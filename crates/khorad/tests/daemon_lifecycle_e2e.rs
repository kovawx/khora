//! End-to-end integration tests for `khorad` Phase 4A 24/7 daemon lifecycle:
//! 1. Idle auto-sleep (`2 -> 5, reason=101`) + event-driven auto-wake (`5 -> 2, reason=102`) + `op=202` dispatch
//! 2. Heartbeat timeout watchdog (`3 -> 1, reason=302`), capability-matched handoff over live WS, and `err_code=3002`
//! 3. Live 0-Token memory decay sweep demoting aged cards out of `TurnDispatchPayload.recalled_cards`

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_core::HubEngine;
use khora_proto::{
    AckPayload, ClientInputPayload, CorePayload, EmpiricalStats, Envelope, ErrCode, ErrorBody,
    FeatureFlags, GovPolicy, HeartbeatPayload, LifecycleState, MemScope, MemWriteReqPayload,
    MemWriteResPayload, NodeContract, NodeKind, NodeMeta, OpCode, PROTOCOL_VERSION, ReasonCode,
    RegisterPayload, Space, SpaceType, StateChangePayload, TokenRole, TurnDispatchPayload,
    WelcomePayload,
};
use khorad::{HubState, TokenStore, build_router};
use serde::Serialize;
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type WsClient = WebSocketStream<MaybeTlsStream<TcpStream>>;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ADMIN_TOKEN: &str = "khora_admin_4a_0";
const NODE_TOKEN: &str = "khora_node_4a_1";
const CLIENT_TOKEN: &str = "khora_client_4a_2";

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

fn make_profile(
    node_id: &str,
    flags: FeatureFlags,
    idle_sleep_sec: u32,
    cap_codes: Vec<u32>,
) -> NodeMeta {
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags: flags,
        contract: NodeContract {
            cap_codes,
            effective_ctx_tokens: 32_000,
            protocol_caps: 3,
            allowed_tools: vec!["fs.read".to_string()],
            approval_required_tools: Vec::new(),
            idle_sleep_sec,
            token_budget_daily: 100_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: "daemon_worker".to_string(),
            samples: Vec::new(),
        },
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    }
}

async fn spawn_test_hub() -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin_a", TokenRole::Admin)?;
    tokens.insert_token(NODE_TOKEN, "node_auth", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_b", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    engine.nodes().upsert_profile(make_profile(
        "node_sleep",
        FeatureFlags::AUTO_SLEEP,
        120,
        vec![1001],
    ))?;
    engine.nodes().upsert_profile(make_profile(
        "node_primary",
        FeatureFlags::empty(),
        0,
        vec![1001],
    ))?;
    engine.nodes().upsert_profile(make_profile(
        "node_peer",
        FeatureFlags::empty(),
        0,
        vec![1001, 1002],
    ))?;

    engine.create_space(Space {
        space_id: "sp_4a".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::SteppedTurn,
        member_ids: vec![
            "node_sleep".to_string(),
            "node_primary".to_string(),
            "node_peer".to_string(),
        ],
        shared_mem_scope_id: "mem_sp_4a".to_string(),
        stage_hint: Some("phase_4a".to_string()),
        max_turns: 20,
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
        ts: 1_796_200_000,
        p: serde_json::to_value(payload)?,
    };
    let wire = serde_json::to_string(&env)?;
    ws.send(Message::Text(wire.into())).await?;
    Ok(())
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

async fn register_node(ws: &mut WsClient, node_id: &str, seq: u64) -> TestResult<WelcomePayload> {
    send_ws_envelope(
        ws,
        OpCode::NodeRegister,
        seq,
        &RegisterPayload {
            node_id: node_id.to_string(),
            node_kind: NodeKind::ApiShell,
            cached_meta_version: 0,
            local_tools: vec!["fs.read".to_string()],
            quota_ratio: 1.0,
            load_ratio: 0.1,
            security_policy: None,
        },
    )
    .await?;
    let env = recv_ws_envelope(ws).await?;
    assert_eq!(env.op, OpCode::NodeWelcome);
    let welcome: WelcomePayload = serde_json::from_value(env.p)?;
    Ok(welcome)
}

#[tokio::test]
async fn idle_auto_sleep_2_to_5_and_event_wake_5_to_2_dispatches_202() -> TestResult {
    let hub = spawn_test_hub().await?;
    let mut client_b = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    let mut node_ws = connect_ws(hub.addr, "/v1/ws/node", NODE_TOKEN).await?;

    let welcome = register_node(&mut node_ws, "node_sleep", 1).await?;
    assert_eq!(welcome.lifecycle_state, LifecycleState::Idle);

    // Drain initial registration broadcast (0 -> 2).
    let reg_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(reg_bcast.op, OpCode::NodeStateBroadcast);

    // Deterministic sweep past idle_sleep_sec (120s) -> Idle(2) -> Sleeping(5), reason=101.
    let future_ts = hub.state.now_ts() + 200;
    let slept = hub.state.sweep_idle_sleep(future_ts)?;
    assert_eq!(slept.len(), 1);
    assert_eq!(slept[0].prev_state, LifecycleState::Idle);
    assert_eq!(slept[0].next_state, LifecycleState::Sleeping);
    assert_eq!(slept[0].reason_code, ReasonCode::IdleTimeout);

    // Client B receives op=401 (2 -> 5, reason=101).
    let sleep_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(sleep_bcast.op, OpCode::NodeStateBroadcast);
    assert_eq!(sleep_bcast.p["prev_state"], serde_json::json!(2));
    assert_eq!(sleep_bcast.p["next_state"], serde_json::json!(5));
    assert_eq!(sleep_bcast.p["reason_code"], serde_json::json!(101));

    // Client B sends op=201 targeting sleeping node_sleep.
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        10,
        &ClientInputPayload {
            space_id: "sp_4a".to_string(),
            target_node_id: Some("node_sleep".to_string()),
            input_type: 0,
            content: "wake_and_execute".to_string(),
        },
    )
    .await?;

    // Client B receives both op=900 Ack and op=401 wake broadcast (5 -> 2, reason=102).
    let mut saw_ack = false;
    let mut saw_wake_401 = false;
    let mut dispatched_turn_id = String::new();
    for _ in 0..2 {
        let env = recv_ws_envelope(&mut client_b).await?;
        match env.op {
            OpCode::Ack => {
                assert_eq!(env.ref_seq, Some(10));
                let ack: AckPayload = serde_json::from_value(env.p)?;
                dispatched_turn_id = ack.turn_id.ok_or("missing_turn_id")?;
                saw_ack = true;
            }
            OpCode::NodeStateBroadcast => {
                let sc: StateChangePayload = serde_json::from_value(env.p)?;
                assert_eq!(sc.node_id, "node_sleep");
                assert_eq!(sc.prev_state, LifecycleState::Sleeping);
                assert_eq!(sc.next_state, LifecycleState::Idle);
                assert_eq!(sc.reason_code, ReasonCode::EventWake);
                saw_wake_401 = true;
            }
            other => return Err(format!("unexpected_client_op:{other:?}").into()),
        }
    }
    assert!(saw_ack);
    assert!(saw_wake_401);

    // Woken node immediately receives op=202 TurnDispatch.
    let dispatch_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(dispatch_env.op, OpCode::TurnDispatch);
    let dispatch: TurnDispatchPayload = serde_json::from_value(dispatch_env.p)?;
    assert_eq!(dispatch.turn_id, dispatched_turn_id);
    assert_eq!(dispatch.input.content, "wake_and_execute");

    Ok(())
}

#[tokio::test]
async fn heartbeat_timeout_302_hands_off_pending_turn_and_rejects_timed_out_node() -> TestResult {
    let hub = spawn_test_hub().await?;
    let mut client_b = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    let mut primary_ws = connect_ws(hub.addr, "/v1/ws/node", NODE_TOKEN).await?;
    let mut peer_ws = connect_ws(hub.addr, "/v1/ws/node", NODE_TOKEN).await?;

    let _ = register_node(&mut primary_ws, "node_primary", 1).await?;
    let _ = recv_ws_envelope(&mut client_b).await?;
    let _ = register_node(&mut peer_ws, "node_peer", 1).await?;
    let _ = recv_ws_envelope(&mut client_b).await?;

    // Dispatch a turn to node_primary and transition it Idle(2) -> Busy(3).
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        20,
        &ClientInputPayload {
            space_id: "sp_4a".to_string(),
            target_node_id: Some("node_primary".to_string()),
            input_type: 0,
            content: "critical_build".to_string(),
        },
    )
    .await?;
    let ack_env = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(ack_env.op, OpCode::Ack);
    let ack: AckPayload = serde_json::from_value(ack_env.p)?;
    let turn_id = ack.turn_id.ok_or("missing_turn_id")?;

    let primary_dispatch = recv_ws_envelope(&mut primary_ws).await?;
    assert_eq!(primary_dispatch.op, OpCode::TurnDispatch);

    send_ws_envelope(
        &mut primary_ws,
        OpCode::NodeStateChange,
        2,
        &StateChangePayload {
            node_id: "node_primary".to_string(),
            space_id: Some("sp_4a".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Busy,
            reason_code: ReasonCode::EventWake,
            turn_id: Some(turn_id.clone()),
        },
    )
    .await?;
    let _ = recv_ws_envelope(&mut primary_ws).await?;
    let busy_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(busy_bcast.op, OpCode::NodeStateBroadcast);
    assert_eq!(busy_bcast.p["next_state"], serde_json::json!(3));

    // Keep node_peer fresh with a heartbeat while node_primary goes silent.
    let future_ts = hub.state.now_ts() + 120;
    hub.state.engine().handle_node_heartbeat(
        HeartbeatPayload {
            node_id: "node_peer".to_string(),
            lifecycle_state: LifecycleState::Idle,
            quota_ratio: 1.0,
            load_ratio: 0.1,
        },
        future_ts - 10,
    )?;

    // Watchdog sweep with timeout=60s transitions node_primary Busy(3) -> Offline(1) (reason=302).
    let timed_out = hub.state.sweep_heartbeat_timeouts(future_ts, 60)?;
    assert_eq!(timed_out.len(), 1);
    assert_eq!(timed_out[0].node_id, "node_primary");
    assert_eq!(timed_out[0].prev_state, LifecycleState::Busy);
    assert_eq!(timed_out[0].next_state, LifecycleState::Offline);
    assert_eq!(timed_out[0].reason_code, ReasonCode::HeartbeatTimeout);

    // Client B receives op=401 (3 -> 1, reason=302).
    let timeout_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(timeout_bcast.op, OpCode::NodeStateBroadcast);
    assert_eq!(timeout_bcast.p["prev_state"], serde_json::json!(3));
    assert_eq!(timeout_bcast.p["next_state"], serde_json::json!(1));
    assert_eq!(timeout_bcast.p["reason_code"], serde_json::json!(302));

    // Matching-capability peer node receives the handed-off turn via live WS op=202.
    let handoff_env = recv_ws_envelope(&mut peer_ws).await?;
    assert_eq!(handoff_env.op, OpCode::TurnDispatch);
    let handoff: TurnDispatchPayload = serde_json::from_value(handoff_env.p)?;
    assert_eq!(handoff.turn_id, turn_id);
    assert_eq!(handoff.input.content, "critical_build");

    // Subsequent dispatch targeting timed-out node_primary MUST fail with err_code=3002.
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        21,
        &ClientInputPayload {
            space_id: "sp_4a".to_string(),
            target_node_id: Some("node_primary".to_string()),
            input_type: 0,
            content: "retry_dead_node".to_string(),
        },
    )
    .await?;
    let err_env = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(err_env.op, OpCode::Error);
    assert_eq!(err_env.ref_seq, Some(21));
    let err_body: ErrorBody = serde_json::from_value(err_env.p)?;
    assert_eq!(err_body.err_code, ErrCode::NodeUnavailable);
    assert_eq!(err_body.err_code as u16, 3002);

    Ok(())
}

#[tokio::test]
async fn live_memory_decay_sweep_drops_aged_card_from_turn_dispatch_recall() -> TestResult {
    let hub = spawn_test_hub().await?;
    let mut client_b = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    let mut node_ws = connect_ws(hub.addr, "/v1/ws/node", NODE_TOKEN).await?;

    let _ = register_node(&mut node_ws, "node_primary", 1).await?;
    let _ = recv_ws_envelope(&mut client_b).await?;

    // Write a SpaceShared memory card over WS op=303.
    send_ws_envelope(
        &mut node_ws,
        OpCode::MemWriteReq,
        2,
        &MemWriteReqPayload {
            mem_scope: MemScope::SpaceShared,
            space_id: Some("sp_4a".to_string()),
            summary: "postgres replica failover port 5432".to_string(),
            entity_ids: vec!["svc_pg".to_string()],
            source_event_ids: Vec::new(),
            importance: 0.5,
        },
    )
    .await?;
    let write_env = recv_ws_envelope(&mut node_ws).await?;
    assert_eq!(write_env.op, OpCode::MemWriteRes);
    let write_res: MemWriteResPayload = serde_json::from_value(write_env.p)?;
    assert!(!write_res.card_id.is_empty());

    // First dispatch recalls the fresh card in TurnDispatchPayload.recalled_cards.
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        30,
        &ClientInputPayload {
            space_id: "sp_4a".to_string(),
            target_node_id: Some("node_primary".to_string()),
            input_type: 0,
            content: "check postgres replica port".to_string(),
        },
    )
    .await?;
    let _ = recv_ws_envelope(&mut client_b).await?;
    let first_dispatch: TurnDispatchPayload =
        serde_json::from_value(recv_ws_envelope(&mut node_ws).await?.p)?;
    assert_eq!(first_dispatch.recalled_cards.len(), 1);
    assert_eq!(first_dispatch.recalled_cards[0].card_id, write_res.card_id);

    // Run 0-Token memory decay sweep 60 days into the future -> card demotes to ColdArchive (2).
    let future_ts = hub.state.now_ts() + 60 * 86_400;
    let swept = hub.state.run_memory_decay_sweep(future_ts)?;
    assert_eq!(swept, 1);

    // Subsequent dispatch MUST NOT recall the demoted ColdArchive card.
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        31,
        &ClientInputPayload {
            space_id: "sp_4a".to_string(),
            target_node_id: Some("node_primary".to_string()),
            input_type: 0,
            content: "check postgres replica port".to_string(),
        },
    )
    .await?;
    let _ = recv_ws_envelope(&mut client_b).await?;
    let second_dispatch: TurnDispatchPayload =
        serde_json::from_value(recv_ws_envelope(&mut node_ws).await?.p)?;
    assert!(second_dispatch.recalled_cards.is_empty());

    Ok(())
}
