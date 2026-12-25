//! End-to-end async integration tests for `khorad` MCP Streamable HTTP endpoint (`POST /v1/mcp`):
//! - Auto-discovery via `GET /v1/spec` (`mcp_path == "/v1/mcp"`)
//! - Bearer authentication (`1001` unauthorized, `2001` wrong role, node bound to own `node_id`)
//! - JSON-RPC 2.0 `initialize`, `notifications/initialized`, `tools/list`, and all 6 Khora MCP tools:
//!   `khora_mem_write`, `khora_mem_search`, `khora_mem_tier`, `khora_space_post`,
//!   `khora_space_poll`, and `khora_node_state` (broadcasting live `op=401`/`op=403` to Client B).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use khora_core::HubEngine;
use khora_proto::{
    Envelope, EventLogRecord, GovPolicy, LifecycleState, MemScope, MemTier, MemoryCard, NodeKind,
    OpCode, PROTOCOL_VERSION, ReasonCode, RegisterPayload, Space, SpaceType, StateChangePayload,
    StreamEventKind, TokenRole, TurnStreamPayload,
};
use khorad::{HubState, TokenStore, build_router};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type WsClient = WebSocketStream<MaybeTlsStream<TcpStream>>;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ADMIN_TOKEN: &str = "mcp_admin_secret_0";
const NODE_A_TOKEN: &str = "mcp_node_a_secret_1";
const NODE_B_TOKEN: &str = "mcp_node_b_secret_1";
const CLIENT_TOKEN: &str = "mcp_client_secret_2";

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

async fn spawn_mcp_hub() -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin_0", TokenRole::Admin)?;
    tokens.insert_token(NODE_A_TOKEN, "node_a", TokenRole::Node)?;
    tokens.insert_token(NODE_B_TOKEN, "node_b", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_b", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    engine.create_space(Space {
        space_id: "sp_07".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::SteppedTurn,
        member_ids: vec!["node_a".to_string(), "node_b".to_string()],
        shared_mem_scope_id: "mem_sp_07".to_string(),
        stage_hint: Some("phase_2b".to_string()),
        max_turns: 20,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    })?;
    engine.create_space(Space {
        space_id: "sp_private_a".to_string(),
        space_type: SpaceType::Exclusive,
        gov_policy: GovPolicy::StrictFlow,
        member_ids: vec!["node_a".to_string()],
        shared_mem_scope_id: "mem_sp_private_a".to_string(),
        stage_hint: None,
        max_turns: 20,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    })?;

    // Register node_a so it is in Idle (2) and ready for khora_node_state transitions.
    engine.handle_node_register(
        RegisterPayload {
            node_id: "node_a".to_string(),
            node_kind: NodeKind::ExternalAdapter,
            cached_meta_version: 0,
            local_tools: vec!["fs.read".to_string()],
            quota_ratio: 1.0,
            load_ratio: 0.0,
            security_policy: None,
        },
        1_796_200_000,
    )?;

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

async fn mcp_call(addr: SocketAddr, token: &str, body: &Value) -> TestResult<(u16, Value)> {
    let raw = serde_json::to_string(body)?;
    let (status, resp_body) =
        raw_http_request(addr, "POST", "/v1/mcp", Some(token), Some(&raw)).await?;
    if resp_body.trim().is_empty() {
        return Ok((status, Value::Null));
    }
    let parsed: Value = serde_json::from_str(&resp_body)?;
    Ok((status, parsed))
}

fn extract_tool_payload(rpc_resp: &Value) -> TestResult<(bool, Value)> {
    let result = rpc_resp
        .get("result")
        .ok_or("missing_jsonrpc_result_field")?;
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .ok_or("missing_isError")?;
    let text = result["content"][0]["text"]
        .as_str()
        .ok_or("missing_content_text")?;
    let parsed_text: Value = serde_json::from_str(text)?;
    assert_eq!(result["structuredContent"], parsed_text);
    Ok((is_error, parsed_text))
}

#[tokio::test]
async fn mcp_six_tool_live_loop_and_auth_isolation() -> TestResult {
    let hub = spawn_mcp_hub().await?;

    // 1. Verify /v1/spec advertises mcp_path = "/v1/mcp".
    let (spec_status, spec_raw) = raw_http_request(hub.addr, "GET", "/v1/spec", None, None).await?;
    assert_eq!(spec_status, 200);
    let spec: Value = serde_json::from_str(&spec_raw)?;
    assert_eq!(spec["v"], json!(PROTOCOL_VERSION));
    assert_eq!(spec["mcp_path"], json!("/v1/mcp"));

    // 2. Verify Bearer auth enforcement on POST /v1/mcp (1001 & 2001).
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "protocolVersion": "2025-03-26" }
    });
    let init_raw = serde_json::to_string(&init_req)?;

    let (no_auth_status, no_auth_body) =
        raw_http_request(hub.addr, "POST", "/v1/mcp", None, Some(&init_raw)).await?;
    assert_eq!(no_auth_status, 401);
    assert_eq!(
        serde_json::from_str::<Value>(&no_auth_body)?,
        json!({ "err_code": 1001 })
    );

    let (client_role_status, client_role_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/mcp",
        Some(CLIENT_TOKEN),
        Some(&init_raw),
    )
    .await?;
    assert_eq!(client_role_status, 403);
    assert_eq!(
        serde_json::from_str::<Value>(&client_role_body)?,
        json!({ "err_code": 2001 })
    );

    // 3. Handshake: initialize -> notifications/initialized -> tools/list.
    let (init_status, init_resp) = mcp_call(hub.addr, NODE_A_TOKEN, &init_req).await?;
    assert_eq!(init_status, 200);
    assert_eq!(init_resp["jsonrpc"], json!("2.0"));
    assert_eq!(init_resp["id"], json!(1));
    assert_eq!(init_resp["result"]["serverInfo"]["name"], json!("khorad"));
    assert_eq!(init_resp["result"]["serverInfo"]["version"], json!("0.1.0"));
    assert!(init_resp["result"]["capabilities"]["tools"].is_object());

    let (notif_status, _) = mcp_call(
        hub.addr,
        NODE_A_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    )
    .await?;
    assert_eq!(notif_status, 202);

    let (list_status, list_resp) = mcp_call(
        hub.addr,
        NODE_A_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }),
    )
    .await?;
    assert_eq!(list_status, 200);
    let tools = list_resp["result"]["tools"]
        .as_array()
        .ok_or("tools_not_array")?;
    assert_eq!(tools.len(), 39);
    let tool_names: Vec<&str> = tools
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .collect();
    for expected in [
        "khora_schedule_list",
        "khora_schedule_update",
        "khora_schedule_cancel",
        "khora_express_action",
        "khora_evolve_self",
        "khora_world_interact",
        "khora_skill_publish",
        "khora_skill_search",
        "khora_subtask_claim",
        "khora_subtask_progress",
        "khora_subtask_handoff",
        "khora_artifact_put",
        "khora_artifact_get",
        "khora_artifact_list",
        "khora_notify_human",
        "khora_node_state",
        "khora_space_poll",
        "khora_space_post",
        "khora_mem_search",
        "khora_mem_write",
        "khora_mem_tier",
        "khora_world_observe",
        "khora_move_space",
        "khora_convene_meeting",
        "khora_dismiss_meeting",
        "khora_handoff",
        "khora_speak",
        "khora_update_relation",
        "khora_goal_create",
        "khora_goal_add_subtask",
        "khora_goal_status",
        "khora_subtask_complete",
        "khora_subtask_verify",
        "khora_schedule_task",
        "khora_inner_thought",
        "khora_step_aside",
        "khora_world_stimulus",
    ] {
        assert!(tool_names.contains(&expected), "missing tool {expected}");
    }

    // 4. khora_mem_write: node_a writes Private (0) and SpaceShared (1) cards.
    let (_, priv_write_resp) = mcp_call(
        hub.addr,
        NODE_A_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "khora_mem_write",
                "arguments": {
                    "mem_scope": 0,
                    "summary": "node_a_secret_key_rotation",
                    "entity_ids": ["ent_secret"],
                    "importance": 0.9
                }
            }
        }),
    )
    .await?;
    let (is_err, priv_write) = extract_tool_payload(&priv_write_resp)?;
    assert!(!is_err);
    let priv_card_id = priv_write["card_id"]
        .as_str()
        .ok_or("missing_priv_card_id")?
        .to_string();

    let (_, space_write_resp) = mcp_call(
        hub.addr,
        NODE_A_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "khora_mem_write",
                "arguments": {
                    "mem_scope": 1,
                    "space_id": "sp_07",
                    "summary": "sp_07_shared_schema_spec",
                    "entity_ids": ["ent_schema"],
                    "importance": 0.85
                }
            }
        }),
    )
    .await?;
    let (is_err, space_write) = extract_tool_payload(&space_write_resp)?;
    assert!(!is_err);
    let space_card_id = space_write["card_id"]
        .as_str()
        .ok_or("missing_space_card_id")?
        .to_string();

    // 5. khora_mem_search: verify scope isolation & 4001 forbidden cross-node access.
    let (_, search_a_resp) = mcp_call(
        hub.addr,
        NODE_A_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "khora_mem_search",
                "arguments": {
                    "query": "node_a_secret_key_rotation sp_07_shared_schema_spec",
                    "scopes": [0, 1],
                    "space_id": "sp_07",
                    "max_tokens": 512
                }
            }
        }),
    )
    .await?;
    let (is_err, search_a) = extract_tool_payload(&search_a_resp)?;
    assert!(!is_err);
    let cards_a: Vec<MemoryCard> = serde_json::from_value(search_a["cards"].clone())?;
    assert!(
        cards_a
            .iter()
            .any(|c| c.card_id == priv_card_id && c.mem_scope == MemScope::Private)
    );
    assert!(
        cards_a
            .iter()
            .any(|c| c.card_id == space_card_id && c.mem_scope == MemScope::SpaceShared)
    );

    // node_b cannot see node_a's private card.
    let (_, search_b_priv_resp) = mcp_call(
        hub.addr,
        NODE_B_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "khora_mem_search",
                "arguments": {
                    "query": "node_a_secret_key_rotation",
                    "scopes": [0]
                }
            }
        }),
    )
    .await?;
    let (is_err, search_b_priv) = extract_tool_payload(&search_b_priv_resp)?;
    assert!(!is_err);
    let cards_b_priv: Vec<MemoryCard> = serde_json::from_value(search_b_priv["cards"].clone())?;
    assert!(cards_b_priv.is_empty());

    // node_b searching sp_private_a (not a member) -> 4001 MemScopeForbidden.
    let (_, search_b_forbid_resp) = mcp_call(
        hub.addr,
        NODE_B_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "khora_mem_search",
                "arguments": {
                    "query": "secret",
                    "scopes": [1],
                    "space_id": "sp_private_a"
                }
            }
        }),
    )
    .await?;
    let (is_err, forbid_body) = extract_tool_payload(&search_b_forbid_resp)?;
    assert!(is_err);
    assert_eq!(forbid_body, json!({ "err_code": 4001 }));

    // node_b attempting khora_mem_tier on node_a's private card -> 4001 MemScopeForbidden.
    let (_, tier_forbid_resp) = mcp_call(
        hub.addr,
        NODE_B_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {
                "name": "khora_mem_tier",
                "arguments": {
                    "card_id": priv_card_id,
                    "mem_tier": 2
                }
            }
        }),
    )
    .await?;
    let (is_err, tier_forbid_body) = extract_tool_payload(&tier_forbid_resp)?;
    assert!(is_err);
    assert_eq!(tier_forbid_body, json!({ "err_code": 4001 }));

    // 6. khora_mem_tier: node_a demotes its own private card to ColdArchive (2) -> excluded from search.
    let (_, tier_ok_resp) = mcp_call(
        hub.addr,
        NODE_A_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {
                "name": "khora_mem_tier",
                "arguments": {
                    "card_id": priv_card_id,
                    "mem_tier": MemTier::ColdArchive as u8,
                    "pinned": false
                }
            }
        }),
    )
    .await?;
    let (is_err, tier_ok_body) = extract_tool_payload(&tier_ok_resp)?;
    assert!(!is_err);
    assert_eq!(tier_ok_body, json!({ "ok": true }));

    let (_, search_after_cold_resp) = mcp_call(
        hub.addr,
        NODE_A_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "khora_mem_search",
                "arguments": {
                    "query": "node_a_secret_key_rotation",
                    "scopes": [0]
                }
            }
        }),
    )
    .await?;
    let (is_err, search_after_cold) = extract_tool_payload(&search_after_cold_resp)?;
    assert!(!is_err);
    let cards_after_cold: Vec<MemoryCard> =
        serde_json::from_value(search_after_cold["cards"].clone())?;
    assert!(cards_after_cold.is_empty());

    // 7. Connect live Client B, verify khora_space_post -> op=403 broadcast + khora_space_poll.
    let mut client_b = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    let (_, post_resp) = mcp_call(
        hub.addr,
        NODE_A_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "khora_space_post",
                "arguments": {
                    "space_id": "sp_07",
                    "turn_id": "t_mcp_post_1",
                    "content": "mcp_space_deliverable"
                }
            }
        }),
    )
    .await?;
    let (is_err, post_body) = extract_tool_payload(&post_resp)?;
    assert!(!is_err);
    let posted_event_id = post_body["event_id"]
        .as_str()
        .ok_or("missing_event_id")?
        .to_string();
    assert!(post_body["ts"].is_i64());

    let post_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(post_bcast.op, OpCode::TurnStreamBroadcast);
    let stream_payload: TurnStreamPayload = serde_json::from_value(post_bcast.p)?;
    assert_eq!(stream_payload.space_id, "sp_07");
    assert_eq!(stream_payload.node_id, "node_a");
    assert_eq!(stream_payload.turn_id, "t_mcp_post_1");
    assert_eq!(stream_payload.event_kind, StreamEventKind::Done);
    assert_eq!(stream_payload.delta, "mcp_space_deliverable");

    // node_b polls sp_07 and sees the posted EventLogRecord.
    let (_, poll_resp) = mcp_call(
        hub.addr,
        NODE_B_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "khora_space_poll",
                "arguments": {
                    "space_id": "sp_07",
                    "limit": 10
                }
            }
        }),
    )
    .await?;
    let (is_err, poll_body) = extract_tool_payload(&poll_resp)?;
    assert!(!is_err);
    let events: Vec<EventLogRecord> = serde_json::from_value(poll_body["events"].clone())?;
    assert!(
        events
            .iter()
            .any(|ev| ev.event_id == posted_event_id && ev.actor_id == "node_a")
    );

    // Non-member node_b polling or posting to sp_private_a -> 3003 SpaceNotFoundOrNotMember.
    let (_, poll_denied_resp) = mcp_call(
        hub.addr,
        NODE_B_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": {
                "name": "khora_space_poll",
                "arguments": {
                    "space_id": "sp_private_a"
                }
            }
        }),
    )
    .await?;
    let (is_err, poll_denied) = extract_tool_payload(&poll_denied_resp)?;
    assert!(is_err);
    assert_eq!(poll_denied, json!({ "err_code": 3003 }));

    let (_, post_denied_resp) = mcp_call(
        hub.addr,
        NODE_B_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tools/call",
            "params": {
                "name": "khora_space_post",
                "arguments": {
                    "space_id": "sp_private_a",
                    "content": "forbidden"
                }
            }
        }),
    )
    .await?;
    let (is_err, post_denied) = extract_tool_payload(&post_denied_resp)?;
    assert!(is_err);
    assert_eq!(post_denied, json!({ "err_code": 3003 }));

    // 8. khora_node_state: node_a transitions Idle(2) -> Busy(3) -> live Client B receives op=401(next_state=3).
    let (_, state_resp) = mcp_call(
        hub.addr,
        NODE_A_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 15,
            "method": "tools/call",
            "params": {
                "name": "khora_node_state",
                "arguments": {
                    "next_state": LifecycleState::Busy as u8,
                    "reason_code": ReasonCode::EventWake as u16,
                    "space_id": "sp_07",
                    "turn_id": "t_mcp_state_1"
                }
            }
        }),
    )
    .await?;
    let (is_err, state_body) = extract_tool_payload(&state_resp)?;
    assert!(!is_err);
    assert_eq!(state_body["ok"], json!(true));
    assert!(state_body["ts"].is_i64());

    let state_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(state_bcast.op, OpCode::NodeStateBroadcast);
    assert_eq!(state_bcast.p["next_state"], json!(3));
    let state_payload: StateChangePayload = serde_json::from_value(state_bcast.p)?;
    assert_eq!(state_payload.node_id, "node_a");
    assert_eq!(state_payload.prev_state, LifecycleState::Idle);
    assert_eq!(state_payload.next_state, LifecycleState::Busy);
    assert_eq!(state_payload.reason_code, ReasonCode::EventWake);
    assert_eq!(state_payload.space_id.as_deref(), Some("sp_07"));
    assert_eq!(state_payload.turn_id.as_deref(), Some("t_mcp_state_1"));

    // Verify persisted state in HubEngine matches Busy(3).
    let node_rec = hub
        .state
        .engine()
        .nodes()
        .get_node("node_a")?
        .ok_or("missing_node_a")?;
    assert_eq!(node_rec.meta.lifecycle_state, LifecycleState::Busy);

    Ok(())
}

#[tokio::test]
async fn mcp_mem_search_and_write_tolerant_parsing_and_error_detail() -> TestResult {
    let hub = spawn_mcp_hub().await?;

    // 1. khora_mem_write accepts string scope alias and defaults entity_ids/importance.
    let (_, write_resp) = mcp_call(
        hub.addr,
        NODE_A_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 101,
            "method": "tools/call",
            "params": {
                "name": "khora_mem_write",
                "arguments": {
                    "mem_scope": "private",
                    "summary": "preferred_alias_captain_alpha"
                }
            }
        }),
    )
    .await?;
    let (is_err, write_body) = extract_tool_payload(&write_resp)?;
    assert!(!is_err);
    let card_id = write_body["card_id"]
        .as_str()
        .ok_or("missing_card_id")?
        .to_string();

    // 2. Omitted scopes, null scopes, string scopes, scalar scope, multi-scope without space_id,
    //    and whole-number float max_tokens all succeed instead of returning 1003.
    for (req_id, arguments) in [
        (102, json!({ "query": "preferred_alias_captain_alpha" })),
        (
            103,
            json!({ "query": "preferred_alias_captain_alpha", "scopes": null, "space_id": null, "max_tokens": 512.0 }),
        ),
        (
            104,
            json!({ "query": "preferred_alias_captain_alpha", "scopes": ["private", "global"] }),
        ),
        (
            105,
            json!({ "query": "preferred_alias_captain_alpha", "scopes": 0 }),
        ),
        (
            106,
            json!({ "query": "preferred_alias_captain_alpha", "scopes": [0, 1, 2] }),
        ),
    ] {
        let (_, resp) = mcp_call(
            hub.addr,
            NODE_A_TOKEN,
            &json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "method": "tools/call",
                "params": {
                    "name": "khora_mem_search",
                    "arguments": arguments
                }
            }),
        )
        .await?;
        let (is_err, body) = extract_tool_payload(&resp)?;
        assert!(!is_err, "req_id={req_id} failed: {body}");
        let cards: Vec<MemoryCard> = serde_json::from_value(body["cards"].clone())?;
        assert!(
            cards.iter().any(|c| c.card_id == card_id),
            "req_id={req_id} did not recall expected card"
        );
    }

    // 3. Truly invalid scope returns 1003 with a diagnostic detail string so agents can self-correct.
    let (_, bad_resp) = mcp_call(
        hub.addr,
        NODE_A_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 107,
            "method": "tools/call",
            "params": {
                "name": "khora_mem_search",
                "arguments": {
                    "query": "preferred_alias_captain_alpha",
                    "scopes": [99]
                }
            }
        }),
    )
    .await?;
    let (is_err, bad_body) = extract_tool_payload(&bad_resp)?;
    assert!(is_err);
    assert_eq!(bad_body["err_code"], json!(1003));
    assert!(
        bad_body["detail"]
            .as_str()
            .is_some_and(|d| d.contains("expected 0")),
        "expected diagnostic detail, got: {bad_body}"
    );

    Ok(())
}
