//! End-to-end integration tests for browser-friendly `khorad` enablers:
//! - `GET /v1/spaces` (Admin/Client auth, deterministic sorting, role enforcement)
//! - Lightweight CORS middleware (`OPTIONS` 204 preflight + headers on standard responses)
//! - Browser WebSocket auth fallback on `GET /v1/ws/client?token=<raw_token>` with header precedence

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use khora_core::HubEngine;
use khora_proto::{
    CorePayload, EmpiricalStats, Envelope, ErrCode, ErrorBody, FeatureFlags, GovPolicy,
    LifecycleState, MetricDeltaPayload, NodeContract, NodeMeta, OpCode, ReasonCode, Space,
    SpaceType, TokenRole,
};
use khorad::{HubState, TokenStore, build_router};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ADMIN_TOKEN: &str = "khora_browser_admin_0";
const NODE_TOKEN: &str = "khora_browser_node_1";
const CLIENT_TOKEN: &str = "khora_browser_client_2";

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
    tokens.insert_token(ADMIN_TOKEN, "admin_web", TokenRole::Admin)?;
    tokens.insert_token(NODE_TOKEN, "node_worker", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_web", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    engine.upsert_node_meta(NodeMeta {
        node_id: "n_web_1".to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Idle,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::METRIC_INJECTION,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 32_000,
            protocol_caps: 3,
            allowed_tools: vec![],
            approval_required_tools: vec![],
            idle_sleep_sec: 0,
            token_budget_daily: 10_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: "web_test".to_string(),
            samples: vec![],
        },
        metrics: BTreeMap::from([("m_01".to_string(), 0.8)]),
        metric_rules: vec![],
        runtime_control: None,
        capability_note: None,
    })?;

    engine.create_space(Space {
        space_id: "sp_team".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::SteppedTurn,
        member_ids: vec!["n_web_1".to_string()],
        shared_mem_scope_id: "mem_sp_team".to_string(),
        stage_hint: None,
        max_turns: 20,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    })?;
    engine.create_space(Space {
        space_id: "sp_global".to_string(),
        space_type: SpaceType::GlobalPublic,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec![],
        shared_mem_scope_id: "mem_sp_global".to_string(),
        stage_hint: None,
        max_turns: 0,
        token_budget_cap: 0,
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

async fn raw_http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    auth_token: Option<&str>,
) -> TestResult<(u16, String, String)> {
    let mut stream = TcpStream::connect(addr).await?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if let Some(tok) = auth_token {
        req.push_str(&format!("Authorization: Bearer {tok}\r\n"));
    }
    req.push_str("\r\n");

    stream.write_all(req.as_bytes()).await?;
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await?;
    let raw = String::from_utf8(buf)?;
    let (head, body) = raw
        .split_once("\r\n\r\n")
        .ok_or("malformed http response")?;
    let status_line = head.lines().next().ok_or("missing status line")?;
    let code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .ok_or("missing status code")?
        .parse()?;
    Ok((code, head.to_lowercase(), body.to_string()))
}

#[tokio::test]
async fn get_spaces_and_cors_preflight_work_for_browser_clients() -> TestResult {
    let hub = spawn_test_hub().await?;

    // 1. CORS preflight OPTIONS -> 204 No Content with required headers
    let (opt_status, opt_headers, opt_body) =
        raw_http(hub.addr, "OPTIONS", "/v1/spaces", None).await?;
    assert_eq!(opt_status, 204);
    assert!(opt_body.is_empty());
    assert!(opt_headers.contains("access-control-allow-origin: *"));
    assert!(opt_headers.contains("access-control-allow-headers: *"));
    assert!(opt_headers.contains("access-control-allow-private-network: true"));
    assert!(
        opt_headers
            .contains("access-control-allow-methods: get, post, patch, put, delete, options")
    );

    // 2. Normal GET /v1/spec also carries CORS headers
    let (spec_status, spec_headers, _) = raw_http(hub.addr, "GET", "/v1/spec", None).await?;
    assert_eq!(spec_status, 200);
    assert!(spec_headers.contains("access-control-allow-origin: *"));

    // 3. GET /v1/spaces requires Client or Admin auth
    let (unauth_status, _, unauth_body) = raw_http(hub.addr, "GET", "/v1/spaces", None).await?;
    assert_eq!(unauth_status, 401);
    let err: ErrorBody = serde_json::from_str(&unauth_body)?;
    assert_eq!(err.err_code, ErrCode::AuthInvalid);

    let (node_status, _, node_body) =
        raw_http(hub.addr, "GET", "/v1/spaces", Some(NODE_TOKEN)).await?;
    assert_eq!(node_status, 403);
    let err: ErrorBody = serde_json::from_str(&node_body)?;
    assert_eq!(err.err_code, ErrCode::PermissionDenied);

    // 4. Client & Admin receive deterministically sorted spaces
    let (cli_status, cli_headers, cli_body) =
        raw_http(hub.addr, "GET", "/v1/spaces", Some(CLIENT_TOKEN)).await?;
    assert_eq!(cli_status, 200);
    assert!(cli_headers.contains("access-control-allow-origin: *"));
    let spaces: Vec<Space> = serde_json::from_str(&cli_body)?;
    assert_eq!(spaces.len(), 2);
    assert_eq!(spaces[0].space_id, "sp_global");
    assert_eq!(spaces[1].space_id, "sp_team");

    let (adm_status, _, adm_body) =
        raw_http(hub.addr, "GET", "/v1/spaces", Some(ADMIN_TOKEN)).await?;
    assert_eq!(adm_status, 200);
    let adm_spaces: Vec<Space> = serde_json::from_str(&adm_body)?;
    assert_eq!(adm_spaces, spaces);

    Ok(())
}

#[tokio::test]
async fn ws_client_query_token_fallback_and_header_precedence() -> TestResult {
    let hub = spawn_test_hub().await?;

    // 1. Missing both header and query token -> 401
    let no_auth_url = format!("ws://{}/v1/ws/client", hub.addr);
    let no_auth_err = tokio_tungstenite::connect_async(no_auth_url)
        .await
        .err()
        .ok_or("expected 401 without auth")?;
    if let WsError::Http(resp) = no_auth_err {
        assert_eq!(resp.status().as_u16(), 401);
    } else {
        return Err(format!("unexpected ws error: {no_auth_err}").into());
    }

    // 2. Node token in query -> 403 PermissionDenied
    let node_q_url = format!("ws://{}/v1/ws/client?token={NODE_TOKEN}", hub.addr);
    let node_err = tokio_tungstenite::connect_async(node_q_url)
        .await
        .err()
        .ok_or("expected 403 for node token")?;
    if let WsError::Http(resp) = node_err {
        assert_eq!(resp.status().as_u16(), 403);
    } else {
        return Err(format!("unexpected ws error: {node_err}").into());
    }

    // 3. Authorization header takes strict precedence over ?token= query param
    let mut bad_hdr_req =
        format!("ws://{}/v1/ws/client?token={CLIENT_TOKEN}", hub.addr).into_client_request()?;
    bad_hdr_req
        .headers_mut()
        .insert("authorization", HeaderValue::from_static("Bearer bad_tok"));
    let hdr_prec_err = tokio_tungstenite::connect_async(bad_hdr_req)
        .await
        .err()
        .ok_or("expected 401 when bad Authorization header overrides valid query token")?;
    if let WsError::Http(resp) = hdr_prec_err {
        assert_eq!(resp.status().as_u16(), 401);
    } else {
        return Err(format!("unexpected ws error: {hdr_prec_err}").into());
    }

    // 4. Valid browser ?token=<client_token> without Authorization header connects & streams events
    let ok_url = format!("ws://{}/v1/ws/client?token={CLIENT_TOKEN}", hub.addr);
    let (mut ws_stream, _) = tokio_tungstenite::connect_async(ok_url).await?;

    // Trigger an op=405 metric delta broadcast and verify browser client receives it
    hub.state
        .engine()
        .update_node_metric("n_web_1", "m_01", 0.42)?;

    let frame = timeout(Duration::from_secs(3), ws_stream.next())
        .await?
        .ok_or("ws closed unexpectedly")??;
    let Message::Text(text) = frame else {
        return Err("expected text ws frame".into());
    };
    let env: Envelope = serde_json::from_str(text.as_str())?;
    assert_eq!(env.op, OpCode::MetricDeltaBroadcast);
    let delta: MetricDeltaPayload = serde_json::from_value(env.p)?;
    assert_eq!(delta.node_id, "n_web_1");
    assert_eq!(delta.metric_id, "m_01");
    assert!((delta.next_value - 0.42).abs() < 1e-5);

    Ok(())
}
