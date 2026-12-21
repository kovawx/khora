//! End-to-end tests for the Living Autonomous World:
//! - Hub-native world-citizen tools (`khora.handoff`, `khora.space_post`, `khora.mem_write`, `khora.mem_search`)
//! - Dynamic peer delegation in `GovPolicy::Autonomous (2)` with ZERO pre-wired `FlowEdge`s
//! - Automatic 0-Token collaborative `RelationImpression` & `energy` metric (`op=405`) evolution + sleep recovery
//! - Budget-locked Autonomous World Pulse (`run_autonomous_pulse`)

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_core::{
    HubEngine, WORLD_TOOL_HANDOFF, WORLD_TOOL_MEM_SEARCH, WORLD_TOOL_MEM_WRITE,
    WORLD_TOOL_SPACE_POST,
};
use khora_proto::{
    ClientInputPayload, CorePayload, EmpiricalStats, Envelope, ErrCode, FeatureFlags, GovPolicy,
    LifecycleState, MetricDeltaPayload, NodeContract, NodeKind, NodeMeta, OpCode, PROTOCOL_VERSION,
    ReasonCode, RegisterPayload, Space, SpaceType, StateChangePayload, StreamEventKind, TokenRole,
    ToolExecReqPayload, ToolExecResPayload, TurnDispatchPayload, TurnDonePayload,
    TurnStreamPayload, UsageStats,
};
use khorad::{HubState, TokenStore, build_router};
use serde::Serialize;
use serde_json::json;
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type WsClient = WebSocketStream<MaybeTlsStream<TcpStream>>;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const LEAD_TOKEN: &str = "auto_lead_tok_1";
const REVIEW_TOKEN: &str = "auto_review_tok_2";
const CLIENT_TOKEN: &str = "auto_client_tok_3";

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

fn make_agent_meta(node_id: &str) -> NodeMeta {
    let mut metrics = BTreeMap::new();
    metrics.insert("energy".to_string(), 1.0_f32);
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::METRIC_INJECTION
            | FeatureFlags::RELATION_IMPRESSION
            | FeatureFlags::AUTO_SLEEP,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 32_000,
            protocol_caps: 3,
            allowed_tools: vec![
                WORLD_TOOL_HANDOFF.to_string(),
                WORLD_TOOL_SPACE_POST.to_string(),
                WORLD_TOOL_MEM_SEARCH.to_string(),
                WORLD_TOOL_MEM_WRITE.to_string(),
            ],
            approval_required_tools: Vec::new(),
            idle_sleep_sec: 60,
            token_budget_daily: 100_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload::default(),
        metrics,
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    }
}

async fn spawn_autonomous_hub() -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(LEAD_TOKEN, "n_lead", TokenRole::Node)?;
    tokens.insert_token(REVIEW_TOKEN, "n_reviewer", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_boss", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    engine.nodes().upsert_profile(make_agent_meta("n_lead"))?;
    engine
        .nodes()
        .upsert_profile(make_agent_meta("n_reviewer"))?;

    // Autonomous space (GovPolicy::Autonomous = 2) with ZERO pre-wired FlowEdges!
    engine.create_space(Space {
        space_id: "sp_auto".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_lead".to_string(), "n_reviewer".to_string()],
        shared_mem_scope_id: "mem_sp_auto".to_string(),
        stage_hint: Some("autonomous_team".to_string()),
        max_turns: 10,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    })?;

    // StrictFlow space (GovPolicy::StrictFlow = 0) to verify khora.handoff is gated out.
    engine.create_space(Space {
        space_id: "sp_strict".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::StrictFlow,
        member_ids: vec!["n_lead".to_string(), "n_reviewer".to_string()],
        shared_mem_scope_id: "mem_sp_strict".to_string(),
        stage_hint: None,
        max_turns: 10,
        token_budget_cap: 50_000,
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

async fn connect_ws(addr: SocketAddr, path: &str, token: &str) -> TestResult<WsClient> {
    let mut req = format!("ws://{addr}{path}").into_client_request()?;
    req.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {token}"))?,
    );
    let (stream, _) = tokio_tungstenite::connect_async(req).await?;
    Ok(stream)
}

async fn send_ws<T: Serialize>(ws: &mut WsClient, op: OpCode, seq: u64, payload: &T) -> TestResult {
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

async fn recv_ws(ws: &mut WsClient) -> TestResult<Envelope> {
    let frame = timeout(Duration::from_secs(5), async {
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
    .await
    .map_err(|_| "ws_recv_timeout")??;
    Ok(serde_json::from_str(&frame)?)
}

#[tokio::test]
async fn autonomous_world_tools_dynamic_handoff_evolution_and_pulse_e2e() -> TestResult {
    let hub = spawn_autonomous_hub().await?;
    let mut client = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    let mut lead = connect_ws(hub.addr, "/v1/ws/node", LEAD_TOKEN).await?;
    let mut reviewer = connect_ws(hub.addr, "/v1/ws/node", REVIEW_TOKEN).await?;

    // Register both agents.
    for (ws, id) in [(&mut lead, "n_lead"), (&mut reviewer, "n_reviewer")] {
        send_ws(
            ws,
            OpCode::NodeRegister,
            1,
            &RegisterPayload {
                node_id: id.to_string(),
                node_kind: NodeKind::ApiShell,
                cached_meta_version: 0,
                local_tools: Vec::new(),
                quota_ratio: 1.0,
                load_ratio: 0.0,
                security_policy: None,
            },
        )
        .await?;
        let welcome = recv_ws(ws).await?;
        assert_eq!(welcome.op, OpCode::NodeWelcome);
    }

    // Put n_reviewer to Sleeping(5) so we also prove khora.handoff auto-wakes sleeping peers!
    send_ws(
        &mut reviewer,
        OpCode::NodeStateChange,
        2,
        &StateChangePayload {
            node_id: "n_reviewer".to_string(),
            space_id: None,
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Sleeping,
            reason_code: ReasonCode::IdleTimeout,
            turn_id: None,
        },
    )
    .await?;
    assert_eq!(recv_ws(&mut reviewer).await?.op, OpCode::Ack);

    // 1. Boss sends a task to n_lead in sp_auto (ZERO pre-wired FlowEdges).
    send_ws(
        &mut client,
        OpCode::ClientInput,
        10,
        &ClientInputPayload {
            space_id: "sp_auto".to_string(),
            target_node_id: Some("n_lead".to_string()),
            input_type: 0,
            content: "implement_and_get_peer_review".to_string(),
        },
    )
    .await?;
    let lead_dispatch_env = recv_ws(&mut lead).await?;
    assert_eq!(lead_dispatch_env.op, OpCode::TurnDispatch);
    let lead_dispatch: TurnDispatchPayload = serde_json::from_value(lead_dispatch_env.p)?;

    // 2. n_lead uses Hub-native world tools: khora.mem_write -> khora.mem_search -> khora.space_post -> khora.handoff!
    send_ws(
        &mut lead,
        OpCode::ToolExecReq,
        11,
        &ToolExecReqPayload {
            turn_id: lead_dispatch.turn_id.clone(),
            tool_id: WORLD_TOOL_MEM_WRITE.to_string(),
            args: json!({
                "mem_scope": 1,
                "summary": "auth_module_refactored",
                "entity_ids": ["auth_module"],
                "importance": 0.85
            }),
        },
    )
    .await?;
    let mem_write_res: ToolExecResPayload = serde_json::from_value(recv_ws(&mut lead).await?.p)?;
    assert_eq!(mem_write_res.status_code, 0);
    assert_eq!(mem_write_res.result["executed_by_hub"], json!(true));

    send_ws(
        &mut lead,
        OpCode::ToolExecReq,
        12,
        &ToolExecReqPayload {
            turn_id: lead_dispatch.turn_id.clone(),
            tool_id: WORLD_TOOL_MEM_SEARCH.to_string(),
            args: json!({ "query": "auth_module" }),
        },
    )
    .await?;
    let mem_search_res: ToolExecResPayload = serde_json::from_value(recv_ws(&mut lead).await?.p)?;
    assert_eq!(mem_search_res.result["executed_by_hub"], json!(true));
    assert_eq!(
        mem_search_res.result["cards"].as_array().map(Vec::len),
        Some(1)
    );

    send_ws(
        &mut lead,
        OpCode::ToolExecReq,
        13,
        &ToolExecReqPayload {
            turn_id: lead_dispatch.turn_id.clone(),
            tool_id: WORLD_TOOL_SPACE_POST.to_string(),
            args: json!({ "content": "patch_ready_calling_reviewer" }),
        },
    )
    .await?;
    let post_res: ToolExecResPayload = serde_json::from_value(recv_ws(&mut lead).await?.p)?;
    assert_eq!(post_res.result["executed_by_hub"], json!(true));

    // Dynamic peer handoff in Autonomous space auto-wakes n_reviewer and sends op=202!
    send_ws(
        &mut lead,
        OpCode::ToolExecReq,
        14,
        &ToolExecReqPayload {
            turn_id: lead_dispatch.turn_id.clone(),
            tool_id: WORLD_TOOL_HANDOFF.to_string(),
            args: json!({
                "target_node_id": "n_reviewer",
                "content": "please_review_auth_module"
            }),
        },
    )
    .await?;
    let handoff_res: ToolExecResPayload = serde_json::from_value(recv_ws(&mut lead).await?.p)?;
    assert_eq!(handoff_res.status_code, 0);
    assert_eq!(handoff_res.result["executed_by_hub"], json!(true));
    assert_eq!(handoff_res.result["target_node_id"], json!("n_reviewer"));

    // n_reviewer receives op=202 directly from n_lead without any FlowEdge!
    let rev_dispatch_env = recv_ws(&mut reviewer).await?;
    assert_eq!(rev_dispatch_env.op, OpCode::TurnDispatch);
    let rev_dispatch: TurnDispatchPayload = serde_json::from_value(rev_dispatch_env.p)?;
    assert_eq!(rev_dispatch.input.from_id, "n_lead");
    assert_eq!(rev_dispatch.input.content, "please_review_auth_module");

    // n_reviewer completes the delegated turn -> auto-evolves energy metric (op=405) AND RelationImpression!
    send_ws(
        &mut reviewer,
        OpCode::TurnDone,
        15,
        &TurnDonePayload {
            turn_id: rev_dispatch.turn_id,
            status_code: 0,
            output: "lgtm_verified".to_string(),
            usage: UsageStats {
                in_tokens: 40,
                cached_in_tokens: 10,
                out_tokens: 20,
                latency_ms: 12,
            },
            phases: Vec::new(),
        },
    )
    .await?;
    assert_eq!(recv_ws(&mut reviewer).await?.op, OpCode::Ack);

    // n_lead completes its own turn too.
    send_ws(
        &mut lead,
        OpCode::TurnDone,
        16,
        &TurnDonePayload {
            turn_id: lead_dispatch.turn_id,
            status_code: 0,
            output: "handed_off_to_reviewer".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
    )
    .await?;
    assert_eq!(recv_ws(&mut lead).await?.op, OpCode::Ack);

    // Verify automatic 0-Token RelationImpression evolution (0.5 -> 0.55) on both peers!
    let rev_rels = hub.state.engine().list_relations("n_reviewer")?;
    assert!(
        rev_rels
            .iter()
            .any(|r| r.target_node_id == "n_lead" && (r.affinity - 0.55).abs() < 1e-4),
        "expected n_reviewer -> n_lead affinity 0.55, got: {rev_rels:?}"
    );
    let lead_rels = hub.state.engine().list_relations("n_lead")?;
    assert!(
        lead_rels
            .iter()
            .any(|r| r.target_node_id == "n_reviewer" && (r.affinity - 0.55).abs() < 1e-4),
        "expected n_lead -> n_reviewer affinity 0.55, got: {lead_rels:?}"
    );

    // Verify client received op=405 MetricDeltaBroadcast (energy drained 1.0 -> 0.95) and op=403 review result!
    let mut saw_energy_drain = false;
    let mut saw_review_done = false;
    for _ in 0..20 {
        let env = recv_ws(&mut client).await?;
        match env.op {
            OpCode::MetricDeltaBroadcast => {
                let md: MetricDeltaPayload = serde_json::from_value(env.p)?;
                if md.node_id == "n_reviewer"
                    && md.metric_id == "energy"
                    && (md.next_value - 0.95).abs() < 1e-4
                {
                    saw_energy_drain = true;
                }
            }
            OpCode::TurnStreamBroadcast => {
                let ts: TurnStreamPayload = serde_json::from_value(env.p)?;
                if ts.node_id == "n_reviewer"
                    && ts.event_kind == StreamEventKind::Done
                    && ts.delta == "lgtm_verified"
                {
                    saw_review_done = true;
                }
            }
            _ => {}
        }
        if saw_energy_drain && saw_review_done {
            break;
        }
    }
    assert!(saw_energy_drain && saw_review_done);

    // 3. Verify khora.handoff is REJECTED (2001) in a StrictFlow (0) space!
    let strict_err = hub.state.engine().handle_tool_exec_with_dispatches(
        "n_lead",
        ToolExecReqPayload {
            turn_id: "t_strict".to_string(),
            tool_id: WORLD_TOOL_HANDOFF.to_string(),
            args: json!({
                "target_node_id": "n_reviewer",
                "space_id": "sp_strict",
                "content": "should_fail_in_strict_space"
            }),
        },
        hub.state.now_ts(),
    );
    assert_eq!(strict_err, Err(ErrCode::PermissionDenied));

    // 4. Verify Budget-Locked Autonomous World Pulse dispatches to an idle agent after min_idle_sec
    //    and respects cooldown on immediate second invocation!
    let future_ts = hub.state.now_ts() + 300;
    let pulsed_count = hub.state.run_autonomous_pulse(future_ts, 60)?;
    assert_eq!(pulsed_count, 1);

    let pulse_env = recv_ws(&mut lead).await?;
    assert_eq!(pulse_env.op, OpCode::TurnDispatch);
    let pulse_dispatch: TurnDispatchPayload = serde_json::from_value(pulse_env.p)?;
    assert_eq!(pulse_dispatch.input.from_id, "world_pulse");
    assert!(pulse_dispatch.turn_token_budget <= 2_048);

    // Immediate re-invocation inside cooldown window fires 0 pulses.
    let cooldown_count = hub.state.run_autonomous_pulse(future_ts + 10, 60)?;
    assert_eq!(cooldown_count, 0);

    Ok(())
}
