//! HTTP + WebSocket E2E tests for dynamic live agent provisioning (`POST /v1/nodes/provision`).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_core::HubEngine;
use khora_proto::{
    Envelope, ErrCode, ErrorBody, FeatureFlags, GovPolicy, LifecycleState, MetaSyncPayload,
    NodeKind, NodeMeta, OpCode, PROTOCOL_VERSION, ProvisionNodeRequest, ProvisionNodeResponse,
    ReasoningEffort, RegisterPayload, RuntimeControl, SecurityPolicy, SecurityTier, Space,
    SpaceMemberAction, SpaceMemberPayload, SpaceType, TokenRole, WelcomePayload,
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

const ADMIN_TOKEN: &str = "khora_prov_admin_0";
const CLIENT_TOKEN: &str = "khora_prov_client_2";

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
    tokens.insert_token(ADMIN_TOKEN, "admin_prov", TokenRole::Admin)?;
    tokens.insert_token(CLIENT_TOKEN, "client_prov", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    engine.create_space(Space {
        space_id: "sp_team".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::SteppedTurn,
        member_ids: Vec::new(),
        shared_mem_scope_id: "mem_sp_team".to_string(),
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
        ts: 1_796_400_000,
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

async fn http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> TestResult<(u16, String)> {
    let mut stream = TcpStream::connect(addr).await?;
    let body_bytes = body.unwrap_or("").as_bytes();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if let Some(tok) = token {
        req.push_str(&format!("Authorization: Bearer {tok}\r\n"));
    }
    if body.is_some() {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", body_bytes.len()));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await?;
    if !body_bytes.is_empty() {
        stream.write_all(body_bytes).await?;
    }
    stream.flush().await?;

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await?;
    let text = String::from_utf8(raw)?;
    let (head, resp_body) = text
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
    Ok((status, resp_body.to_string()))
}

#[tokio::test]
async fn dynamic_node_provision_mints_live_token_and_connects_without_restart() -> TestResult {
    let hub = spawn_test_hub().await?;
    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    let expected_rc = RuntimeControl {
        reasoning_effort: ReasoningEffort::High,
        thinking_budget_tokens: 12_000,
        model_override: Some("claude-sonnet-4-20250514".to_string()),
        active_model: None,
        available_models: Vec::new(),
        cli_extra_args: vec!["--verbose".to_string()],
    };
    let expected_policy = SecurityPolicy {
        tier: SecurityTier::Allowlist,
        tool_allowlist: vec!["fs.read".to_string(), "fs.write".to_string()],
        cmd_allowlist: vec!["cargo".to_string()],
        approval_timeout_sec: 45,
        ..SecurityPolicy::default()
    };
    let prov_req = ProvisionNodeRequest {
        node_id: "n_dyn_01".to_string(),
        node_kind: NodeKind::ExternalAdapter,
        essence: "dynamic systems architect".to_string(),
        space_id: Some("sp_team".to_string()),
        feature_flags: None,
        allowed_tools: vec!["fs.read".to_string(), "khora.world_observe".to_string()],
        approval_required_tools: vec!["cmd.exec".to_string()],
        runtime_control: Some(expected_rc.clone()),
        security_policy: Some(expected_policy.clone()),
        custom_token: None,
        capability_note: None,
    };
    let prov_body = serde_json::to_string(&prov_req)?;

    // 1. Non-admin token calling POST /v1/nodes/provision -> 403 PermissionDenied (2001)
    let (denied_st, denied_body) = http_request(
        hub.addr,
        "POST",
        "/v1/nodes/provision",
        Some(CLIENT_TOKEN),
        Some(&prov_body),
    )
    .await?;
    assert_eq!(denied_st, 403);
    let err_body: ErrorBody = serde_json::from_str(&denied_body)?;
    assert_eq!(err_body.err_code, ErrCode::PermissionDenied);

    // Invalid node_id -> 400 InvalidPayload (1003)
    let invalid_body = serde_json::to_string(&ProvisionNodeRequest {
        node_id: "bad/node id!".to_string(),
        ..ProvisionNodeRequest::default()
    })?;
    let (bad_st, bad_resp) = http_request(
        hub.addr,
        "POST",
        "/v1/nodes/provision",
        Some(ADMIN_TOKEN),
        Some(&invalid_body),
    )
    .await?;
    assert_eq!(bad_st, 400);
    let bad_err: ErrorBody = serde_json::from_str(&bad_resp)?;
    assert_eq!(bad_err.err_code, ErrCode::InvalidPayload);

    // 2. Admin calls POST /v1/nodes/provision -> 200 OK with minted khn_... token & persisted NodeMeta
    let (ok_st, ok_body) = http_request(
        hub.addr,
        "POST",
        "/v1/nodes/provision",
        Some(ADMIN_TOKEN),
        Some(&prov_body),
    )
    .await?;
    assert_eq!(ok_st, 200);
    let prov_resp: ProvisionNodeResponse = serde_json::from_str(&ok_body)?;
    assert_eq!(prov_resp.node.node_id, "n_dyn_01");
    assert_eq!(prov_resp.node.lifecycle_state, LifecycleState::Offline);
    assert_eq!(prov_resp.node.meta_version, 1);
    assert_eq!(
        prov_resp.node.core_payload.essence,
        "dynamic systems architect"
    );
    assert_eq!(
        prov_resp.node.feature_flags,
        FeatureFlags::METRIC_INJECTION
            | FeatureFlags::RELATION_IMPRESSION
            | FeatureFlags::AUTO_SLEEP
            | FeatureFlags::SLEEP_CONSOLIDATION
    );
    assert_eq!(prov_resp.node.runtime_control, Some(expected_rc.clone()));
    assert_eq!(prov_resp.ws_node_path, "/v1/ws/node");
    assert_eq!(prov_resp.mcp_path, "/v1/mcp");
    assert!(prov_resp.node_token.starts_with("khn_"));
    assert_eq!(prov_resp.node_token.len(), 36);

    // Client WS receives op=402 SpaceMemberBroadcast for n_dyn_01 joining sp_team
    let member_env = recv_ws_envelope(&mut client_ws).await?;
    assert_eq!(member_env.op, OpCode::SpaceMemberBroadcast);
    let member_payload: SpaceMemberPayload = serde_json::from_value(member_env.p)?;
    assert_eq!(member_payload.space_id, "sp_team");
    assert_eq!(member_payload.node_id, "n_dyn_01");
    assert_eq!(member_payload.action, SpaceMemberAction::Joined);

    // 3. Immediately connect live WS to /v1/ws/node with minted token & send op=101 without restart
    let mut node_ws = connect_ws(hub.addr, &prov_resp.ws_node_path, &prov_resp.node_token).await?;
    send_ws_envelope(
        &mut node_ws,
        OpCode::NodeRegister,
        1,
        &RegisterPayload {
            node_id: "n_dyn_01".to_string(),
            node_kind: NodeKind::ExternalAdapter,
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
    assert_eq!(welcome.node_id, "n_dyn_01");
    assert_eq!(welcome.lifecycle_state, LifecycleState::Idle);
    assert_eq!(welcome.meta_version, 1);
    assert_eq!(welcome.runtime_control, Some(expected_rc.clone()));
    assert_eq!(welcome.security_policy, Some(expected_policy));
    assert_eq!(
        welcome.core_payload.as_ref().map(|c| c.essence.as_str()),
        Some("dynamic systems architect")
    );
    assert_eq!(welcome.tool_stubs.len(), 3);

    // 4. Verify GET /v1/nodes lists n_dyn_01 as Idle (2) with pre-provisioned runtime_control intact
    let (list_st, list_body) =
        http_request(hub.addr, "GET", "/v1/nodes", Some(CLIENT_TOKEN), None).await?;
    assert_eq!(list_st, 200);
    let nodes: Vec<NodeMeta> = serde_json::from_str(&list_body)?;
    let dyn_node = nodes
        .iter()
        .find(|n| n.node_id == "n_dyn_01")
        .ok_or("missing_n_dyn_01")?;
    assert_eq!(dyn_node.lifecycle_state, LifecycleState::Idle);
    assert_eq!(dyn_node.runtime_control, Some(expected_rc));
    assert_eq!(dyn_node.core_payload.essence, "dynamic systems architect");

    // 5. Re-provisioning an online node updates meta_version & hot-pushes op=105 over live WS
    let updated_rc = RuntimeControl {
        reasoning_effort: ReasoningEffort::Max,
        thinking_budget_tokens: 24_576,
        model_override: Some("claude-opus-4-20250514".to_string()),
        active_model: None,
        available_models: Vec::new(),
        cli_extra_args: Vec::new(),
    };
    let update_req = ProvisionNodeRequest {
        node_id: "n_dyn_01".to_string(),
        essence: "upgraded dynamic architect".to_string(),
        runtime_control: Some(updated_rc.clone()),
        ..ProvisionNodeRequest::default()
    };
    let update_body = serde_json::to_string(&update_req)?;
    let (upd_st, upd_resp_body) = http_request(
        hub.addr,
        "POST",
        "/v1/nodes/provision",
        Some(ADMIN_TOKEN),
        Some(&update_body),
    )
    .await?;
    assert_eq!(upd_st, 200);
    let upd_resp: ProvisionNodeResponse = serde_json::from_str(&upd_resp_body)?;
    assert_eq!(upd_resp.node.meta_version, 2);
    assert_eq!(upd_resp.node.runtime_control, Some(updated_rc.clone()));

    let sync_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(sync_env.op, OpCode::NodeMetaSync);
    let sync: MetaSyncPayload = serde_json::from_value(sync_env.p)?;
    assert_eq!(sync.node_id, "n_dyn_01");
    assert_eq!(sync.meta_version, 2);
    assert_eq!(sync.runtime_control, Some(updated_rc));
    assert_eq!(
        sync.core_payload.as_ref().map(|c| c.essence.as_str()),
        Some("upgraded dynamic architect")
    );

    Ok(())
}
