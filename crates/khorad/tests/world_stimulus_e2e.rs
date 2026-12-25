//! End-to-end integration tests for the Neutral World Sensory Window
//! (`POST /v1/world/stimulus`, `OpCode::WorldStimulus = 407`) and Agent Expression World Tools
//! (`khora.inner_thought`, `khora.step_aside`):
//! 1. `POST /v1/world/stimulus` (`PeerEnteredRoom`) records trajectory in SQLite
//!    (`GET /v1/nodes/{id}/records` returns `op=407`), broadcasts `op=407` over `/v1/ws/client`,
//!    and dispatches an objective sensory turn (`from_id = "world_stimulus"`) to an online idle
//!    node carrying `source_essence`, `source_capability_note`, and `my_impression_of_source`
//!    without auto-nudging relation affinity on turn completion.
//!    Meanwhile, UI-only `SpatialOccluded` requests are ignored with `recorded: false, dispatched: false`.
//! 2. Duplicate stimulus within cooldown returns `cooldown_skipped: true, dispatched: false`,
//!    and `cooldown_sec: Some(0)` bypasses cooldown.
//! 3. Agent executing `khora.inner_thought` and `khora.step_aside` via `op=207` persists both
//!    into SQLite `event_log` (`GET /v1/nodes/{id}/records`) and broadcasts `op=407` live
//!    without emitting spoken chat (`op=403`).
//! 4. `/v1/mcp` exposes and executes `khora_inner_thought`, `khora_step_aside`, and
//!    `khora_world_stimulus`.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_core::{
    HubEngine, WORLD_STIMULUS_ACTOR_ID, WORLD_TOOL_INNER_THOUGHT, WORLD_TOOL_STEP_ASIDE,
};
use khora_proto::{
    CorePayload, EmpiricalStats, Envelope, FeatureFlags, GovPolicy, LifecycleState, NodeContract,
    NodeKind, NodeMeta, NodeRecordsResponse, OpCode, PROTOCOL_VERSION, ReasonCode, RegisterPayload,
    RelationUpsertBody, Space, SpaceType, StimulusKind, TokenRole, ToolExecReqPayload,
    ToolExecResPayload, TurnDispatchPayload, TurnDonePayload, UsageStats,
    WorldStimulusBroadcastPayload, WorldStimulusRequest, WorldStimulusResponse,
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

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ADMIN_TOKEN: &str = "stim_admin_secret_0";
const CLIENT_TOKEN: &str = "stim_client_secret_1";
const TARGET_NODE_TOKEN: &str = "stim_node_target_secret_2";
const SOURCE_NODE_TOKEN: &str = "stim_node_source_secret_3";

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

fn make_node_meta(node_id: &str, essence: &str, capability_note: Option<&str>) -> NodeMeta {
    let mut metrics = BTreeMap::new();
    metrics.insert("energy".to_string(), 1.0);
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Offline,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::METRIC_INJECTION | FeatureFlags::RELATION_IMPRESSION,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 16_000,
            protocol_caps: 3,
            allowed_tools: vec![
                WORLD_TOOL_INNER_THOUGHT.to_string(),
                WORLD_TOOL_STEP_ASIDE.to_string(),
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
        metrics,
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: capability_note.map(str::to_string),
    }
}

async fn spawn_stimulus_hub() -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin_0", TokenRole::Admin)?;
    tokens.insert_token(CLIENT_TOKEN, "client_ui", TokenRole::Client)?;
    tokens.insert_token(TARGET_NODE_TOKEN, "n_target", TokenRole::Node)?;
    tokens.insert_token(SOURCE_NODE_TOKEN, "n_source", TokenRole::Node)?;

    let engine = Arc::new(HubEngine::new()?);
    engine.upsert_node_meta(make_node_meta(
        "n_target",
        "thoughtful observer who values quiet focus",
        Some("specializes in architecture review"),
    ))?;
    engine.upsert_node_meta(make_node_meta(
        "n_source",
        "fast-moving systems builder",
        Some("deep Rust systems debugging & live profiling"),
    ))?;
    engine.upsert_relation(
        "n_target",
        "n_source",
        RelationUpsertBody {
            affinity: 0.65,
            note: "reliable collaborator, tends to pace around desks".to_string(),
        },
        1_796_300_000,
    )?;
    engine.create_space(Space {
        space_id: "sp_sanctuary".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_target".to_string(), "n_source".to_string()],
        shared_mem_scope_id: "mem_sp_sanctuary".to_string(),
        stage_hint: Some("sanctuary_lounge".to_string()),
        max_turns: 32,
        token_budget_cap: 100_000,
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

async fn send_ws_envelope<T: serde::Serialize>(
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
        ts: 1_796_300_100,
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
                Some(Ok(Message::Text(t))) => return Ok::<String, String>(t.to_string()),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(other)) => return Err(format!("unexpected_ws_frame:{other:?}")),
                Some(Err(err)) => return Err(format!("ws_err:{err}")),
                None => return Err("ws_closed".to_string()),
            }
        }
    })
    .await??;
    Ok(serde_json::from_str(&text)?)
}

async fn recv_until_op(ws: &mut WsStream, target_op: OpCode) -> TestResult<Envelope> {
    timeout(Duration::from_secs(3), async {
        loop {
            let env = recv_ws_envelope(ws).await?;
            if env.op == target_op {
                return Ok::<Envelope, Box<dyn std::error::Error>>(env);
            }
        }
    })
    .await?
}

async fn register_live_node(addr: SocketAddr, token: &str, node_id: &str) -> TestResult<WsStream> {
    let mut ws = connect_ws(addr, "/v1/ws/node", token).await?;
    send_ws_envelope(
        &mut ws,
        OpCode::NodeRegister,
        1,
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
    let welcome = recv_ws_envelope(&mut ws).await?;
    assert_eq!(welcome.op, OpCode::NodeWelcome);
    Ok(ws)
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

async fn post_world_stimulus(
    addr: SocketAddr,
    token: &str,
    req: &WorldStimulusRequest,
) -> TestResult<(u16, WorldStimulusResponse)> {
    let raw = serde_json::to_string(req)?;
    let (status, resp_body) =
        raw_http_request(addr, "POST", "/v1/world/stimulus", Some(token), Some(&raw)).await?;
    let parsed: WorldStimulusResponse = serde_json::from_str(&resp_body)?;
    Ok((status, parsed))
}

async fn mcp_call(addr: SocketAddr, token: &str, body: &Value) -> TestResult<(u16, Value)> {
    let raw = serde_json::to_string(body)?;
    let (status, resp_body) =
        raw_http_request(addr, "POST", "/v1/mcp", Some(token), Some(&raw)).await?;
    let parsed: Value = serde_json::from_str(&resp_body)?;
    Ok((status, parsed))
}

fn extract_mcp_payload(rpc_resp: &Value) -> TestResult<(bool, Value)> {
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
async fn world_stimulus_records_broadcasts_dispatches_and_enforces_cooldown() -> TestResult {
    let hub = spawn_stimulus_hub().await?;
    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    let mut target_ws = register_live_node(hub.addr, TARGET_NODE_TOKEN, "n_target").await?;

    // Drain initial NodeState broadcast for n_target going Idle.
    let _ = recv_until_op(&mut client_ws, OpCode::NodeStateBroadcast).await?;

    // 0. 2D visual SpatialOccluded is strictly frontend-only: ignored with recorded=false, dispatched=false.
    let occluded_req = WorldStimulusRequest {
        target_node_id: "n_target".to_string(),
        stimulus_kind: StimulusKind::SpatialOccluded,
        source_node_id: Some("n_source".to_string()),
        space_id: Some("sp_sanctuary".to_string()),
        room_id: Some("room_lounge".to_string()),
        facts: json!({
            "distance_px": 12,
            "overlap_ratio": 0.42
        }),
        cooldown_sec: Some(30),
    };
    let (occ_status, occ_resp) = post_world_stimulus(hub.addr, CLIENT_TOKEN, &occluded_req).await?;
    assert_eq!(occ_status, 200);
    assert!(!occ_resp.recorded);
    assert!(!occ_resp.dispatched);
    assert!(!occ_resp.cooldown_skipped);
    assert_eq!(occ_resp.stimulus_kind, StimulusKind::SpatialOccluded);
    assert!(occ_resp.event_id.is_empty());

    // 1. Send semantic PeerEnteredRoom stimulus via POST /v1/world/stimulus.
    let req = WorldStimulusRequest {
        target_node_id: "n_target".to_string(),
        stimulus_kind: StimulusKind::PeerEnteredRoom,
        source_node_id: Some("n_source".to_string()),
        space_id: Some("sp_sanctuary".to_string()),
        room_id: Some("room_lounge".to_string()),
        facts: json!({
            "distance_px": 12,
            "overlap_ratio": 0.42,
            "duration_ms": 1800
        }),
        cooldown_sec: Some(30),
    };
    let (status, resp) = post_world_stimulus(hub.addr, CLIENT_TOKEN, &req).await?;
    assert_eq!(status, 200);
    assert!(resp.recorded);
    assert!(resp.dispatched);
    assert!(!resp.cooldown_skipped);
    assert_eq!(resp.target_node_id, "n_target");
    assert_eq!(resp.stimulus_kind, StimulusKind::PeerEnteredRoom);
    assert!(!resp.event_id.is_empty());

    // 2. Client WS receives op=407 WorldStimulus broadcast.
    let ws_env = recv_until_op(&mut client_ws, OpCode::WorldStimulus).await?;
    let ws_broadcast: WorldStimulusBroadcastPayload = serde_json::from_value(ws_env.p)?;
    assert_eq!(ws_broadcast.event_id, resp.event_id);
    assert_eq!(ws_broadcast.target_node_id, "n_target");
    assert_eq!(ws_broadcast.trajectory_kind, "stimulus");
    assert_eq!(
        ws_broadcast.stimulus_kind,
        Some(StimulusKind::PeerEnteredRoom)
    );
    assert_eq!(ws_broadcast.source_node_id.as_deref(), Some("n_source"));
    assert_eq!(ws_broadcast.room_id.as_deref(), Some("room_lounge"));
    assert_eq!(ws_broadcast.data["distance_px"], json!(12));

    // 3. Target live node receives neutral objective sensory TurnDispatch (op=202).
    let dispatch_env = recv_until_op(&mut target_ws, OpCode::TurnDispatch).await?;
    let dispatch: TurnDispatchPayload = serde_json::from_value(dispatch_env.p)?;
    assert_eq!(dispatch.input.from_id, WORLD_STIMULUS_ACTOR_ID);
    assert_eq!(dispatch.space_id, "sp_sanctuary");
    let sensory_json: Value = serde_json::from_str(&dispatch.input.content)?;
    assert_eq!(sensory_json["world_rule"], json!("sensory_stimulus"));
    assert_eq!(sensory_json["event_id"], json!(resp.event_id));
    assert_eq!(sensory_json["stimulus_kind"], json!(1));
    assert_eq!(sensory_json["source_node_id"], json!("n_source"));
    assert_eq!(
        sensory_json["source_essence"],
        json!("fast-moving systems builder")
    );
    assert_eq!(
        sensory_json["source_capability_note"],
        json!("deep Rust systems debugging & live profiling")
    );
    assert_eq!(
        sensory_json["my_impression_of_source"]["note"],
        json!("reliable collaborator, tends to pace around desks")
    );
    assert_eq!(sensory_json["room_id"], json!("room_lounge"));
    assert_eq!(sensory_json["facts"]["overlap_ratio"], json!(0.42));

    // 4. Target node executes khora.inner_thought and khora.step_aside via op=207 during the turn.
    send_ws_envelope(
        &mut target_ws,
        OpCode::ToolExecReq,
        2,
        &ToolExecReqPayload {
            turn_id: dispatch.turn_id.clone(),
            tool_id: WORLD_TOOL_INNER_THOUGHT.to_string(),
            args: json!({
                "thought": "They seem absorbed in profiling; I can give them room.",
                "mood": "calm"
            }),
        },
    )
    .await?;
    let thought_res_env = recv_until_op(&mut target_ws, OpCode::ToolExecRes).await?;
    let thought_res: ToolExecResPayload = serde_json::from_value(thought_res_env.p)?;
    assert_eq!(thought_res.status_code, 0);
    assert_eq!(thought_res.result["recorded"], json!(true));
    let thought_event_id = thought_res.result["event_id"]
        .as_str()
        .ok_or("missing_thought_event_id")?
        .to_string();

    send_ws_envelope(
        &mut target_ws,
        OpCode::ToolExecReq,
        3,
        &ToolExecReqPayload {
            turn_id: dispatch.turn_id.clone(),
            tool_id: WORLD_TOOL_STEP_ASIDE.to_string(),
            args: json!({
                "direction": "right",
                "away_from_node_id": "n_source",
                "reason": "making room near the whiteboard"
            }),
        },
    )
    .await?;
    let step_res_env = recv_until_op(&mut target_ws, OpCode::ToolExecRes).await?;
    let step_res: ToolExecResPayload = serde_json::from_value(step_res_env.p)?;
    assert_eq!(step_res.status_code, 0);
    assert_eq!(step_res.result["moved"], json!(true));
    assert_eq!(step_res.result["direction"], json!("right"));
    let step_event_id = step_res.result["event_id"]
        .as_str()
        .ok_or("missing_step_event_id")?
        .to_string();

    // Verify client WS received both op=407 expression broadcasts (inner_thought + step_aside)
    // without any spoken chat broadcast (op=403) from those tools.
    let mut seen_thought = false;
    let mut seen_step = false;
    timeout(Duration::from_secs(3), async {
        while !(seen_thought && seen_step) {
            let env = recv_ws_envelope(&mut client_ws).await?;
            if env.op == OpCode::TurnStreamBroadcast {
                return Err(Box::<dyn std::error::Error>::from(
                    "unexpected TurnStream broadcast for private inner_thought/step_aside",
                ));
            }
            if env.op == OpCode::WorldStimulus {
                let ev: WorldStimulusBroadcastPayload = serde_json::from_value(env.p)?;
                if ev.event_id == thought_event_id {
                    assert_eq!(ev.trajectory_kind, "inner_thought");
                    assert_eq!(ev.target_node_id, "n_target");
                    assert_eq!(ev.data["mood"], json!("calm"));
                    seen_thought = true;
                } else if ev.event_id == step_event_id {
                    assert_eq!(ev.trajectory_kind, "step_aside");
                    assert_eq!(ev.target_node_id, "n_target");
                    assert_eq!(ev.source_node_id.as_deref(), Some("n_source"));
                    assert_eq!(ev.data["direction"], json!("right"));
                    seen_step = true;
                }
            }
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    })
    .await??;

    // 5. Complete the sensory turn and verify relation affinity was NOT auto-nudged.
    send_ws_envelope(
        &mut target_ws,
        OpCode::TurnDone,
        4,
        &TurnDonePayload {
            turn_id: dispatch.turn_id.clone(),
            status_code: 0,
            output: String::new(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
    )
    .await?;
    let ack = recv_until_op(&mut target_ws, OpCode::Ack).await?;
    assert_eq!(ack.op, OpCode::Ack);

    let rels = hub.state.engine().list_relations("n_target")?;
    let rel = rels
        .iter()
        .find(|r| r.target_node_id == "n_source")
        .ok_or("missing_relation")?;
    assert!((rel.affinity - 0.65).abs() < 1e-5);
    assert_eq!(
        rel.note,
        "reliable collaborator, tends to pace around desks"
    );

    // 6. Verify GET /v1/nodes/n_target/records?ops=407 returns all three trajectory entries.
    let (rec_status, rec_raw) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/nodes/n_target/records?ops=407",
        Some(CLIENT_TOKEN),
        None,
    )
    .await?;
    assert_eq!(rec_status, 200);
    let records: NodeRecordsResponse = serde_json::from_str(&rec_raw)?;
    assert_eq!(records.records.len(), 3);
    assert!(
        records
            .records
            .iter()
            .all(|r| r.op == OpCode::WorldStimulus)
    );
    assert!(records.records.iter().any(|r| {
        r.event_id == resp.event_id && r.payload["trajectory_kind"] == json!("stimulus")
    }));
    assert!(records.records.iter().any(|r| {
        r.event_id == thought_event_id && r.payload["trajectory_kind"] == json!("inner_thought")
    }));
    assert!(records.records.iter().any(|r| {
        r.event_id == step_event_id && r.payload["trajectory_kind"] == json!("step_aside")
    }));

    // 7. Duplicate stimulus within cooldown returns cooldown_skipped=true, recorded=false, dispatched=false.
    let (dup_status, dup) = post_world_stimulus(hub.addr, CLIENT_TOKEN, &req).await?;
    assert_eq!(dup_status, 200);
    assert!(dup.cooldown_skipped);
    assert!(!dup.recorded);
    assert!(!dup.dispatched);
    assert!(dup.event_id.is_empty());

    // 8. Cooldown=0 bypasses cooldown and records + dispatches cleanly.
    let mut immediate_req = req.clone();
    immediate_req.cooldown_sec = Some(0);
    let (imm_status, immediate) =
        post_world_stimulus(hub.addr, CLIENT_TOKEN, &immediate_req).await?;
    assert_eq!(imm_status, 200);
    assert!(!immediate.cooldown_skipped);
    assert!(immediate.recorded);
    assert!(immediate.dispatched);

    Ok(())
}

#[tokio::test]
async fn mcp_exposes_and_executes_inner_thought_step_aside_and_world_stimulus() -> TestResult {
    let hub = spawn_stimulus_hub().await?;
    let mut observer_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    // 1. Verify tools/list exposes all MCP tools (total 39).
    let (list_status, list_resp) = mcp_call(
        hub.addr,
        TARGET_NODE_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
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
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .collect();
    assert!(names.contains(&"khora_subtask_yield"));
    assert!(names.contains(&"khora_inner_thought"));
    assert!(names.contains(&"khora_step_aside"));
    assert!(names.contains(&"khora_express_action"));
    assert!(names.contains(&"khora_evolve_self"));
    assert!(names.contains(&"khora_world_interact"));
    assert!(names.contains(&"khora_skill_publish"));
    assert!(names.contains(&"khora_skill_search"));
    assert!(names.contains(&"khora_subtask_claim"));
    assert!(names.contains(&"khora_artifact_put"));
    assert!(names.contains(&"khora_artifact_get"));
    assert!(names.contains(&"khora_artifact_list"));
    assert!(names.contains(&"khora_world_stimulus"));

    // 2. Execute khora_inner_thought via /v1/mcp.
    let (t_status, t_resp) = mcp_call(
        hub.addr,
        TARGET_NODE_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "khora_inner_thought",
                "arguments": {
                    "thought": "Quietly noting a refactor idea for later.",
                    "mood": "curious"
                }
            }
        }),
    )
    .await?;
    assert_eq!(t_status, 200);
    let (is_err, t_payload) = extract_mcp_payload(&t_resp)?;
    assert!(!is_err);
    assert_eq!(t_payload["recorded"], json!(true));
    let thought_ev_id = t_payload["event_id"]
        .as_str()
        .ok_or("missing_event_id")?
        .to_string();

    let ev1 = recv_until_op(&mut observer_ws, OpCode::WorldStimulus).await?;
    let b1: WorldStimulusBroadcastPayload = serde_json::from_value(ev1.p)?;
    assert_eq!(b1.event_id, thought_ev_id);
    assert_eq!(b1.trajectory_kind, "inner_thought");
    assert_eq!(b1.target_node_id, "n_target");

    // 3. Execute khora_step_aside via /v1/mcp.
    let (s_status, s_resp) = mcp_call(
        hub.addr,
        TARGET_NODE_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "khora_step_aside",
                "arguments": {
                    "direction": "left",
                    "away_from_node_id": "n_source",
                    "reason": "stepping clear of doorway"
                }
            }
        }),
    )
    .await?;
    assert_eq!(s_status, 200);
    let (is_err, s_payload) = extract_mcp_payload(&s_resp)?;
    assert!(!is_err);
    assert_eq!(s_payload["moved"], json!(true));
    assert_eq!(s_payload["direction"], json!("left"));
    let step_ev_id = s_payload["event_id"]
        .as_str()
        .ok_or("missing_event_id")?
        .to_string();

    let ev2 = recv_until_op(&mut observer_ws, OpCode::WorldStimulus).await?;
    let b2: WorldStimulusBroadcastPayload = serde_json::from_value(ev2.p)?;
    assert_eq!(b2.event_id, step_ev_id);
    assert_eq!(b2.trajectory_kind, "step_aside");
    assert_eq!(b2.source_node_id.as_deref(), Some("n_source"));

    // 4. Execute khora_world_stimulus via /v1/mcp (Admin calling on offline target records & broadcasts).
    let (w_status, w_resp) = mcp_call(
        hub.addr,
        ADMIN_TOKEN,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "khora_world_stimulus",
                "arguments": {
                    "target_node_id": "n_target",
                    "stimulus_kind": 1,
                    "source_node_id": "n_source",
                    "room_id": "room_study",
                    "facts": { "entered_via": "north_door" }
                }
            }
        }),
    )
    .await?;
    assert_eq!(w_status, 200);
    let (is_err, w_payload) = extract_mcp_payload(&w_resp)?;
    assert!(!is_err);
    let stim_res: WorldStimulusResponse = serde_json::from_value(w_payload)?;
    assert!(stim_res.recorded);
    assert!(!stim_res.dispatched);
    assert!(!stim_res.cooldown_skipped);
    assert_eq!(stim_res.stimulus_kind, StimulusKind::PeerEnteredRoom);

    let ev3 = recv_until_op(&mut observer_ws, OpCode::WorldStimulus).await?;
    let b3: WorldStimulusBroadcastPayload = serde_json::from_value(ev3.p)?;
    assert_eq!(b3.event_id, stim_res.event_id);
    assert_eq!(b3.trajectory_kind, "stimulus");
    assert_eq!(b3.stimulus_kind, Some(StimulusKind::PeerEnteredRoom));
    assert_eq!(b3.room_id.as_deref(), Some("room_study"));

    // 5. Verify all 3 MCP actions are persisted in GET /v1/nodes/n_target/records?ops=407.
    let (rec_status, rec_raw) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/nodes/n_target/records?ops=407",
        Some(CLIENT_TOKEN),
        None,
    )
    .await?;
    assert_eq!(rec_status, 200);
    let rec_body: NodeRecordsResponse = serde_json::from_str(&rec_raw)?;
    assert_eq!(rec_body.records.len(), 3);

    Ok(())
}
