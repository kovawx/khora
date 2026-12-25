//! End-to-end integration tests for JIT Tool Mount/Evict (`op=205/206`),
//! Hard Approval Gate (`op=207/208/209/404`), and REST Node Meta Patch (`PATCH /v1/nodes/{id}/meta`).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_core::HubEngine;
use khora_proto::{
    AckPayload, ApprovalDecision, ApprovalDecisionBody, ApprovalDecisionPayload,
    ApprovalPendingPayload, ClientInputPayload, CorePayload, EmpiricalStats, Envelope, ErrCode,
    ErrorBody, FeatureFlags, GovPolicy, LifecycleState, MetaSyncPayload, MetricOp, MetricRule,
    MetricUpdateBody, NodeContract, NodeKind, NodeMeta, NodeMetaPatchPayload, OpCode,
    PROTOCOL_VERSION, ReasonCode, ReasoningEffort, RegisterPayload, RuntimeControl, Space,
    SpaceType, StateChangePayload, TokenRole, ToolExecReqPayload, ToolExecResPayload,
    ToolMountReqPayload, ToolMountResPayload, TurnDispatchPayload, TurnDonePayload, UsageStats,
    WelcomePayload,
};
use khorad::{HubState, TokenStore, build_router};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type WsClient = WebSocketStream<MaybeTlsStream<TcpStream>>;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ADMIN_TOKEN: &str = "approval_admin_secret_0";
const NODE_TOKEN: &str = "approval_node_secret_1";
const CLIENT_TOKEN: &str = "approval_client_secret_2";

struct TestHub {
    addr: SocketAddr,
    _state: Arc<HubState>,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for TestHub {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn spawn_approval_hub() -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin_a", TokenRole::Admin)?;
    tokens.insert_token(NODE_TOKEN, "node_c_auth", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_b", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    engine.tools().register_tool(
        "fs.read",
        serde_json::json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"]
        }),
    )?;
    engine.tools().register_tool(
        "net.send",
        serde_json::json!({
            "type": "object",
            "properties": { "dst": { "type": "string" } },
            "required": ["dst"]
        }),
    )?;
    engine.tools().register_tool(
        "fs.delete",
        serde_json::json!({
            "type": "object",
            "properties": { "path": { "type": "string" } }
        }),
    )?;

    engine.nodes().upsert_profile(NodeMeta {
        node_id: "node_c".to_string(),
        meta_version: 2,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::AUTO_SLEEP,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 32_000,
            protocol_caps: 3,
            allowed_tools: vec!["fs.read".to_string()],
            approval_required_tools: vec!["net.send".to_string()],
            idle_sleep_sec: 900,
            token_budget_daily: 50_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: "core_v2".to_string(),
            samples: vec!["sample_v2".to_string()],
        },
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    })?;

    engine.create_space(Space {
        space_id: "sp_07".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::SteppedTurn,
        member_ids: vec!["node_c".to_string()],
        shared_mem_scope_id: "mem_sp_07".to_string(),
        stage_hint: Some("phase_3".to_string()),
        max_turns: 20,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    })?;

    let state = Arc::new(HubState::new(engine, tokens));
    let router = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;

    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    Ok(TestHub {
        addr,
        _state: state,
        handle,
    })
}

async fn connect_ws(addr: SocketAddr, path: &str, token: &str) -> TestResult<WsClient> {
    let url = format!("ws://{addr}{path}");
    let mut req = url.into_client_request()?;
    req.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {token}"))?,
    );
    let (stream, _) = tokio_tungstenite::connect_async(req).await?;
    Ok(stream)
}

async fn send_ws_envelope<T: Serialize>(
    ws: &mut WsClient,
    op: OpCode,
    seq: u64,
    payload: &T,
) -> TestResult {
    let env = Envelope {
        v: PROTOCOL_VERSION,
        op,
        seq,
        ref_seq: None,
        ts: 1_796_220_000,
        p: serde_json::to_value(payload)?,
    };
    let wire = serde_json::to_string(&env)?;
    ws.send(Message::Text(wire.into())).await?;
    Ok(())
}

async fn recv_ws_envelope(ws: &mut WsClient) -> TestResult<Envelope> {
    let frame = timeout(Duration::from_secs(3), async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(text))) => return Ok::<String, String>(text.to_string()),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(other)) => return Err(format!("unexpected_ws_frame:{other:?}")),
                Some(Err(err)) => return Err(format!("ws_err:{err}")),
                None => return Err("ws_closed".to_string()),
            }
        }
    })
    .await
    .map_err(|_| "ws_recv_timeout")??;

    Ok(serde_json::from_str(&frame)?)
}

async fn raw_http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> TestResult<(u16, String)> {
    let mut stream = TcpStream::connect(addr).await?;
    let payload = body.unwrap_or("");
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if let Some(tok) = token {
        req.push_str(&format!("Authorization: Bearer {tok}\r\n"));
    }
    if !payload.is_empty() {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    req.push_str("\r\n");
    req.push_str(payload);

    stream.write_all(req.as_bytes()).await?;
    stream.flush().await?;

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await?;
    let response = String::from_utf8(raw)?;
    let (head, body_part) = response
        .split_once("\r\n\r\n")
        .ok_or("malformed_http_response")?;
    let status_line = head.lines().next().ok_or("missing_status_line")?;
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .ok_or("missing_status_code")?
        .parse()?;
    Ok((status_code, body_part.to_string()))
}

#[tokio::test]
async fn jit_tool_mount_approval_gate_allow_space_and_meta_patch_e2e() -> TestResult {
    let hub = spawn_approval_hub().await?;

    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    let mut node_ws = connect_ws(hub.addr, "/v1/ws/node", NODE_TOKEN).await?;

    // 1. Register node_c (op=101 -> op=102)
    send_ws_envelope(
        &mut node_ws,
        OpCode::NodeRegister,
        1,
        &RegisterPayload {
            node_id: "node_c".to_string(),
            node_kind: NodeKind::ApiShell,
            cached_meta_version: 0,
            local_tools: vec!["fs.read".to_string()],
            quota_ratio: 1.0,
            load_ratio: 0.0,
            security_policy: None,
        },
    )
    .await?;
    let welcome_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(welcome_env.op, OpCode::NodeWelcome);
    let welcome: WelcomePayload = serde_json::from_value(welcome_env.p)?;
    assert_eq!(welcome.meta_version, 2);

    // Client observes op=401 Unregistered(0) -> Idle(2)
    let reg_bcast = recv_ws_envelope(&mut client_ws).await?;
    assert_eq!(reg_bcast.op, OpCode::NodeStateBroadcast);

    // 2. Dispatch a turn via Client B (op=201 -> op=202)
    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        10,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_c".to_string()),
            input_type: 0,
            content: "run_tools".to_string(),
        },
    )
    .await?;
    let ack_env = recv_ws_envelope(&mut client_ws).await?;
    assert_eq!(ack_env.op, OpCode::Ack);
    let ack: AckPayload = serde_json::from_value(ack_env.p)?;
    let turn_id = ack.turn_id.ok_or("missing_turn_id")?;

    let dispatch_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(dispatch_env.op, OpCode::TurnDispatch);
    let dispatch: TurnDispatchPayload = serde_json::from_value(dispatch_env.p)?;
    assert_eq!(dispatch.turn_id, turn_id);

    // Node transitions Idle(2) -> Busy(3)
    send_ws_envelope(
        &mut node_ws,
        OpCode::NodeStateChange,
        2,
        &StateChangePayload {
            node_id: "node_c".to_string(),
            space_id: Some("sp_07".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Busy,
            reason_code: ReasonCode::EventWake,
            turn_id: Some(turn_id.clone()),
        },
    )
    .await?;
    assert_eq!(recv_ws_envelope(&mut node_ws).await?.op, OpCode::Ack);
    let busy_bcast = recv_ws_envelope(&mut client_ws).await?;
    assert_eq!(busy_bcast.op, OpCode::NodeStateBroadcast);

    // 3. op=205 denied (fs.delete not permitted -> op=999 err_code=2001)
    send_ws_envelope(
        &mut node_ws,
        OpCode::ToolMountReq,
        3,
        &ToolMountReqPayload {
            turn_id: turn_id.clone(),
            tool_id: "fs.delete".to_string(),
        },
    )
    .await?;
    let deny_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(deny_env.op, OpCode::Error);
    assert_eq!(deny_env.ref_seq, Some(3));
    let deny_err: ErrorBody = serde_json::from_value(deny_env.p)?;
    assert_eq!(deny_err.err_code, ErrCode::PermissionDenied);

    // 4. op=205 -> op=206 JIT schema mount for allowed tool (fs.read) & approval tool (net.send)
    send_ws_envelope(
        &mut node_ws,
        OpCode::ToolMountReq,
        4,
        &ToolMountReqPayload {
            turn_id: turn_id.clone(),
            tool_id: "fs.read".to_string(),
        },
    )
    .await?;
    let mount_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(mount_env.op, OpCode::ToolMountRes);
    assert_eq!(mount_env.ref_seq, Some(4));
    let mount_res: ToolMountResPayload = serde_json::from_value(mount_env.p)?;
    assert_eq!(mount_res.tool_id, "fs.read");
    assert_eq!(mount_res.schema["type"], serde_json::json!("object"));

    // Immediate op=207 on allowed tool -> op=208 status_code=0
    send_ws_envelope(
        &mut node_ws,
        OpCode::ToolExecReq,
        5,
        &ToolExecReqPayload {
            turn_id: turn_id.clone(),
            tool_id: "fs.read".to_string(),
            args: serde_json::json!({ "path": "Cargo.toml" }),
        },
    )
    .await?;
    let allow_exec_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(allow_exec_env.op, OpCode::ToolExecRes);
    let allow_exec: ToolExecResPayload = serde_json::from_value(allow_exec_env.p)?;
    assert_eq!(allow_exec.status_code, 0);
    assert_eq!(allow_exec.result["ok"], serde_json::json!(true));

    // 5. op=207 on approval-required tool (net.send) -> hits hard approval gate!
    send_ws_envelope(
        &mut node_ws,
        OpCode::ToolExecReq,
        6,
        &ToolExecReqPayload {
            turn_id: turn_id.clone(),
            tool_id: "net.send".to_string(),
            args: serde_json::json!({ "dst": "10.0.0.1" }),
        },
    )
    .await?;

    // Node receives op=999 (err_code=2004 ApprovalPending)
    let pending_node_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(pending_node_env.op, OpCode::Error);
    assert_eq!(pending_node_env.ref_seq, Some(6));
    let pending_err: ErrorBody = serde_json::from_value(pending_node_env.p)?;
    assert_eq!(pending_err.err_code, ErrCode::ApprovalPending);

    // Client B receives op=401 (Busy(3) -> Blocked(4), reason=401) and op=404 (ApprovalPendingBroadcast)
    let blocked_env = recv_ws_envelope(&mut client_ws).await?;
    assert_eq!(blocked_env.op, OpCode::NodeStateBroadcast);
    let blocked_state: StateChangePayload = serde_json::from_value(blocked_env.p)?;
    assert_eq!(blocked_state.prev_state, LifecycleState::Busy);
    assert_eq!(blocked_state.next_state, LifecycleState::Blocked);
    assert_eq!(blocked_state.reason_code, ReasonCode::ApprovalRequired);

    let apr_env = recv_ws_envelope(&mut client_ws).await?;
    assert_eq!(apr_env.op, OpCode::ApprovalPendingBroadcast);
    let apr_payload: ApprovalPendingPayload = serde_json::from_value(apr_env.p)?;
    assert_eq!(apr_payload.node_id, "node_c");
    assert_eq!(apr_payload.space_id.as_deref(), Some("sp_07"));
    assert_eq!(apr_payload.turn_id, turn_id);
    assert_eq!(apr_payload.tool_id, "net.send");

    // 6. Client B approves via WS op=209(decision=1 AllowOnce)
    send_ws_envelope(
        &mut client_ws,
        OpCode::ApprovalDecision,
        11,
        &ApprovalDecisionPayload {
            approval_id: apr_payload.approval_id,
            decision: ApprovalDecision::AllowOnce,
        },
    )
    .await?;

    // Client B receives Ack and op=401 (Blocked(4) -> Busy(3), reason=0)
    let mut got_ack = false;
    let mut got_resumed = false;
    for _ in 0..2 {
        let env = recv_ws_envelope(&mut client_ws).await?;
        match env.op {
            OpCode::Ack => {
                assert_eq!(env.ref_seq, Some(11));
                got_ack = true;
            }
            OpCode::NodeStateBroadcast => {
                let sc: StateChangePayload = serde_json::from_value(env.p)?;
                assert_eq!(sc.prev_state, LifecycleState::Blocked);
                assert_eq!(sc.next_state, LifecycleState::Busy);
                assert_eq!(sc.reason_code, ReasonCode::Normal);
                got_resumed = true;
            }
            other => return Err(format!("unexpected_client_op:{other:?}").into()),
        }
    }
    assert!(got_ack && got_resumed);

    // Waiting node receives pushed op=208 (status_code=0)
    let exec_res_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(exec_res_env.op, OpCode::ToolExecRes);
    let exec_res: ToolExecResPayload = serde_json::from_value(exec_res_env.p)?;
    assert_eq!(exec_res.tool_id, "net.send");
    assert_eq!(exec_res.status_code, 0);

    // 7. Reject path via op=209(decision=0) -> op=208(status_code=2001)
    send_ws_envelope(
        &mut node_ws,
        OpCode::ToolExecReq,
        7,
        &ToolExecReqPayload {
            turn_id: turn_id.clone(),
            tool_id: "net.send".to_string(),
            args: serde_json::json!({ "dst": "10.0.0.2" }),
        },
    )
    .await?;
    assert_eq!(recv_ws_envelope(&mut node_ws).await?.op, OpCode::Error);
    assert_eq!(
        recv_ws_envelope(&mut client_ws).await?.op,
        OpCode::NodeStateBroadcast
    );
    let apr2_env = recv_ws_envelope(&mut client_ws).await?;
    assert_eq!(apr2_env.op, OpCode::ApprovalPendingBroadcast);
    let apr2: ApprovalPendingPayload = serde_json::from_value(apr2_env.p)?;

    send_ws_envelope(
        &mut client_ws,
        OpCode::ApprovalDecision,
        12,
        &ApprovalDecisionPayload {
            approval_id: apr2.approval_id,
            decision: ApprovalDecision::Reject,
        },
    )
    .await?;
    // Drain Ack + op=401 on client
    let _ = recv_ws_envelope(&mut client_ws).await?;
    let _ = recv_ws_envelope(&mut client_ws).await?;

    let reject_res_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(reject_res_env.op, OpCode::ToolExecRes);
    let reject_res: ToolExecResPayload = serde_json::from_value(reject_res_env.p)?;
    assert_eq!(reject_res.status_code, ErrCode::PermissionDenied as u16);

    // 8. AllowSpace(2) via REST POST /v1/approvals/{id} skips re-approval on subsequent calls!
    send_ws_envelope(
        &mut node_ws,
        OpCode::ToolExecReq,
        8,
        &ToolExecReqPayload {
            turn_id: turn_id.clone(),
            tool_id: "net.send".to_string(),
            args: serde_json::json!({ "dst": "10.0.0.3" }),
        },
    )
    .await?;
    assert_eq!(recv_ws_envelope(&mut node_ws).await?.op, OpCode::Error);
    assert_eq!(
        recv_ws_envelope(&mut client_ws).await?.op,
        OpCode::NodeStateBroadcast
    );
    let apr3_env = recv_ws_envelope(&mut client_ws).await?;
    let apr3: ApprovalPendingPayload = serde_json::from_value(apr3_env.p)?;

    let body = serde_json::to_string(&ApprovalDecisionBody {
        decision: ApprovalDecision::AllowSpace,
    })?;
    let (status, _) = raw_http_request(
        hub.addr,
        "POST",
        &format!("/v1/approvals/{}", apr3.approval_id),
        Some(CLIENT_TOKEN),
        Some(&body),
    )
    .await?;
    assert_eq!(status, 200);
    // Client receives op=401 (4 -> 3) and node receives op=208 (status_code=0)
    assert_eq!(
        recv_ws_envelope(&mut client_ws).await?.op,
        OpCode::NodeStateBroadcast
    );
    let allow_space_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(allow_space_env.op, OpCode::ToolExecRes);
    let allow_space_res: ToolExecResPayload = serde_json::from_value(allow_space_env.p)?;
    assert_eq!(allow_space_res.status_code, 0);

    // Next call to net.send in sp_07 skips approval gate completely -> immediate op=208!
    send_ws_envelope(
        &mut node_ws,
        OpCode::ToolExecReq,
        9,
        &ToolExecReqPayload {
            turn_id: turn_id.clone(),
            tool_id: "net.send".to_string(),
            args: serde_json::json!({ "dst": "10.0.0.4" }),
        },
    )
    .await?;
    let cached_exec_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(cached_exec_env.op, OpCode::ToolExecRes);
    let cached_exec: ToolExecResPayload = serde_json::from_value(cached_exec_env.p)?;
    assert_eq!(cached_exec.status_code, 0);

    // Complete turn cleanly (proving active_turns was preserved across Blocked(4) approval pause)
    send_ws_envelope(
        &mut node_ws,
        OpCode::TurnDone,
        10,
        &TurnDonePayload {
            turn_id: turn_id.clone(),
            status_code: 0,
            output: "tools_done".to_string(),
            usage: UsageStats {
                in_tokens: 50,
                cached_in_tokens: 30,
                out_tokens: 20,
                latency_ms: 15,
            },
            phases: Vec::new(),
        },
    )
    .await?;
    assert_eq!(recv_ws_envelope(&mut node_ws).await?.op, OpCode::Ack);
    assert_eq!(
        recv_ws_envelope(&mut client_ws).await?.op,
        OpCode::TurnStreamBroadcast
    );

    // 9. PATCH /v1/nodes/node_c/meta bumps meta_version & hot-pushes op=105 to connected node
    let patch_body = serde_json::to_string(&NodeMetaPatchPayload {
        core_payload: Some(CorePayload {
            essence: "core_v3".to_string(),
            samples: vec!["sample_v3".to_string()],
        }),
        feature_flags: Some(FeatureFlags::AUTO_SLEEP | FeatureFlags::METRIC_INJECTION),
        allowed_tools: Some(vec!["fs.read".to_string(), "fs.delete".to_string()]),
        approval_required_tools: None,
        runtime_control: None,
        idle_sleep_sec: None,
        token_budget_daily: None,
        metric_rules: None,
        capability_note: None,
    })?;
    let (patch_status, patch_resp) = raw_http_request(
        hub.addr,
        "PATCH",
        "/v1/nodes/node_c/meta",
        Some(ADMIN_TOKEN),
        Some(&patch_body),
    )
    .await?;
    assert_eq!(patch_status, 200);
    let patched_meta: NodeMeta = serde_json::from_str(&patch_resp)?;
    assert_eq!(patched_meta.meta_version, 3);
    assert_eq!(patched_meta.core_payload.essence, "core_v3");

    let sync_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(sync_env.op, OpCode::NodeMetaSync);
    let sync_payload: MetaSyncPayload = serde_json::from_value(sync_env.p)?;
    assert_eq!(sync_payload.meta_version, 3);
    assert_eq!(
        sync_payload
            .core_payload
            .as_ref()
            .map(|c| c.essence.as_str()),
        Some("core_v3")
    );

    // 10. GET /v1/nodes returns updated NodeMeta snapshot
    let (list_status, list_resp) =
        raw_http_request(hub.addr, "GET", "/v1/nodes", Some(CLIENT_TOKEN), None).await?;
    assert_eq!(list_status, 200);
    let nodes: Vec<NodeMeta> = serde_json::from_str(&list_resp)?;
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].node_id, "node_c");
    assert_eq!(nodes[0].meta_version, 3);

    Ok(())
}

#[tokio::test]
async fn patch_node_meta_runtime_control_hot_pushes_op105_and_populates_turn_dispatch() -> TestResult
{
    let hub = spawn_approval_hub().await?;
    let mut node_ws = connect_ws(hub.addr, "/v1/ws/node", NODE_TOKEN).await?;
    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    // 1. Register node_c (Idle)
    send_ws_envelope(
        &mut node_ws,
        OpCode::NodeRegister,
        1,
        &RegisterPayload {
            node_id: "node_c".to_string(),
            node_kind: NodeKind::ApiShell,
            cached_meta_version: 0,
            local_tools: vec!["fs.read".to_string()],
            quota_ratio: 1.0,
            load_ratio: 0.0,
            security_policy: None,
        },
    )
    .await?;
    let welcome_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(welcome_env.op, OpCode::NodeWelcome);
    let _bcast = recv_ws_envelope(&mut client_ws).await?;

    // 2. PATCH /v1/nodes/node_c/meta with runtime_control (including unsanitized whitespace/control chars)
    let patch_body = serde_json::to_string(&NodeMetaPatchPayload {
        runtime_control: Some(RuntimeControl {
            reasoning_effort: ReasoningEffort::High,
            thinking_budget_tokens: 16_000,
            model_override: Some("  claude-opus-4-20250514  ".to_string()),
            active_model: None,
            available_models: Vec::new(),
            service_tier: Some("  FAST ".to_string()),
            available_service_tiers: Vec::new(),
            cli_extra_args: vec![
                " --search ".to_string(),
                "   ".to_string(),
                "drop\nctrl".to_string(),
                "--verbose".to_string(),
            ],
        }),
        ..NodeMetaPatchPayload::default()
    })?;
    let (patch_status, patch_resp) = raw_http_request(
        hub.addr,
        "PATCH",
        "/v1/nodes/node_c/meta",
        Some(ADMIN_TOKEN),
        Some(&patch_body),
    )
    .await?;
    assert_eq!(patch_status, 200);

    let expected_rc = RuntimeControl {
        reasoning_effort: ReasoningEffort::High,
        thinking_budget_tokens: 16_000,
        model_override: Some("claude-opus-4-20250514".to_string()),
        active_model: None,
        available_models: Vec::new(),
        service_tier: Some("fast".to_string()),
        available_service_tiers: Vec::new(),
        cli_extra_args: vec!["--search".to_string(), "--verbose".to_string()],
    };
    let patched_meta: NodeMeta = serde_json::from_str(&patch_resp)?;
    assert_eq!(patched_meta.meta_version, 3);
    assert_eq!(patched_meta.runtime_control.as_ref(), Some(&expected_rc));

    // 3. Connected node immediately receives hot-pushed op=105 NodeMetaSync carrying runtime_control
    let sync_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(sync_env.op, OpCode::NodeMetaSync);
    let sync_payload: MetaSyncPayload = serde_json::from_value(sync_env.p)?;
    assert_eq!(sync_payload.meta_version, 3);
    assert_eq!(sync_payload.runtime_control.as_ref(), Some(&expected_rc));

    // 4. Client submits op=201 ClientInput -> dispatched op=202 TurnDispatch carries runtime_control
    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        10,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_c".to_string()),
            input_type: 0,
            content: "analyze deeply".to_string(),
        },
    )
    .await?;
    let ack_env = recv_ws_envelope(&mut client_ws).await?;
    assert_eq!(ack_env.op, OpCode::Ack);

    let dispatch_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(dispatch_env.op, OpCode::TurnDispatch);
    let dispatch: TurnDispatchPayload = serde_json::from_value(dispatch_env.p)?;
    assert_eq!(dispatch.meta_version, 3);
    assert_eq!(dispatch.runtime_control.as_ref(), Some(&expected_rc));

    Ok(())
}

#[tokio::test]
async fn patch_node_meta_full_contract_persists_hot_pushes_and_evaluates_metric_rules() -> TestResult
{
    let db_path = std::env::temp_dir().join(format!(
        "khora_patch_full_contract_{}.sqlite3",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&db_path);
    let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));

    let result: TestResult = async {
        // Boot 1: Hub backed by SQLite file
        let tokens = Arc::new(TokenStore::new());
        tokens.insert_token(ADMIN_TOKEN, "admin_a", TokenRole::Admin)?;
        tokens.insert_token(NODE_TOKEN, "node_c_auth", TokenRole::Node)?;
        tokens.insert_token(CLIENT_TOKEN, "client_b", TokenRole::Client)?;

        let engine = Arc::new(HubEngine::with_db_path(&db_path)?);
        engine.nodes().upsert_profile(NodeMeta {
            node_id: "node_c".to_string(),
            meta_version: 2,
            lifecycle_state: LifecycleState::Unregistered,
            reason_code: ReasonCode::Normal,
            feature_flags: FeatureFlags::AUTO_SLEEP,
            contract: NodeContract {
                cap_codes: vec![1001],
                effective_ctx_tokens: 32_000,
                protocol_caps: 3,
                allowed_tools: vec!["fs.read".to_string()],
                approval_required_tools: vec!["net.send".to_string()],
                idle_sleep_sec: 900,
                token_budget_daily: 50_000,
            },
            empirical: EmpiricalStats::default(),
            core_payload: CorePayload {
                essence: "core_v2".to_string(),
                samples: vec!["sample_v2".to_string()],
            },
            metrics: BTreeMap::new(),
            metric_rules: Vec::new(),
            runtime_control: None,
            capability_note: None,
        })?;
        engine.create_space(Space {
            space_id: "sp_07".to_string(),
            space_type: SpaceType::DynamicGroup,
            gov_policy: GovPolicy::SteppedTurn,
            member_ids: vec!["node_c".to_string()],
            shared_mem_scope_id: "mem_sp_07".to_string(),
            stage_hint: Some("phase_full".to_string()),
            max_turns: 20,
            token_budget_cap: 50_000,
            on_close_archive_mode: 0,
        })?;

        let state = Arc::new(HubState::new(engine, Arc::clone(&tokens)));
        let router = build_router(Arc::clone(&state));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let hub1 = TestHub {
            addr,
            _state: state,
            handle: tokio::spawn(async move {
                let _ = axum::serve(listener, router).await;
            }),
        };

        let mut node_ws = connect_ws(hub1.addr, "/v1/ws/node", NODE_TOKEN).await?;
        let mut client_ws = connect_ws(hub1.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

        // 1. Register node_c
        send_ws_envelope(
            &mut node_ws,
            OpCode::NodeRegister,
            1,
            &RegisterPayload {
                node_id: "node_c".to_string(),
                node_kind: NodeKind::ApiShell,
                cached_meta_version: 0,
                local_tools: vec!["fs.read".to_string()],
                quota_ratio: 1.0,
                load_ratio: 0.0,
                security_policy: None,
            },
        )
        .await?;
        assert_eq!(
            recv_ws_envelope(&mut node_ws).await?.op,
            OpCode::NodeWelcome
        );
        let _bcast = recv_ws_envelope(&mut client_ws).await?;

        // 2. PATCH /v1/nodes/node_c/meta with full contract fields
        let patch_body = serde_json::to_string(&NodeMetaPatchPayload {
            core_payload: Some(CorePayload {
                essence: "core_v3_full".to_string(),
                samples: vec![
                    "  sample_one  ".to_string(),
                    "   ".to_string(),
                    "sample_two".to_string(),
                ],
            }),
            feature_flags: Some(FeatureFlags::AUTO_SLEEP | FeatureFlags::METRIC_INJECTION),
            idle_sleep_sec: Some(360),
            token_budget_daily: Some(18_000),
            metric_rules: Some(vec![
                MetricRule {
                    metric_id: "  energy  ".to_string(),
                    op: MetricOp::Lt,
                    threshold: 0.35,
                    ephemeral_hint: "  conserve_tokens  ".to_string(),
                },
                MetricRule {
                    metric_id: "   ".to_string(),
                    op: MetricOp::Gt,
                    threshold: 0.9,
                    ephemeral_hint: "should_be_dropped".to_string(),
                },
                MetricRule {
                    metric_id: "mood".to_string(),
                    op: MetricOp::Lte,
                    threshold: 0.2,
                    ephemeral_hint: "   ".to_string(),
                },
            ]),
            ..NodeMetaPatchPayload::default()
        })?;
        let (patch_status, patch_resp) = raw_http_request(
            hub1.addr,
            "PATCH",
            "/v1/nodes/node_c/meta",
            Some(ADMIN_TOKEN),
            Some(&patch_body),
        )
        .await?;
        assert_eq!(patch_status, 200);

        let expected_rules = vec![MetricRule {
            metric_id: "energy".to_string(),
            op: MetricOp::Lt,
            threshold: 0.35,
            ephemeral_hint: "conserve_tokens".to_string(),
        }];
        let expected_samples = vec!["sample_one".to_string(), "sample_two".to_string()];

        let patched: NodeMeta = serde_json::from_str(&patch_resp)?;
        assert_eq!(patched.meta_version, 3);
        assert_eq!(patched.contract.idle_sleep_sec, 360);
        assert_eq!(patched.contract.token_budget_daily, 18_000);
        assert_eq!(patched.metric_rules, expected_rules);
        assert_eq!(patched.core_payload.essence, "core_v3_full");
        assert_eq!(patched.core_payload.samples, expected_samples);

        // 3. Connected node immediately receives op=105 hot-push
        let sync_env = recv_ws_envelope(&mut node_ws).await?;
        assert_eq!(sync_env.op, OpCode::NodeMetaSync);
        let sync_payload: MetaSyncPayload = serde_json::from_value(sync_env.p)?;
        assert_eq!(sync_payload.meta_version, 3);
        assert_eq!(
            sync_payload.feature_flags,
            FeatureFlags::AUTO_SLEEP | FeatureFlags::METRIC_INJECTION
        );
        assert_eq!(
            sync_payload.core_payload,
            Some(patched.core_payload.clone())
        );

        // 4. Update metric & submit turn -> updated metric_rules & token_budget_daily take effect immediately
        let metric_body = serde_json::to_string(&MetricUpdateBody { value: 0.2 })?;
        let (m_status, _) = raw_http_request(
            hub1.addr,
            "POST",
            "/v1/nodes/node_c/metrics/energy",
            Some(ADMIN_TOKEN),
            Some(&metric_body),
        )
        .await?;
        assert_eq!(m_status, 200);
        let _metric_bcast = recv_ws_envelope(&mut client_ws).await?;

        send_ws_envelope(
            &mut client_ws,
            OpCode::ClientInput,
            11,
            &ClientInputPayload {
                space_id: "sp_07".to_string(),
                target_node_id: Some("node_c".to_string()),
                input_type: 0,
                content: "check rules".to_string(),
            },
        )
        .await?;
        assert_eq!(recv_ws_envelope(&mut client_ws).await?.op, OpCode::Ack);

        let dispatch_env = recv_ws_envelope(&mut node_ws).await?;
        assert_eq!(dispatch_env.op, OpCode::TurnDispatch);
        let dispatch: TurnDispatchPayload = serde_json::from_value(dispatch_env.p)?;
        assert_eq!(dispatch.meta_version, 3);
        assert_eq!(
            dispatch.ephemeral_hints,
            vec!["conserve_tokens".to_string()]
        );
        assert_eq!(dispatch.turn_token_budget, 18_000);

        // Drop boot 1 connections & hub, then reload from SQLite and verify via GET /v1/nodes
        drop(node_ws);
        drop(client_ws);
        drop(hub1);

        let reloaded_engine = Arc::new(HubEngine::with_db_path(&db_path)?);
        let reloaded_state = Arc::new(HubState::new(reloaded_engine, tokens));
        let reloaded_router = build_router(Arc::clone(&reloaded_state));
        let reloaded_listener = TcpListener::bind("127.0.0.1:0").await?;
        let reloaded_addr = reloaded_listener.local_addr()?;
        let _hub2 = TestHub {
            addr: reloaded_addr,
            _state: reloaded_state,
            handle: tokio::spawn(async move {
                let _ = axum::serve(reloaded_listener, reloaded_router).await;
            }),
        };

        let (list_status, list_resp) =
            raw_http_request(reloaded_addr, "GET", "/v1/nodes", Some(CLIENT_TOKEN), None).await?;
        assert_eq!(list_status, 200);
        let nodes: Vec<NodeMeta> = serde_json::from_str(&list_resp)?;
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].node_id, "node_c");
        assert_eq!(nodes[0].meta_version, 3);
        assert_eq!(nodes[0].contract.idle_sleep_sec, 360);
        assert_eq!(nodes[0].contract.token_budget_daily, 18_000);
        assert_eq!(nodes[0].metric_rules, expected_rules);
        assert_eq!(nodes[0].core_payload.essence, "core_v3_full");
        assert_eq!(nodes[0].core_payload.samples, expected_samples);

        Ok(())
    }
    .await;

    let _ = std::fs::remove_file(&db_path);
    let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));

    result
}
