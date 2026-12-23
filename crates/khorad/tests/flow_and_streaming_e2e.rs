//! Phase 6A End-to-End Integration Tests for `khorad`:
//! 1. Multi-Turn Sliding History (`recent_history`) across 3 sequential turns with hard cap.
//! 2. Multi-Agent Auto-Handoff Flow Pipeline (`B -> A -> n_worker_1 -> n_reviewer_2 -> B`)
//!    including REST `POST/GET/DELETE /v1/flows` and auto-wakeup of `Sleeping (5)` target (`5->2, reason=102`).
//! 3. Cyclic Flow (`n_1 <-> n_2`) cleanly stopped by `Space.max_turns` circuit breaker without infinite loop.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_core::HubEngine;
use khora_proto::{
    AckPayload, ClientInputPayload, CorePayload, EmpiricalStats, Envelope, FeatureFlags, FlowEdge,
    GovPolicy, HistoryRole, LifecycleState, NodeContract, NodeKind, NodeMeta, OpCode,
    PROTOCOL_VERSION, PhaseCode, ReasonCode, RegisterPayload, Space, SpaceType, StateChangePayload,
    StreamEventKind, TokenRole, TurnChunkPayload, TurnDispatchPayload, TurnDonePayload,
    TurnStreamPayload, UsageStats,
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

const ADMIN_TOKEN: &str = "phase6a_admin_tok";
const WORKER_TOKEN: &str = "phase6a_worker_tok";
const REVIEWER_TOKEN: &str = "phase6a_reviewer_tok";
const CLIENT_TOKEN: &str = "phase6a_client_tok";

struct TestHub {
    addr: SocketAddr,
    state: Arc<HubState>,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for TestHub {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

fn make_node_meta(node_id: &str) -> NodeMeta {
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::AUTO_SLEEP,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 32_000,
            protocol_caps: 3,
            allowed_tools: vec![],
            approval_required_tools: vec![],
            idle_sleep_sec: 900,
            token_budget_daily: 50_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: format!("core_{node_id}"),
            samples: vec![],
        },
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    }
}

async fn spawn_flow_hub(space_max_turns: u32) -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin_a", TokenRole::Admin)?;
    tokens.insert_token(WORKER_TOKEN, "n_worker_1", TokenRole::Node)?;
    tokens.insert_token(REVIEWER_TOKEN, "n_reviewer_2", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_b", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    engine
        .nodes()
        .upsert_profile(make_node_meta("n_worker_1"))?;
    engine
        .nodes()
        .upsert_profile(make_node_meta("n_reviewer_2"))?;
    engine.create_space(Space {
        space_id: "sp_pipe".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::SteppedTurn,
        member_ids: vec!["n_worker_1".to_string(), "n_reviewer_2".to_string()],
        shared_mem_scope_id: "mem_sp_pipe".to_string(),
        stage_hint: Some("stage_pipe".to_string()),
        max_turns: space_max_turns,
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
        state,
        handle,
    })
}

async fn http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> TestResult<(u16, String)> {
    let mut stream = TcpStream::connect(addr).await?;
    let payload = body.unwrap_or("");
    let auth_header = token.map_or_else(String::new, |t| format!("Authorization: Bearer {t}\r\n"));
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{auth_header}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(req.as_bytes()).await?;
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await?;
    let raw = String::from_utf8(buf)?;
    let (head, resp_body) = raw.split_once("\r\n\r\n").ok_or("malformed_http_resp")?;
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .ok_or("missing_http_status")?
        .parse::<u16>()?;
    Ok((status, resp_body.to_string()))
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
        ts: 1_796_240_000,
        p: serde_json::to_value(payload)?,
    };
    let wire = serde_json::to_string(&env)?;
    ws.send(Message::Text(wire.into())).await?;
    Ok(())
}

async fn recv_ws_envelope(ws: &mut WsClient) -> TestResult<Envelope> {
    let frame = timeout(Duration::from_secs(5), async {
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

async fn register_node(ws: &mut WsClient, node_id: &str, seq: u64) -> TestResult {
    send_ws_envelope(
        ws,
        OpCode::NodeRegister,
        seq,
        &RegisterPayload {
            node_id: node_id.to_string(),
            node_kind: NodeKind::ApiShell,
            cached_meta_version: 0,
            local_tools: vec![],
            quota_ratio: 1.0,
            load_ratio: 0.0,
            security_policy: None,
        },
    )
    .await?;
    let welcome = recv_ws_envelope(ws).await?;
    assert_eq!(welcome.op, OpCode::NodeWelcome);
    Ok(())
}

#[tokio::test]
async fn multi_turn_sliding_history_populates_in_order_and_respects_hard_cap() -> TestResult {
    let hub = spawn_flow_hub(20).await?;
    hub.state.engine().set_max_history_turns(3);

    let mut worker_ws = connect_ws(hub.addr, "/v1/ws/node", WORKER_TOKEN).await?;
    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    register_node(&mut worker_ws, "n_worker_1", 1).await?;

    // Turn 1
    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        10,
        &ClientInputPayload {
            space_id: "sp_pipe".to_string(),
            target_node_id: Some("n_worker_1".to_string()),
            input_type: 0,
            content: "q_one".to_string(),
        },
    )
    .await?;
    let d1_env = recv_ws_envelope(&mut worker_ws).await?;
    assert_eq!(d1_env.op, OpCode::TurnDispatch);
    let d1: TurnDispatchPayload = serde_json::from_value(d1_env.p)?;
    assert!(d1.recent_history.is_empty());

    send_ws_envelope(
        &mut worker_ws,
        OpCode::TurnDone,
        2,
        &TurnDonePayload {
            turn_id: d1.turn_id,
            status_code: 0,
            output: "a_one".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
    )
    .await?;
    assert_eq!(recv_ws_envelope(&mut worker_ws).await?.op, OpCode::Ack);

    // Turn 2: recent_history contains [User(q_one), Assistant(a_one)]
    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        11,
        &ClientInputPayload {
            space_id: "sp_pipe".to_string(),
            target_node_id: Some("n_worker_1".to_string()),
            input_type: 0,
            content: "q_two".to_string(),
        },
    )
    .await?;
    let d2_env = recv_ws_envelope(&mut worker_ws).await?;
    let d2: TurnDispatchPayload = serde_json::from_value(d2_env.p)?;
    assert_eq!(d2.recent_history.len(), 2);
    assert_eq!(d2.recent_history[0].role, HistoryRole::User);
    assert_eq!(d2.recent_history[0].content, "q_one");
    assert_eq!(d2.recent_history[1].role, HistoryRole::Assistant);
    assert_eq!(d2.recent_history[1].content, "a_one");

    send_ws_envelope(
        &mut worker_ws,
        OpCode::TurnDone,
        3,
        &TurnDonePayload {
            turn_id: d2.turn_id,
            status_code: 0,
            output: "a_two".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
    )
    .await?;
    assert_eq!(recv_ws_envelope(&mut worker_ws).await?.op, OpCode::Ack);

    // Turn 3: 4 prior messages exist, hard-capped to newest 3 ([a_one, q_two, a_two])
    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        12,
        &ClientInputPayload {
            space_id: "sp_pipe".to_string(),
            target_node_id: Some("n_worker_1".to_string()),
            input_type: 0,
            content: "q_three".to_string(),
        },
    )
    .await?;
    let d3_env = recv_ws_envelope(&mut worker_ws).await?;
    let d3: TurnDispatchPayload = serde_json::from_value(d3_env.p)?;
    assert_eq!(d3.recent_history.len(), 3);
    assert_eq!(d3.recent_history[0].role, HistoryRole::Assistant);
    assert_eq!(d3.recent_history[0].content, "a_one");
    assert_eq!(d3.recent_history[1].role, HistoryRole::User);
    assert_eq!(d3.recent_history[1].content, "q_two");
    assert_eq!(d3.recent_history[2].role, HistoryRole::Assistant);
    assert_eq!(d3.recent_history[2].content, "a_two");
    assert_eq!(d3.input.content, "q_three");
    Ok(())
}

#[tokio::test]
async fn auto_handoff_flow_wakes_sleeping_reviewer_and_delivers_final_review() -> TestResult {
    let hub = spawn_flow_hub(20).await?;

    // Register FlowEdge(n_worker_1 -> n_reviewer_2) via REST Admin API
    let edge = FlowEdge {
        flow_id: "fl_worker_to_reviewer".to_string(),
        space_id: "sp_pipe".to_string(),
        from_node_id: "n_worker_1".to_string(),
        to_node_id: "n_reviewer_2".to_string(),
        trigger_status_code: 0,
        enabled: true,
    };
    let (post_status, post_body) = http_request(
        hub.addr,
        "POST",
        "/v1/flows",
        Some(ADMIN_TOKEN),
        Some(&serde_json::to_string(&edge)?),
    )
    .await?;
    assert_eq!(post_status, 201);
    let created: FlowEdge = serde_json::from_str(&post_body)?;
    assert_eq!(created, edge);

    let (get_status, get_body) = http_request(
        hub.addr,
        "GET",
        "/v1/flows?space_id=sp_pipe",
        Some(CLIENT_TOKEN),
        None,
    )
    .await?;
    assert_eq!(get_status, 200);
    let listed: Vec<FlowEdge> = serde_json::from_str(&get_body)?;
    assert_eq!(listed, vec![edge]);

    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    let mut worker_ws = connect_ws(hub.addr, "/v1/ws/node", WORKER_TOKEN).await?;
    let mut reviewer_ws = connect_ws(hub.addr, "/v1/ws/node", REVIEWER_TOKEN).await?;

    register_node(&mut worker_ws, "n_worker_1", 1).await?;
    register_node(&mut reviewer_ws, "n_reviewer_2", 1).await?;

    // Put n_reviewer_2 into Sleeping (5)
    send_ws_envelope(
        &mut reviewer_ws,
        OpCode::NodeStateChange,
        2,
        &StateChangePayload {
            node_id: "n_reviewer_2".to_string(),
            space_id: None,
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Sleeping,
            reason_code: ReasonCode::IdleTimeout,
            turn_id: None,
        },
    )
    .await?;
    assert_eq!(recv_ws_envelope(&mut reviewer_ws).await?.op, OpCode::Ack);

    // Client B submits task to n_worker_1
    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        100,
        &ClientInputPayload {
            space_id: "sp_pipe".to_string(),
            target_node_id: Some("n_worker_1".to_string()),
            input_type: 0,
            content: "draft_spec".to_string(),
        },
    )
    .await?;

    // n_worker_1 receives dispatch and finishes TurnDone -> triggers auto-handoff to sleeping n_reviewer_2
    let worker_disp_env = recv_ws_envelope(&mut worker_ws).await?;
    assert_eq!(worker_disp_env.op, OpCode::TurnDispatch);
    let worker_disp: TurnDispatchPayload = serde_json::from_value(worker_disp_env.p)?;
    assert_eq!(worker_disp.input.content, "draft_spec");

    send_ws_envelope(
        &mut worker_ws,
        OpCode::TurnDone,
        2,
        &TurnDonePayload {
            turn_id: worker_disp.turn_id,
            status_code: 0,
            output: "worker_draft_v1".to_string(),
            usage: UsageStats {
                in_tokens: 10,
                cached_in_tokens: 0,
                out_tokens: 15,
                latency_ms: 5,
            },
            phases: Vec::new(),
        },
    )
    .await?;
    assert_eq!(recv_ws_envelope(&mut worker_ws).await?.op, OpCode::Ack);

    // n_reviewer_2 automatically receives follow-up TurnDispatch carrying n_worker_1's output!
    let reviewer_disp_env = recv_ws_envelope(&mut reviewer_ws).await?;
    assert_eq!(reviewer_disp_env.op, OpCode::TurnDispatch);
    let reviewer_disp: TurnDispatchPayload = serde_json::from_value(reviewer_disp_env.p)?;
    assert_eq!(reviewer_disp.input.from_id, "n_worker_1");
    assert_eq!(reviewer_disp.input.content, "worker_draft_v1");

    // n_reviewer_2 streams chunk + completes final review
    send_ws_envelope(
        &mut reviewer_ws,
        OpCode::TurnChunk,
        3,
        &TurnChunkPayload {
            turn_id: reviewer_disp.turn_id.clone(),
            phase_code: PhaseCode::OutputDelta,
            delta: "approved:".to_string(),
            usage: None,
        },
    )
    .await?;
    assert_eq!(recv_ws_envelope(&mut reviewer_ws).await?.op, OpCode::Ack);

    send_ws_envelope(
        &mut reviewer_ws,
        OpCode::TurnDone,
        4,
        &TurnDonePayload {
            turn_id: reviewer_disp.turn_id,
            status_code: 0,
            output: "approved:worker_draft_v1".to_string(),
            usage: UsageStats {
                in_tokens: 20,
                cached_in_tokens: 0,
                out_tokens: 12,
                latency_ms: 6,
            },
            phases: Vec::new(),
        },
    )
    .await?;
    assert_eq!(recv_ws_envelope(&mut reviewer_ws).await?.op, OpCode::Ack);

    // Verify Client B observed: wake 401 (5->2, reason=102) AND reviewer's final 403 Done!
    let mut saw_reviewer_wake = false;
    let mut saw_final_review = false;
    for _ in 0..16 {
        let env = recv_ws_envelope(&mut client_ws).await?;
        match env.op {
            OpCode::NodeStateBroadcast => {
                let sc: StateChangePayload = serde_json::from_value(env.p)?;
                if sc.node_id == "n_reviewer_2"
                    && sc.prev_state == LifecycleState::Sleeping
                    && sc.next_state == LifecycleState::Idle
                    && sc.reason_code == ReasonCode::EventWake
                {
                    saw_reviewer_wake = true;
                }
            }
            OpCode::TurnStreamBroadcast => {
                let ts: TurnStreamPayload = serde_json::from_value(env.p)?;
                if ts.node_id == "n_reviewer_2"
                    && ts.event_kind == StreamEventKind::Done
                    && ts.delta == "approved:worker_draft_v1"
                {
                    saw_final_review = true;
                    break;
                }
            }
            _ => {}
        }
    }
    assert!(saw_reviewer_wake);
    assert!(saw_final_review);

    // Delete flow via REST DELETE /v1/flows/{flow_id}
    let (del_status, del_body) = http_request(
        hub.addr,
        "DELETE",
        "/v1/flows/fl_worker_to_reviewer",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(del_status, 200);
    let ack: AckPayload = serde_json::from_str(&del_body)?;
    assert_eq!(ack.status_code, 0);

    let (get_after_status, get_after_body) = http_request(
        hub.addr,
        "GET",
        "/v1/flows?space_id=sp_pipe",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(get_after_status, 200);
    let after_list: Vec<FlowEdge> = serde_json::from_str(&get_after_body)?;
    assert!(after_list.is_empty());
    Ok(())
}

#[tokio::test]
async fn cyclic_flow_stops_cleanly_at_space_max_turns_without_infinite_loop() -> TestResult {
    // Space hard-capped at max_turns = 2 to prove cyclic n_worker_1 <-> n_reviewer_2 stops cleanly.
    let hub = spawn_flow_hub(2).await?;
    hub.state.engine().register_flow(FlowEdge {
        flow_id: "fl_cycle_a".to_string(),
        space_id: "sp_pipe".to_string(),
        from_node_id: "n_worker_1".to_string(),
        to_node_id: "n_reviewer_2".to_string(),
        trigger_status_code: 0,
        enabled: true,
    })?;
    hub.state.engine().register_flow(FlowEdge {
        flow_id: "fl_cycle_b".to_string(),
        space_id: "sp_pipe".to_string(),
        from_node_id: "n_reviewer_2".to_string(),
        to_node_id: "n_worker_1".to_string(),
        trigger_status_code: 0,
        enabled: true,
    })?;

    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    let mut worker_ws = connect_ws(hub.addr, "/v1/ws/node", WORKER_TOKEN).await?;
    let mut reviewer_ws = connect_ws(hub.addr, "/v1/ws/node", REVIEWER_TOKEN).await?;

    register_node(&mut worker_ws, "n_worker_1", 1).await?;
    register_node(&mut reviewer_ws, "n_reviewer_2", 1).await?;

    // Turn 1 starts on n_worker_1
    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        200,
        &ClientInputPayload {
            space_id: "sp_pipe".to_string(),
            target_node_id: Some("n_worker_1".to_string()),
            input_type: 0,
            content: "ping_cycle".to_string(),
        },
    )
    .await?;

    let d1_env = recv_ws_envelope(&mut worker_ws).await?;
    let d1: TurnDispatchPayload = serde_json::from_value(d1_env.p)?;
    send_ws_envelope(
        &mut worker_ws,
        OpCode::TurnDone,
        2,
        &TurnDonePayload {
            turn_id: d1.turn_id,
            status_code: 0,
            output: "hop_1".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
    )
    .await?;
    assert_eq!(recv_ws_envelope(&mut worker_ws).await?.op, OpCode::Ack);

    // Turn 2 auto-dispatches to n_reviewer_2
    let d2_env = recv_ws_envelope(&mut reviewer_ws).await?;
    assert_eq!(d2_env.op, OpCode::TurnDispatch);
    let d2: TurnDispatchPayload = serde_json::from_value(d2_env.p)?;
    assert_eq!(d2.input.from_id, "n_worker_1");
    assert_eq!(d2.input.content, "hop_1");

    send_ws_envelope(
        &mut reviewer_ws,
        OpCode::TurnDone,
        2,
        &TurnDonePayload {
            turn_id: d2.turn_id,
            status_code: 0,
            output: "hop_2".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
    )
    .await?;
    assert_eq!(recv_ws_envelope(&mut reviewer_ws).await?.op, OpCode::Ack);

    // Space max_turns (2) is now reached -> n_worker_1 MUST NOT receive a 3rd dispatch.
    let extra = timeout(Duration::from_millis(200), worker_ws.next()).await;
    assert!(extra.is_err());

    let usage = hub.state.engine().spaces().get_usage("sp_pipe")?;
    assert_eq!(usage.turns_executed, 2);
    Ok(())
}
