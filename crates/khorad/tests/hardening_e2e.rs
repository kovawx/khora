//! Production hardening E2E tests for `khorad`:
//! - Salted SHA-256 `TokenStore` redaction + live auth enforcement
//! - HTTP `DefaultBodyLimit` rejection on oversized payloads (> `MAX_HTTP_BODY_BYTES`)
//! - WebSocket oversized message rejection (> `MAX_WS_FRAME_BYTES`) without destabilizing daemon

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_core::HubEngine;
use khora_proto::TokenRole;
use khorad::{HubState, MAX_HTTP_BODY_BYTES, MAX_WS_FRAME_BYTES, TokenStore, build_router};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ADMIN_TOKEN: &str = "hardening_admin_tok_0";
const CLIENT_TOKEN: &str = "hardening_client_tok_2";

struct TestServer {
    addr: SocketAddr,
    state: Arc<HubState>,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn spawn_server() -> TestResult<TestServer> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin_h", TokenRole::Admin)?;
    tokens.insert_token(CLIENT_TOKEN, "client_h", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    let state = Arc::new(HubState::new(engine, tokens));
    let router = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;

    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    Ok(TestServer {
        addr,
        state,
        handle,
    })
}

#[tokio::test]
async fn http_body_limit_rejects_oversized_payload_and_redacts_tokens() -> TestResult {
    let srv = spawn_server().await?;

    // Verify Debug output of HubState never leaks plaintext tokens.
    let state_debug = format!("{:?}", srv.state);
    assert!(!state_debug.contains(ADMIN_TOKEN));
    assert!(!state_debug.contains(CLIENT_TOKEN));

    // Send an HTTP POST exceeding MAX_HTTP_BODY_BYTES -> expect 413 Payload Too Large.
    let oversized_len = MAX_HTTP_BODY_BYTES + 1024;
    let body = "a".repeat(oversized_len);
    let mut stream = TcpStream::connect(srv.addr).await?;
    let req = format!(
        "POST /v1/spaces HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {ADMIN_TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {oversized_len}\r\nConnection: close\r\n\r\n",
        srv.addr
    );
    stream.write_all(req.as_bytes()).await?;
    let _ = stream.write_all(body.as_bytes()).await;
    let _ = stream.flush().await;

    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await?;
    let resp_text = String::from_utf8_lossy(&resp);
    let status_line = resp_text.lines().next().ok_or("missing_status_line")?;
    assert!(
        status_line.contains("413"),
        "expected HTTP 413 for oversized body, got: {status_line}"
    );

    // Server remains healthy immediately after rejecting the oversized body.
    let mut probe = TcpStream::connect(srv.addr).await?;
    let spec_req = format!(
        "GET /v1/spec HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        srv.addr
    );
    probe.write_all(spec_req.as_bytes()).await?;
    probe.flush().await?;
    let mut spec_resp = Vec::new();
    probe.read_to_end(&mut spec_resp).await?;
    let spec_text = String::from_utf8(spec_resp)?;
    assert!(spec_text.starts_with("HTTP/1.1 200"));
    Ok(())
}

#[tokio::test]
async fn ws_oversized_message_is_rejected_without_crashing_hub() -> TestResult {
    let srv = spawn_server().await?;

    let url = format!("ws://{}/v1/ws/client", srv.addr);
    let mut req = url.into_client_request()?;
    req.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {CLIENT_TOKEN}"))?,
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await?;

    // Send a single text frame exceeding MAX_WS_FRAME_BYTES.
    let oversized = "x".repeat(MAX_WS_FRAME_BYTES + 128);
    let _ = ws.send(Message::Text(oversized.into())).await;

    // Server MUST reject via protocol error / close frame rather than accepting unbounded payload.
    let outcome = timeout(Duration::from_secs(3), ws.next()).await?;
    match outcome {
        None | Some(Ok(Message::Close(_))) | Some(Err(_)) => {}
        Some(Ok(Message::Text(txt))) => {
            let v: serde_json::Value = serde_json::from_str(txt.as_str())?;
            assert_eq!(v["op"], serde_json::json!(999));
            assert_eq!(v["p"]["err_code"], serde_json::json!(1003));
        }
        Some(Ok(other)) => {
            return Err(format!("unexpected_ws_response:{other:?}").into());
        }
    }

    // Fresh client connection still succeeds cleanly.
    let mut req2 = format!("ws://{}/v1/ws/client", srv.addr).into_client_request()?;
    req2.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {CLIENT_TOKEN}"))?,
    );
    let (_ws2, _) = tokio_tungstenite::connect_async(req2).await?;
    Ok(())
}
