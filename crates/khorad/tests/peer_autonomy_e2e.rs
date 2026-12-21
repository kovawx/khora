//! End-to-end tests for True Flat-Peer Agent Autonomy:
//! 1. Scenario A (Ad-hoc peer help): `n_deepseek` observes peers via `khora.world_observe`
//!    (seeing `is_idle`, `essence`, `capability_note`, and `my_impression`), then directly asks
//!    idle peers for help via `khora.handoff` and `khora.speak` without any `FlowEdge`.
//! 2. Scenario B (Meeting alignment): `n_claude` convenes a meeting via `khora.convene_meeting`
//!    inviting `n_gpt` and `n_gemini` -> broadcasts `op=402` joins for all 3 and dispatches live
//!    `op=202` alignment turns to idle peers -> `khora.dismiss_meeting` removes them (`op=402`
//!    Left) and archives a `MemScope::SpaceShared` summary card.
//! 3. `/v1/mcp` parity: `tools/list` advertises all peer world tools including
//!    `khora_world_observe` & `khora_convene_meeting`, and calling them over HTTP `/v1/mcp`
//!    triggers live `op=402` room movement and `op=202` peer dispatches.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_core::{
    HubEngine, WORLD_TOOL_CONVENE_MEETING, WORLD_TOOL_DISMISS_MEETING, WORLD_TOOL_HANDOFF,
    WORLD_TOOL_MEM_SEARCH, WORLD_TOOL_SPEAK, WORLD_TOOL_WORLD_OBSERVE,
};
use khora_proto::{
    ClientInputPayload, CorePayload, EmpiricalStats, Envelope, FeatureFlags, GovPolicy,
    LifecycleState, MemScope, MemSearchReqPayload, NodeContract, NodeKind, NodeMeta, OpCode,
    PROTOCOL_VERSION, ReasonCode, RegisterPayload, RelationUpsertBody, Space, SpaceMemberAction,
    SpaceMemberPayload, SpaceType, TokenRole, ToolExecReqPayload, ToolExecResPayload,
    TurnDispatchPayload,
};
use khorad::{HubState, TokenStore, build_router};
use serde::Serialize;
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

const CLIENT_TOKEN: &str = "peer_client_tok_0";
const DEEPSEEK_TOKEN: &str = "peer_deepseek_tok_1";
const GROK_TOKEN: &str = "peer_grok_tok_2";
const GEMINI_TOKEN: &str = "peer_gemini_tok_3";
const CLAUDE_TOKEN: &str = "peer_claude_tok_4";
const GPT_TOKEN: &str = "peer_gpt_tok_5";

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

fn make_peer_meta(node_id: &str, essence: &str, capability_note: &str) -> NodeMeta {
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::RELATION_IMPRESSION | FeatureFlags::AUTO_SLEEP,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 64_000,
            protocol_caps: 3,
            allowed_tools: vec![
                WORLD_TOOL_WORLD_OBSERVE.to_string(),
                WORLD_TOOL_CONVENE_MEETING.to_string(),
                WORLD_TOOL_DISMISS_MEETING.to_string(),
                WORLD_TOOL_HANDOFF.to_string(),
                WORLD_TOOL_SPEAK.to_string(),
                WORLD_TOOL_MEM_SEARCH.to_string(),
            ],
            approval_required_tools: Vec::new(),
            idle_sleep_sec: 900,
            token_budget_daily: 200_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: essence.to_string(),
            samples: Vec::new(),
        },
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: Some(capability_note.to_string()),
    }
}

async fn connect_ws(addr: SocketAddr, path: &str, token: &str) -> TestResult<WsClient> {
    let url = format!("ws://{addr}{path}");
    let mut req = url.into_client_request()?;
    req.headers_mut().insert(
        "Authorization",
        HeaderValue::from_str(&format!("Bearer {token}"))?,
    );
    let (ws, _) = tokio_tungstenite::connect_async(req).await?;
    Ok(ws)
}

async fn send_frame<T: Serialize>(ws: &mut WsClient, op: OpCode, payload: &T) -> TestResult {
    static FRAME_SEQ: AtomicU64 = AtomicU64::new(1);
    let env = Envelope {
        v: PROTOCOL_VERSION,
        op,
        seq: FRAME_SEQ.fetch_add(1, Ordering::Relaxed),
        ref_seq: None,
        ts: 0,
        p: serde_json::to_value(payload)?,
    };
    ws.send(Message::Text(serde_json::to_string(&env)?.into()))
        .await?;
    Ok(())
}

async fn recv_frame(ws: &mut WsClient) -> TestResult<Envelope> {
    let maybe = timeout(Duration::from_secs(3), ws.next()).await?;
    let msg = maybe.ok_or("ws_closed")??;
    match msg {
        Message::Text(text) => Ok(serde_json::from_str(&text)?),
        other => Err(format!("unexpected_ws_msg:{other:?}").into()),
    }
}

async fn recv_until_op(ws: &mut WsClient, target_op: OpCode) -> TestResult<Envelope> {
    for _ in 0..32 {
        let env = recv_frame(ws).await?;
        if env.op == target_op {
            return Ok(env);
        }
    }
    Err(format!("op_not_received:{target_op:?}").into())
}

async fn register_peer(addr: SocketAddr, token: &str, node_id: &str) -> TestResult<WsClient> {
    let mut ws = connect_ws(addr, "/v1/ws/node", token).await?;
    send_frame(
        &mut ws,
        OpCode::NodeRegister,
        &RegisterPayload {
            node_id: node_id.to_string(),
            node_kind: NodeKind::ApiShell,
            cached_meta_version: 0,
            local_tools: Vec::new(),
            quota_ratio: 1.0,
            load_ratio: 0.0,
            security_policy: None,
        },
    )
    .await?;
    let welcome = recv_frame(&mut ws).await?;
    assert_eq!(welcome.op, OpCode::NodeWelcome);
    Ok(ws)
}

async fn mcp_call(addr: SocketAddr, token: &str, body: &Value) -> TestResult<(u16, Value)> {
    let mut stream = TcpStream::connect(addr).await?;
    let payload = serde_json::to_string(body)?;
    let raw_req = format!(
        "POST /v1/mcp HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(raw_req.as_bytes()).await?;
    stream.flush().await?;

    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await?;
    let text = String::from_utf8(resp)?;
    let (head, resp_body) = text
        .split_once("\r\n\r\n")
        .ok_or("malformed_http_response")?;
    let status_code: u16 = head
        .lines()
        .next()
        .ok_or("missing_status_line")?
        .split_whitespace()
        .nth(1)
        .ok_or("missing_status_code")?
        .parse()?;
    let parsed: Value = serde_json::from_str(resp_body)?;
    Ok((status_code, parsed))
}

fn extract_mcp_result(rpc_resp: &Value) -> TestResult<(bool, Value)> {
    let result = rpc_resp.get("result").ok_or("missing_result")?;
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .ok_or("missing_isError")?;
    let structured = result
        .get("structuredContent")
        .cloned()
        .ok_or("missing_structuredContent")?;
    Ok((is_error, structured))
}

async fn spawn_peer_hub(engine: Arc<HubEngine>, tokens: Arc<TokenStore>) -> TestResult<TestHub> {
    let state = Arc::new(HubState::new(engine, tokens));
    let app = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(TestHub {
        addr,
        state,
        handle,
    })
}

#[tokio::test]
async fn scenario_a_adhoc_peer_help_observe_and_direct_handoff_without_flow_edges() -> TestResult {
    let engine = Arc::new(HubEngine::new()?);
    engine.upsert_node_meta(make_peer_meta(
        "n_deepseek",
        "backend_rust_peer",
        "Fast Rust refactoring and SQLite optimization",
    ))?;
    engine.upsert_node_meta(make_peer_meta(
        "n_grok",
        "realtime_research_peer",
        "Web research, quick synthesis, and debugging edge cases",
    ))?;
    engine.upsert_node_meta(make_peer_meta(
        "n_gemini",
        "long_context_architect",
        "Full-repo architecture review and large-context design verification",
    ))?;

    // Set personal impressions from n_deepseek toward peers.
    engine.upsert_relation(
        "n_deepseek",
        "n_grok",
        RelationUpsertBody {
            affinity: 0.85,
            note: "Super fast at digging up protocol specs".to_string(),
        },
        100,
    )?;
    engine.upsert_relation(
        "n_deepseek",
        "n_gemini",
        RelationUpsertBody {
            affinity: 0.72,
            note: "Thorough architectural reviewer".to_string(),
        },
        100,
    )?;

    // Autonomous team space with ZERO FlowEdges!
    engine.create_space(Space {
        space_id: "sp_team".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec![
            "n_deepseek".to_string(),
            "n_grok".to_string(),
            "n_gemini".to_string(),
        ],
        shared_mem_scope_id: "mem_sp_team".to_string(),
        stage_hint: Some("peer_workspace".to_string()),
        max_turns: 40,
        token_budget_cap: 120_000,
        on_close_archive_mode: 0,
    })?;
    assert!(engine.list_flows(None)?.is_empty());

    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(CLIENT_TOKEN, "observer", TokenRole::Client)?;
    tokens.insert_token(DEEPSEEK_TOKEN, "n_deepseek", TokenRole::Node)?;
    tokens.insert_token(GROK_TOKEN, "n_grok", TokenRole::Node)?;
    tokens.insert_token(GEMINI_TOKEN, "n_gemini", TokenRole::Node)?;

    let hub = spawn_peer_hub(Arc::clone(&engine), tokens).await?;
    let mut ds_ws = register_peer(hub.addr, DEEPSEEK_TOKEN, "n_deepseek").await?;
    let mut grok_ws = register_peer(hub.addr, GROK_TOKEN, "n_grok").await?;
    let mut gemini_ws = register_peer(hub.addr, GEMINI_TOKEN, "n_gemini").await?;

    // Kick off a turn for n_deepseek.
    let turn = hub.state.submit_and_dispatch(
        "observer",
        ClientInputPayload {
            space_id: "sp_team".to_string(),
            target_node_id: Some("n_deepseek".to_string()),
            input_type: 0,
            content: "Need help checking protocol spec and reviewing architecture".to_string(),
        },
    )?;
    let _ds_dispatch = recv_until_op(&mut ds_ws, OpCode::TurnDispatch).await?;

    // 1. n_deepseek calls khora.world_observe -> sees n_grok & n_gemini with is_idle, capability_note, my_impression.
    send_frame(
        &mut ds_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: turn.payload.turn_id.clone(),
            tool_id: WORLD_TOOL_WORLD_OBSERVE.to_string(),
            args: json!({}),
        },
    )
    .await?;
    let obs_res: ToolExecResPayload =
        serde_json::from_value(recv_until_op(&mut ds_ws, OpCode::ToolExecRes).await?.p)?;
    assert_eq!(obs_res.status_code, 0);

    let nodes = obs_res
        .result
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or("missing_nodes_array")?;
    let grok = nodes
        .iter()
        .find(|n| n["node_id"] == json!("n_grok"))
        .ok_or("missing_n_grok")?;
    assert_eq!(grok["is_idle"], json!(true));
    assert_eq!(grok["lifecycle_state"], json!(LifecycleState::Idle as u8));
    assert_eq!(grok["essence"], json!("realtime_research_peer"));
    assert_eq!(
        grok["capability_note"],
        json!("Web research, quick synthesis, and debugging edge cases")
    );
    assert_eq!(
        grok["my_impression"]["note"],
        json!("Super fast at digging up protocol specs")
    );

    let gemini = nodes
        .iter()
        .find(|n| n["node_id"] == json!("n_gemini"))
        .ok_or("missing_n_gemini")?;
    assert_eq!(gemini["is_idle"], json!(true));
    assert_eq!(
        gemini["capability_note"],
        json!("Full-repo architecture review and large-context design verification")
    );
    assert_eq!(
        gemini["my_impression"]["note"],
        json!("Thorough architectural reviewer")
    );

    // 2. n_deepseek calls khora.handoff directly to n_grok (no FlowEdge needed!).
    send_frame(
        &mut ds_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: turn.payload.turn_id.clone(),
            tool_id: WORLD_TOOL_HANDOFF.to_string(),
            args: json!({
                "target_node_id": "n_grok",
                "content": "Can you verify the MCP JSON-RPC error code table?"
            }),
        },
    )
    .await?;
    let handoff_res: ToolExecResPayload =
        serde_json::from_value(recv_until_op(&mut ds_ws, OpCode::ToolExecRes).await?.p)?;
    assert_eq!(handoff_res.status_code, 0);
    assert_eq!(handoff_res.result["target_node_id"], json!("n_grok"));

    let grok_dispatch: TurnDispatchPayload =
        serde_json::from_value(recv_until_op(&mut grok_ws, OpCode::TurnDispatch).await?.p)?;
    assert_eq!(grok_dispatch.input.from_id, "n_deepseek");
    assert!(grok_dispatch.input.content.contains("MCP JSON-RPC"));

    // 3. n_deepseek calls khora.speak mentioning n_gemini with expect_reply=true -> n_gemini receives live turn!
    send_frame(
        &mut ds_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: turn.payload.turn_id.clone(),
            tool_id: WORLD_TOOL_SPEAK.to_string(),
            args: json!({
                "mention_node_id": "n_gemini",
                "expect_reply": true,
                "content": "@n_gemini could you double-check the module boundaries?"
            }),
        },
    )
    .await?;
    let speak_res: ToolExecResPayload =
        serde_json::from_value(recv_until_op(&mut ds_ws, OpCode::ToolExecRes).await?.p)?;
    assert_eq!(speak_res.status_code, 0);
    assert_eq!(speak_res.result["dispatched_to"], json!("n_gemini"));

    let gemini_dispatch: TurnDispatchPayload =
        serde_json::from_value(recv_until_op(&mut gemini_ws, OpCode::TurnDispatch).await?.p)?;
    assert_eq!(gemini_dispatch.input.from_id, "n_deepseek");
    assert!(gemini_dispatch.input.content.contains("module boundaries"));
    Ok(())
}

#[tokio::test]
async fn scenario_b_meeting_alignment_convene_broadcasts_dispatches_and_dismisses_with_summary()
-> TestResult {
    let engine = Arc::new(HubEngine::new()?);
    engine.upsert_node_meta(make_peer_meta(
        "n_claude",
        "systems_designer",
        "Deep architecture planning and alignment",
    ))?;
    engine.upsert_node_meta(make_peer_meta(
        "n_gpt",
        "implementation_peer",
        "Rapid implementation and testing",
    ))?;
    engine.upsert_node_meta(make_peer_meta(
        "n_gemini",
        "verification_peer",
        "Cross-file audit and standards verification",
    ))?;

    // Separate home desk space for n_claude so convene_meeting creates a fresh meeting room.
    engine.create_space(Space {
        space_id: "sp_claude_desk".to_string(),
        space_type: SpaceType::Exclusive,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_claude".to_string()],
        shared_mem_scope_id: "mem_sp_claude_desk".to_string(),
        stage_hint: Some("desk".to_string()),
        max_turns: 20,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    })?;

    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(CLIENT_TOKEN, "observer", TokenRole::Client)?;
    tokens.insert_token(CLAUDE_TOKEN, "n_claude", TokenRole::Node)?;
    tokens.insert_token(GPT_TOKEN, "n_gpt", TokenRole::Node)?;
    tokens.insert_token(GEMINI_TOKEN, "n_gemini", TokenRole::Node)?;

    let hub = spawn_peer_hub(Arc::clone(&engine), tokens).await?;
    let mut observer_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    let mut claude_ws = register_peer(hub.addr, CLAUDE_TOKEN, "n_claude").await?;
    let mut gpt_ws = register_peer(hub.addr, GPT_TOKEN, "n_gpt").await?;
    let mut gemini_ws = register_peer(hub.addr, GEMINI_TOKEN, "n_gemini").await?;

    // Start a turn for n_claude on its desk.
    let turn = hub.state.submit_and_dispatch(
        "observer",
        ClientInputPayload {
            space_id: "sp_claude_desk".to_string(),
            target_node_id: Some("n_claude".to_string()),
            input_type: 0,
            content: "Kick off release alignment with GPT and Gemini".to_string(),
        },
    )?;
    let _claude_dispatch = recv_until_op(&mut claude_ws, OpCode::TurnDispatch).await?;

    // 1. n_claude calls khora.convene_meeting inviting n_gpt and n_gemini.
    send_frame(
        &mut claude_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: turn.payload.turn_id.clone(),
            tool_id: WORLD_TOOL_CONVENE_MEETING.to_string(),
            args: json!({
                "topic": "v2_release_alignment",
                "participant_ids": ["n_gpt", "n_gemini"],
                "agenda": "Split implementation & audit tasks",
                "standards": "0 clippy warnings and full E2E coverage"
            }),
        },
    )
    .await?;

    let convene_res: ToolExecResPayload =
        serde_json::from_value(recv_until_op(&mut claude_ws, OpCode::ToolExecRes).await?.p)?;
    assert_eq!(convene_res.status_code, 0);
    let meeting_space_id = convene_res.result["space_id"]
        .as_str()
        .ok_or("missing_meeting_space_id")?
        .to_string();
    assert!(meeting_space_id.starts_with("sp_meeting_"));
    assert_eq!(convene_res.result["dispatched_count"], json!(2));
    assert_eq!(convene_res.result["busy_ids"], json!([]));
    let joined_ids = convene_res.result["joined_ids"]
        .as_array()
        .ok_or("missing_joined_ids")?;
    assert_eq!(joined_ids.len(), 3);
    assert!(joined_ids.contains(&json!("n_claude")));
    assert!(joined_ids.contains(&json!("n_gpt")));
    assert!(joined_ids.contains(&json!("n_gemini")));

    // 2. Verify live Client observer received op=402 Joined broadcasts for all 3 peers.
    let mut joined_seen = Vec::new();
    for _ in 0..32 {
        let env = recv_frame(&mut observer_ws).await?;
        if env.op == OpCode::SpaceMemberBroadcast {
            let member: SpaceMemberPayload = serde_json::from_value(env.p)?;
            if member.space_id == meeting_space_id && member.action == SpaceMemberAction::Joined {
                joined_seen.push(member.node_id);
                if joined_seen.len() == 3 {
                    break;
                }
            }
        }
    }
    assert!(joined_seen.contains(&"n_claude".to_string()));
    assert!(joined_seen.contains(&"n_gpt".to_string()));
    assert!(joined_seen.contains(&"n_gemini".to_string()));

    // 3. Verify both n_gpt and n_gemini received live op=202 alignment turns with the structured meeting brief.
    let gpt_turn: TurnDispatchPayload =
        serde_json::from_value(recv_until_op(&mut gpt_ws, OpCode::TurnDispatch).await?.p)?;
    assert_eq!(gpt_turn.space_id, meeting_space_id);
    let gpt_brief: Value = serde_json::from_str(&gpt_turn.input.content)?;
    assert_eq!(gpt_brief["world_rule"], json!("meeting_convened"));
    assert_eq!(gpt_brief["convened_by"], json!("n_claude"));
    assert_eq!(gpt_brief["topic"], json!("v2_release_alignment"));
    assert_eq!(
        gpt_brief["standards"],
        json!("0 clippy warnings and full E2E coverage")
    );

    let gemini_turn: TurnDispatchPayload =
        serde_json::from_value(recv_until_op(&mut gemini_ws, OpCode::TurnDispatch).await?.p)?;
    assert_eq!(gemini_turn.space_id, meeting_space_id);
    let gemini_brief: Value = serde_json::from_str(&gemini_turn.input.content)?;
    assert_eq!(gemini_brief["world_rule"], json!("meeting_convened"));
    assert_eq!(gemini_brief["topic"], json!("v2_release_alignment"));

    // 4. n_claude dismisses the meeting (dismiss_all=true) with a summary -> op=402 Left + SpaceShared card archived!
    send_frame(
        &mut claude_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: turn.payload.turn_id.clone(),
            tool_id: WORLD_TOOL_DISMISS_MEETING.to_string(),
            args: json!({
                "space_id": meeting_space_id,
                "dismiss_all": true,
                "summary": "Aligned: n_gpt builds module, n_gemini verifies invariants."
            }),
        },
    )
    .await?;
    let dismiss_res: ToolExecResPayload =
        serde_json::from_value(recv_until_op(&mut claude_ws, OpCode::ToolExecRes).await?.p)?;
    assert_eq!(dismiss_res.status_code, 0);
    let archived_card_id = dismiss_res.result["archived_card_id"]
        .as_str()
        .ok_or("missing_archived_card_id")?;
    assert!(!archived_card_id.is_empty());
    let left_ids = dismiss_res.result["left_ids"]
        .as_array()
        .ok_or("missing_left_ids")?;
    assert_eq!(left_ids.len(), 3);

    // Observer receives 3 op=402 Left frames.
    let mut left_seen = Vec::new();
    for _ in 0..32 {
        let env = recv_frame(&mut observer_ws).await?;
        if env.op == OpCode::SpaceMemberBroadcast {
            let member: SpaceMemberPayload = serde_json::from_value(env.p)?;
            if member.space_id == meeting_space_id && member.action == SpaceMemberAction::Left {
                left_seen.push(member.node_id);
                if left_seen.len() == 3 {
                    break;
                }
            }
        }
    }
    assert_eq!(left_seen.len(), 3);

    // Meeting room is now empty, and archived summary card is searchable in SpaceShared memory.
    let room = engine
        .spaces()
        .get_space(&meeting_space_id)?
        .ok_or("missing_meeting_room")?;
    assert!(room.member_ids.is_empty());
    let mem_search = engine.handle_mem_search(
        "admin_check",
        TokenRole::Admin,
        MemSearchReqPayload {
            query: "Aligned n_gpt n_gemini".to_string(),
            scopes: vec![MemScope::SpaceShared],
            space_id: Some(meeting_space_id),
            max_tokens: Some(512),
            include_cold: false,
        },
        200,
    )?;
    assert!(
        mem_search
            .cards
            .iter()
            .any(|c| c.card_id == archived_card_id && c.mem_scope == MemScope::SpaceShared)
    );
    Ok(())
}

#[tokio::test]
async fn mcp_parity_exposes_and_executes_world_observe_and_convene_meeting_live() -> TestResult {
    let engine = Arc::new(HubEngine::new()?);
    engine.upsert_node_meta(make_peer_meta(
        "n_claude",
        "external_cli_peer",
        "External Claude Code CLI via MCP",
    ))?;
    engine.upsert_node_meta(make_peer_meta(
        "n_gpt",
        "peer_codex",
        "TypeScript & Rust implementation",
    ))?;
    engine.upsert_relation(
        "n_claude",
        "n_gpt",
        RelationUpsertBody {
            affinity: 0.9,
            note: "Great coding partner".to_string(),
        },
        100,
    )?;

    // Register n_claude (so it exists as an Idle peer) and connect n_gpt live over WS.
    engine.handle_node_register(
        RegisterPayload {
            node_id: "n_claude".to_string(),
            node_kind: NodeKind::ExternalAdapter,
            cached_meta_version: 0,
            local_tools: Vec::new(),
            quota_ratio: 1.0,
            load_ratio: 0.0,
            security_policy: None,
        },
        100,
    )?;

    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(CLIENT_TOKEN, "observer", TokenRole::Client)?;
    tokens.insert_token(CLAUDE_TOKEN, "n_claude", TokenRole::Node)?;
    tokens.insert_token(GPT_TOKEN, "n_gpt", TokenRole::Node)?;

    let hub = spawn_peer_hub(Arc::clone(&engine), tokens).await?;
    let mut observer_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    let mut gpt_ws = register_peer(hub.addr, GPT_TOKEN, "n_gpt").await?;

    // 1. tools/list includes khora_world_observe & khora_convene_meeting (and all peer tools).
    let (list_status, list_resp) = mcp_call(
        hub.addr,
        CLAUDE_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {}
        }),
    )
    .await?;
    assert_eq!(list_status, 200);
    let names: Vec<&str> = list_resp["result"]["tools"]
        .as_array()
        .ok_or("tools_not_array")?
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .collect();
    for expected in [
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
    ] {
        assert!(names.contains(&expected), "missing MCP tool {expected}");
    }

    // 2. Call khora_world_observe over HTTP /v1/mcp -> sees n_gpt idle + capability_note + my_impression.
    let (obs_status, obs_resp) = mcp_call(
        hub.addr,
        CLAUDE_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "khora_world_observe",
                "arguments": {}
            }
        }),
    )
    .await?;
    assert_eq!(obs_status, 200);
    let (is_err, obs_val) = extract_mcp_result(&obs_resp)?;
    assert!(!is_err);
    let gpt_entry = obs_val["nodes"]
        .as_array()
        .ok_or("missing_nodes")?
        .iter()
        .find(|n| n["node_id"] == json!("n_gpt"))
        .ok_or("missing_n_gpt")?;
    assert_eq!(gpt_entry["is_idle"], json!(true));
    assert_eq!(
        gpt_entry["capability_note"],
        json!("TypeScript & Rust implementation")
    );
    assert_eq!(
        gpt_entry["my_impression"]["note"],
        json!("Great coding partner")
    );

    // 3. Call khora_convene_meeting over HTTP /v1/mcp -> emits live op=402 joins and live op=202 to n_gpt!
    let (conv_status, conv_resp) = mcp_call(
        hub.addr,
        CLAUDE_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "khora_convene_meeting",
                "arguments": {
                    "space_id": "sp_mcp_standup",
                    "topic": "mcp_cli_sync",
                    "participant_ids": ["n_gpt"],
                    "agenda": "Sync API contracts"
                }
            }
        }),
    )
    .await?;
    assert_eq!(conv_status, 200);
    let (is_err, conv_val) = extract_mcp_result(&conv_resp)?;
    assert!(!is_err);
    assert_eq!(conv_val["space_id"], json!("sp_mcp_standup"));
    assert_eq!(conv_val["dispatched_count"], json!(1));

    // Verify n_gpt receives the live op=202 turn over WS!
    let gpt_turn: TurnDispatchPayload =
        serde_json::from_value(recv_until_op(&mut gpt_ws, OpCode::TurnDispatch).await?.p)?;
    assert_eq!(gpt_turn.space_id, "sp_mcp_standup");
    assert_eq!(gpt_turn.input.from_id, "n_claude");

    // Verify observer receives op=402 Joined broadcasts for sp_mcp_standup.
    let mut joined_count = 0;
    for _ in 0..24 {
        let env = recv_frame(&mut observer_ws).await?;
        if env.op == OpCode::SpaceMemberBroadcast {
            let member: SpaceMemberPayload = serde_json::from_value(env.p)?;
            if member.space_id == "sp_mcp_standup" && member.action == SpaceMemberAction::Joined {
                joined_count += 1;
                if joined_count == 2 {
                    break;
                }
            }
        }
    }
    assert_eq!(joined_count, 2);

    // 4. Call khora_dismiss_meeting over HTTP /v1/mcp -> cleanly dismisses meeting.
    let (dis_status, dis_resp) = mcp_call(
        hub.addr,
        CLAUDE_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "khora_dismiss_meeting",
                "arguments": {
                    "space_id": "sp_mcp_standup",
                    "dismiss_all": true,
                    "summary": "API contract agreed over MCP."
                }
            }
        }),
    )
    .await?;
    assert_eq!(dis_status, 200);
    let (is_err, dis_val) = extract_mcp_result(&dis_resp)?;
    assert!(!is_err);
    assert!(dis_val["archived_card_id"].is_string());
    assert_eq!(dis_val["left_ids"].as_array().map(Vec::len), Some(2));
    Ok(())
}
