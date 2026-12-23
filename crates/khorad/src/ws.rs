//! WebSocket handlers for `/v1/ws/node` and `/v1/ws/client` with bounded queues,
//! frame size limits, and structured `tracing` instrumentation.

use std::sync::Arc;

use axum::extract::ws::{Message, Utf8Bytes, WebSocket};
use futures_util::{SinkExt, StreamExt};
use khora_core::{ExecutionTelemetry, NodeReconcileRequest, ToolExecOutcome};
use khora_proto::{
    AckPayload, ApprovalDecisionPayload, ClientInputPayload, Envelope, ErrCode, HeartbeatPayload,
    LifecycleState, MemSearchReqPayload, MemTierUpdateReqPayload, MemWriteReqPayload, OpCode,
    PROTOCOL_VERSION, ReasonCode, RegisterPayload, StateChangePayload, ToolExecReqPayload,
    ToolMountReqPayload, TurnChunkPayload, TurnDonePayload,
};
use tokio::sync::{broadcast, mpsc, oneshot};
use tracing::Instrument;

use crate::auth::Principal;
use crate::error::WsSendError;
use crate::state::HubState;

/// Maximum permitted WebSocket message/frame size in bytes (1 MiB).
pub const MAX_WS_FRAME_BYTES: usize = 1_048_576;

/// Handles a single authenticated `/v1/ws/node` connection.
pub async fn handle_node_socket(socket: WebSocket, state: Arc<HubState>, principal: Principal) {
    let conn_id = state.next_conn_id();
    let span = tracing::info_span!(
        "ws_node",
        conn_id,
        principal_id = %principal.id,
        role = principal.role as u8
    );

    async move {
        let (mut ws_tx, mut ws_rx) = socket.split();
        let (out_tx, mut out_rx) = mpsc::channel::<Envelope>(state.outbound_capacity());
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let mut shutdown_tx_slot = Some(shutdown_tx);
        let mut bound_node_id: Option<String> = None;

        tracing::info!("ws_node_connected");

        loop {
            tokio::select! {
                _ = &mut shutdown_rx => {
                    tracing::warn!(
                        node_id = bound_node_id.as_deref().unwrap_or(""),
                        conn_id,
                        "ws_node_fenced_closing_superseded_connection"
                    );
                    let _ = ws_tx.send(Message::Close(None)).await;
                    break;
                }
                maybe_out = out_rx.recv() => {
                    let Some(env) = maybe_out else {
                        break;
                    };
                    if let Err(err) = send_envelope(&mut ws_tx, &env).await {
                        tracing::warn!(
                            node_id = bound_node_id.as_deref().unwrap_or(""),
                            op = env.op as u16,
                            error = %err,
                            "ws_node_outbound_send_failed"
                        );
                        break;
                    }
                }
                maybe_in = ws_rx.next() => {
                    let Some(frame_res) = maybe_in else {
                        break;
                    };
                    let msg = match frame_res {
                        Ok(m) => m,
                        Err(err) => {
                            tracing::warn!(
                                node_id = bound_node_id.as_deref().unwrap_or(""),
                                error = %err,
                                "ws_node_recv_error"
                            );
                            break;
                        }
                    };
                    match msg {
                        Message::Text(text) => {
                            let response = if text.len() > MAX_WS_FRAME_BYTES {
                                tracing::warn!(
                                    node_id = bound_node_id.as_deref().unwrap_or(""),
                                    bytes = text.len(),
                                    limit = MAX_WS_FRAME_BYTES,
                                    "ws_node_frame_too_large"
                                );
                                Some(state.build_error_envelope(None, ErrCode::InvalidPayload))
                            } else {
                                process_node_frame(
                                    &state,
                                    &principal,
                                    &out_tx,
                                    &mut shutdown_tx_slot,
                                    conn_id,
                                    &mut bound_node_id,
                                    text.as_str(),
                                )
                            };
                            if let Some(reply) = response
                                && let Err(err) = send_envelope(&mut ws_tx, &reply).await
                            {
                                tracing::warn!(
                                    node_id = bound_node_id.as_deref().unwrap_or(""),
                                    op = reply.op as u16,
                                    error = %err,
                                    "ws_node_reply_send_failed"
                                );
                                break;
                            }
                        }
                        Message::Ping(data) => {
                            if let Err(err) = ws_tx.send(Message::Pong(data)).await {
                                tracing::warn!(error = %err, "ws_node_pong_failed");
                                break;
                            }
                        }
                        Message::Close(_) => break,
                        Message::Binary(_) | Message::Pong(_) => {}
                    }
                }
            }
        }

        if let Some(node_id) = bound_node_id {
            match state.unbind_node_conn(&node_id, conn_id) {
                Ok(true) => match state.engine().handle_node_disconnect(
                    &node_id,
                    ReasonCode::GracefulDisconnect,
                    state.now_ts(),
                ) {
                    Ok(outcome) => {
                        state.forward_handoffs(&outcome.handoff_dispatches);
                    }
                    Err(err) => {
                        tracing::warn!(
                            node_id = %node_id,
                            err_code = err as u16,
                            "ws_node_disconnect_transition_failed"
                        );
                    }
                },
                Ok(false) => {}
                Err(err) => {
                    tracing::warn!(
                        node_id = %node_id,
                        err_code = err as u16,
                        "ws_node_unbind_failed"
                    );
                }
            }
        }
        tracing::info!("ws_node_disconnected");
    }
    .instrument(span)
    .await;
}

fn process_node_frame(
    state: &Arc<HubState>,
    principal: &Principal,
    out_tx: &mpsc::Sender<Envelope>,
    shutdown_tx_slot: &mut Option<oneshot::Sender<()>>,
    conn_id: u64,
    bound_node_id: &mut Option<String>,
    raw: &str,
) -> Option<Envelope> {
    let env: Envelope = match serde_json::from_str(raw) {
        Ok(parsed) => parsed,
        Err(err) => {
            tracing::warn!(error = %err, "ws_node_envelope_parse_failed");
            return Some(state.build_error_envelope(None, ErrCode::InvalidPayload));
        }
    };

    if env.v != PROTOCOL_VERSION {
        tracing::warn!(
            proto_version = env.v,
            expected = PROTOCOL_VERSION,
            "ws_node_proto_version_mismatch"
        );
        return Some(state.build_error_envelope(Some(env.seq), ErrCode::ProtoVersionMismatch));
    }

    let now_ts = state.now_ts();
    if principal.is_guest {
        if let Some(policy) = state.engine().get_guest_policy(&principal.id) {
            if policy.expires_at > 0 && now_ts >= policy.expires_at {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::AuthInvalid));
            }
        } else {
            return Some(state.build_error_envelope(Some(env.seq), ErrCode::AuthInvalid));
        }
    }
    let result = match env.op {
        OpCode::NodeRegister => {
            let in_flight_field_present = env.p.get("in_flight_turn_ids").is_some();
            let in_flight_turn_ids: Vec<String> = env
                .p
                .get("in_flight_turn_ids")
                .and_then(|v| serde_json::from_value::<Vec<String>>(v.clone()).ok())
                .unwrap_or_default();
            let conn_protocol_caps = env
                .p
                .get("protocol_caps")
                .and_then(serde_json::Value::as_u64);
            let conn_recovery_protocol_version = env
                .p
                .get("recovery_protocol_version")
                .and_then(serde_json::Value::as_u64)
                .and_then(|v| u8::try_from(v).ok());
            let req: RegisterPayload = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 101, error = %err, "ws_node_payload_parse_failed");
                    return Some(
                        state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload),
                    );
                }
            };
            if principal.is_guest && req.node_id != principal.id {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            }
            let node_id = req.node_id.clone();
            match state.engine().handle_node_register(req, now_ts) {
                Ok(welcome) => {
                    state.engine().set_node_connection_recovery_caps(
                        &node_id,
                        conn_protocol_caps,
                        conn_recovery_protocol_version,
                    );
                    let epoch = state
                        .engine()
                        .next_node_session_epoch(&node_id)
                        .unwrap_or(1);
                    let shutdown_tx = shutdown_tx_slot
                        .take()
                        .unwrap_or_else(|| oneshot::channel().0);
                    if let Err(err) = state.bind_node_conn_with_fencing(
                        &node_id,
                        conn_id,
                        epoch,
                        out_tx.clone(),
                        shutdown_tx,
                    ) {
                        Err(err)
                    } else {
                        *bound_node_id = Some(node_id.clone());
                        let mut stale_turn_ids = Vec::new();
                        let mut reconciled_frozen_unknown = Vec::new();
                        if let Ok((report, dispatches)) =
                            state.engine().reconcile_node_state_with_mode(
                                &node_id,
                                NodeReconcileRequest {
                                    in_flight_turn_ids,
                                    completed_turns: Vec::new(),
                                },
                                in_flight_field_present,
                                now_ts,
                            )
                        {
                            stale_turn_ids = report.stale_turn_ids;
                            reconciled_frozen_unknown = report.reconciled_frozen_unknown;
                            if !reconciled_frozen_unknown.is_empty() {
                                tracing::warn!(
                                    node_id = %node_id,
                                    authoritative_in_flight_snapshot = in_flight_field_present,
                                    frozen_turns = ?reconciled_frozen_unknown,
                                    "ws_node_reconcile_frozen_unknown_pending_human_verification"
                                );
                            }
                            state.forward_handoffs(&dispatches);
                        }
                        state.notify_peers_of_world_event(
                            &node_id,
                            khora_proto::StimulusKind::PeerEnteredRoom,
                            None,
                            serde_json::json!({
                                "event": "peer_online",
                                "peer_node_id": node_id,
                            }),
                            300,
                        );
                        let mut welcome_val =
                            serde_json::to_value(&welcome).map_err(|_| ErrCode::InternalError);
                        if let Ok(serde_json::Value::Object(ref mut obj)) = welcome_val {
                            obj.insert("session_epoch".to_string(), serde_json::json!(epoch));
                            if !stale_turn_ids.is_empty() {
                                obj.insert(
                                    "stale_turn_ids".to_string(),
                                    serde_json::json!(stale_turn_ids),
                                );
                            }
                            if !reconciled_frozen_unknown.is_empty() {
                                obj.insert(
                                    "reconciled_frozen_unknown".to_string(),
                                    serde_json::json!(reconciled_frozen_unknown),
                                );
                            }
                        }
                        welcome_val.and_then(|val| {
                            state.build_envelope(OpCode::NodeWelcome, Some(env.seq), &val)
                        })
                    }
                }
                Err(err) => Err(err),
            }
        }
        OpCode::NodeHeartbeat => {
            let Some(active_id) = bound_node_id.as_deref() else {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            };
            if !state.is_active_node_conn(active_id, conn_id) {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            }
            let execution_tel: Option<ExecutionTelemetry> = env
                .p
                .get("execution")
                .and_then(|v| serde_json::from_value::<ExecutionTelemetry>(v.clone()).ok());
            let hb: HeartbeatPayload = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 103, error = %err, "ws_node_payload_parse_failed");
                    return Some(
                        state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload),
                    );
                }
            };
            if hb.node_id != active_id {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            }
            match state.engine().handle_node_heartbeat_with_telemetry(
                hb,
                execution_tel.as_ref(),
                now_ts,
            ) {
                Ok(outcome) => {
                    state.forward_handoffs(&outcome.handoff_dispatches);
                    state.build_envelope(
                        OpCode::Ack,
                        Some(env.seq),
                        &AckPayload {
                            turn_id: None,
                            node_id: Some(active_id.to_string()),
                            space_id: None,
                            status_code: 0,
                        },
                    )
                }
                Err(err) => Err(err),
            }
        }
        OpCode::NodeStateChange => {
            let Some(active_id) = bound_node_id.as_deref() else {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            };
            if !state.is_active_node_conn(active_id, conn_id) {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            }
            let change: StateChangePayload = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 104, error = %err, "ws_node_payload_parse_failed");
                    return Some(
                        state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload),
                    );
                }
            };
            if change.node_id != active_id {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            }
            let became_idle = change.next_state == LifecycleState::Idle;
            match state.engine().handle_node_state_change(change, now_ts) {
                Ok(outcome) => {
                    state.forward_handoffs(&outcome.handoff_dispatches);
                    if became_idle {
                        let _ = state.sweep_goal_boards(now_ts);
                    }
                    state.build_envelope(
                        OpCode::Ack,
                        Some(env.seq),
                        &AckPayload {
                            turn_id: None,
                            node_id: Some(active_id.to_string()),
                            space_id: None,
                            status_code: 0,
                        },
                    )
                }
                Err(err) => Err(err),
            }
        }
        OpCode::TurnChunk => {
            let Some(active_id) = bound_node_id.as_deref() else {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            };
            if !state.is_active_node_conn(active_id, conn_id) {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            }
            let chunk: TurnChunkPayload = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 203, error = %err, "ws_node_payload_parse_failed");
                    return Some(
                        state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload),
                    );
                }
            };
            let turn_id = chunk.turn_id.clone();
            match state.engine().handle_turn_chunk(active_id, chunk) {
                Ok(()) => state.build_envelope(
                    OpCode::Ack,
                    Some(env.seq),
                    &AckPayload {
                        turn_id: Some(turn_id),
                        node_id: Some(active_id.to_string()),
                        space_id: None,
                        status_code: 0,
                    },
                ),
                Err(err) => {
                    if err == ErrCode::InvalidPayload {
                        state.maybe_send_zombie_turn_cancel(active_id, &turn_id, now_ts);
                    }
                    Err(err)
                }
            }
        }
        OpCode::TurnDone => {
            let Some(active_id) = bound_node_id.as_deref() else {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            };
            if !state.is_active_node_conn(active_id, conn_id) {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            }
            let done: TurnDonePayload = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 204, error = %err, "ws_node_payload_parse_failed");
                    return Some(
                        state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload),
                    );
                }
            };
            let turn_id = done.turn_id.clone();
            let done_output = done.output.clone();
            match state
                .engine()
                .handle_turn_done_with_flows(active_id, done, now_ts)
            {
                Ok(flow_dispatches) => {
                    state.forward_handoffs(&flow_dispatches);
                    crate::channels::inbound::maybe_deliver_recovered_channel_reply(
                        &state,
                        active_id,
                        &turn_id,
                        &done_output,
                        now_ts,
                    );
                    let _ = state.check_daily_cost_guardrail(now_ts);
                    state.build_envelope(
                        OpCode::Ack,
                        Some(env.seq),
                        &AckPayload {
                            turn_id: Some(turn_id),
                            node_id: Some(active_id.to_string()),
                            space_id: None,
                            status_code: 0,
                        },
                    )
                }
                Err(err) => Err(err),
            }
        }
        OpCode::ToolMountReq => {
            let Some(active_id) = bound_node_id.as_deref() else {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            };
            let req: ToolMountReqPayload = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 205, error = %err, "ws_node_payload_parse_failed");
                    return Some(
                        state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload),
                    );
                }
            };
            match state.engine().handle_tool_mount(active_id, req) {
                Ok(res) => state.build_envelope(OpCode::ToolMountRes, Some(env.seq), &res),
                Err(err) => Err(err),
            }
        }
        OpCode::ToolExecReq => {
            let Some(active_id) = bound_node_id.as_deref() else {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            };
            if !state.is_active_node_conn(active_id, conn_id) {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            }
            let req: ToolExecReqPayload = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 207, error = %err, "ws_node_payload_parse_failed");
                    return Some(
                        state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload),
                    );
                }
            };
            match state
                .engine()
                .handle_tool_exec_with_dispatches(active_id, req, now_ts)
            {
                Ok(exec) => {
                    state.forward_handoffs(&exec.dispatches);
                    match exec.outcome {
                        ToolExecOutcome::Executed(res) => {
                            state.build_envelope(OpCode::ToolExecRes, Some(env.seq), &res)
                        }
                        ToolExecOutcome::PendingApproval(_) => Err(ErrCode::ApprovalPending),
                    }
                }
                Err(err) => Err(err),
            }
        }
        OpCode::NodeControl => {
            let Some(active_id) = bound_node_id.as_deref() else {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            };
            if !state.is_active_node_conn(active_id, conn_id) {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            }
            let action = env
                .p
                .get("action")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if action != "recover_turn_result" {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload));
            }
            let conf: khora_core::TurnRecoveryConfirmation = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 107, error = %err, "ws_node_recovery_confirm_parse_failed");
                    return Some(
                        state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload),
                    );
                }
            };
            let tid = conf.target_turn_id.clone();
            match state.confirm_stalled_turn_recovery(active_id, active_id, &conf, now_ts) {
                Ok(_) => state.build_envelope(
                    OpCode::Ack,
                    Some(env.seq),
                    &AckPayload {
                        turn_id: Some(tid),
                        node_id: Some(active_id.to_string()),
                        space_id: None,
                        status_code: 0,
                    },
                ),
                Err(err) => Err(err),
            }
        }
        OpCode::Ack => return None,
        OpCode::MemSearchReq => {
            let Some(active_id) = bound_node_id.as_deref() else {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            };
            let req: MemSearchReqPayload = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 301, error = %err, "ws_node_payload_parse_failed");
                    return Some(
                        state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload),
                    );
                }
            };
            match state
                .engine()
                .handle_mem_search(active_id, principal.role, req, now_ts)
            {
                Ok(res) => state.build_envelope(OpCode::MemSearchRes, Some(env.seq), &res),
                Err(err) => Err(err),
            }
        }
        OpCode::MemWriteReq => {
            let Some(active_id) = bound_node_id.as_deref() else {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            };
            let req: MemWriteReqPayload = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 303, error = %err, "ws_node_payload_parse_failed");
                    return Some(
                        state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload),
                    );
                }
            };
            match state
                .engine()
                .handle_mem_write(active_id, principal.role, req, now_ts)
            {
                Ok(res) => state.build_envelope(OpCode::MemWriteRes, Some(env.seq), &res),
                Err(err) => Err(err),
            }
        }
        OpCode::MemTierUpdateReq => {
            let Some(active_id) = bound_node_id.as_deref() else {
                return Some(state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied));
            };
            let req: MemTierUpdateReqPayload = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 305, error = %err, "ws_node_payload_parse_failed");
                    return Some(
                        state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload),
                    );
                }
            };
            match state
                .engine()
                .handle_mem_tier_update(active_id, principal.role, req)
            {
                Ok(()) => state.build_envelope(
                    OpCode::Ack,
                    Some(env.seq),
                    &AckPayload {
                        turn_id: None,
                        node_id: Some(active_id.to_string()),
                        space_id: None,
                        status_code: 0,
                    },
                ),
                Err(err) => Err(err),
            }
        }
        _ => Err(ErrCode::InvalidPayload),
    };

    Some(match result {
        Ok(reply) => reply,
        Err(err_code) => {
            tracing::warn!(
                node_id = bound_node_id.as_deref().unwrap_or(""),
                op = env.op as u16,
                err_code = err_code as u16,
                "ws_node_op_failed"
            );
            state.build_error_envelope(Some(env.seq), err_code)
        }
    })
}

/// Handles a single authenticated `/v1/ws/client` connection.
pub async fn handle_client_socket(socket: WebSocket, state: Arc<HubState>, principal: Principal) {
    let conn_id = state.next_conn_id();
    let span = tracing::info_span!(
        "ws_client",
        conn_id,
        principal_id = %principal.id,
        role = principal.role as u8
    );

    async move {
        let (mut ws_tx, mut ws_rx) = socket.split();
        let mut event_rx = state.engine().events().subscribe();
        let mut ping_ticker = tokio::time::interval(std::time::Duration::from_secs(30));
        ping_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ping_ticker.tick().await;

        tracing::info!("ws_client_connected");

        loop {
            tokio::select! {
                _ = ping_ticker.tick() => {
                    if let Err(err) = ws_tx.send(Message::Ping(Vec::new().into())).await {
                        tracing::warn!(error = %err, "ws_client_ping_failed");
                        break;
                    }
                }
                ev_res = event_rx.recv() => {
                    match ev_res {
                        Ok(event) => {
                            let outbound_event = if principal.read_only_observer {
                                let Some(sanitized) = crate::access::redact_ws_event_for_observer(&event) else {
                                    continue;
                                };
                                sanitized
                            } else {
                                event
                            };
                            match outbound_event.to_envelope(state.next_seq(), state.now_ts()) {
                                Ok(env) => {
                                    if let Err(err) = send_envelope(&mut ws_tx, &env).await {
                                        tracing::warn!(
                                            op = env.op as u16,
                                            error = %err,
                                            "ws_client_broadcast_send_failed"
                                        );
                                        break;
                                    }
                                }
                                Err(err) => {
                                    tracing::error!(
                                        err_code = err as u16,
                                        "ws_client_event_encode_failed"
                                    );
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            tracing::warn!(skipped, "ws_client_event_bus_lagged");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                maybe_in = ws_rx.next() => {
                    let Some(frame_res) = maybe_in else {
                        break;
                    };
                    let msg = match frame_res {
                        Ok(m) => m,
                        Err(err) => {
                            tracing::warn!(error = %err, "ws_client_recv_error");
                            break;
                        }
                    };
                    match msg {
                        Message::Text(text) => {
                            let reply = if text.len() > MAX_WS_FRAME_BYTES {
                                tracing::warn!(
                                    bytes = text.len(),
                                    limit = MAX_WS_FRAME_BYTES,
                                    "ws_client_frame_too_large"
                                );
                                state.build_error_envelope(None, ErrCode::InvalidPayload)
                            } else {
                                process_client_frame(&state, &principal, text.as_str()).await
                            };
                            if let Err(err) = send_envelope(&mut ws_tx, &reply).await {
                                tracing::warn!(
                                    op = reply.op as u16,
                                    error = %err,
                                    "ws_client_reply_send_failed"
                                );
                                break;
                            }
                        }
                        Message::Ping(data) => {
                            if let Err(err) = ws_tx.send(Message::Pong(data)).await {
                                tracing::warn!(error = %err, "ws_client_pong_failed");
                                break;
                            }
                        }
                        Message::Close(_) => break,
                        Message::Binary(_) | Message::Pong(_) => {}
                    }
                }
            }
        }

        tracing::info!("ws_client_disconnected");
    }
    .instrument(span)
    .await;
}

async fn process_client_frame(state: &Arc<HubState>, principal: &Principal, raw: &str) -> Envelope {
    let env: Envelope = match serde_json::from_str(raw) {
        Ok(parsed) => parsed,
        Err(err) => {
            tracing::warn!(error = %err, "ws_client_envelope_parse_failed");
            return state.build_error_envelope(None, ErrCode::InvalidPayload);
        }
    };

    if env.v != PROTOCOL_VERSION {
        tracing::warn!(
            proto_version = env.v,
            expected = PROTOCOL_VERSION,
            "ws_client_proto_version_mismatch"
        );
        return state.build_error_envelope(Some(env.seq), ErrCode::ProtoVersionMismatch);
    }

    if principal.read_only_observer {
        return state.build_error_envelope(Some(env.seq), ErrCode::PermissionDenied);
    }

    let now_ts = state.now_ts();
    let result = match env.op {
        OpCode::ClientInput => {
            let idem_key = env
                .p
                .get("idempotency_key")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let mut input: ClientInputPayload = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 201, error = %err, "ws_client_payload_parse_failed");
                    return state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload);
                }
            };
            let target_missing = input
                .target_node_id
                .as_deref()
                .map(str::trim)
                .is_none_or(str::is_empty);
            if target_missing
                && let Some(route) = crate::decision::decide_inbound_route(
                    state,
                    Some(&input.space_id),
                    &input.content,
                    0,
                )
                .await
                && let Some(picked) = route.target_node
            {
                input.target_node_id = Some(picked);
            }
            state
                .submit_and_dispatch_idempotent(&principal.id, input, idem_key.as_deref())
                .and_then(|out| {
                    state.build_envelope(
                        OpCode::Ack,
                        Some(env.seq),
                        &AckPayload {
                            turn_id: Some(out.turn_id),
                            node_id: out.node_id,
                            space_id: out.space_id,
                            status_code: 0,
                        },
                    )
                })
        }
        OpCode::ApprovalDecision => {
            let req: ApprovalDecisionPayload = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 209, error = %err, "ws_client_payload_parse_failed");
                    return state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload);
                }
            };
            match state.resolve_approval(&principal.id, req) {
                Ok(outcome) => state.build_envelope(
                    OpCode::Ack,
                    Some(env.seq),
                    &AckPayload {
                        turn_id: Some(outcome.turn_id),
                        node_id: Some(outcome.node_id),
                        space_id: outcome.space_id,
                        status_code: 0,
                    },
                ),
                Err(err) => Err(err),
            }
        }
        OpCode::MemSearchReq => {
            let req: MemSearchReqPayload = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 301, error = %err, "ws_client_payload_parse_failed");
                    return state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload);
                }
            };
            match state
                .engine()
                .handle_mem_search(&principal.id, principal.role, req, now_ts)
            {
                Ok(res) => state.build_envelope(OpCode::MemSearchRes, Some(env.seq), &res),
                Err(err) => Err(err),
            }
        }
        OpCode::MemWriteReq => {
            let req: MemWriteReqPayload = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 303, error = %err, "ws_client_payload_parse_failed");
                    return state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload);
                }
            };
            match state
                .engine()
                .handle_mem_write(&principal.id, principal.role, req, now_ts)
            {
                Ok(res) => state.build_envelope(OpCode::MemWriteRes, Some(env.seq), &res),
                Err(err) => Err(err),
            }
        }
        OpCode::MemTierUpdateReq => {
            let req: MemTierUpdateReqPayload = match serde_json::from_value(env.p) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(op = 305, error = %err, "ws_client_payload_parse_failed");
                    return state.build_error_envelope(Some(env.seq), ErrCode::InvalidPayload);
                }
            };
            match state
                .engine()
                .handle_mem_tier_update(&principal.id, principal.role, req)
            {
                Ok(()) => state.build_envelope(
                    OpCode::Ack,
                    Some(env.seq),
                    &AckPayload {
                        turn_id: None,
                        node_id: None,
                        space_id: None,
                        status_code: 0,
                    },
                ),
                Err(err) => Err(err),
            }
        }
        _ => Err(ErrCode::InvalidPayload),
    };

    match result {
        Ok(reply) => reply,
        Err(err_code) => {
            tracing::warn!(
                op = env.op as u16,
                err_code = err_code as u16,
                "ws_client_op_failed"
            );
            state.build_error_envelope(Some(env.seq), err_code)
        }
    }
}

async fn send_envelope(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    env: &Envelope,
) -> Result<(), WsSendError> {
    let serialized = serde_json::to_string(env).map_err(WsSendError::Serialize)?;
    ws_tx
        .send(Message::Text(Utf8Bytes::from(serialized)))
        .await
        .map_err(WsSendError::Transport)
}
