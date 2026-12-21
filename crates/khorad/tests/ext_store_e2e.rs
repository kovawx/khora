//! End-to-end integration tests for the generic opaque external document store (`/v1/ext/...`):
//! - `PUT /v1/ext/{namespace}/{key}` (version 1 -> 2, Admin/Client auth, Node 403, unauth 401)
//! - `GET /v1/ext/{namespace}/{key}` and `4003` (`ExtDocNotFound` -> HTTP 404) on missing key
//! - `GET /v1/ext/{namespace}` namespace-isolated listing
//! - `DELETE /v1/ext/{namespace}/{key}` deletion
//! - `1003` (`InvalidPayload` -> HTTP 400) on invalid namespace or key
//! - Live `op=406` (`ExtDocBroadcast`) lightweight invalidation frames over `/v1/ws/client`
//! - SQLite WAL persistence across `HubEngine::with_db_path` reopen

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use khora_core::HubEngine;
use khora_proto::{
    AckPayload, Envelope, ErrCode, ErrorBody, ExtDocDeltaPayload, ExtDocument, OpCode, TokenRole,
};
use khorad::{HubState, TokenStore, build_router};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ADMIN_TOKEN: &str = "khora_ext_admin_0";
const NODE_TOKEN: &str = "khora_ext_node_1";
const CLIENT_TOKEN: &str = "khora_ext_client_2";

struct TestHub {
    addr: SocketAddr,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for TestHub {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn spawn_hub_with_engine(engine: Arc<HubEngine>) -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin_ext", TokenRole::Admin)?;
    tokens.insert_token(NODE_TOKEN, "node_ext", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_ext", TokenRole::Client)?;

    let state = Arc::new(HubState::new(engine, tokens));
    let router = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;

    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    Ok(TestHub { addr, handle })
}

async fn raw_http_json(
    addr: SocketAddr,
    method: &str,
    path: &str,
    auth_token: Option<&str>,
    body: Option<&str>,
) -> TestResult<(u16, String)> {
    let mut stream = TcpStream::connect(addr).await?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if let Some(tok) = auth_token {
        req.push_str(&format!("Authorization: Bearer {tok}\r\n"));
    }
    if let Some(payload) = body {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
        req.push_str("\r\n");
        req.push_str(payload);
    } else {
        req.push_str("\r\n");
    }

    stream.write_all(req.as_bytes()).await?;
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await?;
    let raw = String::from_utf8(buf)?;
    let (head, resp_body) = raw
        .split_once("\r\n\r\n")
        .ok_or("malformed http response")?;
    let status_line = head.lines().next().ok_or("missing status line")?;
    let code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .ok_or("missing status code")?
        .parse()?;
    Ok((code, resp_body.to_string()))
}

async fn recv_ext_delta(
    ws_stream: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<TcpStream>,
    >,
) -> TestResult<(Envelope, ExtDocDeltaPayload)> {
    let frame = timeout(Duration::from_secs(3), ws_stream.next())
        .await?
        .ok_or("ws closed unexpectedly")??;
    let Message::Text(text) = frame else {
        return Err("expected text ws frame".into());
    };
    let env: Envelope = serde_json::from_str(text.as_str())?;
    assert_eq!(env.op, OpCode::ExtDocBroadcast);
    assert!(
        env.p.get("data").is_none(),
        "op=406 delta must not flood WS with full JSON document data"
    );
    let delta: ExtDocDeltaPayload = serde_json::from_value(env.p.clone())?;
    Ok((env, delta))
}

#[tokio::test]
async fn ext_store_crud_validation_auth_and_ws_406_broadcast_work() -> TestResult {
    let engine = Arc::new(HubEngine::new()?);
    let hub = spawn_hub_with_engine(engine).await?;

    // 1. Auth enforcement: missing token -> 401, Node token -> 403
    let (unauth_code, unauth_body) =
        raw_http_json(hub.addr, "GET", "/v1/ext/ns.one", None, None).await?;
    assert_eq!(unauth_code, 401);
    let err: ErrorBody = serde_json::from_str(&unauth_body)?;
    assert_eq!(err.err_code, ErrCode::AuthInvalid);

    let (node_code, node_body) =
        raw_http_json(hub.addr, "GET", "/v1/ext/ns.one", Some(NODE_TOKEN), None).await?;
    assert_eq!(node_code, 403);
    let err: ErrorBody = serde_json::from_str(&node_body)?;
    assert_eq!(err.err_code, ErrCode::PermissionDenied);

    // 2. Missing key -> HTTP 404 with ErrCode::ExtDocNotFound (4003)
    let (miss_code, miss_body) = raw_http_json(
        hub.addr,
        "GET",
        "/v1/ext/ns.one/missing_key",
        Some(CLIENT_TOKEN),
        None,
    )
    .await?;
    assert_eq!(miss_code, 404);
    let err: ErrorBody = serde_json::from_str(&miss_body)?;
    assert_eq!(err.err_code, ErrCode::ExtDocNotFound);

    // 3. Invalid namespace / key -> HTTP 400 with ErrCode::InvalidPayload (1003)
    let (bad_ns_code, bad_ns_body) =
        raw_http_json(hub.addr, "GET", "/v1/ext/bad$ns", Some(CLIENT_TOKEN), None).await?;
    assert_eq!(bad_ns_code, 400);
    let err: ErrorBody = serde_json::from_str(&bad_ns_body)?;
    assert_eq!(err.err_code, ErrCode::InvalidPayload);

    let long_ns = "a".repeat(129);
    let (long_code, long_body) = raw_http_json(
        hub.addr,
        "GET",
        &format!("/v1/ext/{long_ns}"),
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(long_code, 400);
    let err: ErrorBody = serde_json::from_str(&long_body)?;
    assert_eq!(err.err_code, ErrCode::InvalidPayload);

    let (bad_key_code, bad_key_body) = raw_http_json(
        hub.addr,
        "PUT",
        "/v1/ext/ns.one/bad$key",
        Some(CLIENT_TOKEN),
        Some(r#"{"data":{"x":1}}"#),
    )
    .await?;
    assert_eq!(bad_key_code, 400);
    let err: ErrorBody = serde_json::from_str(&bad_key_body)?;
    assert_eq!(err.err_code, ErrCode::InvalidPayload);

    // 4. Connect a live WS client to observe op=406 broadcasts
    let ws_url = format!("ws://{}/v1/ws/client?token={CLIENT_TOKEN}", hub.addr);
    let (mut ws_stream, _) = tokio_tungstenite::connect_async(ws_url).await?;

    // 5. PUT v1 with Client token -> version 1 + op=406 broadcast
    let (put1_code, put1_body) = raw_http_json(
        hub.addr,
        "PUT",
        "/v1/ext/ns.one/doc_a",
        Some(CLIENT_TOKEN),
        Some(r#"{"data":{"nodes":[{"id":"n1","x":10,"y":20}]}}"#),
    )
    .await?;
    assert_eq!(put1_code, 200);
    let doc_v1: ExtDocument = serde_json::from_str(&put1_body)?;
    assert_eq!(doc_v1.namespace, "ns.one");
    assert_eq!(doc_v1.key, "doc_a");
    assert_eq!(doc_v1.version, 1);
    assert_eq!(
        doc_v1.data,
        serde_json::json!({"nodes": [{"id": "n1", "x": 10, "y": 20}]})
    );

    let (_, delta1) = recv_ext_delta(&mut ws_stream).await?;
    assert_eq!(
        delta1,
        ExtDocDeltaPayload {
            namespace: "ns.one".to_string(),
            key: "doc_a".to_string(),
            version: 1,
            deleted: false,
        }
    );

    // 6. PUT v2 with Admin token -> version 2 + op=406 broadcast
    let (put2_code, put2_body) = raw_http_json(
        hub.addr,
        "PUT",
        "/v1/ext/ns.one/doc_a",
        Some(ADMIN_TOKEN),
        Some(r#"{"data":{"nodes":[{"id":"n1","x":42,"y":99}],"zoom":1.25}}"#),
    )
    .await?;
    assert_eq!(put2_code, 200);
    let doc_v2: ExtDocument = serde_json::from_str(&put2_body)?;
    assert_eq!(doc_v2.version, 2);
    assert_eq!(doc_v2.data["zoom"], serde_json::json!(1.25));

    let (_, delta2) = recv_ext_delta(&mut ws_stream).await?;
    assert_eq!(
        delta2,
        ExtDocDeltaPayload {
            namespace: "ns.one".to_string(),
            key: "doc_a".to_string(),
            version: 2,
            deleted: false,
        }
    );

    // 7. Add a second doc in ns.one and an isolated doc in ns.two
    let (put_b_code, _) = raw_http_json(
        hub.addr,
        "PUT",
        "/v1/ext/ns.one/doc_b",
        Some(CLIENT_TOKEN),
        Some(r#"{"data":[1,2,3]}"#),
    )
    .await?;
    assert_eq!(put_b_code, 200);
    let _ = recv_ext_delta(&mut ws_stream).await?;

    let (put_other_code, _) = raw_http_json(
        hub.addr,
        "PUT",
        "/v1/ext/ns.two/doc_a",
        Some(CLIENT_TOKEN),
        Some(r#"{"data":{"other":true}}"#),
    )
    .await?;
    assert_eq!(put_other_code, 200);
    let _ = recv_ext_delta(&mut ws_stream).await?;

    // 8. GET and LIST verify namespace isolation and updated v2 data
    let (get_code, get_body) = raw_http_json(
        hub.addr,
        "GET",
        "/v1/ext/ns.one/doc_a",
        Some(CLIENT_TOKEN),
        None,
    )
    .await?;
    assert_eq!(get_code, 200);
    let fetched: ExtDocument = serde_json::from_str(&get_body)?;
    assert_eq!(fetched, doc_v2);

    let (list_code, list_body) =
        raw_http_json(hub.addr, "GET", "/v1/ext/ns.one", Some(CLIENT_TOKEN), None).await?;
    assert_eq!(list_code, 200);
    let listed: Vec<ExtDocument> = serde_json::from_str(&list_body)?;
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].key, "doc_a");
    assert_eq!(listed[0].version, 2);
    assert_eq!(listed[1].key, "doc_b");
    assert_eq!(listed[1].version, 1);

    // 9. DELETE removes doc_a, broadcasts op=406 with deleted=true, and subsequent GET returns 4003
    let (del_code, del_body) = raw_http_json(
        hub.addr,
        "DELETE",
        "/v1/ext/ns.one/doc_a",
        Some(CLIENT_TOKEN),
        None,
    )
    .await?;
    assert_eq!(del_code, 200);
    let ack: AckPayload = serde_json::from_str(&del_body)?;
    assert_eq!(ack.status_code, 0);

    let (_, del_delta) = recv_ext_delta(&mut ws_stream).await?;
    assert_eq!(
        del_delta,
        ExtDocDeltaPayload {
            namespace: "ns.one".to_string(),
            key: "doc_a".to_string(),
            version: 2,
            deleted: true,
        }
    );

    let (after_del_code, after_del_body) = raw_http_json(
        hub.addr,
        "GET",
        "/v1/ext/ns.one/doc_a",
        Some(CLIENT_TOKEN),
        None,
    )
    .await?;
    assert_eq!(after_del_code, 404);
    let err: ErrorBody = serde_json::from_str(&after_del_body)?;
    assert_eq!(err.err_code, ErrCode::ExtDocNotFound);

    // ns.two/doc_a remains intact
    let (ns2_code, ns2_body) = raw_http_json(
        hub.addr,
        "GET",
        "/v1/ext/ns.two/doc_a",
        Some(CLIENT_TOKEN),
        None,
    )
    .await?;
    assert_eq!(ns2_code, 200);
    let ns2_doc: ExtDocument = serde_json::from_str(&ns2_body)?;
    assert_eq!(ns2_doc.version, 1);
    assert_eq!(ns2_doc.data, serde_json::json!({"other": true}));

    Ok(())
}

fn cleanup_sqlite_files(db_path: &Path) {
    let _ = std::fs::remove_file(db_path);
    let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
}

#[tokio::test]
async fn ext_store_persists_in_sqlite_wal_across_hub_engine_reopen() -> TestResult {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let db_path = std::env::temp_dir().join(format!("khora_ext_e2e_reopen_{nanos}.sqlite"));

    {
        let engine = Arc::new(HubEngine::with_db_path(&db_path)?);
        let hub = spawn_hub_with_engine(engine).await?;

        let (c1, _) = raw_http_json(
            hub.addr,
            "PUT",
            "/v1/ext/ext.persist/scene_main",
            Some(CLIENT_TOKEN),
            Some(r#"{"data":{"step":1}}"#),
        )
        .await?;
        assert_eq!(c1, 200);

        let (c2, b2) = raw_http_json(
            hub.addr,
            "PUT",
            "/v1/ext/ext.persist/scene_main",
            Some(CLIENT_TOKEN),
            Some(r#"{"data":{"step":2,"slots":["s1","s2"]}}"#),
        )
        .await?;
        assert_eq!(c2, 200);
        let saved: ExtDocument = serde_json::from_str(&b2)?;
        assert_eq!(saved.version, 2);
    }

    // Reopen fresh HubEngine against the same SQLite WAL database
    {
        let reopened_engine = Arc::new(HubEngine::with_db_path(&db_path)?);
        let hub = spawn_hub_with_engine(reopened_engine).await?;

        let (get_code, get_body) = raw_http_json(
            hub.addr,
            "GET",
            "/v1/ext/ext.persist/scene_main",
            Some(CLIENT_TOKEN),
            None,
        )
        .await?;
        assert_eq!(get_code, 200);
        let loaded: ExtDocument = serde_json::from_str(&get_body)?;
        assert_eq!(loaded.namespace, "ext.persist");
        assert_eq!(loaded.key, "scene_main");
        assert_eq!(loaded.version, 2);
        assert_eq!(
            loaded.data,
            serde_json::json!({"step": 2, "slots": ["s1", "s2"]})
        );

        let (put3_code, put3_body) = raw_http_json(
            hub.addr,
            "PUT",
            "/v1/ext/ext.persist/scene_main",
            Some(ADMIN_TOKEN),
            Some(r#"{"data":{"step":3}}"#),
        )
        .await?;
        assert_eq!(put3_code, 200);
        let updated: ExtDocument = serde_json::from_str(&put3_body)?;
        assert_eq!(updated.version, 3);
    }

    cleanup_sqlite_files(&db_path);
    Ok(())
}
