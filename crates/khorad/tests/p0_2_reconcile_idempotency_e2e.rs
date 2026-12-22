//! P0-2 End-to-End Regression Suite (Hub & Windows):
//! - Single active executor fencing on reconnect (old WS connection immediately evicted & rejected)
//! - Network disconnect / late-starting proxy delayed reconnect / duplicate dispatch deduplication
//! - Lost `op=204 TurnDone` ACK replay idempotency (zero double-counting)
//! - Hub restart + node reconnect reconciliation (SQLite persisted receipts & in-flight turns)
//! - Cross-node side-effect idempotency ("side-effect completed, ack lost" -> retry + node switch -> 1x effect)
//! - Unknown-outcome non-idempotent side-effect freeze -> pauses & requires human verification (no blind replay)

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use khora_core::{
    HubEngine, NodeReconcileRequest, RetrySafety, SideEffectDispositionCode,
    SideEffectHumanResolution, SideEffectReserveOutcome, SideEffectReserveRequest,
    SideEffectStatus,
};
use khora_proto::{
    ClientInputPayload, Envelope, ErrCode, GovPolicy, NodeKind, OpCode, PROTOCOL_VERSION,
    RegisterPayload, Space, SpaceType, TokenRole, TurnDonePayload, UsageStats,
};
use khorad::{HubState, TokenStore, build_router};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

struct TempDirGuard(PathBuf);
impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let seq = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("{prefix}_{}_{}_{}", std::process::id(), nanos, seq));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn spawn_live_hub(
    db_path: &std::path::Path,
) -> (
    String,
    Arc<HubEngine>,
    Arc<HubState>,
    tokio::task::JoinHandle<()>,
) {
    let engine = Arc::new(HubEngine::with_db_path(db_path).expect("hub db"));
    engine.hydrate_from_store().expect("hydrate");
    if engine
        .spaces()
        .get_space("sp_ops")
        .expect("get space")
        .is_none()
    {
        engine
            .create_space(Space {
                space_id: "sp_ops".to_string(),
                space_type: SpaceType::DynamicGroup,
                gov_policy: GovPolicy::Autonomous,
                member_ids: vec!["n_win".to_string(), "n_mac".to_string()],
                shared_mem_scope_id: "mem_ops".to_string(),
                stage_hint: None,
                max_turns: 100,
                token_budget_cap: 500_000,
                on_close_archive_mode: 0,
            })
            .expect("create space");
    }
    let tokens = Arc::new(TokenStore::new());
    tokens
        .insert_token("adm_p02", "admin_0", TokenRole::Admin)
        .expect("adm");
    tokens
        .insert_token("win_p02", "n_win", TokenRole::Node)
        .expect("win");
    tokens
        .insert_token("mac_p02", "n_mac", TokenRole::Node)
        .expect("mac");

    let state = Arc::new(HubState::new(Arc::clone(&engine), tokens));
    let app = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("127.0.0.1:{}", addr.port()), engine, state, handle)
}

async fn connect_and_register(
    host_port: &str,
    node_id: &str,
    token: &str,
    in_flight: Vec<String>,
) -> (
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    Envelope,
) {
    let url = format!("ws://{host_port}/v1/ws/node?token={token}");
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("ws connect");
    let mut reg_p = serde_json::to_value(RegisterPayload {
        node_id: node_id.to_string(),
        node_kind: NodeKind::ExternalAdapter,
        cached_meta_version: 0,
        local_tools: vec!["fs.read".to_string()],
        quota_ratio: 1.0,
        load_ratio: 0.1,
        security_policy: None,
    })
    .expect("reg json");
    if !in_flight.is_empty() {
        reg_p["in_flight_turn_ids"] = json!(in_flight);
    }
    let env = Envelope {
        v: PROTOCOL_VERSION,
        op: OpCode::NodeRegister,
        seq: 1,
        ref_seq: None,
        ts: 1_797_910_000,
        p: reg_p,
    };
    ws.send(Message::Text(serde_json::to_string(&env).unwrap().into()))
        .await
        .expect("send reg");
    let welcome_msg = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await
        .expect("welcome timeout")
        .expect("welcome stream")
        .expect("welcome frame");
    let welcome: Envelope = match welcome_msg {
        Message::Text(t) => serde_json::from_str(&t).expect("parse welcome"),
        other => panic!("unexpected frame: {other:?}"),
    };
    assert_eq!(welcome.op, OpCode::NodeWelcome);
    (ws, welcome)
}

async fn http_json(
    base_url: &str,
    method: &str,
    uri: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let client = reqwest::Client::new();
    let full = format!("{base_url}{uri}");
    let mut req = match method {
        "GET" => client.get(&full),
        "POST" => client.post(&full),
        "PUT" => client.put(&full),
        other => panic!("unsupported method {other}"),
    }
    .bearer_auth(token);
    if let Some(val) = body {
        req = req.json(&val);
    }
    let resp = req.send().await.expect("http send");
    let status = resp.status();
    let text = resp.text().await.expect("http text");
    let parsed = serde_json::from_str(&text).unwrap_or(Value::Null);
    (status, parsed)
}

#[tokio::test]
async fn p0_2_fencing_lost_ack_hub_restart_reconcile_and_cross_node_side_effect_idempotency() {
    let tmp = TempDirGuard::new("khora_p02_db");
    let db_path = tmp.path().join("hub_p02.db");

    // === Part 1: Single Active Executor Fencing + Duplicate Dispatch + Lost TurnDone ACK ===
    let (host1, engine1, state1, server1) = spawn_live_hub(&db_path).await;

    let (mut ws_old, w1) = connect_and_register(&host1, "n_win", "win_p02", Vec::new()).await;
    let epoch1 = w1.p["session_epoch"].as_u64().expect("epoch1");
    assert_eq!(epoch1, 1);

    // Reconnect from a newer connection for the SAME node_id -> old socket must be fenced/closed!
    let (mut ws_new, w2) = connect_and_register(&host1, "n_win", "win_p02", Vec::new()).await;
    let epoch2 = w2.p["session_epoch"].as_u64().expect("epoch2");
    assert!(epoch2 > epoch1);

    // Old socket receives Close (or is closed/rejected), and closing old socket MUST NOT disconnect ws_new!
    let old_next = tokio::time::timeout(Duration::from_secs(2), ws_old.next()).await;
    match old_next {
        Ok(Some(Ok(Message::Close(_)))) | Ok(None) | Ok(Some(Err(_))) => {}
        other => panic!("expected old connection to be fenced/closed, got {other:?}"),
    }
    drop(ws_old);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        state1.is_node_connected("n_win"),
        "new executor must stay connected after old socket closes"
    );

    // Duplicate dispatch deduplication using dispatch_key
    let now_ts = state1.now_ts();
    let (inst1, tid1, dup1) = engine1
        .submit_client_input_idempotent(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_ops".to_string(),
                target_node_id: Some("n_win".to_string()),
                input_type: 0,
                content: "build release".to_string(),
            },
            "disp:job-42",
            now_ts,
        )
        .expect("disp1");
    assert!(!dup1);
    let inst1 = inst1.expect("first dispatch");
    state1.send_dispatch(&inst1).expect("send disp1");

    let (inst_dup, tid_dup, dup2) = engine1
        .submit_client_input_idempotent(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_ops".to_string(),
                target_node_id: Some("n_win".to_string()),
                input_type: 0,
                content: "build release".to_string(),
            },
            "disp:job-42",
            now_ts + 1,
        )
        .expect("disp dup");
    assert!(dup2);
    assert!(inst_dup.is_none());
    assert_eq!(tid_dup, tid1);

    // Receive op=202 TurnDispatch on ws_new
    let disp_msg = tokio::time::timeout(Duration::from_secs(2), ws_new.next())
        .await
        .expect("disp timeout")
        .expect("disp stream")
        .expect("disp frame");
    let disp_env: Envelope = match disp_msg {
        Message::Text(t) => serde_json::from_str(&t).expect("parse disp"),
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(disp_env.op, OpCode::TurnDispatch);
    assert_eq!(disp_env.p["turn_id"], json!(tid1));

    // Send op=204 TurnDone (seq=10) -> Hub commits it
    let done_payload = TurnDonePayload {
        turn_id: tid1.clone(),
        status_code: 0,
        output: "release built cleanly".to_string(),
        usage: UsageStats {
            in_tokens: 200,
            cached_in_tokens: 0,
            out_tokens: 80,
            latency_ms: 500,
        },
        phases: Vec::new(),
    };
    let done_env1 = Envelope {
        v: PROTOCOL_VERSION,
        op: OpCode::TurnDone,
        seq: 10,
        ref_seq: None,
        ts: now_ts + 5,
        p: serde_json::to_value(&done_payload).unwrap(),
    };
    ws_new
        .send(Message::Text(
            serde_json::to_string(&done_env1).unwrap().into(),
        ))
        .await
        .expect("send done1");
    let ack1_msg = tokio::time::timeout(Duration::from_secs(2), ws_new.next())
        .await
        .expect("ack1 timeout")
        .expect("ack1 stream")
        .expect("ack1 frame");
    let ack1: Envelope = match ack1_msg {
        Message::Text(t) => serde_json::from_str(&t).unwrap(),
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(ack1.op, OpCode::Ack);
    assert_eq!(ack1.ref_seq, Some(10));
    assert_eq!(ack1.p["turn_id"], json!(tid1));

    // Simulate lost ACK / disconnect / late-starting proxy reconnect -> node replays EXACT same op=204 TurnDone (seq=11)!
    drop(ws_new);
    tokio::time::sleep(Duration::from_millis(80)).await;
    let (mut ws_reconn, _) = connect_and_register(&host1, "n_win", "win_p02", Vec::new()).await;
    let done_env_replay = Envelope {
        v: PROTOCOL_VERSION,
        op: OpCode::TurnDone,
        seq: 11,
        ref_seq: None,
        ts: now_ts + 25,
        p: serde_json::to_value(&done_payload).unwrap(),
    };
    ws_reconn
        .send(Message::Text(
            serde_json::to_string(&done_env_replay).unwrap().into(),
        ))
        .await
        .expect("send done replay");
    let ack2_msg = tokio::time::timeout(Duration::from_secs(2), ws_reconn.next())
        .await
        .expect("ack2 timeout")
        .expect("ack2 stream")
        .expect("ack2 frame");
    let ack2: Envelope = match ack2_msg {
        Message::Text(t) => serde_json::from_str(&t).unwrap(),
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(ack2.op, OpCode::Ack);
    assert_eq!(ack2.ref_seq, Some(11));
    assert_eq!(ack2.p["turn_id"], json!(tid1));
    // Verify tasks_total & space usage were NOT double-counted!
    let rec_after_replay = engine1.nodes().get_node("n_win").unwrap().unwrap();
    assert_eq!(rec_after_replay.meta.empirical.tasks_total, 1);
    assert_eq!(
        engine1.spaces().get_usage("sp_ops").unwrap().turns_executed,
        1
    );

    // === Part 2: Hub Restart + Node Reconnect Reconciliation ===
    let inst_inflight = engine1
        .submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_ops".to_string(),
                target_node_id: Some("n_win".to_string()),
                input_type: 0,
                content: "long job surviving hub restart".to_string(),
            },
            now_ts + 30,
        )
        .expect("dispatch inflight");
    let tid_inflight = inst_inflight.payload.turn_id.clone();

    // Shut down Hub #1 completely and boot fresh Hub #2 on the same SQLite DB file!
    drop(ws_reconn);
    server1.abort();
    drop(state1);
    drop(engine1);
    tokio::time::sleep(Duration::from_millis(80)).await;

    let (host2, engine2, _state2, server2) = spawn_live_hub(&db_path).await;
    // Node reconnects reporting tid_inflight still running + a stale turn_id that Hub doesn't own
    let (mut ws_after_restart, w_after) = connect_and_register(
        &host2,
        "n_win",
        "win_p02",
        vec![tid_inflight.clone(), "t_stale_999".to_string()],
    )
    .await;
    assert_eq!(w_after.p["stale_turn_ids"], json!(["t_stale_999"]));

    // Explicit reconcile API with both replayed completed turn (tid1) and still-running turn (tid_inflight)
    let (report, _) = engine2
        .reconcile_node_state(
            "n_win",
            NodeReconcileRequest {
                in_flight_turn_ids: vec![tid_inflight.clone()],
                completed_turns: vec![done_payload.clone()],
            },
            now_ts + 40,
        )
        .expect("reconcile");
    assert_eq!(report.reconciled_running, vec![tid_inflight.clone()]);
    assert_eq!(report.reconciled_idempotent_replays, vec![tid1.clone()]);

    // Now finish tid_inflight over WS on Hub #2 -> succeeds cleanly!
    let done_inflight = Envelope {
        v: PROTOCOL_VERSION,
        op: OpCode::TurnDone,
        seq: 20,
        ref_seq: None,
        ts: now_ts + 50,
        p: serde_json::to_value(TurnDonePayload {
            turn_id: tid_inflight.clone(),
            status_code: 0,
            output: "completed after hub restart".to_string(),
            usage: UsageStats {
                in_tokens: 50,
                cached_in_tokens: 0,
                out_tokens: 20,
                latency_ms: 100,
            },
            phases: Vec::new(),
        })
        .unwrap(),
    };
    ws_after_restart
        .send(Message::Text(
            serde_json::to_string(&done_inflight).unwrap().into(),
        ))
        .await
        .expect("send done inflight");
    let ack_inflight_msg = tokio::time::timeout(Duration::from_secs(2), ws_after_restart.next())
        .await
        .expect("ack inflight")
        .expect("stream")
        .expect("frame");
    let ack_inflight: Envelope = match ack_inflight_msg {
        Message::Text(t) => serde_json::from_str(&t).unwrap(),
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(ack_inflight.op, OpCode::Ack);
    assert_eq!(ack_inflight.p["turn_id"], json!(tid_inflight));
    drop(ws_after_restart);

    // Post-restart new turn MUST allocate a distinct turn ID (> tid1 and > tid_inflight) and
    // complete cleanly without being swallowed by historical tid1 receipt!
    let next_post_restart = engine2
        .submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_ops".to_string(),
                target_node_id: Some("n_win".to_string()),
                input_type: 0,
                content: "distinct post-restart job".to_string(),
            },
            now_ts + 51,
        )
        .expect("post-restart new dispatch");
    assert_ne!(next_post_restart.payload.turn_id, tid1);
    assert_ne!(next_post_restart.payload.turn_id, tid_inflight);
    let mut next_done = done_payload.clone();
    next_done.turn_id = next_post_restart.payload.turn_id.clone();
    next_done.output = "distinct post-restart work done".to_string();
    engine2
        .handle_turn_done_with_flows("n_win", next_done, now_ts + 52)
        .expect("post-restart turn done");
    assert!(
        engine2
            .nodes()
            .get_active_turn("n_win", &next_post_restart.payload.turn_id)
            .is_err(),
        "post-restart turn completion must settle and clear active_turns"
    );

    server2.abort();

    // === Part 3: Cross-Node Side-Effect Idempotency ("副作用已完成、回执未送达") + Unknown Freeze ===
    let simulated_publish_count = Arc::new(AtomicU32::new(0));
    let req_publish_win = SideEffectReserveRequest {
        idempotency_key: "publish:release-2026.12.21".to_string(),
        operation: "simulated_publish".to_string(),
        node_id: "n_win".to_string(),
        turn_id: Some("t_pub_1".to_string()),
        space_id: Some("sp_ops".to_string()),
        payload: json!({ "package": "khora-test-pkg", "version": "1.0.0" }),
        safety: RetrySafety::NonIdempotentUnknownFreeze,
    };

    // Attempt 1 on n_win: business effect executes ONCE, Hub commits, simulated ACK to caller is LOST!
    match engine2
        .reserve_side_effect(&req_publish_win, now_ts + 60)
        .expect("res1")
    {
        SideEffectReserveOutcome::ProceedExecute { .. } => {
            simulated_publish_count.fetch_add(1, Ordering::SeqCst);
            engine2
                .commit_side_effect(
                    "publish:release-2026.12.21",
                    Some("pub_receipt_001".to_string()),
                    json!({ "published": true }),
                    now_ts + 61,
                )
                .expect("commit");
        }
        other => panic!("expected ProceedExecute, got {other:?}"),
    }
    assert_eq!(simulated_publish_count.load(Ordering::SeqCst), 1);

    // Attempt 2: Retry on SAME node (n_win) after ACK loss -> ReplayedCommitted, business count stays 1!
    let r_retry = engine2
        .reserve_side_effect(&req_publish_win, now_ts + 65)
        .expect("res2");
    assert!(matches!(
        r_retry,
        SideEffectReserveOutcome::ReplayedCommitted { .. }
    ));
    assert_eq!(simulated_publish_count.load(Ordering::SeqCst), 1);

    // Attempt 3: Switch node to n_mac AFTER another Hub restart -> STILL ReplayedCommitted, business count STILL 1!
    drop(engine2);
    let engine3 = Arc::new(HubEngine::with_db_path(&db_path).expect("hub3"));
    engine3.hydrate_from_store().expect("hydrate3");
    let mut req_publish_mac = req_publish_win.clone();
    req_publish_mac.node_id = "n_mac".to_string();
    req_publish_mac.turn_id = Some("t_pub_2".to_string());
    match engine3
        .reserve_side_effect(&req_publish_mac, now_ts + 70)
        .expect("res3")
    {
        SideEffectReserveOutcome::ReplayedCommitted { record } => {
            assert_eq!(record.business_executions, 1);
            assert_eq!(record.first_node_id, "n_win");
            assert_eq!(record.last_attempt_node_id, "n_mac");
            assert_eq!(record.external_ref.as_deref(), Some("pub_receipt_001"));
        }
        other => panic!("expected ReplayedCommitted after node switch + restart, got {other:?}"),
    }
    assert_eq!(simulated_publish_count.load(Ordering::SeqCst), 1);

    // Also test real khora.space_post with idempotency_key across n_win -> n_mac -> strictly 1 message event!
    let _ = engine3.handle_node_register(
        RegisterPayload {
            node_id: "n_win".to_string(),
            node_kind: NodeKind::ExternalAdapter,
            cached_meta_version: 0,
            local_tools: Vec::new(),
            quota_ratio: 1.0,
            load_ratio: 0.1,
            security_policy: None,
        },
        now_ts + 75,
    );
    let _ = engine3.handle_node_register(
        RegisterPayload {
            node_id: "n_mac".to_string(),
            node_kind: NodeKind::ExternalAdapter,
            cached_meta_version: 0,
            local_tools: Vec::new(),
            quota_ratio: 1.0,
            load_ratio: 0.1,
            security_policy: None,
        },
        now_ts + 75,
    );
    let (m1, _) = engine3
        .execute_world_tool(
            "n_win",
            TokenRole::Node,
            Some("sp_ops"),
            khora_core::WORLD_TOOL_SPACE_POST,
            &json!({
                "space_id": "sp_ops",
                "content": "release published once",
                "idempotency_key": "msg:ops-release-1"
            }),
            now_ts + 76,
        )
        .expect("msg 1");
    assert_eq!(m1["idempotent_replay"], json!(false));
    let (m2, _) = engine3
        .execute_world_tool(
            "n_mac",
            TokenRole::Node,
            Some("sp_ops"),
            khora_core::WORLD_TOOL_SPACE_POST,
            &json!({
                "space_id": "sp_ops",
                "content": "release published once",
                "idempotency_key": "msg:ops-release-1"
            }),
            now_ts + 77,
        )
        .expect("msg 2 switch node");
    assert_eq!(m2["idempotent_replay"], json!(true));
    assert_eq!(m2["event_id"], m1["event_id"]);
    let posted_events: Vec<_> = engine3
        .poll_space_events("n_win", TokenRole::Node, "sp_ops", None, 50)
        .expect("poll")
        .into_iter()
        .filter(|e| e.payload.get("delta") == Some(&json!("release published once")))
        .collect();
    assert_eq!(posted_events.len(), 1);

    // === Part 4: Unknown Outcome Freeze via HTTP API -> Pauses & Requires Human Verification ===
    let tokens3 = Arc::new(TokenStore::new());
    tokens3
        .insert_token("adm_p02", "admin_0", TokenRole::Admin)
        .unwrap();
    tokens3
        .insert_token("win_p02", "n_win", TokenRole::Node)
        .unwrap();
    tokens3
        .insert_token("mac_p02", "n_mac", TokenRole::Node)
        .unwrap();
    let router3 = build_router(Arc::new(HubState::new(Arc::clone(&engine3), tokens3)));
    let listener3 = TcpListener::bind("127.0.0.1:0").await.expect("bind3");
    let port3 = listener3.local_addr().expect("addr3").port();
    let _server3 = tokio::spawn(async move {
        let _ = axum::serve(listener3, router3).await;
    });
    let app3 = format!("http://127.0.0.1:{port3}");

    // Execute with simulated unknown transport outcome -> freezes immediately!
    let (st, f1) = http_json(
        &app3,
        "POST",
        "/v1/effects/execute",
        "win_p02",
        Some(json!({
            "idempotency_key": "wire:transfer-77",
            "operation": "external_irreversible_publish",
            "space_id": "sp_ops",
            "payload": { "target": "prod-cdn", "release": "2.0" },
            "safety": RetrySafety::NonIdempotentUnknownFreeze as u8,
            "mode": "unknown_freeze",
            "freeze_reason": "socket_reset_before_http_response"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(f1["executed"], json!(false));
    assert_eq!(
        f1["disposition_code"],
        json!(SideEffectDispositionCode::FrozenPendingHumanVerification as u8)
    );

    // Retry on n_win AND failover to n_mac MUST BOTH refuse blind replay!
    for tok in ["win_p02", "mac_p02"] {
        let (st, replay) = http_json(
            &app3,
            "POST",
            "/v1/effects/execute",
            tok,
            Some(json!({
                "idempotency_key": "wire:transfer-77",
                "operation": "external_irreversible_publish",
                "space_id": "sp_ops",
                "payload": { "target": "prod-cdn", "release": "2.0" },
                "safety": RetrySafety::NonIdempotentUnknownFreeze as u8
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(replay["executed"], json!(false));
        assert_eq!(
            replay["disposition_code"],
            json!(SideEffectDispositionCode::FrozenPendingHumanVerification as u8)
        );
    }

    // Human admin verifies out-of-band that effect was NOT applied and authorizes retry
    let (st, res_val) = http_json(
        &app3,
        "POST",
        "/v1/effects/wire:transfer-77/resolve",
        "adm_p02",
        Some(json!({
            "resolution": SideEffectHumanResolution::ConfirmNotAppliedAllowRetry as u8
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        res_val["record"]["status"],
        json!(SideEffectStatus::HumanConfirmedNotApplied as u8)
    );

    // Now n_mac can execute cleanly ONCE!
    let (st, ok_exec) = http_json(
        &app3,
        "POST",
        "/v1/effects/execute",
        "mac_p02",
        Some(json!({
            "idempotency_key": "wire:transfer-77",
            "operation": "external_irreversible_publish",
            "space_id": "sp_ops",
            "payload": { "target": "prod-cdn", "release": "2.0" },
            "safety": RetrySafety::NonIdempotentUnknownFreeze as u8,
            "external_ref": "cdn_200_ok"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ok_exec["executed"], json!(true));
    assert_eq!(
        ok_exec["record"]["status"],
        json!(SideEffectStatus::Committed as u8)
    );
    assert_eq!(ok_exec["record"]["business_executions"], json!(1));
    assert_eq!(
        engine3.get_side_effect("wire:transfer-77").unwrap().status,
        SideEffectStatus::Committed
    );
    let _ = ErrCode::PermissionDenied;
    let _ = SideEffectHumanResolution::ConfirmCommitted;
}

async fn mcp_call_p02(
    base_url: &str,
    token: &str,
    tool_name: &str,
    args: Value,
) -> (StatusCode, Value) {
    http_json(
        base_url,
        "POST",
        "/v1/mcp",
        token,
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": args
            }
        })),
    )
    .await
}

#[tokio::test]
async fn p0_2_real_entrypoints_idempotency_concurrency_cross_node_and_restart() {
    let tmp = TempDirGuard::new("khora_p02_real_entries");
    let db_path = tmp.path().join("hub_entries.db");
    let (host1, engine1, state1, server1) = spawn_live_hub(&db_path).await;
    let app1 = format!("http://{host1}");

    let (mut ws_win, _) = connect_and_register(&host1, "n_win", "win_p02", Vec::new()).await;
    let (_ws_mac, _) = connect_and_register(&host1, "n_mac", "mac_p02", Vec::new()).await;

    // 1. Real HTTP POST /v1/input with Idempotency-Key header: concurrent duplicate calls produce strictly ONE turn & ONE op=202!
    let client = reqwest::Client::new();
    let url = format!("{app1}/v1/input");
    let body = json!({
        "space_id": "sp_ops",
        "target_node_id": "n_win",
        "input_type": 0,
        "content": "idempotent http input"
    });
    let req_a = client
        .post(&url)
        .bearer_auth("adm_p02")
        .header("Idempotency-Key", "http-input-key-1")
        .json(&body)
        .send();
    let req_b = client
        .post(&url)
        .bearer_auth("adm_p02")
        .header("Idempotency-Key", "http-input-key-1")
        .json(&body)
        .send();
    let (resp_a, resp_b) = tokio::join!(req_a, req_b);
    let resp_a = resp_a.expect("resp_a");
    let resp_b = resp_b.expect("resp_b");
    assert_eq!(resp_a.status(), StatusCode::OK);
    assert_eq!(resp_b.status(), StatusCode::OK);
    let ack_a: Value = resp_a.json().await.expect("json a");
    let ack_b: Value = resp_b.json().await.expect("json b");
    assert_eq!(ack_a["turn_id"], ack_b["turn_id"]);
    let http_turn_id = ack_a["turn_id"].as_str().expect("tid").to_string();

    // Only ONE op=202 TurnDispatch frame delivered to n_win!
    let disp1 = tokio::time::timeout(Duration::from_secs(2), ws_win.next())
        .await
        .expect("disp1")
        .expect("stream")
        .expect("frame");
    let disp_env: Envelope = match disp1 {
        Message::Text(t) => serde_json::from_str(&t).unwrap(),
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(disp_env.op, OpCode::TurnDispatch);
    assert_eq!(disp_env.p["turn_id"], json!(http_turn_id));
    let extra = tokio::time::timeout(Duration::from_millis(120), ws_win.next()).await;
    assert!(
        extra.is_err(),
        "duplicate HTTP /v1/input must NOT send a second op=202"
    );

    // 2. Real WS Client op=201 ClientInput with idempotency_key -> deduplicated!
    let ws_client_url = format!("ws://{host1}/v1/ws/client?token=adm_p02");
    let (mut ws_cli, _) = tokio_tungstenite::connect_async(&ws_client_url)
        .await
        .expect("ws client");
    for seq in [1_u64, 2_u64] {
        let env = Envelope {
            v: PROTOCOL_VERSION,
            op: OpCode::ClientInput,
            seq,
            ref_seq: None,
            ts: state1.now_ts(),
            p: json!({
                "space_id": "sp_ops",
                "target_node_id": "n_mac",
                "input_type": 0,
                "content": "idempotent ws input",
                "idempotency_key": "ws-input-key-1"
            }),
        };
        ws_cli
            .send(Message::Text(serde_json::to_string(&env).unwrap().into()))
            .await
            .expect("send ws input");
    }
    let mut ws_tids = Vec::new();
    while ws_tids.len() < 2 {
        let m = tokio::time::timeout(Duration::from_secs(2), ws_cli.next())
            .await
            .expect("ws ack")
            .expect("stream")
            .expect("frame");
        if let Message::Text(t) = m {
            let e: Envelope = serde_json::from_str(&t).unwrap();
            if e.op == OpCode::Ack {
                ws_tids.push(e.p["turn_id"].as_str().unwrap().to_string());
            }
        }
    }
    assert_eq!(ws_tids[0], ws_tids[1]);

    // 3. Real MCP /v1/mcp khora_space_post: concurrent same-node + cross-node retry -> strictly 1 space event!
    let post_args = json!({
        "space_id": "sp_ops",
        "content": "mcp once across concurrency and nodes",
        "idempotency_key": "mcp-post-key-1"
    });
    let (r1, r2) = tokio::join!(
        mcp_call_p02(&app1, "win_p02", "khora_space_post", post_args.clone()),
        mcp_call_p02(&app1, "win_p02", "khora_space_post", post_args.clone()),
    );
    assert_eq!(r1.0, StatusCode::OK);
    assert_eq!(r2.0, StatusCode::OK);
    assert_eq!(r1.1["result"]["isError"], json!(false));
    assert_eq!(r2.1["result"]["isError"], json!(false));
    assert_eq!(
        r1.1["result"]["structuredContent"]["event_id"],
        r2.1["result"]["structuredContent"]["event_id"]
    );
    // Cross-node retry from n_mac with same idempotency_key
    let (st_mac, r_mac) =
        mcp_call_p02(&app1, "mac_p02", "khora_space_post", post_args.clone()).await;
    assert_eq!(st_mac, StatusCode::OK);
    assert_eq!(r_mac["result"]["isError"], json!(false));
    assert_eq!(
        r_mac["result"]["structuredContent"]["idempotent_replay"],
        json!(true)
    );
    assert_eq!(
        r_mac["result"]["structuredContent"]["event_id"],
        r1.1["result"]["structuredContent"]["event_id"]
    );

    // 4. Real MCP /v1/mcp khora_speak with idempotency_key -> strictly 1 event!
    let speak_args = json!({
        "space_id": "sp_ops",
        "content": "mcp speak once",
        "expect_reply": false,
        "idempotency_key": "mcp-speak-key-1"
    });
    let (_, sp1) = mcp_call_p02(&app1, "win_p02", "khora_speak", speak_args.clone()).await;
    let (_, sp2) = mcp_call_p02(&app1, "mac_p02", "khora_speak", speak_args.clone()).await;
    assert_eq!(sp1["result"]["isError"], json!(false));
    assert_eq!(sp2["result"]["isError"], json!(false));
    assert_eq!(
        sp1["result"]["structuredContent"]["event_id"],
        sp2["result"]["structuredContent"]["event_id"]
    );
    assert_eq!(
        sp2["result"]["structuredContent"]["idempotent_replay"],
        json!(true)
    );

    // 5. Restart Hub on same SQLite DB -> replay of BOTH HTTP /v1/input and MCP khora_space_post still deduplicated!
    drop(ws_win);
    drop(ws_cli);
    server1.abort();
    drop(state1);
    drop(engine1);
    tokio::time::sleep(Duration::from_millis(80)).await;

    let (host2, engine2, _state2, server2) = spawn_live_hub(&db_path).await;
    let app2 = format!("http://{host2}");
    let (_ws_win2, _) =
        connect_and_register(&host2, "n_win", "win_p02", vec![http_turn_id.clone()]).await;

    let resp_after_restart = client
        .post(format!("{app2}/v1/input"))
        .bearer_auth("adm_p02")
        .header("Idempotency-Key", "http-input-key-1")
        .json(&body)
        .send()
        .await
        .expect("post after restart");
    assert_eq!(resp_after_restart.status(), StatusCode::OK);
    let ack_after_restart: Value = resp_after_restart.json().await.expect("json");
    assert_eq!(ack_after_restart["turn_id"], json!(http_turn_id));

    let (_, r_post_restart) = mcp_call_p02(&app2, "win_p02", "khora_space_post", post_args).await;
    assert_eq!(r_post_restart["result"]["isError"], json!(false));
    assert_eq!(
        r_post_restart["result"]["structuredContent"]["idempotent_replay"],
        json!(true)
    );

    let post_count = engine2
        .poll_space_events("n_win", TokenRole::Node, "sp_ops", None, 50)
        .expect("poll")
        .into_iter()
        .filter(|e| e.payload.get("delta") == Some(&json!("mcp once across concurrency and nodes")))
        .count();
    assert_eq!(
        post_count, 1,
        "MCP khora_space_post must persist strictly 1 event across concurrency, node switch, and restart"
    );

    let speak_count = engine2
        .poll_space_events("n_win", TokenRole::Node, "sp_ops", None, 50)
        .expect("poll")
        .into_iter()
        .filter(|e| e.payload.get("delta") == Some(&json!("mcp speak once")))
        .count();
    assert_eq!(
        speak_count, 1,
        "MCP khora_speak must persist strictly 1 event"
    );

    server2.abort();
}

#[tokio::test]
async fn p0_2_storage_write_failure_fault_injection_propagates_error_and_rolls_back() {
    let tmp = TempDirGuard::new("khora_p02_fault_inj");
    let db_path = tmp.path().join("hub_fault.db");
    let (host, engine, _state, server) = spawn_live_hub(&db_path).await;
    let (_ws, _) = connect_and_register(&host, "n_win", "win_p02", Vec::new()).await;
    let now_ts = 1_797_950_000_i64;

    // Reserve a key normally first so we can also test commit_side_effect write failure
    let req_ok = SideEffectReserveRequest {
        idempotency_key: "fault-commit-key".to_string(),
        operation: "simulated_publish".to_string(),
        node_id: "n_win".to_string(),
        turn_id: None,
        space_id: Some("sp_ops".to_string()),
        payload: json!({ "v": 1 }),
        safety: RetrySafety::NonIdempotentUnknownFreeze,
    };
    assert!(matches!(
        engine
            .reserve_side_effect(&req_ok, now_ts)
            .expect("reserve"),
        SideEffectReserveOutcome::ProceedExecute { .. }
    ));

    // Inject persistent storage write failure!
    engine.set_ext_write_fault_injection(true);

    // 1. reserve_side_effect must FAIL (not silently succeed) and roll back in-memory ledger!
    let req_fail = SideEffectReserveRequest {
        idempotency_key: "fault-reserve-key".to_string(),
        operation: "simulated_publish".to_string(),
        node_id: "n_win".to_string(),
        turn_id: None,
        space_id: Some("sp_ops".to_string()),
        payload: json!({ "v": 2 }),
        safety: RetrySafety::NonIdempotentUnknownFreeze,
    };
    assert_eq!(
        engine.reserve_side_effect(&req_fail, now_ts + 1),
        Err(ErrCode::InternalError)
    );
    assert!(
        engine.get_side_effect("fault-reserve-key").is_none(),
        "failed reserve must roll back in-memory ledger"
    );

    // 2. commit_side_effect must FAIL and NOT falsely mark in-memory record Committed!
    assert_eq!(
        engine.commit_side_effect(
            "fault-commit-key",
            Some("ext_1".to_string()),
            json!({}),
            now_ts + 2
        ),
        Err(ErrCode::InternalError)
    );
    assert_eq!(
        engine.get_side_effect("fault-commit-key").unwrap().status,
        SideEffectStatus::InFlight,
        "failed commit must roll back status to InFlight"
    );

    // 3. submit_client_input_idempotent must FAIL and NOT leave orphaned active turn!
    assert_eq!(
        engine.submit_client_input_idempotent(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_ops".to_string(),
                target_node_id: Some("n_win".to_string()),
                input_type: 0,
                content: "should fail on storage error".to_string(),
            },
            "fault-disp-key",
            now_ts + 3,
        ),
        Err(ErrCode::InternalError)
    );
    assert!(
        engine
            .nodes()
            .get_node("n_win")
            .unwrap()
            .unwrap()
            .active_turns
            .is_empty(),
        "failed persistence must not leave active turn"
    );

    // Clear fault injection -> normal commit succeeds cleanly!
    engine.set_ext_write_fault_injection(false);
    let committed = engine
        .commit_side_effect(
            "fault-commit-key",
            Some("ext_1".to_string()),
            json!({ "ok": true }),
            now_ts + 10,
        )
        .expect("commit succeeds once storage recovers");
    assert_eq!(committed.status, SideEffectStatus::Committed);

    server.abort();
}

#[tokio::test]
async fn p0_2_r3_send_failure_retry_payload_conflict_and_cross_node_dedup() {
    let tmp = TempDirGuard::new("khora_p02_r3_dispatch");
    let db_path = tmp.path().join("hub_p02_r3.db");
    let (host, engine, state, server) = spawn_live_hub(&db_path).await;
    let app = format!("http://{host}");
    let url = format!("{app}/v1/input");
    let client = reqwest::Client::new();

    let (_ws_win, _) = connect_and_register(&host, "n_win", "win_p02", Vec::new()).await;
    let (_ws_mac, _) = connect_and_register(&host, "n_mac", "mac_p02", Vec::new()).await;

    // 1. Deterministic pre-transport send failure (closed channel) -> HTTP 503 -> reconnect ->
    //    same key & same payload actually delivers op=202 ONCE!
    let (dead_tx, dead_rx) = tokio::sync::mpsc::channel(1);
    drop(dead_rx);
    state.bind_node_conn("n_win", 999_999, dead_tx).unwrap();

    let body = json!({
        "space_id": "sp_ops",
        "target_node_id": "n_win",
        "input_type": 0,
        "content": "deliver once after transient send failure"
    });
    let first = client
        .post(&url)
        .bearer_auth("adm_p02")
        .header("Idempotency-Key", "r3-send-fail-key")
        .json(&body)
        .send()
        .await
        .expect("first send");
    assert_eq!(first.status(), StatusCode::SERVICE_UNAVAILABLE);

    // Reconnect n_win and retry with identical key + body -> MUST deliver op=202!
    let (mut retry_ws, _) = connect_and_register(&host, "n_win", "win_p02", Vec::new()).await;
    let second = client
        .post(&url)
        .bearer_auth("adm_p02")
        .header("Idempotency-Key", "r3-send-fail-key")
        .json(&body)
        .send()
        .await
        .expect("second send");
    assert_eq!(second.status(), StatusCode::OK);
    let ack2: Value = second.json().await.expect("ack2");
    let delivered_tid = ack2["turn_id"].as_str().expect("tid2").to_string();

    let mut received_202 = false;
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(Ok(Message::Text(t))) = retry_ws.next().await {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v["op"] == 202 && v["p"]["turn_id"] == json!(delivered_tid) {
                received_202 = true;
                break;
            }
        }
    })
    .await;
    assert!(
        received_202,
        "retry after deterministic send failure MUST deliver op=202 once"
    );

    // 2. Legitimate cross-node target failover with SAME key & SAME logical payload deduplicates!
    let mut failover_body = body.clone();
    failover_body["target_node_id"] = json!("n_mac");
    let failover = client
        .post(&url)
        .bearer_auth("adm_p02")
        .header("Idempotency-Key", "r3-send-fail-key")
        .json(&failover_body)
        .send()
        .await
        .expect("failover send");
    assert_eq!(failover.status(), StatusCode::OK);
    let ack_failover: Value = failover.json().await.expect("ack_failover");
    assert_eq!(ack_failover["turn_id"], json!(delivered_tid));

    // 3. Same key with DIFFERENT business content MUST fail explicitly (HTTP 400), NOT ack old turn!
    let mut diff_content = body.clone();
    diff_content["content"] = json!("completely different logical task");
    let conflict = client
        .post(&url)
        .bearer_auth("adm_p02")
        .header("Idempotency-Key", "r3-send-fail-key")
        .json(&diff_content)
        .send()
        .await
        .expect("conflict send");
    assert_eq!(conflict.status(), StatusCode::BAD_REQUEST);

    // 4. Same key with DIFFERENT space_id MUST fail explicitly (HTTP 400)!
    let mut diff_space = body.clone();
    diff_space["space_id"] = json!("sp_other");
    let space_conflict = client
        .post(&url)
        .bearer_auth("adm_p02")
        .header("Idempotency-Key", "r3-send-fail-key")
        .json(&diff_space)
        .send()
        .await
        .expect("space conflict");
    assert_eq!(space_conflict.status(), StatusCode::BAD_REQUEST);

    // 5. Unknown delivery state (Reserved persisted, never marked Dispatched) MUST NOT blindly
    //    replay and MUST NOT falsely return HTTP 200!
    let unknown_body = json!({
        "space_id": "sp_ops",
        "target_node_id": "n_mac",
        "input_type": 0,
        "content": "ambiguous delivery after crash"
    });
    let reserved = engine
        .reserve_client_input_dispatch(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_ops".to_string(),
                target_node_id: Some("n_mac".to_string()),
                input_type: 0,
                content: "ambiguous delivery after crash".to_string(),
            },
            "r3-unknown-reserved-key",
            state.now_ts(),
        )
        .expect("reserve");
    assert!(reserved.dispatch.is_some());
    let ambiguous_retry = client
        .post(&url)
        .bearer_auth("adm_p02")
        .header("Idempotency-Key", "r3-unknown-reserved-key")
        .json(&unknown_body)
        .send()
        .await
        .expect("ambiguous retry");
    assert_eq!(
        ambiguous_retry.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "ambiguous Reserved delivery must refuse blind replay and refuse false 200"
    );

    drop(retry_ws);
    server.abort();
}

#[tokio::test]
async fn p0_2_r4_unknown_delivery_restart_frozen_turn_reconcile_and_orphan_side_effect() {
    let tmp = TempDirGuard::new("khora_p02_r4_reconcile");
    let db_path = tmp.path().join("hub_r4.db");

    // 1. Op=202 sent over WS before mark_dispatch_delivered persists -> Hub restart -> empty
    //    reconcile MUST freeze as unknown (NOT DeliveryFailed / NOT requeueable) so cross-node
    //    retry cannot duplicate the simulated message!
    let (host1, engine1, state1, server1) = spawn_live_hub(&db_path).await;
    let (mut ws_win1, _) = connect_and_register(&host1, "n_win", "win_p02", Vec::new()).await;
    let input = ClientInputPayload {
        space_id: "sp_ops".to_string(),
        target_node_id: Some("n_win".to_string()),
        input_type: 0,
        content: "r4 simulated non-idempotent message".to_string(),
    };
    let key = "r4-unknown-delivery-key";
    let first = engine1
        .reserve_client_input_dispatch("admin_0", input.clone(), key, state1.now_ts())
        .expect("reserve");
    state1
        .send_dispatch(first.dispatch.as_ref().expect("dispatch"))
        .expect("send op202");
    let frame_msg = tokio::time::timeout(Duration::from_secs(2), ws_win1.next())
        .await
        .expect("recv timeout")
        .expect("stream")
        .expect("frame");
    let frame_val: Value = match frame_msg {
        Message::Text(t) => serde_json::from_str(&t).expect("json"),
        other => panic!("unexpected frame: {other:?}"),
    };
    assert_eq!(frame_val["op"], json!(202));
    assert_eq!(frame_val["p"]["turn_id"], json!(first.turn_id));
    let mut simulated_messages = vec![first.turn_id.clone()];

    // Crash Hub before mark_dispatch_delivered persists!
    drop(ws_win1);
    server1.abort();
    let _ = server1.await;
    drop(state1);
    drop(engine1);
    tokio::time::sleep(Duration::from_millis(80)).await;

    let (host2, engine2, state2, server2) = spawn_live_hub(&db_path).await;
    let (_ws_win2, _) = connect_and_register(&host2, "n_win", "win_p02", Vec::new()).await;
    let (mut ws_mac2, _) = connect_and_register(&host2, "n_mac", "mac_p02", Vec::new()).await;
    let base2 = format!("http://{host2}");
    let client = reqwest::Client::new();
    let mut retry_input = input.clone();
    retry_input.target_node_id = Some("n_mac".to_string());

    let pre_rec = client
        .post(format!("{base2}/v1/input"))
        .bearer_auth("adm_p02")
        .header("Idempotency-Key", key)
        .json(&retry_input)
        .send()
        .await
        .expect("pre reconcile retry");
    assert_eq!(pre_rec.status(), StatusCode::SERVICE_UNAVAILABLE);

    let (st, report) = http_json(
        &base2,
        "POST",
        "/v1/nodes/n_win/reconcile",
        "win_p02",
        Some(json!({ "in_flight_turn_ids": [], "completed_turns": [] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        report["reconciled_frozen_unknown"]
            .as_array()
            .is_some_and(|arr| arr
                .iter()
                .any(|v| v.as_str() == Some(first.turn_id.as_str()))),
        "missing Reserved turn must classify as reconciled_frozen_unknown: {report:?}"
    );
    assert!(
        report["reconciled_missing_requeueable"]
            .as_array()
            .is_some_and(|arr| arr.is_empty()),
        "missing Reserved turn must NOT classify as requeueable: {report:?}"
    );

    let post_rec = client
        .post(format!("{base2}/v1/input"))
        .bearer_auth("adm_p02")
        .header("Idempotency-Key", key)
        .json(&retry_input)
        .send()
        .await
        .expect("post reconcile retry");
    assert_eq!(post_rec.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        tokio::time::timeout(Duration::from_millis(200), ws_mac2.next())
            .await
            .is_err(),
        "mac must NOT receive duplicate op=202 while outcome is unknown"
    );
    assert_eq!(simulated_messages.len(), 1);

    // Operator explicitly verifies out-of-band that message WAS committed -> replay without duplicate!
    let resolved_disp = engine2
        .resolve_frozen_dispatch(
            key,
            "admin_0",
            SideEffectHumanResolution::ConfirmCommitted,
            state2.now_ts() + 5,
        )
        .expect("resolve frozen dispatch");
    assert_eq!(
        resolved_disp.delivery_status,
        khora_core::DispatchDeliveryStatus::Completed
    );
    let post_resolve = client
        .post(format!("{base2}/v1/input"))
        .bearer_auth("adm_p02")
        .header("Idempotency-Key", key)
        .json(&retry_input)
        .send()
        .await
        .expect("post resolve retry");
    assert_eq!(post_resolve.status(), StatusCode::OK);
    let post_resolve_body: Value = post_resolve.json().await.expect("json");
    assert_eq!(post_resolve_body["turn_id"], json!(first.turn_id));
    assert_eq!(post_resolve_body["status_code"], json!(0));
    assert!(
        tokio::time::timeout(Duration::from_millis(200), ws_mac2.next())
            .await
            .is_err(),
        "confirmed committed dispatch must replay without sending op=202"
    );

    // 2. Turn with UnknownFrozen side effect linked by turn_id MUST report reconciled_frozen_unknown
    //    (even when PersistedInFlightTurn originally had linked_side_effect_key=None).
    let disp2 = state2
        .submit_and_dispatch(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_ops".to_string(),
                target_node_id: Some("n_mac".to_string()),
                input_type: 0,
                content: "r4 frozen turn reconcile".to_string(),
            },
        )
        .expect("disp2");
    let tid2 = disp2.payload.turn_id.clone();
    let _ = tokio::time::timeout(Duration::from_secs(2), ws_mac2.next())
        .await
        .expect("recv disp2");
    let se_req = SideEffectReserveRequest {
        idempotency_key: "r4-publish-frozen".to_string(),
        operation: "simulated_publish".to_string(),
        node_id: "n_mac".to_string(),
        turn_id: Some(tid2.clone()),
        space_id: Some("sp_ops".to_string()),
        payload: json!({ "item": 42 }),
        safety: RetrySafety::NonIdempotentUnknownFreeze,
    };
    assert!(matches!(
        engine2
            .reserve_side_effect(&se_req, state2.now_ts())
            .expect("reserve se"),
        SideEffectReserveOutcome::ProceedExecute { .. }
    ));
    let frozen = engine2
        .mark_side_effect_unknown(&se_req.idempotency_key, "lost receipt", state2.now_ts())
        .expect("mark unknown")
        .expect("frozen record");
    assert_eq!(frozen.status, SideEffectStatus::UnknownFrozen);
    let (rep2, _) = engine2
        .reconcile_node_state("n_mac", NodeReconcileRequest::default(), state2.now_ts())
        .expect("reconcile frozen");
    assert!(rep2.reconciled_frozen_unknown.contains(&tid2));
    assert!(!rep2.reconciled_missing_requeueable.contains(&tid2));
    simulated_messages.push(tid2);
    assert_eq!(simulated_messages.len(), 2);

    drop(ws_mac2);
    server2.abort();
    let _ = server2.await;
    drop(state2);
    drop(engine2);

    // 3. Orphaned InFlight non-idempotent side effect across Hub restart MUST hydrate as
    //    UnknownFrozen (NOT spin in InFlightConflict) and accept human ConfirmCommitted!
    let orphan_db = tmp.path().join("hub_orphan.db");
    let mut orphan_req = SideEffectReserveRequest {
        idempotency_key: "r4-orphan-effect".to_string(),
        operation: "simulated_publish".to_string(),
        node_id: "n_win".to_string(),
        turn_id: Some("t_orphan".to_string()),
        space_id: Some("sp_ops".to_string()),
        payload: json!({ "item": 99 }),
        safety: RetrySafety::NonIdempotentUnknownFreeze,
    };
    let eng_a = HubEngine::with_db_path(&orphan_db).expect("open a");
    eng_a.hydrate_from_store().expect("hydrate a");
    assert!(matches!(
        eng_a
            .reserve_side_effect(&orphan_req, 100)
            .expect("reserve orphan"),
        SideEffectReserveOutcome::ProceedExecute { .. }
    ));
    drop(eng_a);

    let eng_b = HubEngine::with_db_path(&orphan_db).expect("open b");
    eng_b.hydrate_from_store().expect("hydrate b");
    orphan_req.node_id = "n_mac".to_string();
    let replay = eng_b
        .reserve_side_effect(&orphan_req, 100 + 86_400)
        .expect("replay orphan");
    assert!(matches!(
        replay,
        SideEffectReserveOutcome::FrozenPendingHumanVerification { .. }
    ));
    let resolved = eng_b
        .resolve_frozen_side_effect(
            &orphan_req.idempotency_key,
            "admin_0",
            SideEffectHumanResolution::ConfirmCommitted,
            None,
            None,
            100 + 86_401,
        )
        .expect("human confirm committed");
    assert_eq!(resolved.status, SideEffectStatus::Committed);
    assert_eq!(resolved.business_executions, 1);
}

#[tokio::test]
async fn p0_2_r5_regression_atomic_space_post_resolve_slots_and_duplicate_commit() {
    let tmp = TempDirGuard::new("khora_p02_r5_reg");

    // 1. Resolve frozen dispatch: BOTH ConfirmNotAppliedAllowRetry AND ConfirmCommitted must
    //    release the stale active turn slot on the node (no 2-active leak).
    let slot_db = tmp.path().join("slot.db");
    let (host, engine, state, server) = spawn_live_hub(&slot_db).await;
    let (_ws, _) = connect_and_register(&host, "n_win", "win_p02", vec![]).await;

    // 1a. ConfirmNotAppliedAllowRetry releases old slot so retry leaves strictly 1 active turn.
    let input_retry = ClientInputPayload {
        space_id: "sp_ops".to_string(),
        target_node_id: Some("n_win".to_string()),
        input_type: 0,
        content: "r5 retry slot".to_string(),
    };
    let first = engine
        .reserve_client_input_dispatch(
            "admin_0",
            input_retry.clone(),
            "r5-slot-retry",
            state.now_ts(),
        )
        .expect("reserve 1");
    let tid1 = first.turn_id.clone();
    let (rep1, _) = engine
        .reconcile_node_state("n_win", NodeReconcileRequest::default(), state.now_ts())
        .expect("reconcile 1");
    assert!(rep1.reconciled_frozen_unknown.contains(&tid1));
    engine
        .resolve_frozen_dispatch(
            "r5-slot-retry",
            "admin_0",
            SideEffectHumanResolution::ConfirmNotAppliedAllowRetry,
            state.now_ts(),
        )
        .expect("resolve allow retry");
    assert!(engine.nodes().get_active_turn("n_win", &tid1).is_err());
    let retry_out = state
        .submit_and_dispatch_idempotent("admin_0", input_retry, Some("r5-slot-retry"))
        .expect("retry dispatch");
    assert!(retry_out.dispatch.is_some());
    assert_ne!(retry_out.turn_id, tid1);
    let active_turns = engine
        .nodes()
        .get_node("n_win")
        .expect("get")
        .expect("some")
        .active_turns;
    assert_eq!(active_turns.len(), 1);
    assert_eq!(active_turns[0].turn_id, retry_out.turn_id);
    // Complete the retried turn cleanly before testing ConfirmCommitted
    engine
        .handle_turn_done_with_flows(
            "n_win",
            TurnDonePayload {
                turn_id: retry_out.turn_id,
                status_code: 0,
                output: "ok".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            state.now_ts(),
        )
        .expect("done retry");

    // 1b. ConfirmCommitted also releases old slot AND persists TurnReceipt so replay is idempotent.
    let input_commit = ClientInputPayload {
        space_id: "sp_ops".to_string(),
        target_node_id: Some("n_win".to_string()),
        input_type: 0,
        content: "r5 committed slot".to_string(),
    };
    let second = engine
        .reserve_client_input_dispatch("admin_0", input_commit, "r5-slot-committed", state.now_ts())
        .expect("reserve 2");
    let tid2 = second.turn_id.clone();
    let (rep2, _) = engine
        .reconcile_node_state("n_win", NodeReconcileRequest::default(), state.now_ts())
        .expect("reconcile 2");
    assert!(rep2.reconciled_frozen_unknown.contains(&tid2));
    engine
        .resolve_frozen_dispatch(
            "r5-slot-committed",
            "admin_0",
            SideEffectHumanResolution::ConfirmCommitted,
            state.now_ts(),
        )
        .expect("resolve committed");
    assert!(engine.nodes().get_active_turn("n_win", &tid2).is_err());
    assert!(
        engine
            .reliability_ledger()
            .get_turn_receipt(&tid2)
            .is_some()
    );
    assert_eq!(
        engine
            .nodes()
            .get_node("n_win")
            .expect("get")
            .expect("some")
            .active_turns
            .len(),
        0
    );
    server.abort();

    // 2. Duplicate identical commit acknowledgement keeps business_executions == 1 across restart.
    let dup_db = tmp.path().join("dup_commit.db");
    let eng_c1 = HubEngine::with_db_path(&dup_db).expect("db c1");
    eng_c1.hydrate_from_store().expect("hydrate c1");
    let req_c = SideEffectReserveRequest {
        idempotency_key: "r5-commit-once".to_string(),
        operation: "simulated_publish".to_string(),
        node_id: "n_win".to_string(),
        turn_id: Some("t_r5".to_string()),
        space_id: Some("sp_ops".to_string()),
        payload: json!({ "item": 7 }),
        safety: RetrySafety::NonIdempotentUnknownFreeze,
    };
    assert!(matches!(
        eng_c1.reserve_side_effect(&req_c, 10).expect("res"),
        SideEffectReserveOutcome::ProceedExecute { .. }
    ));
    let ack = json!({ "published": 7 });
    eng_c1
        .commit_side_effect(&req_c.idempotency_key, None, ack.clone(), 11)
        .expect("commit 1");
    eng_c1
        .commit_side_effect(&req_c.idempotency_key, None, ack, 12)
        .expect("commit 2 idempotent");
    assert_eq!(
        eng_c1.commit_side_effect(
            &req_c.idempotency_key,
            None,
            json!({ "published": 999 }),
            13
        ),
        Err(ErrCode::InvalidPayload)
    );
    drop(eng_c1);
    let eng_c2 = HubEngine::with_db_path(&dup_db).expect("db c2");
    eng_c2.hydrate_from_store().expect("hydrate c2");
    assert_eq!(
        eng_c2
            .get_side_effect(&req_c.idempotency_key)
            .expect("rec")
            .business_executions,
        1
    );
    drop(eng_c2);

    // 3. Atomic space_post & khora_speak receipt write failure rolls back event_log cleanly;
    //    after restart and node switch, retry produces strictly 1 event!
    let msg_db = tmp.path().join("atomic_msg.db");
    let (host1, eng_m1, state_m1, srv1) = spawn_live_hub(&msg_db).await;
    let (_ws1, _) = connect_and_register(&host1, "n_win", "win_p02", vec![]).await;
    eng_m1.set_ext_write_fault_key(Some("ledger"));
    let post_args = json!({
        "space_id": "sp_ops",
        "content": "r5 atomic post once",
        "idempotency_key": "r5-atomic-post"
    });
    let (_, first_post) = mcp_call_p02(
        &format!("http://{host1}"),
        "win_p02",
        "khora_space_post",
        post_args.clone(),
    )
    .await;
    assert_eq!(first_post["result"]["isError"], json!(true));
    assert_eq!(
        eng_m1
            .poll_space_events("n_win", TokenRole::Node, "sp_ops", None, 50)
            .expect("poll")
            .into_iter()
            .filter(|e| e.payload["delta"] == post_args["content"])
            .count(),
        0
    );
    eng_m1.set_ext_write_fault_key(None);
    srv1.abort();
    drop(state_m1);
    drop(eng_m1);
    tokio::time::sleep(Duration::from_millis(60)).await;

    let (host2, eng_m2, _state_m2, srv2) = spawn_live_hub(&msg_db).await;
    let (_ws2, _) = connect_and_register(&host2, "n_mac", "mac_p02", vec![]).await;
    let (_, second_post) = mcp_call_p02(
        &format!("http://{host2}"),
        "mac_p02",
        "khora_space_post",
        post_args.clone(),
    )
    .await;
    assert_eq!(second_post["result"]["isError"], json!(false));
    let (_, third_post) = mcp_call_p02(
        &format!("http://{host2}"),
        "mac_p02",
        "khora_space_post",
        post_args.clone(),
    )
    .await;
    assert_eq!(third_post["result"]["isError"], json!(false));
    assert_eq!(
        third_post["result"]["structuredContent"]["idempotent_replay"],
        json!(true)
    );
    assert_eq!(
        eng_m2
            .poll_space_events("n_mac", TokenRole::Node, "sp_ops", None, 50)
            .expect("poll2")
            .into_iter()
            .filter(|e| e.payload["delta"] == post_args["content"])
            .count(),
        1
    );
    srv2.abort();
}

#[tokio::test]
async fn p0_2_r6_regression_delivered_no_receipt_freeze_and_atomic_khora_speak_peer() {
    let tmp = TempDirGuard::new("khora_p0_2_r6");

    // 1. Dispatched turn with op=202 read by WS, worker dies without completion receipt ->
    //    empty reconcile MUST freeze as UnknownFrozen (NOT requeueable), pause retries, and
    //    support BOTH ConfirmNotAppliedAllowRetry (single retry) and ConfirmCommitted (no retry).
    let db_disp = tmp.path().join("delivered_no_receipt.db");
    let (host, engine, state, server) = spawn_live_hub(&db_disp).await;
    let (mut ws_win, _) = connect_and_register(&host, "n_win", "win_p02", vec![]).await;
    let input_a = ClientInputPayload {
        space_id: "sp_ops".to_string(),
        target_node_id: Some("n_win".to_string()),
        input_type: 0,
        content: "r6 delivered no receipt branch A".to_string(),
    };
    let input_b = ClientInputPayload {
        space_id: "sp_ops".to_string(),
        target_node_id: Some("n_win".to_string()),
        input_type: 0,
        content: "r6 delivered no receipt branch B".to_string(),
    };
    let disp_a = state
        .submit_and_dispatch_idempotent("admin_0", input_a.clone(), Some("r6-key-a"))
        .expect("disp a");
    let frame_a = tokio::time::timeout(Duration::from_secs(2), ws_win.next())
        .await
        .expect("timeout a")
        .expect("stream a")
        .expect("msg a");
    let env_a: Envelope = match frame_a {
        Message::Text(t) => serde_json::from_str(&t).expect("env a"),
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(env_a.op, OpCode::TurnDispatch);
    assert_eq!(env_a.p["turn_id"], json!(disp_a.turn_id));

    drop(ws_win);
    server.abort();
    let _ = server.await;
    drop(state);
    drop(engine);
    tokio::time::sleep(Duration::from_millis(60)).await;

    let (host, next, state, server) = spawn_live_hub(&db_disp).await;
    let (_ws_win, _) = connect_and_register(&host, "n_win", "win_p02", vec![]).await;
    let (mut ws_mac, _) = connect_and_register(&host, "n_mac", "mac_p02", vec![]).await;
    let (rep, _) = next
        .reconcile_node_state("n_win", NodeReconcileRequest::default(), state.now_ts())
        .expect("reconcile a");
    assert!(rep.reconciled_frozen_unknown.contains(&disp_a.turn_id));
    assert!(!rep.reconciled_missing_requeueable.contains(&disp_a.turn_id));

    // Retry while frozen MUST pause (Err(NodeUnavailable)), never falsely report replay=true!
    let paused = state.submit_and_dispatch_idempotent(
        "admin_0",
        ClientInputPayload {
            target_node_id: Some("n_mac".to_string()),
            ..input_a.clone()
        },
        Some("r6-key-a"),
    );
    assert_eq!(paused.err(), Some(ErrCode::NodeUnavailable));

    // Branch A: ConfirmNotAppliedAllowRetry -> allows exactly one retry on n_mac, then replays
    let res_a = next
        .resolve_frozen_dispatch(
            "r6-key-a",
            "admin_0",
            SideEffectHumanResolution::ConfirmNotAppliedAllowRetry,
            state.now_ts(),
        )
        .expect("resolve a");
    assert_eq!(
        res_a.delivery_status,
        khora_core::DispatchDeliveryStatus::DeliveryFailed
    );
    let retried_a = state
        .submit_and_dispatch_idempotent(
            "admin_0",
            ClientInputPayload {
                target_node_id: Some("n_mac".to_string()),
                ..input_a.clone()
            },
            Some("r6-key-a"),
        )
        .expect("retry a");
    assert!(!retried_a.idempotent_replay);
    assert!(retried_a.dispatch.is_some());
    assert!(
        tokio::time::timeout(Duration::from_secs(2), ws_mac.next())
            .await
            .is_ok()
    );
    let dedup_a = state
        .submit_and_dispatch_idempotent(
            "admin_0",
            ClientInputPayload {
                target_node_id: Some("n_mac".to_string()),
                ..input_a
            },
            Some("r6-key-a"),
        )
        .expect("dedup a");
    assert!(dedup_a.idempotent_replay);
    assert!(dedup_a.dispatch.is_none());

    // Branch B: ConfirmCommitted -> marks Completed & writes receipt; subsequent retry MUST NOT dispatch
    let disp_b = state
        .submit_and_dispatch_idempotent("admin_0", input_b.clone(), Some("r6-key-b"))
        .expect("disp b");
    let (rep_b, _) = next
        .reconcile_node_state("n_win", NodeReconcileRequest::default(), state.now_ts())
        .expect("reconcile b");
    assert!(rep_b.reconciled_frozen_unknown.contains(&disp_b.turn_id));
    let res_b = next
        .resolve_frozen_dispatch(
            "r6-key-b",
            "admin_0",
            SideEffectHumanResolution::ConfirmCommitted,
            state.now_ts(),
        )
        .expect("resolve b");
    assert_eq!(
        res_b.delivery_status,
        khora_core::DispatchDeliveryStatus::Completed
    );
    let after_b = state
        .submit_and_dispatch_idempotent(
            "admin_0",
            ClientInputPayload {
                target_node_id: Some("n_mac".to_string()),
                ..input_b
            },
            Some("r6-key-b"),
        )
        .expect("after b");
    assert!(after_b.idempotent_replay);
    assert!(after_b.dispatch.is_none());
    server.abort();

    // 2. khora_speak with mention_node_id + expect_reply=true: fault on ledger commit MUST roll back
    //    op=201, op=403, and peer in_flight_turns atomically; after restart, retry succeeds once!
    let db_speak = tmp.path().join("speak_peer_atomic.db");
    let (host, engine, state, server) = spawn_live_hub(&db_speak).await;
    let (_ws_win, _) = connect_and_register(&host, "n_win", "win_p02", vec![]).await;
    let (_ws_mac, _) = connect_and_register(&host, "n_mac", "mac_p02", vec![]).await;
    engine.set_ext_write_fault_key(Some("ledger"));
    let speak_args = json!({
        "space_id": "sp_ops",
        "content": "r6 atomic peer speak",
        "mention_node_id": "n_mac",
        "expect_reply": true,
        "idempotency_key": "r6-peer-speak"
    });
    let (_, first_speak) = mcp_call_p02(
        &format!("http://{host}"),
        "win_p02",
        "khora_speak",
        speak_args.clone(),
    )
    .await;
    assert_eq!(first_speak["result"]["isError"], json!(true));
    assert_eq!(
        engine
            .reliability_ledger()
            .list_in_flight_for_node("n_mac")
            .len(),
        0
    );
    assert_eq!(
        engine
            .poll_space_events("n_win", TokenRole::Node, "sp_ops", None, 50)
            .expect("poll")
            .into_iter()
            .filter(|e| e.payload.to_string().contains("r6 atomic peer speak"))
            .count(),
        0
    );
    engine.set_ext_write_fault_key(None);
    drop(_ws_win);
    drop(_ws_mac);
    server.abort();
    let _ = server.await;
    drop(state);
    drop(engine);
    tokio::time::sleep(Duration::from_millis(60)).await;

    let (host, next, _state, server) = spawn_live_hub(&db_speak).await;
    assert_eq!(
        next.reliability_ledger()
            .list_in_flight_for_node("n_mac")
            .len(),
        0
    );
    let (_ws_win, _) = connect_and_register(&host, "n_win", "win_p02", vec![]).await;
    let (_ws_mac, _) = connect_and_register(&host, "n_mac", "mac_p02", vec![]).await;
    let (_, retry_speak) = mcp_call_p02(
        &format!("http://{host}"),
        "win_p02",
        "khora_speak",
        speak_args.clone(),
    )
    .await;
    assert_eq!(retry_speak["result"]["isError"], json!(false));
    assert_eq!(
        next.reliability_ledger()
            .list_in_flight_for_node("n_mac")
            .len(),
        1
    );
    let (_, replay_speak) = mcp_call_p02(
        &format!("http://{host}"),
        "win_p02",
        "khora_speak",
        speak_args,
    )
    .await;
    assert_eq!(replay_speak["result"]["isError"], json!(false));
    assert_eq!(
        replay_speak["result"]["structuredContent"]["idempotent_replay"],
        json!(true)
    );
    assert_eq!(
        next.reliability_ledger()
            .list_in_flight_for_node("n_mac")
            .len(),
        1
    );
    let matching_events: Vec<_> = next
        .poll_space_events("n_win", TokenRole::Node, "sp_ops", None, 50)
        .expect("poll2")
        .into_iter()
        .filter(|e| e.payload.to_string().contains("r6 atomic peer speak"))
        .collect();
    // Strictly 1 op=201 (ClientInput to n_mac) + 1 op=403 (TurnStreamBroadcast) = 2 events total!
    assert_eq!(matching_events.len(), 2);
    server.abort();
}

#[tokio::test]
async fn p0_2_r7_regression_ws_empty_omitted_reconcile_legacy_live_and_keyed_stop_admin_http() {
    let tmp = TempDirGuard::new("khora_p02_r7");
    let db = tmp.path().join("r7_ws_reconcile.db");
    let (host, engine, state, server) = spawn_live_hub(&db).await;
    let (mut ws_win, _) = connect_and_register(&host, "n_win", "win_p02", vec![]).await;
    let input = ClientInputPayload {
        space_id: "sp_ops".to_string(),
        target_node_id: Some("n_win".to_string()),
        input_type: 0,
        content: "r7 ws empty reconcile & admin resolve".to_string(),
    };
    let key = "r7-ws-auto-freeze";
    let disp = state
        .submit_and_dispatch_idempotent("admin_0", input.clone(), Some(key))
        .expect("disp");
    let frame = tokio::time::timeout(Duration::from_secs(2), ws_win.next())
        .await
        .expect("timeout")
        .expect("stream")
        .expect("msg");
    let env: Envelope = match frame {
        Message::Text(t) => serde_json::from_str(&t).expect("env"),
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(env.op, OpCode::TurnDispatch);
    assert_eq!(env.p["turn_id"], json!(disp.turn_id));

    drop(ws_win);
    server.abort();
    let _ = server.await;
    drop(state);
    drop(engine);
    tokio::time::sleep(Duration::from_millis(60)).await;

    // 1. After Hub restart, WS register omitting in_flight_turn_ids MUST auto-freeze Dispatched
    //    turn into UnknownFrozen, surface it in NodeWelcome, and pause cross-node retries.
    let (host, next, state, server) = spawn_live_hub(&db).await;
    let (_ws_win, welcome) = connect_and_register(&host, "n_win", "win_p02", vec![]).await;
    let (_ws_mac, _) = connect_and_register(&host, "n_mac", "mac_p02", vec![]).await;
    assert_eq!(
        welcome.p["reconciled_frozen_unknown"],
        json!([disp.turn_id.clone()])
    );
    assert_eq!(
        next.get_dispatch_record(key)
            .expect("record")
            .delivery_status,
        khora_core::DispatchDeliveryStatus::UnknownFrozen
    );
    assert_eq!(
        state
            .submit_and_dispatch_idempotent(
                "admin_0",
                ClientInputPayload {
                    target_node_id: Some("n_mac".to_string()),
                    ..input.clone()
                },
                Some(key),
            )
            .err(),
        Some(ErrCode::NodeUnavailable)
    );

    // 2. Admin HTTP inspection & resolution endpoints: list frozen, get key, reject non-admin,
    //    then resolve via Admin token!
    let base_url = format!("http://{host}");
    let (list_code, list_body) = http_json(
        &base_url,
        "GET",
        "/v1/reliability/dispatch-keys?status=unknown_frozen",
        "adm_p02",
        None,
    )
    .await;
    assert_eq!(list_code, StatusCode::OK);
    assert_eq!(list_body["count"], json!(1));
    assert_eq!(list_body["items"][0]["idempotency_key"], json!(key));

    let (get_code, get_body) = http_json(
        &base_url,
        "GET",
        &format!("/v1/reliability/dispatch-keys/{key}"),
        "adm_p02",
        None,
    )
    .await;
    assert_eq!(get_code, StatusCode::OK);
    assert_eq!(get_body["record"]["delivery_status"], json!(4));

    let (deny_code, _) = http_json(
        &base_url,
        "POST",
        &format!("/v1/reliability/dispatch-keys/{key}/resolve"),
        "win_p02",
        Some(json!({ "resolution": 1 })),
    )
    .await;
    assert_eq!(deny_code, StatusCode::FORBIDDEN);

    let (res_code, res_body) = http_json(
        &base_url,
        "POST",
        &format!("/v1/reliability/dispatch-keys/{key}/resolve"),
        "adm_p02",
        Some(json!({ "resolution": 1 })),
    )
    .await;
    assert_eq!(res_code, StatusCode::OK);
    assert_eq!(res_body["ok"], json!(true));
    assert_eq!(res_body["record"]["delivery_status"], json!(3));

    // After ConfirmCommitted, retry deduplicates cleanly without dispatching again
    let replay = state
        .submit_and_dispatch_idempotent(
            "admin_0",
            ClientInputPayload {
                target_node_id: Some("n_mac".to_string()),
                ..input.clone()
            },
            Some(key),
        )
        .expect("replay after confirm_committed");
    assert!(replay.idempotent_replay);
    assert!(replay.dispatch.is_none());

    // 3. Legacy node live reconnect omitting in_flight_turn_ids preserves an active UNKEYED turn
    let plain = state
        .submit_and_dispatch_idempotent(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_ops".to_string(),
                target_node_id: Some("n_win".to_string()),
                input_type: 0,
                content: "legacy live unkeyed turn".to_string(),
            },
            None,
        )
        .expect("plain");
    let (_ws_win_re, _) = connect_and_register(&host, "n_win", "win_p02", vec![]).await;
    assert!(
        next.nodes()
            .get_active_turn("n_win", &plain.turn_id)
            .is_ok(),
        "live legacy reconnect omitting in_flight_turn_ids must not force-kill active unkeyed turn"
    );

    server.abort();
}

#[tokio::test]
async fn p0_2_r8_regression_uncertain_handoff_omitted_unkeyed_done_dup_ack_and_goal_sweep_guard() {
    let tmp = TempDirGuard::new("khora_p02_r8");

    // 1. Uncertain keyed/non-idempotent turn on disconnect: MUST freeze side effect, MUST NOT
    //    auto-handoff to healthy peer, and reconnecting original node MUST NOT create dual-active.
    {
        let db = tmp.path().join("r8_uncertain_handoff.db");
        let (host, engine, state, server) = spawn_live_hub(&db).await;
        let (mut ws_win, _) = connect_and_register(&host, "n_win", "win_p02", vec![]).await;
        let (mut ws_mac, _) = connect_and_register(&host, "n_mac", "mac_p02", vec![]).await;
        let input = ClientInputPayload {
            space_id: "sp_ops".to_string(),
            target_node_id: Some("n_win".to_string()),
            input_type: 0,
            content: "r8 uncertain non-idempotent message".to_string(),
        };
        let tid = state
            .submit_and_dispatch_idempotent("admin_0", input, Some("r8-uncertain-key"))
            .expect("dispatch")
            .turn_id;
        let _ = tokio::time::timeout(Duration::from_secs(2), ws_win.next())
            .await
            .expect("win frame");
        let req = SideEffectReserveRequest {
            idempotency_key: "r8-mock-send".to_string(),
            operation: "simulated_send".to_string(),
            node_id: "n_win".to_string(),
            turn_id: Some(tid.clone()),
            space_id: Some("sp_ops".to_string()),
            payload: json!({ "msg": 1 }),
            safety: RetrySafety::NonIdempotentUnknownFreeze,
        };
        assert!(matches!(
            engine
                .reserve_side_effect(&req, state.now_ts())
                .expect("reserve"),
            SideEffectReserveOutcome::ProceedExecute { .. }
        ));
        drop(ws_win);
        let mut peer_got_dispatch = false;
        while let Ok(Some(Ok(Message::Text(t)))) =
            tokio::time::timeout(Duration::from_millis(350), ws_mac.next()).await
        {
            let env: Envelope = serde_json::from_str(&t).expect("env");
            if env.op == OpCode::TurnDispatch && env.p["turn_id"] == json!(tid) {
                peer_got_dispatch = true;
                break;
            }
        }
        assert!(
            !peer_got_dispatch,
            "uncertain non-idempotent turn must NEVER auto-handoff to peer on disconnect"
        );
        assert!(
            engine
                .reliability_ledger()
                .is_side_effect_frozen("r8-mock-send"),
            "in-flight NonIdempotentUnknownFreeze side effect must freeze on disconnect"
        );
        let (_ws_win_re, _) =
            connect_and_register(&host, "n_win", "win_p02", vec![tid.clone()]).await;
        assert!(engine.nodes().get_active_turn("n_win", &tid).is_ok());
        assert!(engine.nodes().get_active_turn("n_mac", &tid).is_err());
        server.abort();
    }

    // 2. Safe unkeyed turn handoff syncs ReliabilityLedger ownership so reconnecting source cannot
    //    revive a second active executor.
    {
        let db = tmp.path().join("r8_safe_handoff.db");
        let (host, engine, state, server) = spawn_live_hub(&db).await;
        let (mut ws_win, _) = connect_and_register(&host, "n_win", "win_p02", vec![]).await;
        let (mut ws_mac, _) = connect_and_register(&host, "n_mac", "mac_p02", vec![]).await;
        let tid = state
            .submit_and_dispatch_idempotent(
                "admin_0",
                ClientInputPayload {
                    space_id: "sp_ops".to_string(),
                    target_node_id: Some("n_win".to_string()),
                    input_type: 0,
                    content: "r8 safe unkeyed handoff".to_string(),
                },
                None,
            )
            .expect("safe dispatch")
            .turn_id;
        let _ = tokio::time::timeout(Duration::from_secs(2), ws_win.next())
            .await
            .expect("win frame");
        drop(ws_win);
        let mut peer_got_dispatch = false;
        while let Ok(Some(Ok(Message::Text(t)))) =
            tokio::time::timeout(Duration::from_millis(800), ws_mac.next()).await
        {
            let env: Envelope = serde_json::from_str(&t).expect("env");
            if env.op == OpCode::TurnDispatch && env.p["turn_id"] == json!(tid) {
                peer_got_dispatch = true;
                break;
            }
        }
        assert!(
            peer_got_dispatch,
            "safe unkeyed turn should hand off cleanly"
        );
        assert_eq!(
            engine
                .reliability_ledger()
                .get_in_flight(&tid)
                .map(|t| t.node_id),
            Some("n_mac".to_string())
        );
        let (_ws_win_re, welcome_win) =
            connect_and_register(&host, "n_win", "win_p02", vec![tid.clone()]).await;
        assert_eq!(welcome_win.p["stale_turn_ids"], json!([tid.clone()]));
        assert!(engine.nodes().get_active_turn("n_win", &tid).is_err());
        assert!(engine.nodes().get_active_turn("n_mac", &tid).is_ok());
        server.abort();
    }

    // 3. Unkeyed turn disconnect + Hub restart + register omitting in_flight_turn_ids: in_flight
    //    survives registration, post-Welcome pending op=204 returns Ack and records receipt ONCE,
    //    and duplicate op=204 replays idempotently without double-recording.
    for restart_hub in [false, true] {
        let db = tmp.path().join(format!("r8_unkeyed_done_{restart_hub}.db"));
        let (host, engine, state, server) = spawn_live_hub(&db).await;
        let (mut ws_win, _) = connect_and_register(&host, "n_win", "win_p02", vec![]).await;
        let tid = state
            .submit_and_dispatch_idempotent(
                "admin_0",
                ClientInputPayload {
                    space_id: "sp_ops".to_string(),
                    target_node_id: Some("n_win".to_string()),
                    input_type: 0,
                    content: "r8 unkeyed pending done".to_string(),
                },
                None,
            )
            .expect("unkeyed dispatch")
            .turn_id;
        let _ = tokio::time::timeout(Duration::from_secs(2), ws_win.next())
            .await
            .expect("win dispatch");
        drop(ws_win);

        let (host2, next, state2, server2) = if restart_hub {
            server.abort();
            let _ = server.await;
            drop(state);
            drop(engine);
            tokio::time::sleep(Duration::from_millis(80)).await;
            spawn_live_hub(&db).await
        } else {
            tokio::time::sleep(Duration::from_millis(120)).await;
            (host, engine, state, server)
        };
        assert!(next.reliability_ledger().get_in_flight(&tid).is_some());
        let (mut ws_new, _) = connect_and_register(&host2, "n_win", "win_p02", vec![]).await;
        assert!(
            next.reliability_ledger().get_in_flight(&tid).is_some(),
            "omitted in_flight_turn_ids must preserve persisted unkeyed turn for pending op=204"
        );

        let done_payload = TurnDonePayload {
            turn_id: tid.clone(),
            status_code: 0,
            output: "r8 unkeyed done output".to_string(),
            usage: UsageStats {
                in_tokens: 40,
                cached_in_tokens: 0,
                out_tokens: 15,
                latency_ms: 80,
            },
            phases: Vec::new(),
        };
        for seq in [30_u64, 31_u64] {
            let env = Envelope {
                v: PROTOCOL_VERSION,
                op: OpCode::TurnDone,
                seq,
                ref_seq: None,
                ts: state2.now_ts(),
                p: serde_json::to_value(&done_payload).expect("done json"),
            };
            ws_new
                .send(Message::Text(serde_json::to_string(&env).unwrap().into()))
                .await
                .expect("send done");
            let reply = tokio::time::timeout(Duration::from_secs(2), ws_new.next())
                .await
                .expect("ack timeout")
                .expect("ack stream")
                .expect("ack ok");
            let ack: Envelope = match reply {
                Message::Text(t) => serde_json::from_str(&t).expect("ack env"),
                other => panic!("unexpected: {other:?}"),
            };
            assert_eq!(ack.op, OpCode::Ack);
        }
        let receipt = next
            .reliability_ledger()
            .get_turn_receipt(&tid)
            .expect("receipt recorded once");
        assert_eq!(receipt.duplicate_replay_count, 1);
        assert!(next.reliability_ledger().get_in_flight(&tid).is_none());
        server2.abort();
    }

    // 4. Goal verification 90s sweep guard across Hub restart (both omitted & frozen) + resume
    //    after explicit human resolution / authoritative reconcile.
    {
        let db = tmp.path().join("r8_goal_sweep_guard.db");
        let mut engine = HubEngine::with_db_path(&db).expect("engine");
        engine.hydrate_from_store().expect("hydrate");
        for nid in ["n_owner", "n_ver"] {
            engine
                .handle_node_register(
                    RegisterPayload {
                        node_id: nid.to_string(),
                        node_kind: NodeKind::ExternalAdapter,
                        cached_meta_version: 0,
                        local_tools: Vec::new(),
                        quota_ratio: 1.0,
                        load_ratio: 0.1,
                        security_policy: None,
                    },
                    1_000,
                )
                .expect("reg");
        }
        engine
            .create_space(Space {
                space_id: "sp_goal_r8".to_string(),
                space_type: SpaceType::DynamicGroup,
                gov_policy: GovPolicy::Autonomous,
                member_ids: vec!["n_owner".to_string(), "n_ver".to_string()],
                shared_mem_scope_id: "mem_goal_r8".to_string(),
                stage_hint: None,
                max_turns: 100,
                token_budget_cap: 500_000,
                on_close_archive_mode: 0,
            })
            .expect("space");
        let goal = engine
            .create_goal(
                "admin_0",
                khora_proto::CreateGoalBody {
                    goal_id: None,
                    space_id: "sp_goal_r8".to_string(),
                    objective: "r8 verify guard".to_string(),
                    acceptance_criteria: None,
                    max_retries: Some(2),
                },
                1_001,
            )
            .expect("goal");
        let (st, _) = engine
            .add_subtask(
                &goal.goal_id,
                khora_proto::CreateSubtaskBody {
                    subtask_id: None,
                    owner_node_id: Some("n_owner".to_string()),
                    verifier_node_id: Some("n_ver".to_string()),
                    depends_on: Vec::new(),
                    required_caps: Vec::new(),
                    resource_locks: Vec::new(),
                    reasoning_effort: None,
                    content: "verify me".to_string(),
                    max_retries: Some(2),
                },
                1_002,
            )
            .expect("subtask");
        let (in_rev, ds) = engine
            .complete_subtask("n_owner", &st.subtask_id, true, "done".to_string(), 1_003)
            .expect("complete");
        let tid = in_rev.active_turn_id.expect("verify tid");
        assert_eq!(ds[0].payload.turn_id, tid);
        let se_req = SideEffectReserveRequest {
            idempotency_key: "r8-goal-mock-se".to_string(),
            operation: "mock_verify_action".to_string(),
            node_id: "n_ver".to_string(),
            turn_id: Some(tid.clone()),
            space_id: Some("sp_goal_r8".to_string()),
            payload: json!({}),
            safety: RetrySafety::NonIdempotentUnknownFreeze,
        };
        assert!(matches!(
            engine.reserve_side_effect(&se_req, 1_004).expect("se"),
            SideEffectReserveOutcome::ProceedExecute { .. }
        ));

        drop(engine);
        engine = HubEngine::with_db_path(&db).expect("reopen");
        engine.hydrate_from_store().expect("rehydrate");
        engine
            .handle_node_register(
                RegisterPayload {
                    node_id: "n_ver".to_string(),
                    node_kind: NodeKind::ExternalAdapter,
                    cached_meta_version: 0,
                    local_tools: Vec::new(),
                    quota_ratio: 1.0,
                    load_ratio: 0.1,
                    security_policy: None,
                },
                1_091,
            )
            .expect("rereg ver");
        let (rep, _) = engine
            .reconcile_node_state_with_mode("n_ver", NodeReconcileRequest::default(), false, 1_091)
            .expect("reconcile omitted");
        assert!(rep.reconciled_frozen_unknown.contains(&tid));
        assert!(
            engine
                .sweep_goal_boards(1_093)
                .expect("sweep 90s")
                .dispatches
                .is_empty()
        );

        // After human confirms side effect was not applied, scheduling resumes cleanly!
        engine
            .resolve_frozen_side_effect(
                "r8-goal-mock-se",
                "admin_0",
                SideEffectHumanResolution::ConfirmNotAppliedAllowRetry,
                None,
                None,
                1_095,
            )
            .expect("resolve se");
        let resumed = engine.sweep_goal_boards(1_096).expect("sweep resumed");
        assert_eq!(resumed.dispatches.len(), 1);
        assert_eq!(resumed.dispatches[0].target_node_id, "n_ver");
        assert_ne!(resumed.dispatches[0].payload.turn_id, tid);
    }
}
