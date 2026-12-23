//! End-to-end integration test for `khora-client` SDK against a live `khorad` hub and WS node.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_client::{ClientConfig, ClientEvent, KhoraClient};
use khora_core::HubEngine;
use khora_proto::{
    ApprovalDecision, CorePayload, EmpiricalStats, Envelope, ErrCode, ErrorBody, FeatureFlags,
    GovPolicy, LifecycleState, MetricDeltaPayload, MetricUpdateBody, NodeContract, NodeKind,
    NodeMeta, OpCode, PROTOCOL_VERSION, PhaseCode, ReasonCode, RegisterPayload, Space, SpaceType,
    StateChangePayload, StreamEventKind, TokenRole, ToolExecReqPayload, ToolExecResPayload,
    TurnChunkPayload, TurnDispatchPayload, TurnDonePayload, UsageStats,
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

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ADMIN_TOKEN: &str = "khora_sdk_admin_0";
const NODE_TOKEN: &str = "khora_sdk_node_1";
const CLIENT_TOKEN: &str = "khora_sdk_client_2";

struct TestHub {
    addr: SocketAddr,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for TestHub {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn spawn_test_hub() -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin_sdk", TokenRole::Admin)?;
    tokens.insert_token(NODE_TOKEN, "node_sdk_auth", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_sdk", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    engine.tools().register_tool(
        "net.send",
        serde_json::json!({
            "type": "object",
            "properties": { "dst": { "type": "string" } },
            "required": ["dst"]
        }),
    )?;

    let mut metrics = BTreeMap::new();
    metrics.insert("m_01".to_string(), 0.9);

    engine.nodes().upsert_profile(NodeMeta {
        node_id: "node_sdk".to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::METRIC_INJECTION,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 16_384,
            protocol_caps: 3,
            allowed_tools: vec![],
            approval_required_tools: vec!["net.send".to_string()],
            idle_sleep_sec: 900,
            token_budget_daily: 50_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: "sdk_node_core".to_string(),
            samples: vec![],
        },
        metrics,
        metric_rules: vec![],
        runtime_control: None,
        capability_note: None,
    })?;

    engine.create_space(Space {
        space_id: "sp_sdk".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::SteppedTurn,
        member_ids: vec!["node_sdk".to_string()],
        shared_mem_scope_id: "mem_sp_sdk".to_string(),
        stage_hint: None,
        max_turns: 32,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    })?;

    let state = Arc::new(HubState::new(engine, tokens));
    let router = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;

    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    Ok(TestHub { addr, handle })
}

async fn connect_node_ws(addr: SocketAddr) -> TestResult<WsStream> {
    let url = format!("ws://{addr}/v1/ws/node");
    let mut req = url.into_client_request()?;
    req.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {NODE_TOKEN}"))?,
    );
    let (stream, _) = tokio_tungstenite::connect_async(req).await?;
    Ok(stream)
}

async fn send_node_envelope<T: Serialize>(
    ws: &mut WsStream,
    op: OpCode,
    seq: u64,
    payload: &T,
) -> TestResult {
    let env = Envelope {
        v: PROTOCOL_VERSION,
        op,
        seq,
        ref_seq: None,
        ts: 1_796_260_000,
        p: serde_json::to_value(payload)?,
    };
    ws.send(Message::Text(serde_json::to_string(&env)?.into()))
        .await?;
    Ok(())
}

async fn recv_node_envelope(ws: &mut WsStream) -> TestResult<Envelope> {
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
    Ok(serde_json::from_str(&frame)?)
}

async fn recv_client_event(client: &mut KhoraClient) -> TestResult<ClientEvent> {
    let maybe = timeout(Duration::from_secs(3), client.next_event()).await?;
    let event = maybe.ok_or("client_stream_closed")??;
    Ok(event)
}

async fn post_metric_http(addr: SocketAddr, value: f32) -> TestResult<(u16, String)> {
    let mut stream = TcpStream::connect(addr).await?;
    let body = serde_json::to_string(&MetricUpdateBody { value })?;
    let req = format!(
        "POST /v1/nodes/node_sdk/metrics/m_01 HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nAuthorization: Bearer {ADMIN_TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).await?;
    stream.flush().await?;

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await?;
    let text = String::from_utf8(raw)?;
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
async fn khora_client_sdk_handles_turn_stream_metric_delta_and_approval_e2e() -> TestResult {
    let hub = spawn_test_hub().await?;

    // Connect and register a real WS node before connecting KhoraClient.
    let mut node_ws = connect_node_ws(hub.addr).await?;
    send_node_envelope(
        &mut node_ws,
        OpCode::NodeRegister,
        1,
        &RegisterPayload {
            node_id: "node_sdk".to_string(),
            node_kind: NodeKind::ApiShell,
            cached_meta_version: 0,
            local_tools: vec![],
            quota_ratio: 1.0,
            load_ratio: 0.0,
            security_policy: None,
        },
    )
    .await?;
    assert_eq!(
        recv_node_envelope(&mut node_ws).await?.op,
        OpCode::NodeWelcome
    );

    // Connect KhoraClient via explicit hub_ws_url.
    let mut client = KhoraClient::connect(
        ClientConfig::new(CLIENT_TOKEN).with_hub_ws_url(format!("ws://{}/v1/ws/client", hub.addr)),
    )
    .await?;

    // 1. Send op=201 input -> observe NodeState(2->3), TurnStream, and NodeState(3->2).
    let seq1 = client
        .send_input("sp_sdk", Some("node_sdk".to_string()), 0, "hello_sdk")
        .await?;
    assert_eq!(seq1, 1);

    let ack1 = recv_client_event(&mut client).await?;
    let turn_id_1 = match ack1 {
        ClientEvent::Ack(ack) => {
            assert_eq!(ack.status_code, 0);
            ack.turn_id.ok_or("missing_turn_id_1")?
        }
        other => return Err(format!("expected_ack_1_got:{other:?}").into()),
    };

    let dispatch_env = recv_node_envelope(&mut node_ws).await?;
    assert_eq!(dispatch_env.op, OpCode::TurnDispatch);
    let dispatch: TurnDispatchPayload = serde_json::from_value(dispatch_env.p)?;
    assert_eq!(dispatch.turn_id, turn_id_1);

    // Node enters Busy(3), streams a chunk + completion, then returns to Idle(2).
    send_node_envelope(
        &mut node_ws,
        OpCode::NodeStateChange,
        2,
        &StateChangePayload {
            node_id: "node_sdk".to_string(),
            space_id: Some("sp_sdk".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Busy,
            reason_code: ReasonCode::EventWake,
            turn_id: Some(turn_id_1.clone()),
        },
    )
    .await?;
    assert_eq!(recv_node_envelope(&mut node_ws).await?.op, OpCode::Ack);

    send_node_envelope(
        &mut node_ws,
        OpCode::TurnChunk,
        3,
        &TurnChunkPayload {
            turn_id: turn_id_1.clone(),
            phase_code: PhaseCode::OutputDelta,
            delta: "sdk_chunk".to_string(),
            usage: None,
        },
    )
    .await?;
    assert_eq!(recv_node_envelope(&mut node_ws).await?.op, OpCode::Ack);

    send_node_envelope(
        &mut node_ws,
        OpCode::TurnDone,
        4,
        &TurnDonePayload {
            turn_id: turn_id_1.clone(),
            status_code: 0,
            output: "sdk_done".to_string(),
            usage: UsageStats {
                in_tokens: 16,
                cached_in_tokens: 8,
                out_tokens: 12,
                latency_ms: 10,
            },
            phases: Vec::new(),
        },
    )
    .await?;
    assert_eq!(recv_node_envelope(&mut node_ws).await?.op, OpCode::Ack);

    send_node_envelope(
        &mut node_ws,
        OpCode::NodeStateChange,
        5,
        &StateChangePayload {
            node_id: "node_sdk".to_string(),
            space_id: Some("sp_sdk".to_string()),
            prev_state: LifecycleState::Busy,
            next_state: LifecycleState::Idle,
            reason_code: ReasonCode::Normal,
            turn_id: Some(turn_id_1.clone()),
        },
    )
    .await?;
    assert_eq!(recv_node_envelope(&mut node_ws).await?.op, OpCode::Ack);

    match recv_client_event(&mut client).await? {
        ClientEvent::NodeState(st) => {
            assert_eq!(st.node_id, "node_sdk");
            assert_eq!(st.prev_state, LifecycleState::Idle);
            assert_eq!(st.next_state, LifecycleState::Busy);
            assert_eq!(st.reason_code, ReasonCode::EventWake);
        }
        other => return Err(format!("expected_busy_state_got:{other:?}").into()),
    }

    match recv_client_event(&mut client).await? {
        ClientEvent::TurnStream(stream) => {
            assert_eq!(stream.turn_id, turn_id_1);
            assert_eq!(stream.event_kind, StreamEventKind::Chunk);
            assert_eq!(stream.delta, "sdk_chunk");
        }
        other => return Err(format!("expected_turn_chunk_got:{other:?}").into()),
    }

    match recv_client_event(&mut client).await? {
        ClientEvent::TurnStream(stream) => {
            assert_eq!(stream.turn_id, turn_id_1);
            assert_eq!(stream.event_kind, StreamEventKind::Done);
            assert_eq!(stream.status_code, Some(0));
            assert_eq!(stream.delta, "sdk_done");
        }
        other => return Err(format!("expected_turn_done_got:{other:?}").into()),
    }

    match recv_client_event(&mut client).await? {
        ClientEvent::NodeState(st) => {
            assert_eq!(st.node_id, "node_sdk");
            assert_eq!(st.prev_state, LifecycleState::Busy);
            assert_eq!(st.next_state, LifecycleState::Idle);
            assert_eq!(st.reason_code, ReasonCode::Normal);
        }
        other => return Err(format!("expected_idle_state_got:{other:?}").into()),
    }

    // 2. Trigger POST /v1/nodes/node_sdk/metrics/m_01 -> observe typed ClientEvent::MetricDelta.
    let (metric_st, metric_body) = post_metric_http(hub.addr, 0.25).await?;
    assert_eq!(metric_st, 200);
    let http_delta: MetricDeltaPayload = serde_json::from_str(&metric_body)?;
    assert_eq!(http_delta.metric_id, "m_01");

    match recv_client_event(&mut client).await? {
        ClientEvent::MetricDelta(delta) => {
            assert_eq!(delta.node_id, "node_sdk");
            assert_eq!(delta.metric_id, "m_01");
            assert!((delta.prev_value - 0.9).abs() < 1e-6);
            assert!((delta.next_value - 0.25).abs() < 1e-6);
        }
        other => return Err(format!("expected_metric_delta_got:{other:?}").into()),
    }

    // 3. Approval flow: dispatch turn -> Busy(3) -> op=207 on approval-required tool ->
    //    Client receives NodeState(3->4) & ApprovalPending -> calls send_approval(AllowOnce) ->
    //    Client receives NodeState(4->3) & node receives op=208(status_code=0).
    let seq2 = client
        .send_input("sp_sdk", Some("node_sdk".to_string()), 0, "need_net_send")
        .await?;
    assert_eq!(seq2, 2);

    let turn_id_2 = match recv_client_event(&mut client).await? {
        ClientEvent::Ack(ack) => ack.turn_id.ok_or("missing_turn_id_2")?,
        other => return Err(format!("expected_ack_2_got:{other:?}").into()),
    };

    let disp2_env = recv_node_envelope(&mut node_ws).await?;
    assert_eq!(disp2_env.op, OpCode::TurnDispatch);
    let disp2: TurnDispatchPayload = serde_json::from_value(disp2_env.p)?;
    assert_eq!(disp2.turn_id, turn_id_2);

    send_node_envelope(
        &mut node_ws,
        OpCode::NodeStateChange,
        6,
        &StateChangePayload {
            node_id: "node_sdk".to_string(),
            space_id: Some("sp_sdk".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Busy,
            reason_code: ReasonCode::EventWake,
            turn_id: Some(turn_id_2.clone()),
        },
    )
    .await?;
    assert_eq!(recv_node_envelope(&mut node_ws).await?.op, OpCode::Ack);
    match recv_client_event(&mut client).await? {
        ClientEvent::NodeState(st) => {
            assert_eq!(st.prev_state, LifecycleState::Idle);
            assert_eq!(st.next_state, LifecycleState::Busy);
        }
        other => return Err(format!("expected_busy_2_got:{other:?}").into()),
    }

    send_node_envelope(
        &mut node_ws,
        OpCode::ToolExecReq,
        7,
        &ToolExecReqPayload {
            turn_id: turn_id_2.clone(),
            tool_id: "net.send".to_string(),
            args: serde_json::json!({ "dst": "10.0.0.8" }),
        },
    )
    .await?;
    let node_err_env = recv_node_envelope(&mut node_ws).await?;
    assert_eq!(node_err_env.op, OpCode::Error);
    let node_err: ErrorBody = serde_json::from_value(node_err_env.p)?;
    assert_eq!(node_err.err_code, ErrCode::ApprovalPending);

    match recv_client_event(&mut client).await? {
        ClientEvent::NodeState(st) => {
            assert_eq!(st.node_id, "node_sdk");
            assert_eq!(st.prev_state, LifecycleState::Busy);
            assert_eq!(st.next_state, LifecycleState::Blocked);
            assert_eq!(st.reason_code, ReasonCode::ApprovalRequired);
        }
        other => return Err(format!("expected_blocked_state_got:{other:?}").into()),
    }

    let approval_id = match recv_client_event(&mut client).await? {
        ClientEvent::ApprovalPending(pending) => {
            assert_eq!(pending.node_id, "node_sdk");
            assert_eq!(pending.turn_id, turn_id_2);
            assert_eq!(pending.tool_id, "net.send");
            pending.approval_id
        }
        other => return Err(format!("expected_approval_pending_got:{other:?}").into()),
    };

    let seq3 = client
        .send_approval(approval_id, ApprovalDecision::AllowOnce)
        .await?;
    assert_eq!(seq3, 3);

    let mut got_ack = false;
    let mut got_resumed = false;
    for _ in 0..2 {
        match recv_client_event(&mut client).await? {
            ClientEvent::Ack(ack) => {
                assert_eq!(ack.status_code, 0);
                got_ack = true;
            }
            ClientEvent::NodeState(st) => {
                assert_eq!(st.node_id, "node_sdk");
                assert_eq!(st.prev_state, LifecycleState::Blocked);
                assert_eq!(st.next_state, LifecycleState::Busy);
                assert_eq!(st.reason_code, ReasonCode::Normal);
                got_resumed = true;
            }
            other => return Err(format!("expected_resume_or_ack_got:{other:?}").into()),
        }
    }
    assert!(got_ack && got_resumed);

    let exec_res_env = recv_node_envelope(&mut node_ws).await?;
    assert_eq!(exec_res_env.op, OpCode::ToolExecRes);
    let exec_res: ToolExecResPayload = serde_json::from_value(exec_res_env.p)?;
    assert_eq!(exec_res.turn_id, turn_id_2);
    assert_eq!(exec_res.tool_id, "net.send");
    assert_eq!(exec_res.status_code, 0);

    // 4. Verify KhoraClient::list_node_records retrieves TurnDone, ApprovalPendingBroadcast, and ApprovalDecision.
    let node_records = client
        .list_node_records(
            "node_sdk",
            Some("sp_sdk"),
            Some(&[204, 209, 404]),
            None,
            Some(20),
        )
        .await?;
    assert_eq!(node_records.node_id, "node_sdk");
    assert!(
        node_records
            .records
            .iter()
            .any(|r| r.op == OpCode::TurnDone)
    );
    assert!(
        node_records
            .records
            .iter()
            .any(|r| r.op == OpCode::ApprovalPendingBroadcast)
    );
    assert!(
        node_records
            .records
            .iter()
            .any(|r| r.op == OpCode::ApprovalDecision)
    );

    client.close().await?;
    Ok(())
}
