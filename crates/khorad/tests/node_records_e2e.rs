//! HTTP + WebSocket integration tests for persisted thinking traces & `GET /v1/nodes/{node_id}/records`.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_core::HubEngine;
use khora_proto::{
    AckPayload, ClientInputPayload, Envelope, ErrCode, ErrorBody, GovPolicy, LifecycleState,
    NodeKind, NodeRecordsResponse, OpCode, PROTOCOL_VERSION, PhaseCode, ReasonCode,
    RegisterPayload, Space, SpaceType, StateChangePayload, TokenRole, TurnChunkPayload,
    TurnDispatchPayload, TurnDonePayload, UsageStats,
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

const ADMIN_TOKEN: &str = "khora_rec_admin_0";
const NODE_TOKEN: &str = "khora_rec_node_1";
const CLIENT_TOKEN: &str = "khora_rec_client_2";

struct TestServer {
    addr: SocketAddr,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn spawn_test_hub() -> TestResult<TestServer> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin_rec", TokenRole::Admin)?;
    tokens.insert_token(NODE_TOKEN, "node_rec", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_rec", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    engine.create_space(Space {
        space_id: "sp_rec".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::SteppedTurn,
        member_ids: vec!["node_rec".to_string()],
        shared_mem_scope_id: "mem_sp_rec".to_string(),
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

    Ok(TestServer { addr, handle })
}

async fn connect_ws(addr: SocketAddr, path: &str, token: &str) -> TestResult<WsStream> {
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
        ts: 1_796_300_000,
        p: serde_json::to_value(payload)?,
    };
    ws.send(Message::Text(serde_json::to_string(&env)?.into()))
        .await?;
    Ok(())
}

async fn recv_ws_envelope(ws: &mut WsStream) -> TestResult<Envelope> {
    let text = timeout(Duration::from_secs(3), async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(txt))) => return Ok::<String, String>(txt.to_string()),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(other)) => return Err(format!("unexpected_frame:{other:?}")),
                Some(Err(err)) => return Err(format!("ws_err:{err}")),
                None => return Err("ws_closed".to_string()),
            }
        }
    })
    .await??;
    Ok(serde_json::from_str(&text)?)
}

async fn http_get(addr: SocketAddr, path: &str, token: Option<&str>) -> TestResult<(u16, String)> {
    let mut stream = TcpStream::connect(addr).await?;
    let mut req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if let Some(tok) = token {
        req.push_str(&format!("Authorization: Bearer {tok}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await?;
    stream.flush().await?;

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await?;
    let text = String::from_utf8(raw)?;
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or("malformed_http_response")?;
    let status: u16 = head
        .lines()
        .next()
        .ok_or("missing_status_line")?
        .split_whitespace()
        .nth(1)
        .ok_or("missing_status_code")?
        .parse()?;
    Ok((status, body.to_string()))
}

#[tokio::test]
async fn get_node_records_returns_persisted_turn_done_phases_with_ops_filter_and_pagination()
-> TestResult {
    let hub = spawn_test_hub().await?;
    let mut node_ws = connect_ws(hub.addr, "/v1/ws/node", NODE_TOKEN).await?;
    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    // 1. Register node_rec
    send_ws_envelope(
        &mut node_ws,
        OpCode::NodeRegister,
        1,
        &RegisterPayload {
            node_id: "node_rec".to_string(),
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
        recv_ws_envelope(&mut node_ws).await?.op,
        OpCode::NodeWelcome
    );
    assert_eq!(
        recv_ws_envelope(&mut client_ws).await?.op,
        OpCode::NodeStateBroadcast
    );

    // 2. Client submits input
    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        1,
        &ClientInputPayload {
            space_id: "sp_rec".to_string(),
            target_node_id: Some("node_rec".to_string()),
            input_type: 0,
            content: "analyze memory usage".to_string(),
        },
    )
    .await?;
    let ack_env = recv_ws_envelope(&mut client_ws).await?;
    assert_eq!(ack_env.op, OpCode::Ack);
    let ack: AckPayload = serde_json::from_value(ack_env.p)?;
    let turn_id = ack.turn_id.ok_or("missing_turn_id")?;

    let disp_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(disp_env.op, OpCode::TurnDispatch);
    let disp: TurnDispatchPayload = serde_json::from_value(disp_env.p)?;
    assert_eq!(disp.turn_id, turn_id);

    // 3. Node enters Busy, emits Reasoning (x2 coalesced) + ToolExec + OutputDelta, then TurnDone & Idle.
    send_ws_envelope(
        &mut node_ws,
        OpCode::NodeStateChange,
        2,
        &StateChangePayload {
            node_id: "node_rec".to_string(),
            space_id: Some("sp_rec".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Busy,
            reason_code: ReasonCode::EventWake,
            turn_id: Some(turn_id.clone()),
        },
    )
    .await?;
    assert_eq!(recv_ws_envelope(&mut node_ws).await?.op, OpCode::Ack);

    for (seq, phase_code, delta) in [
        (3, PhaseCode::Reasoning, "checking heap "),
        (4, PhaseCode::Reasoning, "and wal cache"),
        (
            5,
            PhaseCode::ToolExec,
            r#"{"tool_id":"fs.read","args":{"path":"stats.json"}}"#,
        ),
        (6, PhaseCode::OutputDelta, "memory looks healthy"),
    ] {
        send_ws_envelope(
            &mut node_ws,
            OpCode::TurnChunk,
            seq,
            &TurnChunkPayload {
                turn_id: turn_id.clone(),
                phase_code,
                delta: delta.to_string(),
                usage: None,
            },
        )
        .await?;
        assert_eq!(recv_ws_envelope(&mut node_ws).await?.op, OpCode::Ack);
    }

    send_ws_envelope(
        &mut node_ws,
        OpCode::TurnDone,
        7,
        &TurnDonePayload {
            turn_id: turn_id.clone(),
            status_code: 0,
            output: "memory looks healthy".to_string(),
            usage: UsageStats {
                in_tokens: 100,
                cached_in_tokens: 50,
                out_tokens: 25,
                latency_ms: 40,
            },
            phases: Vec::new(),
        },
    )
    .await?;
    assert_eq!(recv_ws_envelope(&mut node_ws).await?.op, OpCode::Ack);

    send_ws_envelope(
        &mut node_ws,
        OpCode::NodeStateChange,
        8,
        &StateChangePayload {
            node_id: "node_rec".to_string(),
            space_id: Some("sp_rec".to_string()),
            prev_state: LifecycleState::Busy,
            next_state: LifecycleState::Idle,
            reason_code: ReasonCode::Normal,
            turn_id: Some(turn_id.clone()),
        },
    )
    .await?;
    assert_eq!(recv_ws_envelope(&mut node_ws).await?.op, OpCode::Ack);

    // 4. Unauthorized request -> 401
    let (unauth_st, _) = http_get(hub.addr, "/v1/nodes/node_rec/records", None).await?;
    assert_eq!(unauth_st, 401);

    // 5. Invalid ops query -> 400 + ErrCode::InvalidPayload (1003)
    let (bad_st, bad_body) = http_get(
        hub.addr,
        "/v1/nodes/node_rec/records?ops=204,invalid",
        Some(CLIENT_TOKEN),
    )
    .await?;
    assert_eq!(bad_st, 400);
    let err_body: ErrorBody = serde_json::from_str(&bad_body)?;
    assert_eq!(err_body.err_code, ErrCode::InvalidPayload);

    // 6. Query op=204 only -> verifies persisted TurnDone with coalesced phases!
    let (st_done, body_done) = http_get(
        hub.addr,
        "/v1/nodes/node_rec/records?space_id=sp_rec&ops=204",
        Some(CLIENT_TOKEN),
    )
    .await?;
    assert_eq!(st_done, 200);
    let done_resp: NodeRecordsResponse = serde_json::from_str(&body_done)?;
    assert_eq!(done_resp.node_id, "node_rec");
    assert!(!done_resp.has_more);
    assert_eq!(done_resp.next_before_seq, None);
    assert_eq!(done_resp.records.len(), 1);
    assert_eq!(done_resp.records[0].op, OpCode::TurnDone);

    let persisted: TurnDonePayload = serde_json::from_value(done_resp.records[0].payload.clone())?;
    assert_eq!(persisted.turn_id, turn_id);
    assert_eq!(persisted.output, "memory looks healthy");
    assert_eq!(persisted.phases.len(), 2);
    assert_eq!(persisted.phases[0].phase_code, PhaseCode::Reasoning);
    assert_eq!(persisted.phases[0].content, "checking heap and wal cache");
    assert_eq!(persisted.phases[1].phase_code, PhaseCode::ToolExec);
    assert_eq!(
        persisted.phases[1].content,
        r#"{"tool_id":"fs.read","args":{"path":"stats.json"}}"#
    );

    // 7. Paginate all records (limit=2) in reverse seq_id order!
    let (st_p1, body_p1) = http_get(
        hub.addr,
        "/v1/nodes/node_rec/records?limit=2",
        Some(ADMIN_TOKEN),
    )
    .await?;
    assert_eq!(st_p1, 200);
    let p1: NodeRecordsResponse = serde_json::from_str(&body_p1)?;
    assert_eq!(p1.records.len(), 2);
    assert!(p1.has_more);
    let cursor = p1.next_before_seq.ok_or("missing_next_before_seq")?;
    assert_eq!(cursor, p1.records[1].seq_id);
    assert!(p1.records[0].seq_id > p1.records[1].seq_id);

    let (st_p2, body_p2) = http_get(
        hub.addr,
        &format!("/v1/nodes/node_rec/records?limit=2&before_seq={cursor}"),
        Some(ADMIN_TOKEN),
    )
    .await?;
    assert_eq!(st_p2, 200);
    let p2: NodeRecordsResponse = serde_json::from_str(&body_p2)?;
    assert_eq!(p2.records.len(), 2);
    assert!(p2.records[0].seq_id < cursor);
    assert!(p2.records[0].seq_id > p2.records[1].seq_id);

    Ok(())
}
