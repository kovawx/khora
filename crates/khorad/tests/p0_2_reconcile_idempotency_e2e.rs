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
    HubEngine, NodeReconcileRequest, RetrySafety, SideEffectHumanResolution,
    SideEffectReserveOutcome, SideEffectReserveRequest, SideEffectStatus,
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
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{prefix}_{}_{}", std::process::id(), nanos));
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
            "safety": "non_idempotent_unknown_freeze",
            "mode": "unknown_freeze",
            "freeze_reason": "socket_reset_before_http_response"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(f1["executed"], json!(false));
    assert_eq!(
        f1["disposition"],
        json!("frozen_pending_human_verification")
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
                "safety": "non_idempotent_unknown_freeze"
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(replay["executed"], json!(false));
        assert_eq!(
            replay["disposition"],
            json!("frozen_pending_human_verification")
        );
    }

    // Human admin verifies out-of-band that effect was NOT applied and authorizes retry
    let (st, res_val) = http_json(
        &app3,
        "POST",
        "/v1/effects/wire:transfer-77/resolve",
        "adm_p02",
        Some(json!({
            "resolution": "confirm_not_applied_allow_retry"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        res_val["record"]["status"],
        json!("human_confirmed_not_applied")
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
            "safety": "non_idempotent_unknown_freeze",
            "external_ref": "cdn_200_ok"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ok_exec["executed"], json!(true));
    assert_eq!(ok_exec["record"]["status"], json!("committed"));
    assert_eq!(ok_exec["record"]["business_executions"], json!(1));
    assert_eq!(
        engine3.get_side_effect("wire:transfer-77").unwrap().status,
        SideEffectStatus::Committed
    );
    let _ = ErrCode::PermissionDenied;
    let _ = SideEffectHumanResolution::ConfirmCommitted;
}
