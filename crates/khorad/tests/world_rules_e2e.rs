//! End-to-end HTTP + WebSocket integration tests for Engine-Driven World Rules:
//! 1. World Rule #1: Autonomous Persona Growth (`auto_apply: true` + `previous_essence` + `op=105`
//!    hot-push) and 1-click Rollback (`POST /v1/evolution/proposals/{proposal_id}/rollback`).
//! 2. World Rule #2: Structured collaborative impression notes (no hardcoded `"collab"`),
//!    node record auditing, and `POST /v1/nodes/{node_id}/relations/reflect` World-Rule reflection
//!    dispatch (`from_id: "world_rule"`) with zero infinite loop.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_core::{HubEngine, WORLD_RULE_ACTOR_ID, WORLD_TOOL_HANDOFF, WORLD_TOOL_UPDATE_RELATION};
use khora_proto::{
    ClientInputPayload, CorePayload, EmpiricalStats, Envelope, EvolutionProposal, FeatureFlags,
    GovPolicy, LifecycleState, MemScope, MemWriteReqPayload, MetaSyncPayload, NodeContract,
    NodeKind, NodeMeta, NodeRecordsResponse, OpCode, PROTOCOL_VERSION, ProposalStatus,
    ProposeEvolutionBody, ReasonCode, ReflectRelationBody, ReflectRelationResponse,
    RegisterPayload, RelationImpression, Space, SpaceType, TokenRole, ToolExecReqPayload,
    TurnDispatchPayload, TurnDonePayload, UsageStats,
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

const ADMIN_TOKEN: &str = "khora_admin_world_rules_0";
const NODE_TOKEN: &str = "khora_node_world_rules_1";
const CLIENT_TOKEN: &str = "khora_client_world_rules_2";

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

fn make_node_meta(node_id: &str, feature_flags: FeatureFlags, essence: &str) -> NodeMeta {
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 16_384,
            protocol_caps: 3,
            allowed_tools: vec![
                WORLD_TOOL_HANDOFF.to_string(),
                WORLD_TOOL_UPDATE_RELATION.to_string(),
            ],
            approval_required_tools: Vec::new(),
            idle_sleep_sec: 0,
            token_budget_daily: 50_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: essence.to_string(),
            samples: vec!["sample_0".to_string()],
        },
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    }
}

async fn spawn_hub_with(nodes: Vec<NodeMeta>, spaces: Vec<Space>) -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin_wr", TokenRole::Admin)?;
    tokens.insert_token(NODE_TOKEN, "node_wr", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_wr", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    for meta in nodes {
        engine.upsert_node_meta(meta)?;
    }
    for sp in spaces {
        engine.create_space(sp)?;
    }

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
        ts: 1_796_250_000,
        p: serde_json::to_value(payload)?,
    };
    ws.send(Message::Text(serde_json::to_string(&env)?.into()))
        .await?;
    Ok(())
}

async fn recv_ws_until_op(ws: &mut WsClient, expected: OpCode) -> TestResult<Envelope> {
    let deadline = timeout(Duration::from_secs(3), async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(text))) => {
                    let env: Envelope =
                        serde_json::from_str(&text).map_err(|err| err.to_string())?;
                    if env.op == expected {
                        return Ok::<Envelope, String>(env);
                    }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(other)) => return Err(format!("unexpected_ws_frame:{other:?}")),
                Some(Err(err)) => return Err(format!("ws_err:{err}")),
                None => return Err("ws_closed".to_string()),
            }
        }
    })
    .await??;
    Ok(deadline)
}

async fn register_live_node(addr: SocketAddr, node_id: &str) -> TestResult<WsClient> {
    let mut ws = connect_ws(addr, "/v1/ws/node", NODE_TOKEN).await?;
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
    let _welcome = recv_ws_until_op(&mut ws, OpCode::NodeWelcome).await?;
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
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if let Some(tok) = token {
        req.push_str(&format!("Authorization: Bearer {tok}\r\n"));
    }
    if let Some(payload) = body {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
        req.push_str("\r\n");
        req.push_str(payload);
    } else {
        req.push_str("Content-Length: 0\r\n\r\n");
    }

    stream.write_all(req.as_bytes()).await?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await?;
    let text = String::from_utf8(raw)?;
    let (head, resp_body) = text.split_once("\r\n\r\n").ok_or("invalid_http_response")?;
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or("invalid_http_status")?;
    Ok((status, resp_body.to_string()))
}

#[tokio::test]
async fn world_rule_autonomous_persona_auto_apply_and_rollback_hot_pushes_op_105_e2e() -> TestResult
{
    let hub = spawn_hub_with(
        vec![make_node_meta(
            "n_evo_wr",
            FeatureFlags::PERSONA_EVOLUTION,
            "base_v1",
        )],
        Vec::new(),
    )
    .await?;

    let mut ws_node = register_live_node(hub.addr, "n_evo_wr").await?;

    hub.state.engine().handle_mem_write(
        "n_evo_wr",
        TokenRole::Node,
        MemWriteReqPayload {
            mem_scope: MemScope::Private,
            space_id: None,
            summary: "always_verify_wal_recovery".to_string(),
            entity_ids: vec!["sqlite".to_string()],
            source_event_ids: vec!["e_1".to_string()],
            importance: 0.92,
        },
        hub.state.now_ts(),
    )?;

    // 1. Legacy behavior preserved when body is omitted -> 201 Created, Pending (0), no mutation.
    let (leg_st, leg_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/nodes/n_evo_wr/evolution/propose",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(leg_st, 201);
    let leg_prop: EvolutionProposal = serde_json::from_str(&leg_body)?;
    assert_eq!(leg_prop.status_code, ProposalStatus::Pending);
    assert_eq!(leg_prop.previous_essence.as_deref(), Some("base_v1"));

    // 2. World Rule #1: auto_apply == true -> 200 OK, status_code=1 (Accepted), previous_essence saved,
    //    core_payload mutated immediately, and op=105 hot-pushed over WS!
    let (auto_st, auto_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/nodes/n_evo_wr/evolution/propose",
        Some(ADMIN_TOKEN),
        Some(&serde_json::to_string(&ProposeEvolutionBody {
            auto_apply: true,
        })?),
    )
    .await?;
    assert_eq!(auto_st, 200);
    let applied: EvolutionProposal = serde_json::from_str(&auto_body)?;
    assert_eq!(applied.status_code, ProposalStatus::Accepted);
    assert_eq!(applied.previous_essence.as_deref(), Some("base_v1"));
    assert!(applied.proposed_essence.contains("base_v1"));
    assert!(
        applied
            .proposed_essence
            .contains("always_verify_wal_recovery")
    );

    let sync_env = recv_ws_until_op(&mut ws_node, OpCode::NodeMetaSync).await?;
    let sync: MetaSyncPayload = serde_json::from_value(sync_env.p)?;
    assert_eq!(sync.node_id, "n_evo_wr");
    assert_eq!(sync.meta_version, 2);
    assert_eq!(
        sync.core_payload.as_ref().map(|c| c.essence.as_str()),
        Some(applied.proposed_essence.as_str())
    );

    // 3. 1-click rollback via POST /v1/evolution/proposals/{proposal_id}/rollback ->
    //    restores previous_essence, marks Rejected (2), and hot-pushes op=105!
    let (rb_st, rb_body) = raw_http_request(
        hub.addr,
        "POST",
        &format!("/v1/evolution/proposals/{}/rollback", applied.proposal_id),
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(rb_st, 200);
    let rolled_back: EvolutionProposal = serde_json::from_str(&rb_body)?;
    assert_eq!(rolled_back.status_code, ProposalStatus::Rejected);
    assert_eq!(rolled_back.previous_essence.as_deref(), Some("base_v1"));

    let rb_sync_env = recv_ws_until_op(&mut ws_node, OpCode::NodeMetaSync).await?;
    let rb_sync: MetaSyncPayload = serde_json::from_value(rb_sync_env.p)?;
    assert_eq!(rb_sync.node_id, "n_evo_wr");
    assert_eq!(rb_sync.meta_version, 3);
    assert_eq!(
        rb_sync.core_payload.as_ref().map(|c| c.essence.as_str()),
        Some("base_v1")
    );

    // Audit records exist in GET /v1/nodes/n_evo_wr/records?ops=105.
    let (rec_st, rec_body) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/nodes/n_evo_wr/records?ops=105",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(rec_st, 200);
    let records: NodeRecordsResponse = serde_json::from_str(&rec_body)?;
    assert!(
        records
            .records
            .iter()
            .any(|r| r.payload.get("rule").and_then(Value::as_str) == Some("persona_evolve"))
    );
    assert!(
        records
            .records
            .iter()
            .any(|r| r.payload.get("rule").and_then(Value::as_str) == Some("persona_rollback"))
    );
    Ok(())
}

#[tokio::test]
async fn world_rule_collaborative_impression_and_relation_reflect_endpoint_e2e() -> TestResult {
    let space = Space {
        space_id: "sp_wr".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_dev".to_string(), "n_rev".to_string()],
        shared_mem_scope_id: "mem_sp_wr".to_string(),
        stage_hint: None,
        max_turns: 32,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    };
    let hub = spawn_hub_with(
        vec![
            make_node_meta("n_dev", FeatureFlags::RELATION_IMPRESSION, "dev"),
            make_node_meta("n_rev", FeatureFlags::RELATION_IMPRESSION, "rev"),
        ],
        vec![space],
    )
    .await?;

    let mut ws_dev = register_live_node(hub.addr, "n_dev").await?;
    let mut ws_rev = register_live_node(hub.addr, "n_rev").await?;
    let mut ws_client = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    // 1. Client asks n_dev -> n_dev hands off to n_rev -> n_rev completes turn.
    send_ws_envelope(
        &mut ws_client,
        OpCode::ClientInput,
        1,
        &ClientInputPayload {
            space_id: "sp_wr".to_string(),
            target_node_id: Some("n_dev".to_string()),
            input_type: 0,
            content: "ship wal patch".to_string(),
        },
    )
    .await?;
    let _ack = recv_ws_until_op(&mut ws_client, OpCode::Ack).await?;
    let dev_disp_env = recv_ws_until_op(&mut ws_dev, OpCode::TurnDispatch).await?;
    let dev_disp: TurnDispatchPayload = serde_json::from_value(dev_disp_env.p)?;

    send_ws_envelope(
        &mut ws_dev,
        OpCode::ToolExecReq,
        2,
        &ToolExecReqPayload {
            turn_id: dev_disp.turn_id.clone(),
            tool_id: WORLD_TOOL_HANDOFF.to_string(),
            args: json!({
                "target_node_id": "n_rev",
                "space_id": "sp_wr",
                "content": "please verify wal checkpoint"
            }),
        },
    )
    .await?;
    let _tool_res = recv_ws_until_op(&mut ws_dev, OpCode::ToolExecRes).await?;
    let rev_disp_env = recv_ws_until_op(&mut ws_rev, OpCode::TurnDispatch).await?;
    let rev_disp: TurnDispatchPayload = serde_json::from_value(rev_disp_env.p)?;

    send_ws_envelope(
        &mut ws_rev,
        OpCode::TurnDone,
        3,
        &TurnDonePayload {
            turn_id: rev_disp.turn_id,
            status_code: 0,
            output: "verified\nSQLite WAL checkpoint".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
    )
    .await?;
    let _rev_ack = recv_ws_until_op(&mut ws_rev, OpCode::Ack).await?;

    send_ws_envelope(
        &mut ws_dev,
        OpCode::TurnDone,
        4,
        &TurnDonePayload {
            turn_id: dev_disp.turn_id,
            status_code: 0,
            output: "merged wal patch".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
    )
    .await?;
    let _dev_ack = recv_ws_until_op(&mut ws_dev, OpCode::Ack).await?;

    // Verify structured collaboration impression note (not bare "collab") via REST.
    let (rels_st, rels_body) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/nodes/n_rev/relations",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(rels_st, 200);
    let rev_rels: Vec<RelationImpression> = serde_json::from_str(&rels_body)?;
    assert_eq!(rev_rels.len(), 1);
    assert_eq!(rev_rels[0].target_node_id, "n_dev");
    assert_ne!(rev_rels[0].note, "collab");
    assert_eq!(rev_rels[0].note, "sp:sp_wr n:1 ok:0");

    // 2. Trigger World-Rule reflection via POST /v1/nodes/n_rev/relations/reflect (Client token allowed).
    let (ref_st, ref_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/nodes/n_rev/relations/reflect",
        Some(CLIENT_TOKEN),
        Some(&serde_json::to_string(&ReflectRelationBody {
            target_node_id: "n_dev".to_string(),
            space_id: Some("sp_wr".to_string()),
            context_excerpt: Some("clean wal review".to_string()),
        })?),
    )
    .await?;
    assert_eq!(ref_st, 200);
    let ref_res: ReflectRelationResponse = serde_json::from_str(&ref_body)?;
    assert!(ref_res.dispatched);
    assert_eq!(ref_res.relation.source_node_id, "n_rev");
    assert_eq!(ref_res.relation.target_node_id, "n_dev");

    // Live idle n_rev immediately receives the World-Rule reflection op=202 TurnDispatch.
    let reflect_env = recv_ws_until_op(&mut ws_rev, OpCode::TurnDispatch).await?;
    let reflect_disp: TurnDispatchPayload = serde_json::from_value(reflect_env.p)?;
    assert_eq!(reflect_disp.input.from_id, WORLD_RULE_ACTOR_ID);
    let reflect_payload: Value = serde_json::from_str(&reflect_disp.input.content)?;
    assert_eq!(reflect_payload["world_rule"], "relation_reflect");
    assert_eq!(reflect_payload["peer_id"], "n_dev");
    assert_eq!(reflect_payload["space_id"], "sp_wr");

    // Complete reflection turn -> zero infinite loop (affinity unchanged by world_rule completion).
    let affinity_before = hub.state.engine().list_relations("n_rev")?[0].affinity;
    send_ws_envelope(
        &mut ws_rev,
        OpCode::TurnDone,
        5,
        &TurnDonePayload {
            turn_id: reflect_disp.turn_id,
            status_code: 0,
            output: "reflected".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
    )
    .await?;
    let _ref_done_ack = recv_ws_until_op(&mut ws_rev, OpCode::Ack).await?;
    let affinity_after = hub.state.engine().list_relations("n_rev")?[0].affinity;
    assert!((affinity_after - affinity_before).abs() < 1e-6);

    // 3. Disconnect n_dev and trigger reflection on offline node -> dispatched == false, baseline still updated.
    drop(ws_dev);
    hub.state.drop_node_conn("n_dev")?;
    let (off_st, off_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/nodes/n_dev/relations/reflect",
        Some(ADMIN_TOKEN),
        Some(&serde_json::to_string(&ReflectRelationBody {
            target_node_id: "n_rev".to_string(),
            space_id: Some("sp_wr".to_string()),
            context_excerpt: Some("offline sync check".to_string()),
        })?),
    )
    .await?;
    assert_eq!(off_st, 200);
    let off_res: ReflectRelationResponse = serde_json::from_str(&off_body)?;
    assert!(!off_res.dispatched);
    assert!(off_res.relation.note.contains("sp:sp_wr"));

    Ok(())
}

#[tokio::test]
async fn autonomous_self_evolution_reflection_and_peer_perception_work()
-> Result<(), Box<dyn std::error::Error>> {
    let space = Space {
        space_id: "sp_global".to_string(),
        space_type: SpaceType::GlobalPublic,
        gov_policy: GovPolicy::SteppedTurn,
        member_ids: vec!["n_dev".to_string(), "n_rev".to_string()],
        shared_mem_scope_id: "mem_global".to_string(),
        stage_hint: None,
        max_turns: 32,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    };
    let flags_full = FeatureFlags::PERSONA_EVOLUTION
        | FeatureFlags::RELATION_IMPRESSION
        | FeatureFlags::WORLD_PERCEPTION;
    let hub = spawn_hub_with(
        vec![
            make_node_meta("n_dev", flags_full, "initial_dev_essence"),
            make_node_meta("n_rev", flags_full, "initial_rev_essence"),
        ],
        vec![space],
    )
    .await?;

    // 1. Register n_dev first (live & Idle). Then register n_rev -> n_dev automatically perceives peer_online!
    let mut ws_dev = register_live_node(hub.addr, "n_dev").await?;
    let mut ws_rev = register_live_node(hub.addr, "n_rev").await?;

    let perceived_env = recv_ws_until_op(&mut ws_dev, OpCode::TurnDispatch).await?;
    let perceived: TurnDispatchPayload = serde_json::from_value(perceived_env.p)?;
    assert_eq!(perceived.input.from_id, "world_stimulus");
    assert!(perceived.input.content.contains("peer_online"));
    assert!(perceived.input.content.contains("n_rev"));

    // Finish n_dev's stimulus turn so it returns to Idle.
    send_ws_envelope(
        &mut ws_dev,
        OpCode::TurnDone,
        10,
        &TurnDonePayload {
            turn_id: perceived.turn_id,
            status_code: 0,
            output: "welcomed_peer".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
    )
    .await?;
    let _ack_dev = recv_ws_until_op(&mut ws_dev, OpCode::Ack).await?;

    // 2. Trigger brain-driven reflection on n_rev via POST /v1/nodes/n_rev/reflect
    let (ref_st, ref_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/nodes/n_rev/reflect",
        Some(ADMIN_TOKEN),
        Some(r#"{"trigger_reason":"post_task_learning"}"#),
    )
    .await?;
    assert_eq!(ref_st, 200);
    let ref_val: serde_json::Value = serde_json::from_str(&ref_body)?;
    assert_eq!(ref_val["dispatched"], true);

    let reflect_env = recv_ws_until_op(&mut ws_rev, OpCode::TurnDispatch).await?;
    let reflect_disp: TurnDispatchPayload = serde_json::from_value(reflect_env.p)?;
    assert_eq!(reflect_disp.input.from_id, "world_rule");
    assert!(reflect_disp.input.content.contains("self_reflection"));
    assert!(reflect_disp.input.content.contains("khora_evolve_self"));

    // 3. Inside reflection, n_rev evolves its own essence + capability_note via MCP khora_evolve_self!
    let (mcp_st, mcp_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/mcp",
        Some(ADMIN_TOKEN),
        Some(
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "khora_evolve_self",
                    "arguments": {
                        "proposed_essence": "distilled_rev_essence_v2",
                        "capability_note": "specializes in cross-language verification",
                        "rationale": "learned from verification loop"
                    }
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(mcp_st, 200);
    // Admin principal has id "admin", not registered node -> test with n_rev directly via engine tool!
    let _ = mcp_body;
    let (ev_res, _) = hub.state.engine().execute_world_tool(
        "n_rev",
        khora_proto::TokenRole::Node,
        Some("sp_global"),
        khora_core::WORLD_TOOL_EVOLVE_SELF,
        &json!({
            "proposed_essence": "distilled_rev_essence_v2",
            "capability_note": "specializes in cross-language verification",
            "rationale": "learned from verification loop"
        }),
        hub.state.now_ts(),
    )?;
    assert_eq!(ev_res["ok"], true);
    assert_eq!(ev_res["applied"], true);
    let updated_meta = hub
        .state
        .engine()
        .list_nodes()?
        .into_iter()
        .find(|n| n.node_id == "n_rev")
        .ok_or("missing n_rev")?;
    assert_eq!(
        updated_meta.core_payload.essence,
        "distilled_rev_essence_v2"
    );
    assert_eq!(
        updated_meta.capability_note.as_deref(),
        Some("specializes in cross-language verification")
    );

    Ok(())
}

#[tokio::test]
async fn worldview_manifest_and_placement_decouple_engine_from_frontend_skin()
-> Result<(), Box<dyn std::error::Error>> {
    let space = Space {
        space_id: "sp_global".to_string(),
        space_type: SpaceType::GlobalPublic,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_pilot".to_string()],
        shared_mem_scope_id: "mem_global".to_string(),
        stage_hint: None,
        max_turns: 16,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    };
    let hub = spawn_hub_with(
        vec![make_node_meta(
            "n_pilot",
            FeatureFlags::RELATION_IMPRESSION,
            "starship navigator",
        )],
        vec![space],
    )
    .await?;

    // 1. A non-office frontend (Starship Bridge skin) registers its worldview manifest via /v1/ext.
    let (put_st, _) = raw_http_request(
        hub.addr,
        "PUT",
        "/v1/ext/world.manifest/default",
        Some(ADMIN_TOKEN),
        Some(
            &json!({
                "data": {
                    "world_id": "starship-bridge",
                    "zones": [
                        { "id": "bridge", "label": "Command Bridge" },
                        { "id": "engine_bay", "label": "Warp Core Bay" }
                    ],
                    "actions": [
                        { "id": "scan_sector", "aliases": ["scan"] },
                        { "id": "warp_prep" }
                    ]
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(put_st, 200);

    // 2. Agent calls khora.world_observe -> dynamically receives Starship zones & actions (zero office prose!).
    let (obs, _) = hub.state.engine().execute_world_tool(
        "n_pilot",
        khora_proto::TokenRole::Node,
        Some("sp_global"),
        khora_core::WORLD_TOOL_WORLD_OBSERVE,
        &json!({}),
        hub.state.now_ts(),
    )?;
    assert_eq!(obs["world_id"], "starship-bridge");
    assert_eq!(obs["zones"].as_array().map(Vec::len), Some(2));
    assert_eq!(obs["available_actions"].as_array().map(Vec::len), Some(2));

    // 3. Engine enforces registered actions: unregistered office action "coffee" is REJECTED!
    let bad_action = hub.state.engine().execute_world_tool(
        "n_pilot",
        khora_proto::TokenRole::Node,
        Some("sp_global"),
        khora_core::WORLD_TOOL_EXPRESS_ACTION,
        &json!({ "action": "coffee" }),
        hub.state.now_ts(),
    );
    assert_eq!(bad_action.err(), Some(khora_proto::ErrCode::InvalidPayload));

    // 4. Registered alias "scan" resolves to canonical "scan_sector" and moves node in world.placement/default!
    let (ok_act, _) = hub.state.engine().execute_world_tool(
        "n_pilot",
        khora_proto::TokenRole::Node,
        Some("sp_global"),
        khora_core::WORLD_TOOL_EXPRESS_ACTION,
        &json!({ "action": "scan", "zone_id": "bridge", "caption": "Scanning sector 7G" }),
        hub.state.now_ts(),
    )?;
    assert_eq!(ok_act["ok"], true);
    assert_eq!(ok_act["action"], "scan_sector");
    assert_eq!(ok_act["zone_id"], "bridge");

    // 5. Subsequent khora.world_observe reflects my_zone_id == "bridge" from neutral world.placement/default!
    let (obs2, _) = hub.state.engine().execute_world_tool(
        "n_pilot",
        khora_proto::TokenRole::Node,
        Some("sp_global"),
        khora_core::WORLD_TOOL_WORLD_OBSERVE,
        &json!({}),
        hub.state.now_ts(),
    )?;
    assert_eq!(obs2["my_zone_id"], "bridge");

    Ok(())
}

#[tokio::test]
async fn declarative_world_rules_allowed_zones_metric_deltas_and_same_zone_peer_perception_e2e()
-> TestResult {
    let space = Space {
        space_id: "sp_global".to_string(),
        space_type: SpaceType::GlobalPublic,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_a".to_string(), "n_b".to_string(), "n_c".to_string()],
        shared_mem_scope_id: "mem_global".to_string(),
        stage_hint: None,
        max_turns: 32,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    };
    let flags = FeatureFlags::WORLD_PERCEPTION | FeatureFlags::METRIC_INJECTION;
    let mut meta_a = make_node_meta("n_a", flags, "engineer_a");
    meta_a.metrics.insert("energy".to_string(), 0.6);
    meta_a.metrics.insert("stress".to_string(), 0.4);
    meta_a
        .contract
        .allowed_tools
        .push(khora_core::WORLD_TOOL_EXPRESS_ACTION.to_string());

    let mut meta_b = make_node_meta("n_b", flags, "engineer_b");
    meta_b.metrics.insert("energy".to_string(), 0.8);
    let mut meta_c = make_node_meta("n_c", flags, "captain_c");
    meta_c.metrics.insert("energy".to_string(), 0.9);
    meta_c
        .contract
        .allowed_tools
        .push(khora_core::WORLD_TOOL_EXPRESS_ACTION.to_string());

    let hub = spawn_hub_with(vec![meta_a, meta_b, meta_c], vec![space]).await?;
    hub.state
        .tokens()
        .insert_token("tok_n_a_mcp", "n_a", TokenRole::Node)?;

    // 1. Register declarative worldview manifest with allowed_zones + metric_deltas.
    let (mf_st, _) = raw_http_request(
        hub.addr,
        "PUT",
        "/v1/ext/world.manifest/default",
        Some(ADMIN_TOKEN),
        Some(
            &json!({
                "data": {
                    "world_id": "starship-bridge",
                    "zones": [
                        { "id": "bridge", "label": "Command Bridge" },
                        { "id": "engine_bay", "label": "Warp Core Bay" }
                    ],
                    "actions": [
                        {
                            "id": "warp_prep",
                            "allowed_zones": ["engine_bay"],
                            "metric_deltas": { "energy": -0.25, "stress": 0.15 }
                        }
                    ]
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(mf_st, 200);

    // 2. Place n_a & n_b together in engine_bay, and n_c separately in bridge.
    let (pl_st, _) = raw_http_request(
        hub.addr,
        "PUT",
        "/v1/ext/world.placement/default",
        Some(ADMIN_TOKEN),
        Some(
            &json!({
                "data": {
                    "zone_by_node": {
                        "n_a": "engine_bay",
                        "n_b": "engine_bay",
                        "n_c": "bridge"
                    }
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(pl_st, 200);

    // Pause autonomy briefly while registering so peer_online turns don't occupy idle slots.
    let (p_st, _) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/world/guardrails",
        Some(ADMIN_TOKEN),
        Some(r#"{"autonomy_paused":true}"#),
    )
    .await?;
    assert_eq!(p_st, 200);

    let _ws_a = register_live_node(hub.addr, "n_a").await?;
    let mut ws_b = register_live_node(hub.addr, "n_b").await?;
    let mut ws_c = register_live_node(hub.addr, "n_c").await?;
    let mut ws_client = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    // Resume autonomy.
    let (r_st, _) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/world/guardrails",
        Some(ADMIN_TOKEN),
        Some(r#"{"autonomy_paused":false}"#),
    )
    .await?;
    assert_eq!(r_st, 200);

    // 3. n_c in bridge attempting warp_prep (allowed_zones=["engine_bay"]) MUST fail with InvalidPayload.
    let disallowed = hub.state.engine().execute_world_tool(
        "n_c",
        TokenRole::Node,
        Some("sp_global"),
        khora_core::WORLD_TOOL_EXPRESS_ACTION,
        &json!({ "action": "warp_prep" }),
        hub.state.now_ts(),
    );
    assert_eq!(disallowed.err(), Some(khora_proto::ErrCode::InvalidPayload));

    // 4. n_a in engine_bay calls MCP khora_express_action(warp_prep) ->
    //    applies declarative metric_deltas, broadcasts op=405 MetricDelta, AND notifies same-zone peer n_b!
    let (mcp_st, mcp_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/mcp",
        Some("tok_n_a_mcp"),
        Some(
            &json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "khora_express_action",
                    "arguments": {
                        "action": "warp_prep",
                        "caption": "Aligning dilithium matrix"
                    }
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(mcp_st, 200);
    let mcp_json: Value = serde_json::from_str(&mcp_body)?;
    let tool_text = mcp_json["result"]["content"][0]["text"]
        .as_str()
        .ok_or("missing_mcp_text")?;
    let tool_out: Value = serde_json::from_str(tool_text)?;
    assert_eq!(tool_out["ok"], true);
    assert_eq!(tool_out["effective_zone_id"], "engine_bay");
    let energy_next = tool_out["applied_metrics"]["energy"]["next"]
        .as_f64()
        .ok_or("missing_energy_next")?;
    let stress_next = tool_out["applied_metrics"]["stress"]["next"]
        .as_f64()
        .ok_or("missing_stress_next")?;
    assert!((energy_next - 0.35).abs() < 1e-3);
    assert!((stress_next - 0.55).abs() < 1e-3);

    // Client receives op=405 MetricDeltaBroadcast.
    let metric_env = recv_ws_until_op(&mut ws_client, OpCode::MetricDeltaBroadcast).await?;
    assert_eq!(metric_env.p["node_id"], "n_a");

    // Same-zone peer n_b receives PeerActionNearby TurnDispatch from world_stimulus!
    let b_env = recv_ws_until_op(&mut ws_b, OpCode::TurnDispatch).await?;
    let b_disp: TurnDispatchPayload = serde_json::from_value(b_env.p)?;
    assert_eq!(b_disp.input.from_id, khora_core::WORLD_STIMULUS_ACTOR_ID);
    assert!(b_disp.input.content.contains("peer_action_nearby"));
    assert!(b_disp.input.content.contains("warp_prep"));
    assert!(b_disp.input.content.contains("engine_bay"));

    // Different-zone peer n_c MUST NOT receive a TurnDispatch.
    let c_recv = timeout(Duration::from_millis(250), ws_c.next()).await;
    assert!(
        c_recv.is_err(),
        "peer in another zone should not receive same-zone action stimulus"
    );

    Ok(())
}

#[tokio::test]
async fn guardrails_kill_switch_daily_token_budget_and_goal_completion_reflection_e2e() -> TestResult
{
    let space = Space {
        space_id: "sp_global".to_string(),
        space_type: SpaceType::GlobalPublic,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_worker".to_string(), "n_peer".to_string()],
        shared_mem_scope_id: "mem_global".to_string(),
        stage_hint: None,
        max_turns: 32,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    };
    let flags = FeatureFlags::WORLD_PERCEPTION | FeatureFlags::PERSONA_EVOLUTION;
    let mut worker = make_node_meta("n_worker", flags, "initial_worker_essence");
    worker.contract.token_budget_daily = 1_000;
    let peer = make_node_meta("n_peer", flags, "initial_peer_essence");

    let hub = spawn_hub_with(vec![worker, peer], vec![space]).await?;

    // 1. Default guardrails state: autonomy_paused == false.
    let (g0_st, g0_body) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/world/guardrails",
        Some(CLIENT_TOKEN),
        None,
    )
    .await?;
    assert_eq!(g0_st, 200);
    let g0: Value = serde_json::from_str(&g0_body)?;
    assert_eq!(g0["autonomy_paused"], false);

    // 2. Enable Kill-Switch -> blocks autonomous peer_online perception & persists to world.guardrails/default.
    let (p_st, p_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/world/guardrails",
        Some(ADMIN_TOKEN),
        Some(r#"{"autonomy_paused":true}"#),
    )
    .await?;
    assert_eq!(p_st, 200);
    let p_json: Value = serde_json::from_str(&p_body)?;
    assert_eq!(p_json["autonomy_paused"], true);
    let persisted = hub
        .state
        .engine()
        .get_ext_doc(khora_core::WORLD_GUARDRAILS_EXT_NS, "default")?;
    assert_eq!(persisted.data["autonomy_paused"], true);

    let mut ws_worker = register_live_node(hub.addr, "n_worker").await?;
    let _ws_peer = register_live_node(hub.addr, "n_peer").await?;
    let suppressed = timeout(Duration::from_millis(250), ws_worker.next()).await;
    assert!(
        suppressed.is_err(),
        "peer_online perception must be suppressed while autonomy_paused == true"
    );

    // Resume autonomy.
    let (r_st, _) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/world/guardrails",
        Some(ADMIN_TOKEN),
        Some(r#"{"autonomy_paused":false}"#),
    )
    .await?;
    assert_eq!(r_st, 200);

    // 3. Goal completion automatically dispatches self_reflection (trigger_reason == "goal_completed")!
    let now = hub.state.now_ts();
    let goal = hub.state.engine().create_goal(
        "admin",
        khora_proto::CreateGoalBody {
            goal_id: None,
            space_id: "sp_global".to_string(),
            objective: "Ship declarative world rules".to_string(),
            acceptance_criteria: Some("All E2E tests pass".to_string()),
            max_retries: Some(1),
        },
        now,
    )?;
    let (subtask, add_sweep) = hub.state.engine().add_subtask(
        &goal.goal_id,
        khora_proto::CreateSubtaskBody {
            subtask_id: None,
            owner_node_id: Some("n_worker".to_string()),
            verifier_node_id: None,
            content: "Run verification suite".to_string(),
            depends_on: Vec::new(),
            required_caps: Vec::new(),
            resource_locks: Vec::new(),
            reasoning_effort: None,
            max_retries: Some(1),
        },
        now,
    )?;
    // Complete the dispatched subtask turn first so n_worker returns to Idle with 400 tokens spent.
    assert_eq!(add_sweep.dispatches.len(), 1);
    let _ = hub.state.engine().handle_turn_done_with_flows(
        "n_worker",
        TurnDonePayload {
            turn_id: add_sweep.dispatches[0].payload.turn_id.clone(),
            status_code: 0,
            output: "subtask executed cleanly".to_string(),
            usage: UsageStats {
                in_tokens: 250,
                cached_in_tokens: 0,
                out_tokens: 150,
                latency_ms: 120,
            },
            phases: Vec::new(),
        },
        now + 1,
    )?;
    // Now mark the subtask Done -> Goal completes -> sweep_goal_boards emits goal_completed self_reflection!
    let (_, done_dispatches) = hub.state.engine().complete_subtask(
        "n_worker",
        &subtask.subtask_id,
        true,
        "all tests green".to_string(),
        now + 2,
    )?;
    assert!(
        done_dispatches.iter().any(|d| {
            d.target_node_id == "n_worker"
                && d.payload.input.from_id == WORLD_RULE_ACTOR_ID
                && d.payload.input.content.contains("self_reflection")
                && d.payload.input.content.contains("goal_completed")
        }),
        "expected automatic goal_completed self_reflection dispatch for n_worker"
    );

    // 4. Exhaust n_worker's daily token budget (1000 tokens total) and verify circuit breaker blocks autonomy!
    let reflect_turn_id = done_dispatches
        .iter()
        .find(|d| d.target_node_id == "n_worker")
        .map(|d| d.payload.turn_id.clone())
        .ok_or("missing_reflect_turn")?;
    let _ = hub.state.engine().handle_turn_done_with_flows(
        "n_worker",
        TurnDonePayload {
            turn_id: reflect_turn_id,
            status_code: 0,
            output: "reflected".to_string(),
            usage: UsageStats {
                in_tokens: 400,
                cached_in_tokens: 0,
                out_tokens: 300,
                latency_ms: 150,
            },
            phases: Vec::new(),
        },
        now + 3,
    )?;

    let (g1_st, g1_body) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/world/guardrails",
        Some(CLIENT_TOKEN),
        None,
    )
    .await?;
    assert_eq!(g1_st, 200);
    let g1: Value = serde_json::from_str(&g1_body)?;
    let worker_row = g1["nodes"]
        .as_array()
        .and_then(|arr| arr.iter().find(|n| n["node_id"] == "n_worker"))
        .ok_or("missing_worker_guardrail_row")?;
    assert_eq!(worker_row["daily_spent_tokens"], 1100);
    assert_eq!(worker_row["budget_exhausted"], true);

    // Subsequent autonomous reflection (even after cooldown) is blocked by daily token budget!
    let (_recorded, blocked_dispatch) = hub.state.engine().trigger_self_reflection(
        "n_worker",
        "post_budget_check",
        None,
        None,
        false,
        now + 500,
    )?;
    assert!(
        blocked_dispatch.is_none(),
        "autonomous reflection must be blocked once daily token budget is exhausted"
    );

    Ok(())
}

#[tokio::test]
async fn declarative_world_objects_interact_and_environment_mediated_peer_perception_e2e()
-> TestResult {
    let space = Space {
        space_id: "sp_global".to_string(),
        space_type: SpaceType::GlobalPublic,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_a".to_string(), "n_b".to_string(), "n_c".to_string()],
        shared_mem_scope_id: "mem_global".to_string(),
        stage_hint: None,
        max_turns: 32,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    };
    let flags = FeatureFlags::WORLD_PERCEPTION | FeatureFlags::METRIC_INJECTION;
    let mut meta_a = make_node_meta("n_a", flags, "architect_a");
    meta_a.metrics.insert("energy".to_string(), 0.7);
    let mut meta_b = make_node_meta("n_b", flags, "reviewer_b");
    meta_b.metrics.insert("energy".to_string(), 0.8);
    let mut meta_c = make_node_meta("n_c", flags, "operator_c");
    meta_c.metrics.insert("energy".to_string(), 0.6);

    let hub = spawn_hub_with(vec![meta_a, meta_b, meta_c], vec![space]).await?;
    hub.state
        .tokens()
        .insert_token("tok_obj_a", "n_a", TokenRole::Node)?;
    hub.state
        .tokens()
        .insert_token("tok_obj_c", "n_c", TokenRole::Node)?;

    // 1. Register neutral declarative world.objects/default & world.placement/default.
    let (obj_st, _) = raw_http_request(
        hub.addr,
        "PUT",
        "/v1/ext/world.objects/default",
        Some(ADMIN_TOKEN),
        Some(
            &json!({
                "data": {
                    "world_id": "khora-studio-building",
                    "objects": [
                        {
                            "id": "shared_whiteboard",
                            "label": "Shared Whiteboard",
                            "zone_id": "lab_1",
                            "mutable": true,
                            "state": { "topic": "init", "notes": 0 },
                            "interactions": [
                                { "id": "write", "state_deltas": { "notes": 1 } }
                            ]
                        },
                        {
                            "id": "coffee_machine",
                            "label": "Espresso Machine",
                            "zone_id": "lounge",
                            "mutable": false,
                            "state": { "beans": 90, "cups_served": 0 },
                            "interactions": [
                                {
                                    "id": "brew",
                                    "allowed_zones": ["lounge"],
                                    "state_deltas": { "beans": -5, "cups_served": 1 },
                                    "metric_deltas": { "energy": 0.2 }
                                }
                            ]
                        }
                    ]
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(obj_st, 200);

    let (pl_st, _) = raw_http_request(
        hub.addr,
        "PUT",
        "/v1/ext/world.placement/default",
        Some(ADMIN_TOKEN),
        Some(
            &json!({
                "data": {
                    "zone_by_node": { "n_a": "lab_1", "n_b": "lab_1", "n_c": "lounge" }
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(pl_st, 200);

    // Pause during registration so peer_online turns don't occupy idle slots.
    let _ = raw_http_request(
        hub.addr,
        "POST",
        "/v1/world/guardrails",
        Some(ADMIN_TOKEN),
        Some(r#"{"autonomy_paused":true}"#),
    )
    .await?;
    let _ws_a = register_live_node(hub.addr, "n_a").await?;
    let mut ws_b = register_live_node(hub.addr, "n_b").await?;
    let _ws_c = register_live_node(hub.addr, "n_c").await?;
    let _ = raw_http_request(
        hub.addr,
        "POST",
        "/v1/world/guardrails",
        Some(ADMIN_TOKEN),
        Some(r#"{"autonomy_paused":false}"#),
    )
    .await?;

    // 2. khora.world_observe dynamically exposes world_objects.
    let (obs, _) = hub.state.engine().execute_world_tool(
        "n_a",
        TokenRole::Node,
        Some("sp_global"),
        khora_core::WORLD_TOOL_WORLD_OBSERVE,
        &json!({}),
        hub.state.now_ts(),
    )?;
    assert_eq!(obs["world_objects"].as_array().map(Vec::len), Some(2));

    // 3. n_a in lab_1 attempting coffee_machine.brew (allowed_zones=["lounge"]) is rejected.
    let denied = hub.state.engine().execute_world_tool(
        "n_a",
        TokenRole::Node,
        Some("sp_global"),
        khora_core::WORLD_TOOL_WORLD_INTERACT,
        &json!({ "object_id": "coffee_machine", "interaction": "brew" }),
        hub.state.now_ts(),
    );
    assert_eq!(denied.err(), Some(khora_proto::ErrCode::InvalidPayload));

    // 4. n_a writes to shared_whiteboard via MCP -> mutates state AND wakes same-zone peer n_b!
    let (wb_st, wb_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/mcp",
        Some("tok_obj_a"),
        Some(
            &json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {
                    "name": "khora_world_interact",
                    "arguments": {
                        "object_id": "shared_whiteboard",
                        "interaction": "write",
                        "state_patch": { "topic": "WAL Audit" },
                        "note": "Posted architecture checklist"
                    }
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(wb_st, 200);
    let wb_json: Value = serde_json::from_str(&wb_body)?;
    let wb_out: Value = serde_json::from_str(
        wb_json["result"]["content"][0]["text"]
            .as_str()
            .ok_or("missing_wb_text")?,
    )?;
    assert_eq!(wb_out["ok"], true);
    assert_eq!(wb_out["state"]["topic"], "WAL Audit");
    assert_eq!(wb_out["state"]["notes"], 1.0);

    // Same-zone peer n_b automatically perceives world_object_changed!
    let b_env = recv_ws_until_op(&mut ws_b, OpCode::TurnDispatch).await?;
    let b_disp: TurnDispatchPayload = serde_json::from_value(b_env.p)?;
    assert_eq!(b_disp.input.from_id, khora_core::WORLD_STIMULUS_ACTOR_ID);
    assert!(b_disp.input.content.contains("world_object_changed"));
    assert!(b_disp.input.content.contains("shared_whiteboard"));

    // 5. n_c in lounge brews coffee -> decrements beans (90 -> 85), increments cups_served, boosts energy (0.6 -> 0.8).
    let (cf_st, cf_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/mcp",
        Some("tok_obj_c"),
        Some(
            &json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "tools/call",
                "params": {
                    "name": "khora_world_interact",
                    "arguments": {
                        "object_id": "coffee_machine",
                        "interaction": "brew"
                    }
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(cf_st, 200);
    let cf_json: Value = serde_json::from_str(&cf_body)?;
    let cf_out: Value = serde_json::from_str(
        cf_json["result"]["content"][0]["text"]
            .as_str()
            .ok_or("missing_cf_text")?,
    )?;
    assert_eq!(cf_out["state"]["beans"], 85.0);
    assert_eq!(cf_out["state"]["cups_served"], 1.0);
    let e_next = cf_out["applied_metrics"]["energy"]["next"]
        .as_f64()
        .ok_or("missing_energy_next")?;
    assert!((e_next - 0.8).abs() < 1e-3);

    Ok(())
}

#[tokio::test]
async fn procedural_skill_publish_search_automatic_recall_and_declarative_turn_metric_drain_e2e()
-> TestResult {
    let space = Space {
        space_id: "sp_global".to_string(),
        space_type: SpaceType::GlobalPublic,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_author".to_string(), "n_learner".to_string()],
        shared_mem_scope_id: "mem_global".to_string(),
        stage_hint: None,
        max_turns: 32,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    };
    let flags = FeatureFlags::METRIC_INJECTION | FeatureFlags::PERSONA_EVOLUTION;
    let meta_author = make_node_meta("n_author", flags, "senior_rust_dev");
    let mut meta_learner = make_node_meta("n_learner", flags, "junior_dev");
    meta_learner.metrics.insert("energy".to_string(), 0.7);
    meta_learner.metric_rules.push(khora_proto::MetricRule {
        metric_id: "energy".to_string(),
        op: khora_proto::MetricOp::Lt,
        threshold: 0.45,
        ephemeral_hint: "Energy low: consider resting or brewing coffee.".to_string(),
    });

    let hub = spawn_hub_with(vec![meta_author, meta_learner], vec![space]).await?;
    hub.state
        .tokens()
        .insert_token("tok_author", "n_author", TokenRole::Node)?;
    hub.state
        .tokens()
        .insert_token("tok_learner", "n_learner", TokenRole::Node)?;

    // Register declarative turn_metric_deltas in world.manifest/default.
    let (mf_st, _) = raw_http_request(
        hub.addr,
        "PUT",
        "/v1/ext/world.manifest/default",
        Some(ADMIN_TOKEN),
        Some(
            &json!({
                "data": {
                    "world_id": "khora-studio-building",
                    "turn_metric_deltas": { "energy": -0.35 },
                    "zones": [{ "id": "lab_1", "label": "Lab" }],
                    "actions": [{ "id": "coffee", "metric_deltas": { "energy": 0.25 } }]
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(mf_st, 200);

    let _ws_author = register_live_node(hub.addr, "n_author").await?;
    let mut ws_learner = register_live_node(hub.addr, "n_learner").await?;

    // 1. n_author publishes a structured reusable Playbook via MCP khora_skill_publish.
    let (pub_st, pub_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/mcp",
        Some("tok_author"),
        Some(
            &json!({
                "jsonrpc": "2.0",
                "id": 21,
                "method": "tools/call",
                "params": {
                    "name": "khora_skill_publish",
                    "arguments": {
                        "title": "WAL Recovery Verification",
                        "trigger_when": "verifying sqlite wal recovery checkpoints",
                        "steps": ["Inspect WAL mode", "Run checkpoint", "Verify row integrity"],
                        "pitfalls": ["Never delete -wal file while open"],
                        "verify_check": "All persisted records reload cleanly",
                        "scope": "global",
                        "tags": ["sqlite", "wal", "recovery"]
                    }
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(pub_st, 200);
    let pub_json: Value = serde_json::from_str(&pub_body)?;
    let pub_out: Value = serde_json::from_str(
        pub_json["result"]["content"][0]["text"]
            .as_str()
            .ok_or("missing_pub_text")?,
    )?;
    assert_eq!(pub_out["ok"], true);
    let skill_id = pub_out["skill_id"]
        .as_str()
        .ok_or("missing_skill_id")?
        .to_string();

    // 2. Peer n_learner searches and retrieves the full Playbook via MCP khora_skill_search.
    let (srch_st, srch_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/mcp",
        Some("tok_learner"),
        Some(
            &json!({
                "jsonrpc": "2.0",
                "id": 22,
                "method": "tools/call",
                "params": {
                    "name": "khora_skill_search",
                    "arguments": { "query": "sqlite wal" }
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(srch_st, 200);
    let srch_json: Value = serde_json::from_str(&srch_body)?;
    let srch_out: Value = serde_json::from_str(
        srch_json["result"]["content"][0]["text"]
            .as_str()
            .ok_or("missing_srch_text")?,
    )?;
    assert_eq!(srch_out["count"], 1);
    assert_eq!(srch_out["skills"][0]["skill_id"], skill_id);

    // 3. Submit a matching turn to n_learner -> Playbook is AUTOMATICALLY injected in recalled_cards!
    let mut ws_client = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    send_ws_envelope(
        &mut ws_client,
        OpCode::ClientInput,
        1,
        &ClientInputPayload {
            space_id: "sp_global".to_string(),
            target_node_id: Some("n_learner".to_string()),
            input_type: 0,
            content: "Please check sqlite wal recovery integrity".to_string(),
        },
    )
    .await?;
    let _ack = recv_ws_until_op(&mut ws_client, OpCode::Ack).await?;
    let d1_env = recv_ws_until_op(&mut ws_learner, OpCode::TurnDispatch).await?;
    let d1: TurnDispatchPayload = serde_json::from_value(d1_env.p)?;
    assert!(
        d1.recalled_cards.iter().any(|c| {
            c.summary.contains("[Skill Index:") && c.summary.contains("WAL Recovery Verification")
        }),
        "expected published Playbook index to be auto-recalled into TurnDispatchPayload.recalled_cards"
    );
    assert!(d1.ephemeral_hints.is_empty());

    // 4. Complete turn -> declarative turn_metric_deltas drains energy (0.7 -> 0.35 < 0.45)!
    send_ws_envelope(
        &mut ws_learner,
        OpCode::TurnDone,
        2,
        &TurnDonePayload {
            turn_id: d1.turn_id,
            status_code: 0,
            output: "verified wal recovery using playbook".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
    )
    .await?;
    let _done_ack = recv_ws_until_op(&mut ws_learner, OpCode::Ack).await?;

    // 5. Next turn automatically carries the triggered low-energy ephemeral_hint!
    send_ws_envelope(
        &mut ws_client,
        OpCode::ClientInput,
        3,
        &ClientInputPayload {
            space_id: "sp_global".to_string(),
            target_node_id: Some("n_learner".to_string()),
            input_type: 0,
            content: "Ready for next task?".to_string(),
        },
    )
    .await?;
    let _ack2 = recv_ws_until_op(&mut ws_client, OpCode::Ack).await?;
    let d2_env = recv_ws_until_op(&mut ws_learner, OpCode::TurnDispatch).await?;
    let d2: TurnDispatchPayload = serde_json::from_value(d2_env.p)?;
    assert!(
        d2.ephemeral_hints.iter().any(|h| h.contains("Energy low")),
        "expected low-energy ephemeral_hint after declarative turn_metric_deltas drain"
    );

    Ok(())
}

#[tokio::test]
async fn sleep_preserves_brain_driven_essence_and_http_world_object_interact_wakes_peer_e2e()
-> TestResult {
    let space = Space {
        space_id: "sp_global".to_string(),
        space_type: SpaceType::GlobalPublic,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_auto".to_string()],
        shared_mem_scope_id: "mem_global".to_string(),
        stage_hint: None,
        max_turns: 32,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    };
    let flags = FeatureFlags::SLEEP_CONSOLIDATION
        | FeatureFlags::PERSONA_EVOLUTION
        | FeatureFlags::WORLD_PERCEPTION;
    let clean_essence = "Clean LLM-crafted engineer persona";
    let hub = spawn_hub_with(
        vec![make_node_meta("n_auto", flags, clean_essence)],
        vec![space],
    )
    .await?;

    // Seed mutable whiteboard + placement
    let (obj_st, _) = raw_http_request(
        hub.addr,
        "PUT",
        "/v1/ext/world.objects/default",
        Some(ADMIN_TOKEN),
        Some(
            &json!({
                "data": {
                    "world_id": "khora-studio-building",
                    "objects": [
                        {
                            "id": "shared_whiteboard",
                            "label": "Shared Whiteboard",
                            "zone_id": "room_office",
                            "mutable": true,
                            "state": { "topic": "init", "note": "stale placeholder" },
                            "interactions": [{ "id": "write", "label": "Write" }]
                        }
                    ]
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(obj_st, 200);

    let _ = raw_http_request(
        hub.addr,
        "PUT",
        "/v1/ext/world.placement/default",
        Some(ADMIN_TOKEN),
        Some(r#"{"data":{"zone_by_node":{"n_auto":"room_office"}}}"#),
    )
    .await?;

    let mut ws_auto = register_live_node(hub.addr, "n_auto").await?;

    // 1. Run a turn so event_log has events, then run sleep consolidation -> clean_essence MUST NOT be mechanically overwritten!
    let now = hub.state.now_ts();
    let d = hub.state.engine().submit_client_input(
        "client_1",
        ClientInputPayload {
            space_id: "sp_global".to_string(),
            target_node_id: Some("n_auto".to_string()),
            input_type: 0,
            content: "hello from human".to_string(),
        },
        now,
    )?;
    let _ = hub.state.engine().handle_turn_done_with_flows(
        "n_auto",
        TurnDonePayload {
            turn_id: d.payload.turn_id,
            status_code: 0,
            output: "replied cleanly".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
        now + 1,
    )?;
    let _ = hub
        .state
        .engine()
        .run_sleep_consolidation("n_auto", now + 2)?;
    let after_sleep = hub
        .state
        .engine()
        .list_nodes()?
        .into_iter()
        .find(|n| n.node_id == "n_auto")
        .ok_or("missing_n_auto")?;
    assert_eq!(
        after_sleep.core_payload.essence, clean_essence,
        "WORLD_PERCEPTION node must not have its clean persona overwritten by mechanical sleep consolidation"
    );

    // Drain any previous WS TurnDispatch from submit_client_input above? Wait: submit_client_input didn't push over WS, only engine.
    // 2. Human calls POST /v1/world/objects/shared_whiteboard/interact -> syncs BOTH last_note & state.note AND wakes n_auto!
    let (int_st, int_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/world/objects/shared_whiteboard/interact",
        Some(CLIENT_TOKEN),
        Some(
            &json!({
                "interaction": "write",
                "state_patch": { "topic": "Next Sprint" },
                "note": "Human posted sprint notes",
                "actor_name": "Researcher"
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(int_st, 200);
    let int_json: Value = serde_json::from_str(&int_body)?;
    assert_eq!(int_json["ok"], true);
    assert_eq!(int_json["state"]["topic"], "Next Sprint");
    assert_eq!(
        int_json["state"]["note"], "Human posted sprint notes",
        "mutable object state.note should automatically sync with note parameter"
    );

    let wake_env = recv_ws_until_op(&mut ws_auto, OpCode::TurnDispatch).await?;
    let wake_disp: TurnDispatchPayload = serde_json::from_value(wake_env.p)?;
    assert_eq!(wake_disp.input.from_id, khora_core::WORLD_STIMULUS_ACTOR_ID);
    assert!(wake_disp.input.content.contains("world_object_changed"));
    assert!(wake_disp.input.content.contains("Researcher"));

    Ok(())
}

#[tokio::test]
async fn playbook_empirical_win_rate_selection_local_consumption_cost_and_world_digest_e2e()
-> TestResult {
    let space = Space {
        space_id: "sp_global".to_string(),
        space_type: SpaceType::GlobalPublic,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_dev".to_string()],
        shared_mem_scope_id: "mem_global".to_string(),
        stage_hint: None,
        max_turns: 32,
        token_budget_cap: 100_000,
        on_close_archive_mode: 0,
    };
    let flags = FeatureFlags::METRIC_INJECTION | FeatureFlags::PERSONA_EVOLUTION;
    let hub = spawn_hub_with(
        vec![make_node_meta("n_dev", flags, "systems_engineer")],
        vec![space],
    )
    .await?;
    hub.state
        .tokens()
        .insert_token("tok_dev_p1", "n_dev", TokenRole::Node)?;

    // Configure per-node pricing ($1/1M in, $0.25/1M cached, $2/1M out).
    hub.state.engine().set_node_pricing(
        "n_dev",
        khora_proto::NodePricing {
            base_in_micros_per_1m: 1_000_000,
            base_cached_in_micros_per_1m: 250_000,
            base_out_micros_per_1m: 2_000_000,
            windows: Vec::new(),
        },
        hub.state.now_ts(),
    )?;

    let mut ws_dev = register_live_node(hub.addr, "n_dev").await?;
    let mut ws_client = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    // 1. Publish a Playbook via MCP.
    let (pub_st, pub_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/mcp",
        Some("tok_dev_p1"),
        Some(
            &json!({
                "jsonrpc": "2.0",
                "id": 31,
                "method": "tools/call",
                "params": {
                    "name": "khora_skill_publish",
                    "arguments": {
                        "skill_id": "sk_deploy_cache",
                        "title": "BuildKit Cache Deploy",
                        "trigger_when": "deploying docker buildkit cache",
                        "steps": ["Enable BuildKit", "Verify healthcheck"],
                        "scope": "global",
                        "tags": ["deploy", "buildkit", "cache"]
                    }
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(pub_st, 200);
    let _ = pub_body;

    // 2. Execute 2 matching turns that auto-recall sk_deploy_cache and succeed with real usage.
    for round in 1..=2u64 {
        send_ws_envelope(
            &mut ws_client,
            OpCode::ClientInput,
            round * 10,
            &ClientInputPayload {
                space_id: "sp_global".to_string(),
                target_node_id: Some("n_dev".to_string()),
                input_type: 0,
                content: "Please run deploy buildkit cache check".to_string(),
            },
        )
        .await?;
        let _ack = recv_ws_until_op(&mut ws_client, OpCode::Ack).await?;
        let d_env = recv_ws_until_op(&mut ws_dev, OpCode::TurnDispatch).await?;
        let disp: TurnDispatchPayload = serde_json::from_value(d_env.p)?;
        assert!(disp.recalled_cards.iter().any(|c| {
            c.summary.contains("[Skill Index: sk_deploy_cache]")
                && c.summary.contains("BuildKit Cache Deploy")
        }));

        send_ws_envelope(
            &mut ws_dev,
            OpCode::TurnDone,
            round * 10 + 1,
            &TurnDonePayload {
                turn_id: disp.turn_id,
                status_code: 0,
                output: format!("deploy check #{round} passed"),
                usage: UsageStats {
                    in_tokens: 2_000,
                    cached_in_tokens: 1_000,
                    out_tokens: 500,
                    latency_ms: 800,
                },
                phases: Vec::new(),
            },
        )
        .await?;
        let _done_ack = recv_ws_until_op(&mut ws_dev, OpCode::Ack).await?;
    }

    // 3. Verify Playbook automatically promoted to status == "verified" with win_rate == 1.0!
    let skill_doc = hub
        .state
        .engine()
        .get_ext_doc(khora_core::WORLD_SKILLS_EXT_NS, "sk_deploy_cache")?;
    assert_eq!(skill_doc.data["recalled_count"], 2);
    assert_eq!(skill_doc.data["success_count"], 2);
    assert_eq!(skill_doc.data["win_rate"], 1.0);
    assert_eq!(skill_doc.data["status"], "verified");

    // 4. Verify GET /v1/world/guardrails reports full local consumption breakdown + USD cost.
    let (g_st, g_body) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/world/guardrails",
        Some(CLIENT_TOKEN),
        None,
    )
    .await?;
    assert_eq!(g_st, 200);
    let g: Value = serde_json::from_str(&g_body)?;
    assert_eq!(g["total_in_tokens"], 4_000);
    assert_eq!(g["total_cached_tokens"], 2_000);
    assert_eq!(g["total_out_tokens"], 1_000);
    assert_eq!(g["total_turns"], 2);
    assert!(g["total_cost_usd"].as_f64().unwrap_or(0.0) > 0.0);

    // 5. Verify GET /v1/world/digest?hours=24 aggregates verified skills + local consumption cleanly.
    let (dg_st, dg_body) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/world/digest?hours=24",
        Some(CLIENT_TOKEN),
        None,
    )
    .await?;
    assert_eq!(dg_st, 200);
    let dg: Value = serde_json::from_str(&dg_body)?;
    assert_eq!(dg["skills"]["verified"], 1);
    assert_eq!(dg["consumption"]["total_spent_tokens"], 5_000);
    assert_eq!(dg["consumption"]["total_cached_tokens"], 2_000);
    assert_eq!(dg["consumption"]["total_turns"], 2);
    assert!(dg["consumption"]["total_cost_usd"].as_f64().unwrap_or(0.0) > 0.0);

    Ok(())
}

#[tokio::test]
async fn phase2_world_laws_tick_drift_threshold_alert_and_self_organizing_subtask_assignment_e2e()
-> TestResult {
    let space = Space {
        space_id: "sp_global".to_string(),
        space_type: SpaceType::GlobalPublic,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_eng".to_string(), "n_ui".to_string()],
        shared_mem_scope_id: "mem_global".to_string(),
        stage_hint: None,
        max_turns: 32,
        token_budget_cap: 100_000,
        on_close_archive_mode: 0,
    };
    let flags = FeatureFlags::WORLD_PERCEPTION | FeatureFlags::METRIC_INJECTION;
    let mut eng = make_node_meta("n_eng", flags, "rust systems warp core specialist");
    eng.capability_note = Some("expert in rust warp core diagnostics".to_string());
    let mut ui = make_node_meta("n_ui", flags, "frontend design reviewer");
    ui.capability_note = Some("expert in visual layout and review".to_string());

    let hub = spawn_hub_with(vec![eng, ui], vec![space]).await?;

    // Register starship manifest with declarative world_law + warp_core object + placement.
    let _ = raw_http_request(
        hub.addr,
        "PUT",
        "/v1/ext/world.manifest/default",
        Some(ADMIN_TOKEN),
        Some(
            &json!({
                "data": {
                    "world_id": "starship-bridge",
                    "world_laws": [
                        {
                            "id": "warp_heat",
                            "label": "Warp Core Heat Drift",
                            "interval_sec": 60,
                            "target_object_id": "warp_core",
                            "state_deltas": { "temp": 10 },
                            "state_min": 20,
                            "state_max": 100,
                            "alert_when": { "field": "temp", "op": "gt", "threshold": 80 },
                            "alert_message": "Warp core overheating!"
                        }
                    ],
                    "zones": [{ "id": "engine_bay", "label": "Engine Bay" }],
                    "actions": [{ "id": "standby" }]
                }
            })
            .to_string(),
        ),
    )
    .await?;
    let _ = raw_http_request(
        hub.addr,
        "PUT",
        "/v1/ext/world.objects/default",
        Some(ADMIN_TOKEN),
        Some(
            &json!({
                "data": {
                    "objects": [
                        {
                            "id": "warp_core",
                            "label": "Warp Core",
                            "zone_id": "engine_bay",
                            "state": { "temp": 75 }
                        }
                    ]
                }
            })
            .to_string(),
        ),
    )
    .await?;
    let _ = raw_http_request(
        hub.addr,
        "PUT",
        "/v1/ext/world.placement/default",
        Some(ADMIN_TOKEN),
        Some(r#"{"data":{"zone_by_node":{"n_eng":"engine_bay","n_ui":"bridge"}}}"#),
    )
    .await?;

    // Pause briefly while registering both nodes so peer_online doesn't occupy idle slots.
    let _ = raw_http_request(
        hub.addr,
        "POST",
        "/v1/world/guardrails",
        Some(ADMIN_TOKEN),
        Some(r#"{"autonomy_paused":true}"#),
    )
    .await?;
    let mut ws_eng = register_live_node(hub.addr, "n_eng").await?;
    let _ws_ui = register_live_node(hub.addr, "n_ui").await?;
    let _ = raw_http_request(
        hub.addr,
        "POST",
        "/v1/world/guardrails",
        Some(ADMIN_TOKEN),
        Some(r#"{"autonomy_paused":false}"#),
    )
    .await?;

    // 1. Trigger World Laws tick via POST /v1/world/laws/tick -> warp_core.temp 75 -> 85 (> 80) -> wakes n_eng!
    let (tick_st, tick_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/world/laws/tick",
        Some(ADMIN_TOKEN),
        Some(r#"{"force":true}"#),
    )
    .await?;
    assert_eq!(tick_st, 200);
    let tick_json: Value = serde_json::from_str(&tick_body)?;
    assert_eq!(tick_json["applied_laws"][0]["state"]["temp"], 85.0);
    assert_eq!(tick_json["alerts_dispatched"], 1);

    let alert_env = recv_ws_until_op(&mut ws_eng, OpCode::TurnDispatch).await?;
    let alert_disp: TurnDispatchPayload = serde_json::from_value(alert_env.p)?;
    assert!(alert_disp.input.content.contains("world_law_alert"));
    assert!(alert_disp.input.content.contains("warp_core"));

    // Finish n_eng's alert turn so both nodes are Idle for self-organizing Goal assignment!
    send_ws_envelope(
        &mut ws_eng,
        OpCode::TurnDone,
        10,
        &TurnDonePayload {
            turn_id: alert_disp.turn_id,
            status_code: 0,
            output: "calibrated warp core".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
    )
    .await?;
    let _ack = recv_ws_until_op(&mut ws_eng, OpCode::Ack).await?;

    // 2. Create Goal with UNASSIGNED subtask (owner=None, verifier=None) -> self-organizes n_eng + n_ui!
    let now = hub.state.now_ts();
    let goal = hub.state.engine().create_goal(
        "admin",
        khora_proto::CreateGoalBody {
            goal_id: None,
            space_id: "sp_global".to_string(),
            objective: "Autonomous Warp Core Safety Audit".to_string(),
            acceptance_criteria: None,
            max_retries: Some(1),
        },
        now,
    )?;
    let (subtask, sweep) = hub.state.engine().add_subtask(
        &goal.goal_id,
        khora_proto::CreateSubtaskBody {
            subtask_id: None,
            owner_node_id: None,
            verifier_node_id: None,
            depends_on: Vec::new(),
            required_caps: Vec::new(),
            resource_locks: Vec::new(),
            reasoning_effort: None,
            content: "Run rust warp core diagnostics audit".to_string(),
            max_retries: Some(1),
        },
        now,
    )?;
    assert_eq!(subtask.owner_node_id.as_deref(), Some("n_eng"));
    assert_eq!(subtask.verifier_node_id.as_deref(), Some("n_ui"));
    assert_eq!(sweep.dispatches.len(), 1);
    assert_eq!(sweep.dispatches[0].target_node_id, "n_eng");

    Ok(())
}

#[tokio::test]
async fn phase3_cross_host_shared_artifacts_put_version_get_list_and_subtask_claim_e2e()
-> TestResult {
    let space = Space {
        space_id: "sp_global".to_string(),
        space_type: SpaceType::GlobalPublic,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_a".to_string(), "n_b".to_string()],
        shared_mem_scope_id: "mem_global".to_string(),
        stage_hint: None,
        max_turns: 32,
        token_budget_cap: 100_000,
        on_close_archive_mode: 0,
    };
    let flags = FeatureFlags::METRIC_INJECTION;
    let hub = spawn_hub_with(
        vec![
            make_node_meta("n_a", flags, "author"),
            make_node_meta("n_b", flags, "reviewer"),
        ],
        vec![space],
    )
    .await?;
    hub.state
        .tokens()
        .insert_token("tok_art_a", "n_a", TokenRole::Node)?;
    hub.state
        .tokens()
        .insert_token("tok_art_b", "n_b", TokenRole::Node)?;

    // 1. n_a publishes versioned artifact v1, then updates to v2 via MCP khora_artifact_put.
    let (p1_st, p1_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/mcp",
        Some("tok_art_a"),
        Some(
            &json!({
                "jsonrpc": "2.0",
                "id": 41,
                "method": "tools/call",
                "params": {
                    "name": "khora_artifact_put",
                    "arguments": {
                        "artifact_id": "spec_auth_gw",
                        "title": "Auth Gateway Spec",
                        "content": "# Auth Spec v1",
                        "goal_id": "g_auth",
                        "tags": ["spec", "auth"]
                    }
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(p1_st, 200);
    let p1_out: Value = serde_json::from_str(
        serde_json::from_str::<Value>(&p1_body)?["result"]["content"][0]["text"]
            .as_str()
            .ok_or("missing_p1_text")?,
    )?;
    assert_eq!(p1_out["version"], 1);

    let (p2_st, p2_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/mcp",
        Some("tok_art_a"),
        Some(
            &json!({
                "jsonrpc": "2.0",
                "id": 42,
                "method": "tools/call",
                "params": {
                    "name": "khora_artifact_put",
                    "arguments": {
                        "artifact_id": "spec_auth_gw",
                        "title": "Auth Gateway Spec",
                        "content": "# Auth Spec v2\nVerified edge cases.",
                        "goal_id": "g_auth",
                        "tags": ["spec", "auth"]
                    }
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(p2_st, 200);
    let p2_out: Value = serde_json::from_str(
        serde_json::from_str::<Value>(&p2_body)?["result"]["content"][0]["text"]
            .as_str()
            .ok_or("missing_p2_text")?,
    )?;
    assert_eq!(p2_out["version"], 2);

    // 2. Peer n_b lists & fetches full artifact via MCP khora_artifact_list + khora_artifact_get!
    let (ls_st, ls_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/mcp",
        Some("tok_art_b"),
        Some(
            &json!({
                "jsonrpc": "2.0",
                "id": 43,
                "method": "tools/call",
                "params": {
                    "name": "khora_artifact_list",
                    "arguments": { "goal_id": "g_auth" }
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(ls_st, 200);
    let ls_out: Value = serde_json::from_str(
        serde_json::from_str::<Value>(&ls_body)?["result"]["content"][0]["text"]
            .as_str()
            .ok_or("missing_ls_text")?,
    )?;
    assert_eq!(ls_out["count"], 1);
    assert_eq!(ls_out["artifacts"][0]["version"], 2);

    let (gt_st, gt_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/mcp",
        Some("tok_art_b"),
        Some(
            &json!({
                "jsonrpc": "2.0",
                "id": 44,
                "method": "tools/call",
                "params": {
                    "name": "khora_artifact_get",
                    "arguments": { "artifact_id": "spec_auth_gw" }
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(gt_st, 200);
    let gt_out: Value = serde_json::from_str(
        serde_json::from_str::<Value>(&gt_body)?["result"]["content"][0]["text"]
            .as_str()
            .ok_or("missing_gt_text")?,
    )?;
    assert_eq!(
        gt_out["artifact"]["content"],
        "# Auth Spec v2\nVerified edge cases."
    );

    // 3. Explicit MCP khora_subtask_claim on an open Pending subtask!
    let now = hub.state.now_ts();
    let goal = hub.state.engine().create_goal(
        "admin",
        khora_proto::CreateGoalBody {
            goal_id: None,
            space_id: "sp_global".to_string(),
            objective: "Open Market Goal".to_string(),
            acceptance_criteria: None,
            max_retries: Some(1),
        },
        now,
    )?;
    let (st, _) = hub.state.engine().add_subtask(
        &goal.goal_id,
        khora_proto::CreateSubtaskBody {
            subtask_id: Some("st_open_1".to_string()),
            owner_node_id: None,
            verifier_node_id: None,
            depends_on: Vec::new(),
            required_caps: Vec::new(),
            resource_locks: Vec::new(),
            reasoning_effort: None,
            content: "Draft protocol doc".to_string(),
            max_retries: Some(1),
        },
        now,
    )?;
    assert!(st.owner_node_id.is_none());

    let (cl_st, cl_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/mcp",
        Some("tok_art_b"),
        Some(
            &json!({
                "jsonrpc": "2.0",
                "id": 45,
                "method": "tools/call",
                "params": {
                    "name": "khora_subtask_claim",
                    "arguments": { "subtask_id": "st_open_1" }
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(cl_st, 200);
    let cl_out: Value = serde_json::from_str(
        serde_json::from_str::<Value>(&cl_body)?["result"]["content"][0]["text"]
            .as_str()
            .ok_or("missing_cl_text")?,
    )?;
    assert_eq!(cl_out["ok"], true);
    assert_eq!(cl_out["subtask"]["owner_node_id"], "n_b");

    Ok(())
}

#[tokio::test]
async fn sleeping_fleet_self_organize_and_split_cache_hit_ratio_e2e() -> TestResult {
    let space = Space {
        space_id: "sp_global".to_string(),
        space_type: SpaceType::GlobalPublic,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_rust".to_string(), "n_qa".to_string()],
        shared_mem_scope_id: "mem_global".to_string(),
        stage_hint: None,
        max_turns: 32,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    };
    let flags = FeatureFlags::WORLD_PERCEPTION;
    let mut n_rust = make_node_meta("n_rust", flags, "Rust systems engineer");
    n_rust.capability_note = Some("rust compiler systems".to_string());
    let mut n_qa = make_node_meta("n_qa", flags, "QA reviewer");
    n_qa.capability_note = Some("verification testing".to_string());

    let hub = spawn_hub_with(vec![n_rust, n_qa], vec![space]).await?;
    let _ws_rust = register_live_node(hub.addr, "n_rust").await?;
    let _ws_qa = register_live_node(hub.addr, "n_qa").await?;
    let now = hub.state.now_ts();

    // Seed a legacy Playbook memory card (without the new `skill_id:` entity prefix)
    // to prove associative recall + fallback ext_doc lookup never self-deadlocks on lock_memory!
    let _ = hub.state.engine().put_ext_doc(
        khora_core::WORLD_SKILLS_EXT_NS,
        "legacy_rust_playbook",
        json!({
            "skill_id": "legacy_rust_playbook",
            "title": "Legacy Rust Audit",
            "trigger_when": "Audit rust compiler crate",
            "steps": ["cargo check"],
            "status": "active",
            "recalled_count": 0,
            "success_count": 0,
            "failure_count": 0
        }),
        now,
    )?;
    let _ = hub.state.engine().handle_mem_write(
        "n_rust",
        khora_proto::TokenRole::Node,
        khora_proto::MemWriteReqPayload {
            mem_scope: khora_proto::MemScope::GlobalShared,
            space_id: Some("sp_global".to_string()),
            entity_ids: vec!["__skill__".to_string(), "legacy_rust_playbook".to_string()],
            summary: "Audit rust compiler crate with legacy_rust_playbook".to_string(),
            importance: 0.95,
            source_event_ids: Vec::new(),
        },
        now,
    )?;

    // Put both nodes into Sleeping state (simulating idle_sleep_sec timeout in production).
    for nid in ["n_rust", "n_qa"] {
        hub.state.engine().handle_node_state_change(
            khora_proto::StateChangePayload {
                node_id: nid.to_string(),
                space_id: Some("sp_global".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Sleeping,
                reason_code: ReasonCode::IdleTimeout,
                turn_id: None,
            },
            now,
        )?;
    }

    // Create an unassigned subtask -> engine must self-organize AND wake the sleeping owner!
    let goal = hub.state.engine().create_goal(
        "admin",
        khora_proto::CreateGoalBody {
            goal_id: None,
            space_id: "sp_global".to_string(),
            objective: "Wake sleeping fleet".to_string(),
            acceptance_criteria: None,
            max_retries: Some(1),
        },
        now,
    )?;
    let (st, sweep) = hub.state.engine().add_subtask(
        &goal.goal_id,
        khora_proto::CreateSubtaskBody {
            subtask_id: None,
            owner_node_id: None,
            verifier_node_id: None,
            depends_on: Vec::new(),
            required_caps: Vec::new(),
            resource_locks: Vec::new(),
            reasoning_effort: None,
            content: "Audit rust compiler crate".to_string(),
            max_retries: Some(1),
        },
        now,
    )?;
    assert_eq!(sweep.dispatches.len(), 1);
    let detail = hub.state.engine().get_goal_with_subtasks(&goal.goal_id)?;
    let saved = detail
        .subtasks
        .iter()
        .find(|s| s.subtask_id == st.subtask_id)
        .ok_or("missing_saved_subtask")?;
    assert_eq!(saved.owner_node_id.as_deref(), Some("n_rust"));
    assert_eq!(saved.verifier_node_id.as_deref(), Some("n_qa"));
    assert_eq!(saved.status, khora_proto::SubtaskStatus::Running);

    // Record split-format usage (Anthropic/CLI style where cached_in_tokens > uncached in_tokens)
    // and assert world_digest reports 90.0% (not clamped 100.0%).
    let turn_id = sweep.dispatches[0].payload.turn_id.clone();
    let _ = hub.state.engine().handle_turn_done_with_flows(
        "n_rust",
        TurnDonePayload {
            turn_id,
            status_code: 0,
            output: "done".to_string(),
            usage: UsageStats {
                in_tokens: 100_000,
                cached_in_tokens: 900_000,
                out_tokens: 10_000,
                latency_ms: 1_500,
            },
            phases: Vec::new(),
        },
        now + 2,
    )?;
    let digest = hub.state.engine().world_digest_snapshot(24, now + 3)?;
    let rust_row = digest["consumption"]["by_node"]
        .as_array()
        .and_then(|arr| arr.iter().find(|r| r["node_id"] == "n_rust"))
        .ok_or("missing_n_rust_digest")?;
    let pct = rust_row["cache_hit_pct"].as_f64().ok_or("missing_pct")?;
    assert!((pct - 90.0).abs() < 0.2, "expected ~90.0%, got {pct}");

    Ok(())
}

#[tokio::test]
async fn track12_late_bind_verifier_goal_auto_plan_recurring_goal_and_webhook_e2e() -> TestResult {
    let space = Space {
        space_id: "sp_global".to_string(),
        space_type: SpaceType::GlobalPublic,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_alpha".to_string(), "n_beta".to_string()],
        shared_mem_scope_id: "mem_global".to_string(),
        stage_hint: None,
        max_turns: 32,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    };
    let flags = FeatureFlags::WORLD_PERCEPTION;
    let mut n_alpha = make_node_meta("n_alpha", flags, "Planner & builder");
    n_alpha.capability_note = Some("architecture rust planning".to_string());
    let mut n_beta = make_node_meta("n_beta", flags, "Independent peer reviewer");
    n_beta.capability_note = Some("review verification qa".to_string());

    let hub = spawn_hub_with(vec![n_alpha, n_beta], vec![space]).await?;
    let now = hub.state.now_ts();
    let _ = hub.state.engine().set_autonomy_paused(true, now)?;
    let _ws_a = register_live_node(hub.addr, "n_alpha").await?;
    let _ws_b = register_live_node(hub.addr, "n_beta").await?;
    let _ = hub.state.engine().set_autonomy_paused(false, now)?;

    // 1. Enable require_independent_verify via POST /v1/world/guardrails
    let (g_st, g_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/world/guardrails",
        Some(ADMIN_TOKEN),
        Some(r#"{"require_independent_verify":true}"#),
    )
    .await?;
    assert_eq!(g_st, 200);
    let g_json: Value = serde_json::from_str(&g_body)?;
    assert_eq!(g_json["require_independent_verify"], true);

    // 2. One-sentence Goal -> POST /v1/goals/{id}/plan dispatches Planner automatically!
    let goal = hub.state.engine().create_goal(
        "admin",
        khora_proto::CreateGoalBody {
            goal_id: None,
            space_id: "sp_global".to_string(),
            objective: "Build and review rust architecture spec".to_string(),
            acceptance_criteria: Some("Peer verified".to_string()),
            max_retries: Some(1),
        },
        now,
    )?;
    let (plan_st, plan_body) = raw_http_request(
        hub.addr,
        "POST",
        &format!("/v1/goals/{}/plan", goal.goal_id),
        Some(ADMIN_TOKEN),
        Some("{}"),
    )
    .await?;
    assert_eq!(plan_st, 200);
    let plan_json: Value = serde_json::from_str(&plan_body)?;
    assert_eq!(plan_json["ok"], true);
    assert_eq!(plan_json["planner_node_id"], "n_alpha");

    // Finish n_alpha's planning turn so n_alpha is Idle again.
    let plan_turn_id = plan_json["turn_id"]
        .as_str()
        .ok_or("missing_plan_turn_id")?
        .to_string();
    let _ = hub.state.engine().handle_turn_done_with_flows(
        "n_alpha",
        TurnDonePayload {
            turn_id: plan_turn_id,
            status_code: 0,
            output: "planned".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
        now + 1,
    )?;

    // 3. Add subtask WITHOUT verifier_node_id; when n_alpha completes it,
    //    require_independent_verify late-binds n_beta and enters InReview (never self-approved!).
    let (st, _) = hub.state.engine().add_subtask(
        &goal.goal_id,
        khora_proto::CreateSubtaskBody {
            subtask_id: None,
            owner_node_id: Some("n_alpha".to_string()),
            verifier_node_id: None,
            depends_on: Vec::new(),
            required_caps: Vec::new(),
            resource_locks: Vec::new(),
            reasoning_effort: None,
            content: "Write spec".to_string(),
            max_retries: Some(1),
        },
        now + 2,
    )?;
    let (completed_st, verify_dispatches) = hub.state.engine().complete_subtask(
        "n_alpha",
        &st.subtask_id,
        true,
        "spec ready".to_string(),
        now + 3,
    )?;
    assert_eq!(completed_st.status, khora_proto::SubtaskStatus::InReview);
    assert_eq!(completed_st.verifier_node_id.as_deref(), Some("n_beta"));
    assert_eq!(verify_dispatches.len(), 1);
    assert_eq!(verify_dispatches[0].target_node_id, "n_beta");

    // 4. Recurring unattended Goal schedule creates a real Goal & dispatches Planner when due!
    let _sched = hub.state.engine().create_scheduled_task(
        "admin",
        "sp_global",
        "n_alpha",
        json!({
            "kind": "recurring_goal",
            "objective": "Nightly health audit",
            "auto_plan": true,
        })
        .to_string(),
        now,
        3600,
        now,
    )?;
    // Finish n_alpha's running subtask turn so it is free for recurring goal planning.
    let active_t = hub
        .state
        .engine()
        .nodes()
        .get_node("n_alpha")?
        .and_then(|r| r.active_turns.first().map(|t| t.turn_id.clone()));
    if let Some(tid) = active_t {
        let _ = hub.state.engine().handle_turn_done_with_flows(
            "n_alpha",
            TurnDonePayload {
                turn_id: tid,
                status_code: 0,
                output: "done".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            now + 4,
        )?;
    }
    let sched_sweep = hub.state.engine().sweep_scheduled_tasks(now + 5)?;
    assert_eq!(sched_sweep.dispatched_task_ids.len(), 1);
    let all_goals = hub.state.engine().list_goals(None)?;
    assert!(
        all_goals
            .iter()
            .any(|g| g.objective == "Nightly health audit"),
        "recurring_goal schedule should create a real Goal"
    );

    // 5. Outbound Webhook receiver + PUT /v1/world/webhooks + POST /v1/world/webhooks/test!
    let received: std::sync::Arc<tokio::sync::Mutex<Vec<(String, Value)>>> =
        std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let recv_clone = std::sync::Arc::clone(&received);
    let wh_app = axum::Router::new().route(
        "/hook",
        axum::routing::post(
            move |headers: axum::http::HeaderMap, body: axum::body::Bytes| {
                let sink = std::sync::Arc::clone(&recv_clone);
                async move {
                    let sig = headers
                        .get("x-khora-signature")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let val: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    sink.lock().await.push((sig, val));
                    axum::http::StatusCode::OK
                }
            },
        ),
    );
    let wh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let wh_addr = wh_listener.local_addr()?;
    let wh_task = tokio::spawn(async move {
        let _ = axum::serve(wh_listener, wh_app).await;
    });

    let put_wh_body = json!({
        "webhooks": [
            {
                "id": "wh_feishu_test",
                "label": "Test Feishu",
                "url": format!("http://{wh_addr}/hook"),
                "format": "feishu",
                "events": ["*"],
                "enabled": true,
                "secret": "topsecret"
            }
        ]
    });
    let (put_st, _) = raw_http_request(
        hub.addr,
        "PUT",
        "/v1/world/webhooks",
        Some(ADMIN_TOKEN),
        Some(&put_wh_body.to_string()),
    )
    .await?;
    assert_eq!(put_st, 200);

    let (test_st, test_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/world/webhooks/test",
        Some(ADMIN_TOKEN),
        Some("{}"),
    )
    .await?;
    assert_eq!(test_st, 200);
    let test_json: Value = serde_json::from_str(&test_body)?;
    assert_eq!(test_json["ok"], true);
    assert_eq!(test_json["count"], 1);

    let got = received.lock().await;
    assert_eq!(got.len(), 1);
    assert!(got[0].0.starts_with("sha256="));
    assert_eq!(got[0].1["msg_type"], "text");
    assert!(
        got[0].1["content"]["text"]
            .as_str()
            .unwrap_or("")
            .contains("Khora")
    );
    wh_task.abort();

    Ok(())
}

#[tokio::test]
async fn kanban_subtask_progress_checkpoint_and_patch_reassign_e2e() -> TestResult {
    let space = Space {
        space_id: "sp_global".to_string(),
        space_type: SpaceType::GlobalPublic,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_a".to_string(), "n_b".to_string()],
        shared_mem_scope_id: "mem_global".to_string(),
        stage_hint: None,
        max_turns: 32,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    };
    let flags = FeatureFlags::WORLD_PERCEPTION;
    let mut n_a = make_node_meta("n_a", flags, "Builder A");
    n_a.contract
        .allowed_tools
        .push(khora_core::WORLD_TOOL_SUBTASK_PROGRESS.to_string());
    let mut n_b = make_node_meta("n_b", flags, "Builder B");
    n_b.contract
        .allowed_tools
        .push(khora_core::WORLD_TOOL_SUBTASK_PROGRESS.to_string());

    let hub = spawn_hub_with(vec![n_a, n_b], vec![space]).await?;
    let now = hub.state.now_ts();
    let _ = hub.state.engine().set_autonomy_paused(true, now)?;
    hub.state
        .tokens()
        .insert_token("tok_kb_a", "n_a", TokenRole::Node)?;
    let _ws_a = register_live_node(hub.addr, "n_a").await?;
    let mut ws_b = register_live_node(hub.addr, "n_b").await?;
    let _ = hub.state.engine().set_autonomy_paused(false, now)?;

    let goal = hub.state.engine().create_goal(
        "admin",
        khora_proto::CreateGoalBody {
            goal_id: None,
            space_id: "sp_global".to_string(),
            objective: "Kanban Board Live Progress".to_string(),
            acceptance_criteria: None,
            max_retries: Some(1),
        },
        now,
    )?;
    let (st, _) = hub.state.engine().add_subtask(
        &goal.goal_id,
        khora_proto::CreateSubtaskBody {
            subtask_id: None,
            owner_node_id: Some("n_a".to_string()),
            verifier_node_id: Some("n_b".to_string()),
            depends_on: Vec::new(),
            required_caps: Vec::new(),
            resource_locks: Vec::new(),
            reasoning_effort: None,
            content: "Build kanban backend".to_string(),
            max_retries: Some(1),
        },
        now,
    )?;

    // 1. n_a reports 55% progress checkpoint via MCP khora_subtask_progress
    let (pr_st, pr_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/mcp",
        Some("tok_kb_a"),
        Some(
            &json!({
                "jsonrpc": "2.0",
                "id": 91,
                "method": "tools/call",
                "params": {
                    "name": "khora_subtask_progress",
                    "arguments": {
                        "subtask_id": st.subtask_id,
                        "progress_pct": 55,
                        "stage_note": "Implemented SQLite progress store"
                    }
                }
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(pr_st, 200);
    let pr_out: Value = serde_json::from_str(
        serde_json::from_str::<Value>(&pr_body)?["result"]["content"][0]["text"]
            .as_str()
            .ok_or("missing_progress_text")?,
    )?;
    assert_eq!(pr_out["ok"], true);
    assert_eq!(pr_out["progress"]["progress_pct"], 55);
    assert_eq!(
        pr_out["progress"]["stage_note"],
        "Implemented SQLite progress store"
    );

    // 2. Operator drags card to n_b via PATCH /v1/subtasks/{id} with reset_to_ready = true ->
    //    subtask reassigns to n_b and dispatches live TurnDispatch to ws_b!
    let (pt_st, pt_body) = raw_http_request(
        hub.addr,
        "PATCH",
        &format!("/v1/subtasks/{}", st.subtask_id),
        Some(ADMIN_TOKEN),
        Some(
            &json!({
                "owner_node_id": "n_b",
                "verifier_node_id": "n_a",
                "reset_to_ready": true
            })
            .to_string(),
        ),
    )
    .await?;
    assert_eq!(pt_st, 200);
    let patched: Value = serde_json::from_str(&pt_body)?;
    assert_eq!(patched["owner_node_id"], "n_b");
    assert_eq!(patched["verifier_node_id"], "n_a");
    assert_eq!(patched["status"], 2); // Running on n_b!

    let b_disp = recv_ws_until_op(&mut ws_b, OpCode::TurnDispatch).await?;
    assert!(
        b_disp.p["input"]["content"]
            .as_str()
            .unwrap_or("")
            .contains("Build kanban backend")
    );

    Ok(())
}
