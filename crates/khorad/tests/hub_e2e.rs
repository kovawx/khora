//! End-to-end async integration tests for `khorad`:
//! - Loop A: 3-machine simulation (`Client B -> Hub A -> Node C -> Hub A -> Client B`)
//! - Loop B: Quota stop-loss protection (`reason_code=201` -> `err_code=3002`)
//! - Pure-numeric `GET /v1/spec` and 3-tier Bearer Token authorization (`0/1/2`)

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_core::HubEngine;
use khora_proto::{
    AckPayload, ClientInputPayload, CorePayload, EmpiricalStats, Envelope, ErrCode, ErrorBody,
    FeatureFlags, GovPolicy, HeartbeatPayload, LifecycleState, NodeContract, NodeKind, NodeMeta,
    OpCode, PROTOCOL_VERSION, PhaseCode, ReasonCode, RegisterPayload, Space, SpaceMemberAction,
    SpaceMemberPayload, SpaceType, StateChangePayload, StreamEventKind, TokenRole,
    TurnChunkPayload, TurnDispatchPayload, TurnDonePayload, TurnStreamPayload, UsageStats,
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

const ADMIN_TOKEN: &str = "khora_admin_secret_0";
const NODE_TOKEN: &str = "khora_node_secret_1";
const CLIENT_TOKEN: &str = "khora_client_secret_2";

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

async fn spawn_test_hub() -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin_a", TokenRole::Admin)?;
    tokens.insert_token(NODE_TOKEN, "node_c_auth", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_b", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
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
            essence: "codex_worker".to_string(),
            samples: vec!["ok".to_string()],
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
        member_ids: Vec::new(),
        shared_mem_scope_id: "mem_sp_07".to_string(),
        stage_hint: Some("phase_1b".to_string()),
        max_turns: 10,
        token_budget_cap: 20_000,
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

async fn connect_ws(addr: SocketAddr, path: &str, token: Option<&str>) -> TestResult<WsClient> {
    let url = format!("ws://{addr}{path}");
    let mut req = url.into_client_request()?;
    if let Some(tok) = token {
        req.headers_mut().insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {tok}"))?,
        );
    }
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
        ts: 1_796_200_000,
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
    .await??;

    let env: Envelope = serde_json::from_str(&frame)?;
    Ok(env)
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
    let auth_line = match token {
        Some(t) => format!("Authorization: Bearer {t}\r\n"),
        None => String::new(),
    };
    let content_headers = if body.is_some() {
        format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            payload.len()
        )
    } else {
        "Content-Length: 0\r\n".to_string()
    };
    let raw_req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n{auth_line}{content_headers}\r\n{payload}"
    );
    stream.write_all(raw_req.as_bytes()).await?;
    stream.flush().await?;

    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await?;
    let text = String::from_utf8(resp)?;
    let (head, resp_body) = text
        .split_once("\r\n\r\n")
        .ok_or("malformed_http_response")?;
    let status_line = head.lines().next().ok_or("missing_status_line")?;
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .ok_or("missing_status_code")?
        .parse()?;
    Ok((status_code, resp_body.to_string()))
}

#[tokio::test]
async fn loop_a_three_machine_flow_end_to_end() -> TestResult {
    let hub = spawn_test_hub().await?;

    // 1. Client B connects first so it receives all real-time broadcasts (401/402/403).
    let mut client_b = connect_ws(hub.addr, "/v1/ws/client", Some(CLIENT_TOKEN)).await?;

    // 2. Node C connects and performs 101 -> 102 handshake.
    let mut node_c = connect_ws(hub.addr, "/v1/ws/node", Some(NODE_TOKEN)).await?;
    send_ws_envelope(
        &mut node_c,
        OpCode::NodeRegister,
        1,
        &RegisterPayload {
            node_id: "node_c".to_string(),
            node_kind: NodeKind::ExternalAdapter,
            cached_meta_version: 0,
            local_tools: vec!["fs.read".to_string()],
            quota_ratio: 0.95,
            load_ratio: 0.1,
            security_policy: None,
        },
    )
    .await?;

    let welcome_env = recv_ws_envelope(&mut node_c).await?;
    assert_eq!(welcome_env.op, OpCode::NodeWelcome);
    assert_eq!(welcome_env.ref_seq, Some(1));
    let welcome: WelcomePayload = serde_json::from_value(welcome_env.p)?;
    assert_eq!(welcome.node_id, "node_c");
    assert_eq!(welcome.lifecycle_state, LifecycleState::Idle);
    assert_eq!(welcome.meta_version, 2);
    assert!(welcome.core_payload.is_some());
    assert_eq!(welcome.tool_stubs.len(), 2);

    // Client B receives op=401 for node_c Unregistered(0) -> Idle(2).
    let reg_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(reg_bcast.op, OpCode::NodeStateBroadcast);
    let reg_state: StateChangePayload = serde_json::from_value(reg_bcast.p)?;
    assert_eq!(reg_state.node_id, "node_c");
    assert_eq!(reg_state.next_state, LifecycleState::Idle);

    // 3. Admin joins node_c into sp_07 -> Client B receives op=402 SpaceMemberBroadcast.
    let (join_status, _) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/spaces/sp_07/members/node_c",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(join_status, 200);

    let member_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(member_bcast.op, OpCode::SpaceMemberBroadcast);
    let member_payload: SpaceMemberPayload = serde_json::from_value(member_bcast.p)?;
    assert_eq!(member_payload.space_id, "sp_07");
    assert_eq!(member_payload.node_id, "node_c");
    assert_eq!(member_payload.action, SpaceMemberAction::Joined);
    assert_eq!(member_payload.member_count, 1);

    // 4. Node C sends 103 heartbeat -> Ack.
    send_ws_envelope(
        &mut node_c,
        OpCode::NodeHeartbeat,
        2,
        &HeartbeatPayload {
            node_id: "node_c".to_string(),
            lifecycle_state: LifecycleState::Idle,
            quota_ratio: 0.94,
            load_ratio: 0.12,
        },
    )
    .await?;
    let hb_ack = recv_ws_envelope(&mut node_c).await?;
    assert_eq!(hb_ack.op, OpCode::Ack);
    assert_eq!(hb_ack.ref_seq, Some(2));

    // 5. Client B submits op=201 -> Hub A dispatches delta-only op=202 to Node C.
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        10,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_c".to_string()),
            input_type: 0,
            content: "compile_and_verify".to_string(),
        },
    )
    .await?;

    let submit_ack_env = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(submit_ack_env.op, OpCode::Ack);
    assert_eq!(submit_ack_env.ref_seq, Some(10));
    let submit_ack: AckPayload = serde_json::from_value(submit_ack_env.p)?;
    let dispatched_turn_id = submit_ack.turn_id.ok_or("missing_turn_id_in_ack")?;

    let dispatch_env = recv_ws_envelope(&mut node_c).await?;
    assert_eq!(dispatch_env.op, OpCode::TurnDispatch);
    let dispatch: TurnDispatchPayload = serde_json::from_value(dispatch_env.p.clone())?;
    assert_eq!(dispatch.turn_id, dispatched_turn_id);
    assert_eq!(dispatch.space_id, "sp_07");
    assert_eq!(dispatch.meta_version, 2);
    assert_eq!(dispatch.input.from_id, "client_b");
    assert_eq!(dispatch.input.content, "compile_and_verify");
    assert!(dispatch_env.p.get("core_payload").is_none());

    // 6. Node C reports 2 -> 3 (op=104) -> Client B receives op=401(next_state=3) in real time.
    send_ws_envelope(
        &mut node_c,
        OpCode::NodeStateChange,
        3,
        &StateChangePayload {
            node_id: "node_c".to_string(),
            space_id: Some("sp_07".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Busy,
            reason_code: ReasonCode::EventWake,
            turn_id: Some(dispatched_turn_id.clone()),
        },
    )
    .await?;
    let busy_ack = recv_ws_envelope(&mut node_c).await?;
    assert_eq!(busy_ack.op, OpCode::Ack);

    let busy_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(busy_bcast.op, OpCode::NodeStateBroadcast);
    assert_eq!(busy_bcast.p["next_state"], serde_json::json!(3));
    let busy_state: StateChangePayload = serde_json::from_value(busy_bcast.p)?;
    assert_eq!(busy_state.prev_state, LifecycleState::Idle);
    assert_eq!(busy_state.next_state, LifecycleState::Busy);

    // 7. Node C emits op=203 chunk -> Client B receives op=403(event_kind=0).
    send_ws_envelope(
        &mut node_c,
        OpCode::TurnChunk,
        4,
        &TurnChunkPayload {
            turn_id: dispatched_turn_id.clone(),
            phase_code: PhaseCode::Reasoning,
            delta: "step_1".to_string(),
            usage: None,
        },
    )
    .await?;
    let chunk_ack = recv_ws_envelope(&mut node_c).await?;
    assert_eq!(chunk_ack.op, OpCode::Ack);

    let chunk_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(chunk_bcast.op, OpCode::TurnStreamBroadcast);
    let chunk_payload: TurnStreamPayload = serde_json::from_value(chunk_bcast.p)?;
    assert_eq!(chunk_payload.event_kind, StreamEventKind::Chunk);
    assert_eq!(chunk_payload.phase_code, PhaseCode::Reasoning);
    assert_eq!(chunk_payload.delta, "step_1");

    // 8. Node C delivers op=204 and transitions 3 -> 2 (op=104).
    send_ws_envelope(
        &mut node_c,
        OpCode::TurnDone,
        5,
        &TurnDonePayload {
            turn_id: dispatched_turn_id.clone(),
            status_code: 0,
            output: "build_passed".to_string(),
            usage: UsageStats {
                in_tokens: 120,
                cached_in_tokens: 80,
                out_tokens: 40,
                latency_ms: 95,
            },
            phases: Vec::new(),
        },
    )
    .await?;
    let done_ack = recv_ws_envelope(&mut node_c).await?;
    assert_eq!(done_ack.op, OpCode::Ack);

    send_ws_envelope(
        &mut node_c,
        OpCode::NodeStateChange,
        6,
        &StateChangePayload {
            node_id: "node_c".to_string(),
            space_id: Some("sp_07".to_string()),
            prev_state: LifecycleState::Busy,
            next_state: LifecycleState::Idle,
            reason_code: ReasonCode::Normal,
            turn_id: Some(dispatched_turn_id.clone()),
        },
    )
    .await?;
    let idle_ack = recv_ws_envelope(&mut node_c).await?;
    assert_eq!(idle_ack.op, OpCode::Ack);

    // Client B receives final result (op=403, event_kind=1) AND op=401(next_state=2).
    let done_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(done_bcast.op, OpCode::TurnStreamBroadcast);
    let done_payload: TurnStreamPayload = serde_json::from_value(done_bcast.p)?;
    assert_eq!(done_payload.turn_id, dispatched_turn_id);
    assert_eq!(done_payload.event_kind, StreamEventKind::Done);
    assert_eq!(done_payload.status_code, Some(0));
    assert_eq!(done_payload.delta, "build_passed");

    let idle_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(idle_bcast.op, OpCode::NodeStateBroadcast);
    assert_eq!(idle_bcast.p["next_state"], serde_json::json!(2));
    let idle_state: StateChangePayload = serde_json::from_value(idle_bcast.p)?;
    assert_eq!(idle_state.prev_state, LifecycleState::Busy);
    assert_eq!(idle_state.next_state, LifecycleState::Idle);
    assert_eq!(idle_state.reason_code, ReasonCode::Normal);

    Ok(())
}

#[tokio::test]
async fn loop_b_quota_exhausted_201_blocks_scheduling_with_3002() -> TestResult {
    let hub = spawn_test_hub().await?;
    hub.state.engine().join_space("sp_07", "node_c")?;

    let mut client_b = connect_ws(hub.addr, "/v1/ws/client", Some(CLIENT_TOKEN)).await?;
    let mut node_c = connect_ws(hub.addr, "/v1/ws/node", Some(NODE_TOKEN)).await?;

    // Register node_c (Idle).
    send_ws_envelope(
        &mut node_c,
        OpCode::NodeRegister,
        1,
        &RegisterPayload {
            node_id: "node_c".to_string(),
            node_kind: NodeKind::ApiShell,
            cached_meta_version: 2,
            local_tools: vec![],
            quota_ratio: 0.5,
            load_ratio: 0.2,
            security_policy: None,
        },
    )
    .await?;
    let welcome = recv_ws_envelope(&mut node_c).await?;
    assert_eq!(welcome.op, OpCode::NodeWelcome);
    // Delta-only check: cached_meta_version == 2 so core_payload is omitted.
    assert!(welcome.p.get("core_payload").is_none());

    let _reg_bcast = recv_ws_envelope(&mut client_b).await?;

    // Node C reports reason_code=201 (QuotaExhausted).
    send_ws_envelope(
        &mut node_c,
        OpCode::NodeStateChange,
        2,
        &StateChangePayload {
            node_id: "node_c".to_string(),
            space_id: Some("sp_07".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Blocked,
            reason_code: ReasonCode::QuotaExhausted,
            turn_id: None,
        },
    )
    .await?;
    let stop_ack = recv_ws_envelope(&mut node_c).await?;
    assert_eq!(stop_ack.op, OpCode::Ack);

    let stop_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(stop_bcast.op, OpCode::NodeStateBroadcast);
    assert_eq!(stop_bcast.p["next_state"], serde_json::json!(4));
    assert_eq!(stop_bcast.p["reason_code"], serde_json::json!(201));

    // Subsequent dispatch targeting node_c MUST fail immediately with err_code=3002.
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        20,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_c".to_string()),
            input_type: 0,
            content: "should_be_rejected".to_string(),
        },
    )
    .await?;
    let err_env = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(err_env.op, OpCode::Error);
    assert_eq!(err_env.ref_seq, Some(20));
    let err_body: ErrorBody = serde_json::from_value(err_env.p)?;
    assert_eq!(err_body.err_code, ErrCode::NodeUnavailable);
    assert_eq!(err_body.err_code as u16, 3002);

    // Space auto-routing dispatch (target_node_id=None) also returns err_code=3002.
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        21,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: None,
            input_type: 0,
            content: "auto_route_rejected".to_string(),
        },
    )
    .await?;
    let auto_err_env = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(auto_err_env.op, OpCode::Error);
    assert_eq!(auto_err_env.ref_seq, Some(21));
    assert_eq!(auto_err_env.p, serde_json::json!({ "err_code": 3002 }));

    Ok(())
}

#[tokio::test]
async fn spec_endpoint_and_three_tier_bearer_auth_return_numeric_errors() -> TestResult {
    let hub = spawn_test_hub().await?;

    // 1. GET /v1/spec returns purely numeric specification with zero display strings.
    let (status, spec_body) = raw_http_request(hub.addr, "GET", "/v1/spec", None, None).await?;
    assert_eq!(status, 200);
    let spec_json: serde_json::Value = serde_json::from_str(&spec_body)?;
    assert_eq!(spec_json["v"], serde_json::json!(PROTOCOL_VERSION));
    assert_eq!(spec_json["token_roles"], serde_json::json!([0, 1, 2]));
    assert!(
        spec_json["err_codes"]
            .as_array()
            .is_some_and(|arr| arr.contains(&serde_json::json!(3002)))
    );

    // 2. Missing Bearer token -> 401 + {"err_code":1001}.
    let (no_auth_status, no_auth_body) =
        raw_http_request(hub.addr, "GET", "/v1/ws/node", None, None).await?;
    assert_eq!(no_auth_status, 401);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&no_auth_body)?,
        serde_json::json!({ "err_code": 1001 })
    );

    // 3. Client token (role=2) on /v1/ws/node -> 403 + {"err_code":2001}.
    let (wrong_role_status, wrong_role_body) =
        raw_http_request(hub.addr, "GET", "/v1/ws/node", Some(CLIENT_TOKEN), None).await?;
    assert_eq!(wrong_role_status, 403);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&wrong_role_body)?,
        serde_json::json!({ "err_code": 2001 })
    );

    // 4. Node token (role=1) on /v1/ws/client -> 403 + {"err_code":2001}.
    let (node_on_client_status, node_on_client_body) =
        raw_http_request(hub.addr, "GET", "/v1/ws/client", Some(NODE_TOKEN), None).await?;
    assert_eq!(node_on_client_status, 403);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&node_on_client_body)?,
        serde_json::json!({ "err_code": 2001 })
    );

    // 5. Client token (role=2) on Admin POST /v1/spaces -> 403 + {"err_code":2001}.
    let (client_admin_status, client_admin_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/spaces",
        Some(CLIENT_TOKEN),
        Some("{}"),
    )
    .await?;
    assert_eq!(client_admin_status, 403);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&client_admin_body)?,
        serde_json::json!({ "err_code": 2001 })
    );

    // 6. Admin token (role=0) can connect to both /v1/ws/node and /v1/ws/client.
    let _admin_as_client = connect_ws(hub.addr, "/v1/ws/client", Some(ADMIN_TOKEN)).await?;
    let _admin_as_node = connect_ws(hub.addr, "/v1/ws/node", Some(ADMIN_TOKEN)).await?;

    Ok(())
}
