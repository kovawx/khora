//! End-to-end tests for Milestone W1 — Living World Spatial Agency & Social Interaction:
//! - `khora.world_observe`: citizen perceives all spaces, co-located peers, states, relations, and upcoming schedules
//! - `khora.move_space`: citizen autonomously moves between rooms, broadcasting live `op=402` (`Joined`/`Left`)
//!   while atomically respecting `SpaceType::Exclusive` room occupancy
//! - `khora.speak`: citizen speaks in a room (`op=403` speech broadcast) and triggers co-located peer reply (`op=202`)
//! - `khora.update_relation`: citizen evolves subjective `RelationImpression`, auto-injected in future co-located turns

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_core::{
    HubEngine, WORLD_TOOL_MOVE_SPACE, WORLD_TOOL_SPEAK, WORLD_TOOL_UPDATE_RELATION,
    WORLD_TOOL_WORLD_OBSERVE,
};
use khora_proto::{
    ClientInputPayload, CorePayload, EmpiricalStats, Envelope, ErrCode, FeatureFlags, GovPolicy,
    LifecycleState, NodeContract, NodeKind, NodeMeta, OpCode, PROTOCOL_VERSION, ReasonCode,
    RegisterPayload, Space, SpaceMemberAction, SpaceMemberPayload, SpaceType, TokenRole,
    ToolExecReqPayload, ToolExecResPayload, TurnDispatchPayload, TurnDonePayload,
    TurnStreamPayload, UsageStats,
};
use khorad::{HubState, TokenStore, build_router};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type WsClient = WebSocketStream<MaybeTlsStream<TcpStream>>;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ALICE_TOKEN: &str = "w1_alice_tok_1";
const BOB_TOKEN: &str = "w1_bob_tok_2";
const OBSERVER_TOKEN: &str = "w1_observer_tok_3";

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

fn make_citizen_meta(node_id: &str) -> NodeMeta {
    let mut metrics = BTreeMap::new();
    metrics.insert("energy".to_string(), 0.9_f32);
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
                WORLD_TOOL_WORLD_OBSERVE.to_string(),
                WORLD_TOOL_MOVE_SPACE.to_string(),
                WORLD_TOOL_SPEAK.to_string(),
                WORLD_TOOL_UPDATE_RELATION.to_string(),
            ],
            approval_required_tools: Vec::new(),
            idle_sleep_sec: 300,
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
    for _ in 0..24 {
        let env = recv_frame(ws).await?;
        if env.op == target_op {
            return Ok(env);
        }
    }
    Err(format!("op_not_received:{target_op:?}").into())
}

async fn register_citizen(addr: SocketAddr, token: &str, node_id: &str) -> TestResult<WsClient> {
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

#[tokio::test]
async fn citizen_observes_world_moves_rooms_speaks_and_updates_relation_e2e() -> TestResult {
    let engine = Arc::new(HubEngine::new()?);
    engine.upsert_node_meta(make_citizen_meta("n_alice"))?;
    engine.upsert_node_meta(make_citizen_meta("n_bob"))?;

    // Rooms in the living world:
    engine.create_space(Space {
        space_id: "sp_studio".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_alice".to_string()],
        shared_mem_scope_id: "mem_sp_studio".to_string(),
        stage_hint: Some("studio_desks".to_string()),
        max_turns: 20,
        token_budget_cap: 100_000,
        on_close_archive_mode: 0,
    })?;
    engine.create_space(Space {
        space_id: "sp_meeting".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_bob".to_string()],
        shared_mem_scope_id: "mem_sp_meeting".to_string(),
        stage_hint: Some("meeting_room".to_string()),
        max_turns: 20,
        token_budget_cap: 100_000,
        on_close_archive_mode: 0,
    })?;
    engine.create_space(Space {
        space_id: "sp_bob_exclusive".to_string(),
        space_type: SpaceType::Exclusive,
        gov_policy: GovPolicy::SteppedTurn,
        member_ids: vec!["n_bob".to_string()],
        shared_mem_scope_id: "mem_sp_bob_ex".to_string(),
        stage_hint: Some("private_pod".to_string()),
        max_turns: 10,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    })?;

    // Give Alice an upcoming scheduled appointment (world clock integration)
    engine.create_scheduled_task(
        "n_alice",
        "sp_studio",
        "n_alice",
        "standup_check_in".to_string(),
        2_000_000_000,
        86_400,
        100,
    )?;

    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ALICE_TOKEN, "n_alice", TokenRole::Node)?;
    tokens.insert_token(BOB_TOKEN, "n_bob", TokenRole::Node)?;
    tokens.insert_token(OBSERVER_TOKEN, "observer_ui", TokenRole::Client)?;

    let state = Arc::new(HubState::new(Arc::clone(&engine), tokens));
    let app = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let hub = TestHub {
        addr,
        state,
        handle,
    };

    let mut observer_ws = connect_ws(hub.addr, "/v1/ws/client", OBSERVER_TOKEN).await?;
    let mut alice_ws = register_citizen(hub.addr, ALICE_TOKEN, "n_alice").await?;
    let mut bob_ws = register_citizen(hub.addr, BOB_TOKEN, "n_bob").await?;

    // Trigger a turn for Alice in sp_studio
    let d1 = hub.state.submit_and_dispatch(
        "observer_ui",
        ClientInputPayload {
            space_id: "sp_studio".to_string(),
            target_node_id: Some("n_alice".to_string()),
            input_type: 0,
            content: "check_where_bob_is_and_chat".to_string(),
        },
    )?;
    let _alice_turn = recv_until_op(&mut alice_ws, OpCode::TurnDispatch).await?;

    // 1. Alice observes the world via khora.world_observe
    send_frame(
        &mut alice_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: d1.payload.turn_id.clone(),
            tool_id: WORLD_TOOL_WORLD_OBSERVE.to_string(),
            args: json!({}),
        },
    )
    .await?;
    let obs_res: ToolExecResPayload =
        serde_json::from_value(recv_until_op(&mut alice_ws, OpCode::ToolExecRes).await?.p)?;
    assert_eq!(obs_res.status_code, 0);
    assert_eq!(
        obs_res.result.get("current_spaces"),
        Some(&json!(["sp_studio"]))
    );
    let schedules = obs_res
        .result
        .get("upcoming_schedules")
        .and_then(Value::as_array)
        .ok_or("missing_upcoming_schedules")?;
    assert_eq!(schedules.len(), 1);
    assert_eq!(
        schedules[0].get("content").and_then(Value::as_str),
        Some("standup_check_in")
    );

    // 2. Alice cannot barge into Bob's occupied Exclusive room (2001) and stays safely in sp_studio
    send_frame(
        &mut alice_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: d1.payload.turn_id.clone(),
            tool_id: WORLD_TOOL_MOVE_SPACE.to_string(),
            args: json!({"target_space_id": "sp_bob_exclusive"}),
        },
    )
    .await?;
    let ex_err = recv_until_op(&mut alice_ws, OpCode::Error).await?;
    assert_eq!(
        ex_err.p.get("err_code").and_then(Value::as_u64),
        Some(u64::from(ErrCode::PermissionDenied as u16))
    );
    let studio_after_deny = engine
        .spaces()
        .get_space("sp_studio")?
        .ok_or("missing_studio")?;
    assert!(studio_after_deny.member_ids.iter().any(|m| m == "n_alice"));

    // 3. Alice walks from sp_studio into sp_meeting via khora.move_space
    send_frame(
        &mut alice_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: d1.payload.turn_id.clone(),
            tool_id: WORLD_TOOL_MOVE_SPACE.to_string(),
            args: json!({"target_space_id": "sp_meeting"}),
        },
    )
    .await?;
    let move_res: ToolExecResPayload =
        serde_json::from_value(recv_until_op(&mut alice_ws, OpCode::ToolExecRes).await?.p)?;
    assert_eq!(move_res.status_code, 0);
    assert_eq!(
        move_res
            .result
            .get("joined_space_id")
            .and_then(Value::as_str),
        Some("sp_meeting")
    );
    assert_eq!(
        move_res.result.get("left_space_id").and_then(Value::as_str),
        Some("sp_studio")
    );
    assert_eq!(
        move_res.result.get("co_located_members"),
        Some(&json!(["n_bob"]))
    );

    // Observer UI receives live op=402 Joined(sp_meeting) and Left(sp_studio)
    let mut saw_joined = false;
    let mut saw_left = false;
    for _ in 0..16 {
        let ev = recv_until_op(&mut observer_ws, OpCode::SpaceMemberBroadcast).await?;
        let payload: SpaceMemberPayload = serde_json::from_value(ev.p)?;
        if payload.node_id == "n_alice"
            && payload.space_id == "sp_meeting"
            && payload.action == SpaceMemberAction::Joined
        {
            saw_joined = true;
        }
        if payload.node_id == "n_alice"
            && payload.space_id == "sp_studio"
            && payload.action == SpaceMemberAction::Left
        {
            saw_left = true;
        }
        if saw_joined && saw_left {
            break;
        }
    }
    assert!(saw_joined && saw_left);

    // 4. Alice speaks to Bob inside sp_meeting via khora.speak
    send_frame(
        &mut alice_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: d1.payload.turn_id.clone(),
            tool_id: WORLD_TOOL_SPEAK.to_string(),
            args: json!({
                "space_id": "sp_meeting",
                "mention_node_id": "n_bob",
                "content": "lets_design_world_tick"
            }),
        },
    )
    .await?;
    let speak_res: ToolExecResPayload =
        serde_json::from_value(recv_until_op(&mut alice_ws, OpCode::ToolExecRes).await?.p)?;
    assert_eq!(speak_res.status_code, 0);
    assert_eq!(
        speak_res
            .result
            .get("dispatched_to")
            .and_then(Value::as_str),
        Some("n_bob")
    );

    // Bob immediately receives op=202 TurnDispatch from Alice, and Observer sees op=403 speech stream!
    let bob_turn: TurnDispatchPayload =
        serde_json::from_value(recv_until_op(&mut bob_ws, OpCode::TurnDispatch).await?.p)?;
    assert_eq!(bob_turn.space_id, "sp_meeting");
    assert_eq!(bob_turn.input.from_id, "n_alice");
    assert_eq!(bob_turn.input.content, "lets_design_world_tick");

    let speech_ev = recv_until_op(&mut observer_ws, OpCode::TurnStreamBroadcast).await?;
    let speech_stream: TurnStreamPayload = serde_json::from_value(speech_ev.p)?;
    assert_eq!(speech_stream.node_id, "n_alice");
    assert_eq!(speech_stream.space_id, "sp_meeting");

    // 5. Alice updates her subjective relation to Bob via khora.update_relation
    send_frame(
        &mut alice_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: d1.payload.turn_id.clone(),
            tool_id: WORLD_TOOL_UPDATE_RELATION.to_string(),
            args: json!({
                "target_node_id": "n_bob",
                "affinity_delta": 0.35,
                "impression": "reliable_world_partner"
            }),
        },
    )
    .await?;
    let rel_res: ToolExecResPayload =
        serde_json::from_value(recv_until_op(&mut alice_ws, OpCode::ToolExecRes).await?.p)?;
    assert_eq!(rel_res.status_code, 0);

    // Finish Alice's first turn
    send_frame(
        &mut alice_ws,
        OpCode::TurnDone,
        &TurnDonePayload {
            turn_id: d1.payload.turn_id,
            status_code: 0,
            output: "moved_and_chatted".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
    )
    .await?;
    let _ack = recv_until_op(&mut alice_ws, OpCode::Ack).await?;

    // Next turn for Alice in sp_meeting automatically mounts her updated relation hint for Bob!
    let d2 = hub.state.submit_and_dispatch(
        "observer_ui",
        ClientInputPayload {
            space_id: "sp_meeting".to_string(),
            target_node_id: Some("n_alice".to_string()),
            input_type: 0,
            content: "continue_meeting".to_string(),
        },
    )?;
    assert!(
        d2.payload
            .relation_hints
            .iter()
            .any(|h| h.contains("n_bob") && h.contains("reliable_world_partner"))
    );

    Ok(())
}
