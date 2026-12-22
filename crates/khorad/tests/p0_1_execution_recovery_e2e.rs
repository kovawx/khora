//! P0-1 End-to-End Regression Suite: Execution State Classification, Independent Process
//! Telemetry Staleness, Fresh-Progress Silence Reset, Two-Phase Targeted Recovery Confirmation,
//! Live Isolated Worker with Parallel Sibling Turns, Zero False Kills, Exit-Code/Outcome
//! Decoupling, and Workspace/Artifact Hash Invariance.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use khora_core::{
    ExecutionActivityKind, ExecutionRuleCode, ExecutionTelemetry, HubEngine,
    PROTOCOL_CAP_TARGETED_TURN_RECOVERY, RecoveryActionOutcome, RecoveryConfirmationCode,
    StallPolicyConfig, TurnOutcome,
};
use khora_proto::{
    ClientInputPayload, CorePayload, EmpiricalStats, Envelope, FeatureFlags, GovPolicy,
    HeartbeatPayload, LifecycleState, NodeContract, NodeKind, NodeMeta, OpCode, PROTOCOL_VERSION,
    ReasonCode, RegisterPayload, Space, SpaceType, StateChangePayload, TokenRole, TurnDonePayload,
    UsageStats,
};
use khorad::{HubState, TokenStore, build_router};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn hash_directory_tree(root: &Path) -> BTreeMap<String, String> {
    let mut hashes = BTreeMap::new();
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .expect("read_dir")
            .map(|e| e.expect("entry").path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                let rel = path
                    .strip_prefix(base)
                    .expect("rel")
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = fs::read(&path).expect("read file");
                let digest = Sha256::digest(&bytes);
                let mut hex = String::with_capacity(64);
                for b in digest {
                    use std::fmt::Write as _;
                    let _ = write!(&mut hex, "{b:02x}");
                }
                out.insert(rel, hex);
            }
        }
    }
    walk(root, root, &mut hashes);
    hashes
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
    let parsed = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
    (status, parsed)
}

async fn setup_engine_with_node(
    node_id: &str,
    protocol_caps: u64,
    now_ts: i64,
) -> (
    Arc<HubEngine>,
    Arc<HubState>,
    String,
    String,
    tokio::task::JoinHandle<()>,
) {
    let engine = Arc::new(HubEngine::new().expect("engine"));
    engine
        .set_stall_policy(StallPolicyConfig {
            post_command_stall_sec: 120,
            generic_stall_alert_sec: 1_800,
            telemetry_stale_sec: 90,
            wake_grace_sec: 120,
            max_recovery_attempts_per_turn: 2,
            max_recovery_attempts_per_node: 5,
            node_recovery_window_sec: 3_600,
            recovery_confirm_timeout_sec: 60,
        })
        .expect("stall policy");
    engine
        .create_space(Space {
            space_id: "sp_verify".to_string(),
            space_type: SpaceType::DynamicGroup,
            gov_policy: GovPolicy::Autonomous,
            member_ids: vec![node_id.to_string()],
            shared_mem_scope_id: "mem_verify".to_string(),
            stage_hint: None,
            max_turns: 50,
            token_budget_cap: 500_000,
            on_close_archive_mode: 0,
        })
        .expect("space");
    engine
        .nodes()
        .upsert_profile(NodeMeta {
            node_id: node_id.to_string(),
            meta_version: 1,
            lifecycle_state: LifecycleState::Offline,
            reason_code: ReasonCode::Normal,
            feature_flags: FeatureFlags::empty(),
            contract: NodeContract {
                cap_codes: vec![1],
                effective_ctx_tokens: 64_000,
                protocol_caps,
                allowed_tools: vec!["fs.read".to_string()],
                approval_required_tools: vec!["net.send".to_string()],
                idle_sleep_sec: 900,
                token_budget_daily: 200_000,
            },
            empirical: EmpiricalStats::default(),
            core_payload: CorePayload::default(),
            metrics: BTreeMap::new(),
            metric_rules: Vec::new(),
            runtime_control: None,
            capability_note: None,
        })
        .expect("upsert");
    engine
        .handle_node_register(
            RegisterPayload {
                node_id: node_id.to_string(),
                node_kind: NodeKind::ExternalAdapter,
                cached_meta_version: 0,
                local_tools: vec!["fs.read".to_string()],
                quota_ratio: 1.0,
                load_ratio: 0.1,
                security_policy: None,
            },
            now_ts,
        )
        .expect("register");

    let tokens = Arc::new(TokenStore::new());
    tokens
        .insert_token("adm_p01", "admin_0", TokenRole::Admin)
        .expect("adm tok");
    tokens
        .insert_token("node_p01", node_id, TokenRole::Node)
        .expect("node tok");
    let state = Arc::new(HubState::new(Arc::clone(&engine), tokens));
    let app = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (
        engine,
        state,
        format!("http://127.0.0.1:{port}"),
        format!("127.0.0.1:{port}"),
        handle,
    )
}

#[tokio::test]
async fn p0_1_execution_states_zero_false_kills_targeted_recovery_and_hash_invariance() {
    let base_ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock")
        .as_secs() as i64;
    let (engine, state, app, _host_port, _server) =
        setup_engine_with_node("n_worker_win", PROTOCOL_CAP_TARGETED_TURN_RECOVERY, base_ts).await;

    // Prepare isolated workspace mimicking real incident scale: 57 workspace files + 66 patch/log files
    let tmp = TempDirGuard::new("khora_p01_ws");
    let ws_dir = tmp.path().join("workspace");
    let logs_dir = tmp.path().join("patches_and_logs");
    fs::create_dir_all(&ws_dir).expect("mkdir ws");
    fs::create_dir_all(&logs_dir).expect("mkdir logs");
    for i in 0..57 {
        fs::write(
            ws_dir.join(format!("module_{i:02}.rs")),
            format!("// workspace file {i}\npub fn f_{i}() -> usize {{ {i} }}\n"),
        )
        .expect("write ws file");
    }
    for i in 0..66 {
        fs::write(
            logs_dir.join(format!("artifact_log_{i:02}.patch")),
            format!("diff --git a/f{i} b/f{i}\n+ok {i}\n"),
        )
        .expect("write log file");
    }
    let hashes_before = hash_directory_tree(tmp.path());
    assert_eq!(hashes_before.len(), 57 + 66);

    // Persist a Khora artifact before recovery and record its hash
    let (art_val, _) = engine
        .execute_world_tool(
            "n_worker_win",
            TokenRole::Node,
            Some("sp_verify"),
            khora_core::WORLD_TOOL_ARTIFACT_PUT,
            &json!({
                "artifact_id": "art_p01_integrity",
                "title": "Pre-recovery artifact",
                "content": "immutable deliverable payload v1"
            }),
            base_ts,
        )
        .expect("artifact put");
    let art_hash_before = art_val["content_hash"]
        .as_str()
        .expect("art hash")
        .to_string();

    // Dispatch turn 1 and mark node Busy
    let disp1 = engine
        .submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_verify".to_string(),
                target_node_id: Some("n_worker_win".to_string()),
                input_type: 0,
                content: "run full verification suite".to_string(),
            },
            base_ts,
        )
        .expect("dispatch 1");
    let turn1_id = disp1.payload.turn_id.clone();
    engine
        .handle_node_state_change(
            StateChangePayload {
                node_id: "n_worker_win".to_string(),
                space_id: Some("sp_verify".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::Normal,
                turn_id: Some(turn1_id.clone()),
            },
            base_ts + 1,
        )
        .expect("busy");

    // 1. Model waiting via HTTP GET /v1/nodes/{id}/execution (pure numeric enum code 1)
    let (st, view_json) = http_json(
        &app,
        "GET",
        "/v1/nodes/n_worker_win/execution",
        "adm_p01",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        view_json["activity"],
        json!(ExecutionActivityKind::ModelWaiting as u8)
    );
    assert!(
        view_json["active_turns"][0]["decision_basis"]["last_activity_ts"]
            .as_i64()
            .is_some()
    );

    // 2. Command executing (short active child process, numeric code 2)
    let (st, cmd_view) = http_json(
        &app,
        "POST",
        "/v1/nodes/n_worker_win/telemetry",
        "node_p01",
        Some(json!({
            "turn_id": turn1_id,
            "activity": ExecutionActivityKind::CommandExecuting as u8,
            "active_child_processes": 1,
            "command_label": "git status --short",
            "reported_at": base_ts + 10
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        cmd_view["activity"],
        json!(ExecutionActivityKind::CommandExecuting as u8)
    );

    // 3. Silent long build (>40 min = 2500s silent, active child process = 1, fresh telemetry) -> ZERO false kill & ZERO stall alert!
    let t_silent_build = base_ts + 2_500;
    engine
        .handle_node_heartbeat_with_telemetry(
            HeartbeatPayload {
                node_id: "n_worker_win".to_string(),
                lifecycle_state: LifecycleState::Busy,
                quota_ratio: 1.0,
                load_ratio: 0.9,
            },
            Some(&ExecutionTelemetry {
                turn_id: Some(turn1_id.clone()),
                activity: Some(ExecutionActivityKind::BuildTesting),
                active_child_processes: Some(1),
                command_label: Some("cargo test --workspace".to_string()),
                reported_at: Some(t_silent_build - 10),
                ..Default::default()
            }),
            t_silent_build - 10,
        )
        .expect("hb build");
    let build_view = engine
        .describe_node_execution("n_worker_win", t_silent_build)
        .expect("describe build");
    assert_eq!(build_view.activity, ExecutionActivityKind::BuildTesting);
    assert!(
        engine
            .sweep_execution_stalls(t_silent_build)
            .expect("sweep")
            .is_empty()
    );
    let (rec_build, _) = engine
        .recover_stalled_turn(
            "watchdog",
            "n_worker_win",
            &turn1_id,
            None,
            None,
            true,
            t_silent_build,
        )
        .expect("attempt recover build");
    assert!(!rec_build.recovered);
    assert_eq!(rec_build.outcome, RecoveryActionOutcome::BlockedNotStalled);

    // 4. Waiting for approval -> ZERO false kill!
    let _pending_ap = engine
        .approvals()
        .register_pending(
            "n_worker_win".to_string(),
            Some("sp_verify".to_string()),
            turn1_id.clone(),
            "net.send".to_string(),
            json!({ "target": "staging" }),
            t_silent_build + 10,
        )
        .expect("pending ap");
    let ap_view = engine
        .describe_node_execution("n_worker_win", t_silent_build + 15)
        .expect("describe ap");
    assert_eq!(ap_view.activity, ExecutionActivityKind::ApprovalWaiting);
    let (rec_ap, _) = engine
        .recover_stalled_turn(
            "watchdog",
            "n_worker_win",
            &turn1_id,
            None,
            None,
            true,
            t_silent_build + 15,
        )
        .expect("attempt recover ap");
    assert!(!rec_ap.recovered);
    assert_eq!(rec_ap.outcome, RecoveryActionOutcome::BlockedNotStalled);
    let ap_id = engine.approvals().list_pending().expect("list")[0]
        .approval_id
        .clone();
    let _ = engine
        .approvals()
        .resolve(&ap_id, khora_proto::ApprovalDecision::AllowOnce);

    // 5. Sleep / wake grace -> ZERO false kill!
    let t_wake = t_silent_build + 30;
    engine
        .ingest_execution_telemetry(
            "n_worker_win",
            &ExecutionTelemetry {
                turn_id: Some(turn1_id.clone()),
                active_child_processes: Some(0),
                last_wake_ts: Some(t_wake),
                reported_at: Some(t_wake),
                ..Default::default()
            },
            t_wake,
        )
        .expect("wake tel");
    let wake_view = engine
        .describe_node_execution("n_worker_win", t_wake + 20)
        .expect("describe wake");
    assert_eq!(wake_view.activity, ExecutionActivityKind::SleepWaking);
    let (rec_wake, _) = engine
        .recover_stalled_turn(
            "watchdog",
            "n_worker_win",
            &turn1_id,
            None,
            None,
            true,
            t_wake + 20,
        )
        .expect("attempt recover wake");
    assert!(!rec_wake.recovered);

    // 6. Telemetry loss (past wake grace AND past telemetry_stale_sec=90) -> insufficient evidence, escalate to human, ZERO false kill!
    let t_tel_lost = t_wake + 300;
    let lost_view = engine
        .describe_node_execution("n_worker_win", t_tel_lost)
        .expect("describe lost");
    assert_eq!(lost_view.activity, ExecutionActivityKind::TelemetryLost);
    let (rec_lost, _) = engine
        .recover_stalled_turn(
            "watchdog",
            "n_worker_win",
            &turn1_id,
            None,
            None,
            true,
            t_tel_lost,
        )
        .expect("attempt recover lost");
    assert!(!rec_lost.recovered);
    assert_eq!(
        rec_lost.outcome,
        RecoveryActionOutcome::EscalatedInsufficientEvidence
    );
    assert!(rec_lost.escalated_to_human);

    // 7. Command succeeded (exit_code = 0) with 0 active children, fresh telemetry, hung past post_command_stall_sec (52 min = 3120s)
    let t_cmd_done = t_tel_lost + 100;
    let t_hung = t_cmd_done + 3_120;
    engine
        .handle_node_heartbeat_with_telemetry(
            HeartbeatPayload {
                node_id: "n_worker_win".to_string(),
                lifecycle_state: LifecycleState::Busy,
                quota_ratio: 1.0,
                load_ratio: 0.02,
            },
            Some(&ExecutionTelemetry {
                turn_id: Some(turn1_id.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(t_cmd_done),
                command_label: Some("pnpm verify (1520 passed, 0 failed)".to_string()),
                progress_seq: Some(10),
                reported_at: Some(t_hung - 5),
                ..Default::default()
            }),
            t_hung - 5,
        )
        .expect("hb hung");

    let stalled_view = engine
        .describe_node_execution("n_worker_win", t_hung)
        .expect("describe stalled");
    assert_eq!(stalled_view.activity, ExecutionActivityKind::TrulyStalled);
    assert_eq!(stalled_view.active_turns[0].command_exit_code, Some(0));
    assert!(
        stalled_view.active_turns[0]
            .decision_basis
            .sufficient_evidence_for_recovery
    );

    // 7a. Alert emitted ONLY ONCE within declared window
    let alerts_1 = engine.sweep_execution_stalls(t_hung).expect("sweep 1");
    assert_eq!(alerts_1.len(), 1);
    assert_eq!(alerts_1[0].command_exit_code, Some(0));
    let alerts_2 = engine.sweep_execution_stalls(t_hung + 30).expect("sweep 2");
    assert_eq!(alerts_2.len(), 0);

    // 7a-extra. Unbound/disconnected worker MUST NOT report recovered and MUST NOT release occupancy!
    let (rec_unbound, disp_unbound) = state
        .recover_stalled_turn(
            "admin_0",
            "n_worker_win",
            &turn1_id,
            Some(10),
            None,
            true,
            t_hung + 1,
        )
        .expect("unbound attempt");
    assert!(!rec_unbound.recovered);
    assert!(!rec_unbound.pending_confirmation);
    assert!(rec_unbound.escalated_to_human);
    assert_eq!(
        rec_unbound.outcome,
        RecoveryActionOutcome::EscalatedNodeUnavailable
    );
    assert_eq!(disp_unbound, 0);
    assert!(
        engine
            .nodes()
            .get_active_turn("n_worker_win", &turn1_id)
            .is_ok()
    );

    // 7b. Fresh progress arriving right before recovery aborts recovery AND restarts the silence window!
    engine
        .ingest_execution_telemetry(
            "n_worker_win",
            &ExecutionTelemetry {
                turn_id: Some(turn1_id.clone()),
                progress_seq: Some(11),
                reported_at: Some(t_hung + 35),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                ..Default::default()
            },
            t_hung + 35,
        )
        .expect("fresh progress tel");
    let view_after_prog = engine
        .describe_node_execution("n_worker_win", t_hung + 36)
        .expect("describe after progress");
    assert!(
        !view_after_prog.active_turns[0]
            .decision_basis
            .sufficient_evidence_for_recovery
    );
    assert_eq!(
        view_after_prog.active_turns[0].decision_basis.rule_code,
        ExecutionRuleCode::FreshProgressResetSilenceWindow
    );
    let (rec_abort, _) = engine
        .recover_stalled_turn(
            "watchdog",
            "n_worker_win",
            &turn1_id,
            Some(10),
            None,
            true,
            t_hung + 36,
        )
        .expect("abort recover");
    assert!(!rec_abort.recovered);
    assert_eq!(rec_abort.outcome, RecoveryActionOutcome::AbortedNewProgress);

    // 7c. After waiting a full fresh silence window past post_command_stall_sec (120s) with fresh
    // process evidence, perform two-phase targeted recovery with live bound WS channel!
    let t_recover_ready = t_hung + 200;
    engine
        .handle_node_heartbeat_with_telemetry(
            HeartbeatPayload {
                node_id: "n_worker_win".to_string(),
                lifecycle_state: LifecycleState::Busy,
                quota_ratio: 1.0,
                load_ratio: 0.02,
            },
            Some(&ExecutionTelemetry {
                turn_id: Some(turn1_id.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(t_cmd_done),
                reported_at: Some(t_recover_ready - 2),
                ..Default::default()
            }),
            t_recover_ready - 2,
        )
        .expect("fresh stalled telemetry after silence reset");

    // Plain heartbeat 180s later MUST NOT keep old process evidence fresh!
    engine
        .handle_node_heartbeat(
            HeartbeatPayload {
                node_id: "n_worker_win".to_string(),
                lifecycle_state: LifecycleState::Busy,
                quota_ratio: 1.0,
                load_ratio: 0.02,
            },
            t_recover_ready + 180,
        )
        .expect("plain hb");
    let stale_after_hb = engine
        .describe_node_execution("n_worker_win", t_recover_ready + 181)
        .expect("describe stale after hb");
    assert_eq!(
        stale_after_hb.activity,
        ExecutionActivityKind::TelemetryLost
    );
    assert!(
        !stale_after_hb.active_turns[0]
            .decision_basis
            .sufficient_evidence_for_recovery
    );
    assert_eq!(
        stale_after_hb.active_turns[0].decision_basis.rule_code,
        ExecutionRuleCode::ProcessTelemetryStaleAfterPlainHeartbeat
    );

    // Refresh genuine process telemetry before executing two-phase recovery
    let t_phase1 = t_recover_ready + 185;
    engine
        .ingest_execution_telemetry(
            "n_worker_win",
            &ExecutionTelemetry {
                turn_id: Some(turn1_id.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(t_cmd_done),
                reported_at: Some(t_phase1),
                ..Default::default()
            },
            t_phase1,
        )
        .expect("refresh process tel");

    let (ws_tx, mut ws_rx) = tokio::sync::mpsc::channel(16);
    state
        .bind_node_conn("n_worker_win", 1, ws_tx)
        .expect("bind ws");

    // Phase 1: Hub sends op=107 action="recover_turn" with target_turn_id (NO source_commit!) and HOLDS occupancy!
    let (rec_req, disp_phase1) = state
        .recover_stalled_turn(
            "admin_0",
            "n_worker_win",
            &turn1_id,
            None,
            Some("post-verify hang recovery"),
            true,
            t_phase1 + 1,
        )
        .expect("phase 1 request");
    assert!(
        !rec_req.recovered,
        "Phase 1 must NOT claim recovered before node confirmation"
    );
    assert!(rec_req.pending_confirmation);
    assert_eq!(
        rec_req.outcome,
        RecoveryActionOutcome::RequestedPendingConfirmation
    );
    assert_eq!(disp_phase1, 0);
    assert!(
        engine
            .nodes()
            .get_active_turn("n_worker_win", &turn1_id)
            .is_ok(),
        "occupancy must remain held until explicit confirmation"
    );

    let ctrl_env = ws_rx.try_recv().expect("op=107 recover_turn frame");
    assert_eq!(ctrl_env.op, OpCode::NodeControl);
    assert_eq!(ctrl_env.p["action"], json!("recover_turn"));
    assert_eq!(ctrl_env.p["target_turn_id"], json!(turn1_id));
    assert!(
        ctrl_env.p.get("source_commit").is_none(),
        "must NEVER abuse source_commit for target_turn_id"
    );
    let req_id = ctrl_env.p["recovery_request_id"]
        .as_str()
        .expect("recovery_request_id")
        .to_string();

    // Phase 2: Explicit node confirmation via HTTP POST /v1/nodes/{id}/turns/{tid}/recovery-result
    let (st, conf_resp) = http_json(
        &app,
        "POST",
        &format!("/v1/nodes/n_worker_win/turns/{turn1_id}/recovery-result"),
        "node_p01",
        Some(json!({
            "recovery_request_id": req_id,
            "target_turn_id": turn1_id,
            "result_code": RecoveryConfirmationCode::TargetStopped as u8,
            "observed_progress_seq": 11,
            "command_exit_code": 0,
            "active_child_processes": 0
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(conf_resp["result"]["recovered"], json!(true));
    assert_eq!(
        conf_resp["result"]["outcome"],
        json!(RecoveryActionOutcome::RecoveredTargetTurn as u8)
    );
    assert_eq!(conf_resp["result"]["command_exit_code"], json!(0));
    assert_eq!(
        conf_resp["result"]["turn_outcome"],
        json!(TurnOutcome::RecoveredFromStall as u8)
    );

    let saved_outcome = engine.get_turn_outcome(&turn1_id).expect("saved outcome");
    assert_eq!(saved_outcome.command_exit_code, Some(0));
    assert_eq!(saved_outcome.turn_outcome, TurnOutcome::RecoveredFromStall);

    // 8. Audit trail persisted and queryable via HTTP GET /v1/reliability/recovery-audit
    let (st, audit_json) = http_json(
        &app,
        "GET",
        "/v1/reliability/recovery-audit",
        "adm_p01",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let audit_entries = audit_json["entries"].as_array().expect("entries");
    assert!(audit_entries.len() >= 6);
    assert_eq!(
        audit_entries[0]["outcome"],
        json!(RecoveryActionOutcome::RecoveredTargetTurn as u8)
    );

    // 9. Node returned to Idle and immediately accepts and finishes the NEXT task!
    let node_after = engine
        .nodes()
        .get_node("n_worker_win")
        .expect("get")
        .expect("some");
    assert_eq!(node_after.meta.lifecycle_state, LifecycleState::Idle);
    assert!(node_after.active_turns.is_empty());

    let disp2 = engine
        .submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_verify".to_string(),
                target_node_id: Some("n_worker_win".to_string()),
                input_type: 0,
                content: "next task after recovery".to_string(),
            },
            t_phase1 + 20,
        )
        .expect("dispatch 2 succeeds");
    engine
        .handle_turn_done(
            "n_worker_win",
            TurnDonePayload {
                turn_id: disp2.payload.turn_id.clone(),
                status_code: 0,
                output: "next task completed cleanly".to_string(),
                usage: UsageStats {
                    in_tokens: 100,
                    cached_in_tokens: 0,
                    out_tokens: 40,
                    latency_ms: 250,
                },
                phases: Vec::new(),
            },
            t_phase1 + 30,
        )
        .expect("turn 2 done");

    // 10. Verify recovery attempt limit escalates to human when exceeded on a repeated stuck turn
    let disp3 = engine
        .submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_verify".to_string(),
                target_node_id: Some("n_worker_win".to_string()),
                input_type: 0,
                content: "limit test".to_string(),
            },
            t_phase1 + 40,
        )
        .expect("dispatch 3");
    engine
        .set_stall_policy(StallPolicyConfig {
            max_recovery_attempts_per_turn: 0,
            ..engine.stall_policy()
        })
        .expect("set limit 0");
    let t_lim = t_phase1 + 500;
    engine
        .handle_node_heartbeat_with_telemetry(
            HeartbeatPayload {
                node_id: "n_worker_win".to_string(),
                lifecycle_state: LifecycleState::Busy,
                quota_ratio: 1.0,
                load_ratio: 0.0,
            },
            Some(&ExecutionTelemetry {
                turn_id: Some(disp3.payload.turn_id.clone()),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(t_phase1 + 50),
                reported_at: Some(t_lim),
                ..Default::default()
            }),
            t_lim,
        )
        .expect("hb lim");
    let (rec_lim, _) = state
        .recover_stalled_turn(
            "watchdog",
            "n_worker_win",
            &disp3.payload.turn_id,
            None,
            None,
            true,
            t_lim + 1,
        )
        .expect("recover lim");
    assert!(!rec_lim.recovered);
    assert_eq!(
        rec_lim.outcome,
        RecoveryActionOutcome::EscalatedAttemptLimitReached
    );
    assert!(rec_lim.escalated_to_human);

    // 11. Workspace files (57 + 66 = 123 files) & Khora artifact hash are 100% unchanged!
    let hashes_after = hash_directory_tree(tmp.path());
    assert_eq!(hashes_before, hashes_after);
    let (art_get, _) = engine
        .execute_world_tool(
            "n_worker_win",
            TokenRole::Node,
            Some("sp_verify"),
            khora_core::WORLD_TOOL_ARTIFACT_GET,
            &json!({ "artifact_id": "art_p01_integrity" }),
            t_lim + 5,
        )
        .expect("artifact get");
    assert_eq!(art_get["artifact"]["content_hash"], json!(art_hash_before));
}

#[tokio::test]
async fn p0_1_isolated_live_worker_parallel_sibling_turns_legacy_reject_and_hash_invariance() {
    let base_ts = 1_797_920_000_i64;
    // Start with protocol_caps = 0 so we first verify legacy node rejection, then reconnect with recovery_protocol_version = 1!
    let (engine, state, _app, host_port, server) =
        setup_engine_with_node("n_live_worker", 0, base_ts).await;

    let tmp = TempDirGuard::new("khora_p01_live_ws");
    for i in 0..12 {
        fs::write(
            tmp.path().join(format!("work_{i:02}.txt")),
            format!("isolated live worker file {i}\n"),
        )
        .expect("write file");
    }
    let hashes_before = hash_directory_tree(tmp.path());
    let (art_val, _) = engine
        .execute_world_tool(
            "n_live_worker",
            TokenRole::Node,
            Some("sp_verify"),
            khora_core::WORLD_TOOL_ARTIFACT_PUT,
            &json!({
                "artifact_id": "art_p01_live",
                "title": "Live worker artifact",
                "content": "live worker immutable payload"
            }),
            base_ts,
        )
        .expect("art put");
    let art_hash_before = art_val["content_hash"].as_str().expect("hash").to_string();

    // 1. Connect legacy node (no recovery_protocol_version, protocol_caps = 0)
    let ws_url = format!("ws://{host_port}/v1/ws/node?token=node_p01");
    let (mut ws_legacy, _) = tokio_tungstenite::connect_async(&ws_url)
        .await
        .expect("connect legacy");
    let reg_legacy = Envelope {
        v: PROTOCOL_VERSION,
        op: OpCode::NodeRegister,
        seq: 1,
        ref_seq: None,
        ts: base_ts,
        p: serde_json::to_value(RegisterPayload {
            node_id: "n_live_worker".to_string(),
            node_kind: NodeKind::ExternalAdapter,
            cached_meta_version: 0,
            local_tools: vec!["fs.read".to_string()],
            quota_ratio: 1.0,
            load_ratio: 0.1,
            security_policy: None,
        })
        .expect("reg"),
    };
    ws_legacy
        .send(Message::Text(
            serde_json::to_string(&reg_legacy).unwrap().into(),
        ))
        .await
        .expect("send legacy reg");
    let _ = tokio::time::timeout(Duration::from_secs(2), ws_legacy.next())
        .await
        .expect("welcome");

    // Dispatch TWO parallel sibling turns to the same worker!
    let d_stalled = engine
        .submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_verify".to_string(),
                target_node_id: Some("n_live_worker".to_string()),
                input_type: 0,
                content: "stalled target turn".to_string(),
            },
            base_ts + 1,
        )
        .expect("d_stalled");
    let d_sibling = engine
        .submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_verify".to_string(),
                target_node_id: Some("n_live_worker".to_string()),
                input_type: 0,
                content: "healthy parallel sibling turn".to_string(),
            },
            base_ts + 2,
        )
        .expect("d_sibling");
    let t_stalled_id = d_stalled.payload.turn_id.clone();
    let t_sibling_id = d_sibling.payload.turn_id.clone();

    // Run a real local child command in the isolated temp dir and capture its real exit code 0!
    let child_status = if cfg!(windows) {
        std::process::Command::new("cmd")
            .args(["/C", "echo isolated_check_ok"])
            .current_dir(tmp.path())
            .status()
            .expect("run cmd")
    } else {
        std::process::Command::new("sh")
            .args(["-c", "echo isolated_check_ok"])
            .current_dir(tmp.path())
            .status()
            .expect("run sh")
    };
    let real_exit_code = child_status.code().unwrap_or(-1);
    assert_eq!(real_exit_code, 0);

    let t_hung = base_ts + 600;
    engine
        .handle_node_heartbeat_with_telemetry(
            HeartbeatPayload {
                node_id: "n_live_worker".to_string(),
                lifecycle_state: LifecycleState::Busy,
                quota_ratio: 1.0,
                load_ratio: 0.3,
            },
            Some(&ExecutionTelemetry {
                turn_id: Some(t_stalled_id.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(real_exit_code),
                last_command_finished_at: Some(base_ts + 10),
                progress_seq: Some(3),
                reported_at: Some(t_hung),
                ..Default::default()
            }),
            t_hung,
        )
        .expect("stalled tel");
    // Sibling turn has active build child process (must NEVER be touched!)
    engine
        .ingest_execution_telemetry(
            "n_live_worker",
            &ExecutionTelemetry {
                turn_id: Some(t_sibling_id.clone()),
                activity: Some(ExecutionActivityKind::BuildTesting),
                active_child_processes: Some(1),
                progress_seq: Some(4),
                reported_at: Some(t_hung),
                ..Default::default()
            },
            t_hung,
        )
        .expect("sibling tel");

    // Legacy node without targeted recovery capability -> EscalatedNodeUnsupported, occupancy HELD!
    let (res_legacy, _) = state
        .recover_stalled_turn(
            "admin_0",
            "n_live_worker",
            &t_stalled_id,
            Some(3),
            None,
            true,
            t_hung + 1,
        )
        .expect("legacy recover");
    assert!(!res_legacy.recovered);
    assert!(res_legacy.escalated_to_human);
    assert_eq!(
        res_legacy.outcome,
        RecoveryActionOutcome::EscalatedNodeUnsupported
    );
    assert!(
        engine
            .nodes()
            .get_active_turn("n_live_worker", &t_stalled_id)
            .is_ok()
    );

    // 2. Reconnect with capable isolated worker advertising recovery_protocol_version = 1!
    let (mut ws_capable, _) = tokio_tungstenite::connect_async(&ws_url)
        .await
        .expect("connect capable");
    let mut reg_p = serde_json::to_value(RegisterPayload {
        node_id: "n_live_worker".to_string(),
        node_kind: NodeKind::ExternalAdapter,
        cached_meta_version: 0,
        local_tools: vec!["fs.read".to_string()],
        quota_ratio: 1.0,
        load_ratio: 0.3,
        security_policy: None,
    })
    .expect("reg");
    reg_p["recovery_protocol_version"] = json!(1);
    reg_p["in_flight_turn_ids"] = json!([t_stalled_id, t_sibling_id]);
    ws_capable
        .send(Message::Text(
            serde_json::to_string(&Envelope {
                v: PROTOCOL_VERSION,
                op: OpCode::NodeRegister,
                seq: 2,
                ref_seq: None,
                ts: t_hung + 2,
                p: reg_p,
            })
            .unwrap()
            .into(),
        ))
        .await
        .expect("send capable reg");
    let _ = tokio::time::timeout(Duration::from_secs(2), ws_capable.next())
        .await
        .expect("welcome capable");
    drop(ws_legacy);

    // Phase 1: Hub sends op=107 action="recover_turn" targeting ONLY t_stalled_id
    let (res_p1, _) = state
        .recover_stalled_turn(
            "admin_0",
            "n_live_worker",
            &t_stalled_id,
            Some(3),
            None,
            true,
            t_hung + 3,
        )
        .expect("capable phase 1");
    assert!(!res_p1.recovered);
    assert!(res_p1.pending_confirmation);

    // Capable worker receives op=107 over real WS
    let frame_msg = tokio::time::timeout(Duration::from_secs(2), ws_capable.next())
        .await
        .expect("ctrl timeout")
        .expect("stream")
        .expect("frame");
    let ctrl_env: Envelope = match frame_msg {
        Message::Text(t) => serde_json::from_str(&t).expect("parse ctrl"),
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(ctrl_env.op, OpCode::NodeControl);
    assert_eq!(ctrl_env.p["action"], json!("recover_turn"));
    assert_eq!(ctrl_env.p["target_turn_id"], json!(t_stalled_id));
    assert_eq!(ctrl_env.p["expected_progress_seq"], json!(3));
    let recovery_request_id = ctrl_env.p["recovery_request_id"]
        .as_str()
        .expect("req id")
        .to_string();

    // Generic op=900 ACK from worker MUST NOT release occupancy!
    let generic_ack = Envelope {
        v: PROTOCOL_VERSION,
        op: OpCode::Ack,
        seq: 3,
        ref_seq: Some(ctrl_env.seq),
        ts: t_hung + 4,
        p: json!({ "node_id": "n_live_worker", "status_code": 0 }),
    };
    ws_capable
        .send(Message::Text(
            serde_json::to_string(&generic_ack).unwrap().into(),
        ))
        .await
        .expect("send generic ack");
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(
        engine
            .nodes()
            .get_active_turn("n_live_worker", &t_stalled_id)
            .is_ok(),
        "generic op=900 ACK must NEVER prematurely release target turn!"
    );

    // Worker re-checks progress_seq (still 3), terminates ONLY t_stalled_id (keeping t_sibling_id running),
    // and sends explicit op=107 action="recover_turn_result" with TargetStopped (1)!
    let confirm_env = Envelope {
        v: PROTOCOL_VERSION,
        op: OpCode::NodeControl,
        seq: 4,
        ref_seq: Some(ctrl_env.seq),
        ts: t_hung + 5,
        p: json!({
            "action": "recover_turn_result",
            "recovery_request_id": recovery_request_id,
            "target_turn_id": t_stalled_id,
            "result_code": RecoveryConfirmationCode::TargetStopped as u8,
            "observed_progress_seq": 3,
            "command_exit_code": real_exit_code,
            "active_child_processes": 0
        }),
    };
    ws_capable
        .send(Message::Text(
            serde_json::to_string(&confirm_env).unwrap().into(),
        ))
        .await
        .expect("send explicit confirm");
    let ack_msg = tokio::time::timeout(Duration::from_secs(2), ws_capable.next())
        .await
        .expect("confirm ack")
        .expect("stream")
        .expect("frame");
    let ack_env: Envelope = match ack_msg {
        Message::Text(t) => serde_json::from_str(&t).expect("parse ack"),
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(ack_env.op, OpCode::Ack);
    assert_eq!(ack_env.p["turn_id"], json!(t_stalled_id));

    // Verify ONLY t_stalled_id was released; parallel sibling turn t_sibling_id is STILL active & Busy!
    assert!(
        engine
            .nodes()
            .get_active_turn("n_live_worker", &t_stalled_id)
            .is_err()
    );
    assert!(
        engine
            .nodes()
            .get_active_turn("n_live_worker", &t_sibling_id)
            .is_ok(),
        "parallel sibling turn MUST remain untouched!"
    );
    let node_mid = engine.nodes().get_node("n_live_worker").unwrap().unwrap();
    assert_eq!(node_mid.meta.lifecycle_state, LifecycleState::Busy);

    // Sibling turn finishes cleanly via op=204 TurnDone -> node transitions to Idle!
    let done_sib = Envelope {
        v: PROTOCOL_VERSION,
        op: OpCode::TurnDone,
        seq: 5,
        ref_seq: None,
        ts: t_hung + 10,
        p: serde_json::to_value(TurnDonePayload {
            turn_id: t_sibling_id.clone(),
            status_code: 0,
            output: "sibling completed cleanly".to_string(),
            usage: UsageStats {
                in_tokens: 50,
                cached_in_tokens: 0,
                out_tokens: 20,
                latency_ms: 120,
            },
            phases: Vec::new(),
        })
        .unwrap(),
    };
    ws_capable
        .send(Message::Text(
            serde_json::to_string(&done_sib).unwrap().into(),
        ))
        .await
        .expect("send sibling done");
    let _ = tokio::time::timeout(Duration::from_secs(2), ws_capable.next())
        .await
        .expect("sibling done ack");
    // Standard adapter protocol: send op=104 NodeStateChange (Busy -> Idle) after last active turn finishes
    let idle_env = Envelope {
        v: PROTOCOL_VERSION,
        op: OpCode::NodeStateChange,
        seq: 6,
        ref_seq: None,
        ts: t_hung + 11,
        p: serde_json::to_value(StateChangePayload {
            node_id: "n_live_worker".to_string(),
            space_id: Some("sp_verify".to_string()),
            prev_state: LifecycleState::Busy,
            next_state: LifecycleState::Idle,
            reason_code: ReasonCode::Normal,
            turn_id: Some(t_sibling_id.clone()),
        })
        .unwrap(),
    };
    ws_capable
        .send(Message::Text(
            serde_json::to_string(&idle_env).unwrap().into(),
        ))
        .await
        .expect("send idle state");
    let _ = tokio::time::timeout(Duration::from_secs(2), ws_capable.next())
        .await
        .expect("idle state ack");
    let node_final = engine.nodes().get_node("n_live_worker").unwrap().unwrap();
    assert_eq!(node_final.meta.lifecycle_state, LifecycleState::Idle);
    assert!(node_final.active_turns.is_empty());

    // Workspace & artifact hashes untouched!
    assert_eq!(hashes_before, hash_directory_tree(tmp.path()));
    let (art_after, _) = engine
        .execute_world_tool(
            "n_live_worker",
            TokenRole::Node,
            Some("sp_verify"),
            khora_core::WORLD_TOOL_ARTIFACT_GET,
            &json!({ "artifact_id": "art_p01_live" }),
            t_hung + 12,
        )
        .expect("art get");
    assert_eq!(
        art_after["artifact"]["content_hash"],
        json!(art_hash_before)
    );

    drop(ws_capable);
    server.abort();
}

struct ChildProcessGuard(Option<std::process::Child>);

impl ChildProcessGuard {
    fn spawn_long_running(workdir: &std::path::Path) -> Self {
        let child = if cfg!(windows) {
            std::process::Command::new("ping")
                .args(["-n", "120", "127.0.0.1"])
                .current_dir(workdir)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("spawn windows isolated sleeper")
        } else {
            std::process::Command::new("sleep")
                .arg("120")
                .current_dir(workdir)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("spawn unix isolated sleeper")
        };
        Self(Some(child))
    }

    fn pid(&self) -> u32 {
        self.0.as_ref().expect("child present").id()
    }

    fn is_alive(&mut self) -> bool {
        self.0
            .as_mut()
            .and_then(|c| c.try_wait().ok())
            .is_some_and(|st| st.is_none())
    }

    fn kill_and_wait(&mut self) -> std::process::ExitStatus {
        let c = self.0.as_mut().expect("child present");
        let _ = c.kill();
        c.wait().expect("wait killed child")
    }
}

impl Drop for ChildProcessGuard {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[tokio::test]
async fn p0_1_real_os_process_targeted_kill_preserves_sibling_and_hashes() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let tmp = TempDirGuard::new("khora_p01_real_kill");
    let db_path = tmp.path().join("hub_real_kill.db");
    let work_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&work_dir).expect("mkdir workspace");
    std::fs::write(work_dir.join("module.rs"), "pub fn stable() -> u32 { 7 }\n").expect("w1");
    std::fs::write(work_dir.join("notes.txt"), "do_not_touch=true\n").expect("w2");
    let hashes_before = hash_directory_tree(&work_dir);

    let engine = Arc::new(HubEngine::with_db_path(&db_path).expect("open sqlite"));
    let base_ts = 1_797_940_000_i64;
    engine
        .set_stall_policy(StallPolicyConfig {
            post_command_stall_sec: 120,
            generic_stall_alert_sec: 600,
            telemetry_stale_sec: 90,
            wake_grace_sec: 120,
            max_recovery_attempts_per_turn: 2,
            max_recovery_attempts_per_node: 5,
            node_recovery_window_sec: 3_600,
            recovery_confirm_timeout_sec: 60,
        })
        .expect("policy");
    engine
        .create_space(Space {
            space_id: "sp_kill".to_string(),
            space_type: SpaceType::DynamicGroup,
            gov_policy: GovPolicy::Autonomous,
            member_ids: vec!["n_real_worker".to_string()],
            shared_mem_scope_id: "mem_kill".to_string(),
            stage_hint: None,
            max_turns: 20,
            token_budget_cap: 100_000,
            on_close_archive_mode: 0,
        })
        .expect("space");
    // Pre-seed NodeContract with protocol_caps = 0 so WS op=101 protocol_caps=1 alone is exercised!
    engine
        .nodes()
        .upsert_profile(NodeMeta {
            node_id: "n_real_worker".to_string(),
            meta_version: 1,
            lifecycle_state: LifecycleState::Offline,
            reason_code: ReasonCode::Normal,
            feature_flags: FeatureFlags::empty(),
            contract: NodeContract {
                cap_codes: vec![1],
                effective_ctx_tokens: 32_000,
                protocol_caps: 0,
                allowed_tools: vec!["fs.read".to_string()],
                approval_required_tools: Vec::new(),
                idle_sleep_sec: 300,
                token_budget_daily: 500_000,
            },
            empirical: EmpiricalStats::default(),
            core_payload: CorePayload::default(),
            metrics: BTreeMap::new(),
            metric_rules: Vec::new(),
            runtime_control: None,
            capability_note: None,
        })
        .expect("upsert worker");

    let tokens = Arc::new(TokenStore::new());
    tokens
        .insert_token("adm_kill", "admin_0", TokenRole::Admin)
        .expect("adm");
    tokens
        .insert_token("wrk_kill", "n_real_worker", TokenRole::Node)
        .expect("wrk");
    let state = Arc::new(HubState::new(Arc::clone(&engine), tokens));
    let app = build_router(Arc::clone(&state));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Connect isolated worker declaring ONLY protocol_caps=1 (no recovery_protocol_version)
    let ws_url = format!("ws://{addr}/v1/ws/node?token=wrk_kill");
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url)
        .await
        .expect("ws connect");
    let mut reg_p = serde_json::to_value(RegisterPayload {
        node_id: "n_real_worker".to_string(),
        node_kind: NodeKind::ExternalAdapter,
        cached_meta_version: 0,
        local_tools: vec!["fs.read".to_string()],
        quota_ratio: 1.0,
        load_ratio: 0.2,
        security_policy: None,
    })
    .expect("reg");
    reg_p["protocol_caps"] = json!(PROTOCOL_CAP_TARGETED_TURN_RECOVERY);
    ws.send(Message::Text(
        serde_json::to_string(&Envelope {
            v: PROTOCOL_VERSION,
            op: OpCode::NodeRegister,
            seq: 1,
            ref_seq: None,
            ts: base_ts,
            p: reg_p,
        })
        .unwrap()
        .into(),
    ))
    .await
    .expect("send reg");
    let _ = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .expect("welcome");

    // Dispatch TWO parallel turns, each backed by its own REAL OS child process!
    let d_target = engine
        .submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_kill".to_string(),
                target_node_id: Some("n_real_worker".to_string()),
                input_type: 0,
                content: "target turn with real os child".to_string(),
            },
            base_ts + 1,
        )
        .expect("d_target");
    let d_sibling = engine
        .submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_kill".to_string(),
                target_node_id: Some("n_real_worker".to_string()),
                input_type: 0,
                content: "sibling turn with real os child".to_string(),
            },
            base_ts + 2,
        )
        .expect("d_sibling");
    let t_target = d_target.payload.turn_id.clone();
    let t_sibling = d_sibling.payload.turn_id.clone();

    let mut target_proc = ChildProcessGuard::spawn_long_running(&work_dir);
    let mut sibling_proc = ChildProcessGuard::spawn_long_running(&work_dir);
    assert_ne!(target_proc.pid(), sibling_proc.pid());
    assert!(target_proc.is_alive(), "target OS process must be alive");
    assert!(sibling_proc.is_alive(), "sibling OS process must be alive");

    // Target turn completed its build command with exit_code=0, now stuck with 0 test children
    // while its turn adapter subprocess (target_proc) is wedged; sibling turn has active build child.
    let t_hung = base_ts + 500;
    engine
        .ingest_execution_telemetry(
            "n_real_worker",
            &ExecutionTelemetry {
                turn_id: Some(t_target.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(base_ts + 20),
                progress_seq: Some(5),
                reported_at: Some(t_hung),
                ..Default::default()
            },
            t_hung,
        )
        .expect("target tel");
    engine
        .ingest_execution_telemetry(
            "n_real_worker",
            &ExecutionTelemetry {
                turn_id: Some(t_sibling.clone()),
                activity: Some(ExecutionActivityKind::BuildTesting),
                active_child_processes: Some(1),
                progress_seq: Some(6),
                reported_at: Some(t_hung),
                ..Default::default()
            },
            t_hung,
        )
        .expect("sibling tel");

    // Phase 1: Hub sends op=107 recover_turn targeting ONLY t_target
    let (res_p1, _) = state
        .recover_stalled_turn(
            "admin_0",
            "n_real_worker",
            &t_target,
            Some(5),
            None,
            true,
            t_hung + 1,
        )
        .expect("phase 1");
    assert!(
        res_p1.pending_confirmation,
        "protocol_caps=1 alone must be recognized: {:?}",
        res_p1.outcome
    );

    let frame_msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .expect("ctrl timeout")
        .expect("stream")
        .expect("frame");
    let ctrl_env: Envelope = match frame_msg {
        Message::Text(t) => serde_json::from_str(&t).expect("parse ctrl"),
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(ctrl_env.op, OpCode::NodeControl);
    assert_eq!(ctrl_env.p["action"], json!("recover_turn"));
    assert_eq!(ctrl_env.p["target_turn_id"], json!(t_target));
    let req_id = ctrl_env.p["recovery_request_id"]
        .as_str()
        .expect("req_id")
        .to_string();

    // Isolated worker executes REAL OS-level targeted termination on ONLY target_proc!
    let kill_status = target_proc.kill_and_wait();
    assert!(!target_proc.is_alive(), "target OS process must be dead");
    assert!(
        sibling_proc.is_alive(),
        "sibling OS process MUST remain alive after targeted kill!"
    );

    // Worker reports explicit TargetStopped (even if worker supplies the kill exit code != 0,
    // Hub MUST preserve the turn's original command_exit_code = Some(0)!).
    let confirm_env = Envelope {
        v: PROTOCOL_VERSION,
        op: OpCode::NodeControl,
        seq: 2,
        ref_seq: Some(ctrl_env.seq),
        ts: t_hung + 2,
        p: json!({
            "action": "recover_turn_result",
            "recovery_request_id": req_id,
            "target_turn_id": t_target,
            "result_code": RecoveryConfirmationCode::TargetStopped as u8,
            "observed_progress_seq": 5,
            "command_exit_code": kill_status.code().unwrap_or(9),
            "active_child_processes": 0
        }),
    };
    ws.send(Message::Text(
        serde_json::to_string(&confirm_env).unwrap().into(),
    ))
    .await
    .expect("send confirm");
    let _ = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .expect("confirm ack");

    // Verify ONLY t_target released, original exit code 0 preserved, t_sibling still running & Busy
    assert!(
        engine
            .nodes()
            .get_active_turn("n_real_worker", &t_target)
            .is_err()
    );
    assert!(
        engine
            .nodes()
            .get_active_turn("n_real_worker", &t_sibling)
            .is_ok()
    );
    let outcome = engine.get_turn_outcome(&t_target).expect("outcome");
    assert_eq!(outcome.turn_outcome, TurnOutcome::RecoveredFromStall);
    assert_eq!(
        outcome.command_exit_code,
        Some(0),
        "original command exit code 0 must never be overwritten by process kill exit code"
    );
    assert!(sibling_proc.is_alive(), "sibling OS process still alive");
    assert_eq!(hashes_before, hash_directory_tree(&work_dir));

    // Cleanly stop sibling process and complete sibling turn
    let _ = sibling_proc.kill_and_wait();
    drop(ws);
    server.abort();
}

#[tokio::test]
async fn p0_1_r3_regression_ordering_partial_duplicate_timeout_multistage_rollback_and_restart() {
    let tmp = TempDirGuard::new("khora_p01_r3_reg");
    let db_path = tmp.path().join("hub_p01_r3.db");
    let base_ts = 1_797_945_000_i64;

    let engine = Arc::new(HubEngine::with_db_path(&db_path).expect("open sqlite"));
    engine
        .set_stall_policy(StallPolicyConfig {
            post_command_stall_sec: 120,
            generic_stall_alert_sec: 600,
            telemetry_stale_sec: 90,
            wake_grace_sec: 120,
            max_recovery_attempts_per_turn: 2,
            max_recovery_attempts_per_node: 5,
            node_recovery_window_sec: 3_600,
            recovery_confirm_timeout_sec: 60,
        })
        .expect("policy");
    engine
        .create_space(Space {
            space_id: "sp_r3".to_string(),
            space_type: SpaceType::DynamicGroup,
            gov_policy: GovPolicy::Autonomous,
            member_ids: vec!["n_r3".to_string()],
            shared_mem_scope_id: "mem_r3".to_string(),
            stage_hint: None,
            max_turns: 20,
            token_budget_cap: 100_000,
            on_close_archive_mode: 0,
        })
        .expect("space");
    engine
        .nodes()
        .upsert_profile(NodeMeta {
            node_id: "n_r3".to_string(),
            meta_version: 1,
            lifecycle_state: LifecycleState::Offline,
            reason_code: ReasonCode::Normal,
            feature_flags: FeatureFlags::empty(),
            contract: NodeContract {
                cap_codes: vec![1],
                effective_ctx_tokens: 32_000,
                protocol_caps: PROTOCOL_CAP_TARGETED_TURN_RECOVERY,
                allowed_tools: vec!["fs.read".to_string()],
                approval_required_tools: Vec::new(),
                idle_sleep_sec: 300,
                token_budget_daily: 500_000,
            },
            empirical: EmpiricalStats::default(),
            core_payload: CorePayload::default(),
            metrics: BTreeMap::new(),
            metric_rules: Vec::new(),
            runtime_control: None,
            capability_note: None,
        })
        .expect("upsert");
    engine
        .handle_node_register(
            RegisterPayload {
                node_id: "n_r3".to_string(),
                node_kind: NodeKind::ExternalAdapter,
                cached_meta_version: 0,
                local_tools: vec!["fs.read".to_string()],
                quota_ratio: 1.0,
                load_ratio: 0.1,
                security_policy: None,
            },
            base_ts,
        )
        .expect("reg");

    let tokens = Arc::new(TokenStore::new());
    let state = Arc::new(HubState::new(Arc::clone(&engine), tokens));
    let (ws_tx, mut ws_rx) = tokio::sync::mpsc::channel(16);
    state.bind_node_conn("n_r3", 1, ws_tx).expect("bind");

    let d1 = engine
        .submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_r3".to_string(),
                target_node_id: Some("n_r3".to_string()),
                input_type: 0,
                content: "r3 stall regression turn".to_string(),
            },
            base_ts + 1,
        )
        .expect("d1");
    let t1 = d1.payload.turn_id.clone();

    // 1. Out-of-order late sample MUST NOT overwrite newer BuildTesting(2 children) snapshot
    let t_obs = base_ts + 500;
    engine
        .ingest_execution_telemetry(
            "n_r3",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::BuildTesting),
                active_child_processes: Some(2),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(base_ts + 10),
                progress_seq: Some(4),
                reported_at: Some(t_obs),
                ..Default::default()
            },
            t_obs,
        )
        .expect("fresh build");
    engine
        .ingest_execution_telemetry(
            "n_r3",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                reported_at: Some(t_obs - 200),
                ..Default::default()
            },
            t_obs + 1,
        )
        .expect("late sample");
    let (r_late, _) = state
        .recover_stalled_turn("admin_0", "n_r3", &t1, None, None, true, t_obs + 2)
        .expect("recover late");
    assert!(!r_late.pending_confirmation);
    assert!(ws_rx.try_recv().is_err());

    // 2. Partial exit-code-only telemetry MUST NOT renew stale 0-child evidence
    let t_zero = t_obs + 10;
    engine
        .ingest_execution_telemetry(
            "n_r3",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(base_ts + 10),
                reported_at: Some(t_zero),
                ..Default::default()
            },
            t_zero,
        )
        .expect("zero children");
    engine
        .ingest_execution_telemetry(
            "n_r3",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                last_command_exit_code: Some(0),
                reported_at: Some(t_zero + 180),
                ..Default::default()
            },
            t_zero + 180,
        )
        .expect("partial exit only");
    let (r_partial, _) = state
        .recover_stalled_turn("admin_0", "n_r3", &t1, None, None, true, t_zero + 181)
        .expect("recover partial");
    assert!(!r_partial.pending_confirmation);
    assert!(ws_rx.try_recv().is_err());

    // 3. Explicit connection protocol_caps=0 overrides pre-seeded NodeContract.protocol_caps=1
    let t_fresh = t_zero + 200;
    engine
        .ingest_execution_telemetry(
            "n_r3",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(base_ts + 10),
                reported_at: Some(t_fresh),
                ..Default::default()
            },
            t_fresh,
        )
        .expect("fresh zero");
    engine.set_node_connection_recovery_caps("n_r3", Some(0), None);
    let (r_old_conn, _) = state
        .recover_stalled_turn("admin_0", "n_r3", &t1, None, None, true, t_fresh + 1)
        .expect("recover old conn");
    assert_eq!(
        r_old_conn.outcome,
        RecoveryActionOutcome::EscalatedNodeUnsupported
    );
    assert!(ws_rx.try_recv().is_err());

    // Re-declare protocol_caps=1 on live connection
    engine.set_node_connection_recovery_caps("n_r3", Some(1), None);

    // 4. Phase 1 + duplicate in-flight request deduplication (no overwrite, no 2nd frame)
    let (r_p1, _) = state
        .recover_stalled_turn("admin_0", "n_r3", &t1, None, None, true, t_fresh + 2)
        .expect("p1");
    assert!(r_p1.pending_confirmation);
    let req_id_1 = r_p1.recovery_request_id.clone().expect("req_id_1");
    assert!(ws_rx.try_recv().is_ok());

    let (r_dup, _) = state
        .recover_stalled_turn("admin_0", "n_r3", &t1, None, None, true, t_fresh + 3)
        .expect("dup");
    assert!(r_dup.pending_confirmation);
    assert_eq!(
        r_dup.recovery_request_id.as_deref(),
        Some(req_id_1.as_str())
    );
    assert!(ws_rx.try_recv().is_err());

    // 5. Timeout sweep (independent of stall alert toggle) expires once & keeps occupancy held
    let expired_n = state
        .sweep_timed_out_recoveries(t_fresh + 65)
        .expect("sweep timeout");
    assert_eq!(expired_n, 1);
    assert_eq!(
        state
            .sweep_timed_out_recoveries(t_fresh + 66)
            .expect("sweep2"),
        0,
        "timeout must notify/audit at most once"
    );
    assert!(engine.nodes().get_active_turn("n_r3", &t1).is_ok());
    assert!(engine.list_recovery_audit().iter().any(|a| {
        a.outcome == RecoveryActionOutcome::EscalatedConfirmTimeout
            && a.recovery_request_id.as_deref() == Some(req_id_1.as_str())
    }));

    // 6. Start second pending recovery (within attempt limit 2), inject multi-stage write failures
    //    on IN_FLIGHT_TURNS_EXT_KEY and RECOVERY_AUDIT_EXT_KEY, then verify restart durability!
    let t_p2 = t_fresh + 70;
    engine
        .ingest_execution_telemetry(
            "n_r3",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(base_ts + 10),
                reported_at: Some(t_p2),
                ..Default::default()
            },
            t_p2,
        )
        .expect("fresh p2");
    let (r_p2, _) = state
        .recover_stalled_turn("admin_0", "n_r3", &t1, None, None, true, t_p2 + 1)
        .expect("p2");
    assert!(r_p2.pending_confirmation);
    let req_id_2 = r_p2.recovery_request_id.clone().expect("req_id_2");
    assert!(ws_rx.try_recv().is_ok());

    let conf = khora_core::TurnRecoveryConfirmation {
        recovery_request_id: req_id_2.clone(),
        target_turn_id: t1.clone(),
        result_code: RecoveryConfirmationCode::TargetStopped,
        observed_progress_seq: Some(4),
        command_exit_code: Some(9), // conflicting exit code -> must preserve original 0!
        active_child_processes: Some(0),
    };

    // Fault stage A: IN_FLIGHT_TURNS_EXT_KEY write fails
    engine.set_ext_write_fault_key(Some(khora_core::IN_FLIGHT_TURNS_EXT_KEY));
    assert!(
        state
            .confirm_stalled_turn_recovery("n_r3", "n_r3", &conf, t_p2 + 2)
            .is_err()
    );
    engine.set_ext_write_fault_key(None);
    assert!(engine.nodes().get_active_turn("n_r3", &t1).is_ok());
    assert!(engine.get_turn_outcome(&t1).is_none());
    assert_eq!(
        engine
            .execution_tracker()
            .get_pending_recovery("n_r3", &t1)
            .map(|p| p.recovery_request_id),
        Some(req_id_2.clone())
    );

    // Fault stage B: RECOVERY_AUDIT_EXT_KEY write fails
    engine.set_ext_write_fault_key(Some(khora_core::RECOVERY_AUDIT_EXT_KEY));
    assert!(
        state
            .confirm_stalled_turn_recovery("n_r3", "n_r3", &conf, t_p2 + 3)
            .is_err()
    );
    engine.set_ext_write_fault_key(None);
    assert!(engine.nodes().get_active_turn("n_r3", &t1).is_ok());
    assert!(engine.get_turn_outcome(&t1).is_none());

    // Restart Hub while pending_recovery is still awaiting confirmation!
    drop(state);
    drop(engine);
    let engine_restarted = Arc::new(HubEngine::with_db_path(&db_path).expect("reopen sqlite"));
    let _ = engine_restarted
        .reconcile_node_state(
            "n_r3",
            khora_core::NodeReconcileRequest {
                in_flight_turn_ids: vec![t1.clone()],
                completed_turns: Vec::new(),
            },
            t_p2 + 4,
        )
        .expect("reconcile after restart");
    assert_eq!(
        engine_restarted
            .execution_tracker()
            .get_pending_recovery("n_r3", &t1)
            .map(|p| p.recovery_request_id),
        Some(req_id_2.clone()),
        "pending recovery must survive Hub restart"
    );
    let state_restarted = Arc::new(HubState::new(
        Arc::clone(&engine_restarted),
        Arc::new(TokenStore::new()),
    ));
    let (res_ok, _) = state_restarted
        .confirm_stalled_turn_recovery("n_r3", "n_r3", &conf, t_p2 + 5)
        .expect("confirm succeeds after restart");
    assert!(res_ok.recovered);
    assert_eq!(
        engine_restarted
            .get_turn_outcome(&t1)
            .expect("outcome")
            .command_exit_code,
        Some(0),
        "original exit code 0 must be preserved across restart & conflicting confirm"
    );
    assert!(
        res_ok
            .audit
            .note
            .as_deref()
            .is_some_and(|n| n.contains("preserved_original=0")),
        "conflict must be logged in audit note"
    );

    // Restart Hub a second time AFTER confirmed recovery -> outcome preserved, turn NOT resurrected!
    drop(state_restarted);
    drop(engine_restarted);
    let engine_final = Arc::new(HubEngine::with_db_path(&db_path).expect("reopen sqlite 2"));
    assert!(
        engine_final
            .reliability_ledger()
            .get_in_flight(&t1)
            .is_none(),
        "recovered turn must not remain in persisted in_flight_turns"
    );
    let persisted_out = engine_final
        .get_turn_outcome(&t1)
        .expect("persisted outcome");
    assert_eq!(persisted_out.turn_outcome, TurnOutcome::RecoveredFromStall);
    assert_eq!(persisted_out.command_exit_code, Some(0));
}

#[tokio::test]
async fn p0_1_r4_regression_second_wake_partial_build_same_second_conflict_and_late_confirm() {
    let base_ts = 1_750_000_000_i64;
    let engine = Arc::new(HubEngine::new().expect("engine"));
    engine
        .set_stall_policy(StallPolicyConfig {
            post_command_stall_sec: 120,
            generic_stall_alert_sec: 600,
            telemetry_stale_sec: 90,
            wake_grace_sec: 120,
            max_recovery_attempts_per_turn: 2,
            max_recovery_attempts_per_node: 5,
            node_recovery_window_sec: 3_600,
            recovery_confirm_timeout_sec: 60,
        })
        .expect("policy");
    engine
        .create_space(Space {
            space_id: "sp_ops".to_string(),
            space_type: SpaceType::DynamicGroup,
            gov_policy: GovPolicy::Autonomous,
            member_ids: vec!["n_r4".to_string()],
            shared_mem_scope_id: "mem_r4".to_string(),
            stage_hint: None,
            max_turns: 20,
            token_budget_cap: 100_000,
            on_close_archive_mode: 0,
        })
        .expect("space");
    engine
        .nodes()
        .upsert_profile(NodeMeta {
            node_id: "n_r4".to_string(),
            meta_version: 1,
            lifecycle_state: LifecycleState::Offline,
            reason_code: ReasonCode::Normal,
            feature_flags: FeatureFlags::empty(),
            contract: NodeContract {
                cap_codes: vec![1],
                effective_ctx_tokens: 32_000,
                protocol_caps: PROTOCOL_CAP_TARGETED_TURN_RECOVERY,
                allowed_tools: vec!["fs.read".to_string()],
                approval_required_tools: Vec::new(),
                idle_sleep_sec: 300,
                token_budget_daily: 500_000,
            },
            empirical: EmpiricalStats::default(),
            core_payload: CorePayload::default(),
            metrics: BTreeMap::new(),
            metric_rules: Vec::new(),
            runtime_control: None,
            capability_note: None,
        })
        .expect("upsert");
    engine
        .handle_node_register(
            RegisterPayload {
                node_id: "n_r4".to_string(),
                node_kind: NodeKind::ExternalAdapter,
                cached_meta_version: 0,
                local_tools: vec!["fs.read".to_string()],
                quota_ratio: 1.0,
                load_ratio: 0.1,
                security_policy: None,
            },
            base_ts,
        )
        .expect("reg");

    let tokens = Arc::new(TokenStore::new());
    tokens
        .insert_token("adm_r4", "admin_0", TokenRole::Admin)
        .expect("admin tok");
    tokens
        .insert_token("n_r4_tok", "n_r4", TokenRole::Node)
        .expect("node tok");
    let state = Arc::new(HubState::new(Arc::clone(&engine), tokens));

    let (ws_tx, mut ws_rx) = tokio::sync::mpsc::channel::<Envelope>(16);
    state.bind_node_conn("n_r4", 1, ws_tx).expect("bind");

    let disp = engine
        .submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_ops".to_string(),
                target_node_id: Some("n_r4".to_string()),
                input_type: 0,
                content: "r4 recovery safety regression".to_string(),
            },
            base_ts + 1,
        )
        .expect("dispatch");
    let t1 = disp.payload.turn_id.clone();

    // Seed prior turn wake at base_ts + 50, then stall at base_ts + 600.
    let t_stall = base_ts + 600;
    engine
        .ingest_execution_telemetry(
            "n_r4",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(base_ts + 100),
                last_wake_ts: Some(base_ts + 50),
                progress_seq: Some(5),
                reported_at: Some(t_stall),
                ..Default::default()
            },
            t_stall,
        )
        .expect("seed stall");

    // 1. Second node-wide wake MUST protect turn for 120s.
    engine
        .ingest_execution_telemetry(
            "n_r4",
            &ExecutionTelemetry {
                last_wake_ts: Some(t_stall + 1),
                reported_at: Some(t_stall + 1),
                ..Default::default()
            },
            t_stall + 1,
        )
        .expect("second wake");
    let (r_wake, _) = state
        .recover_stalled_turn("admin_0", "n_r4", &t1, None, None, true, t_stall + 2)
        .expect("recover wake");
    assert!(!r_wake.pending_confirmation);
    assert!(ws_rx.try_recv().is_err());

    // 2. After wake grace expires, partial BuildTesting report supersedes stale 0 children.
    let t_after_wake = t_stall + 130;
    engine
        .ingest_execution_telemetry(
            "n_r4",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(base_ts + 100),
                reported_at: Some(t_after_wake),
                ..Default::default()
            },
            t_after_wake,
        )
        .expect("refresh zero");
    engine
        .ingest_execution_telemetry(
            "n_r4",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::BuildTesting),
                reported_at: Some(t_after_wake + 1),
                ..Default::default()
            },
            t_after_wake + 1,
        )
        .expect("partial build");
    let (r_build, _) = state
        .recover_stalled_turn("admin_0", "n_r4", &t1, None, None, true, t_after_wake + 2)
        .expect("recover build");
    assert!(!r_build.pending_confirmation);
    assert!(ws_rx.try_recv().is_err());

    // 3. Same-second conflicting snapshots without orderable sequence defer recovery.
    let t_same = t_after_wake + 10;
    for (children, activity) in [
        (2, ExecutionActivityKind::BuildTesting),
        (0, ExecutionActivityKind::ModelWaiting),
    ] {
        engine
            .ingest_execution_telemetry(
                "n_r4",
                &ExecutionTelemetry {
                    turn_id: Some(t1.clone()),
                    reported_at: Some(t_same),
                    activity: Some(activity),
                    active_child_processes: Some(children),
                    ..Default::default()
                },
                t_same,
            )
            .expect("same second");
    }
    let (r_same, _) = state
        .recover_stalled_turn("admin_0", "n_r4", &t1, None, None, true, t_same + 1)
        .expect("recover same");
    assert!(!r_same.pending_confirmation);
    assert!(ws_rx.try_recv().is_err());

    // 4. Strictly newer unambiguous 0-child snapshot permits Phase 1, and late confirmation at
    //    +61s before maintenance expires identically to maintenance (occupancy held, single audit).
    let t_phase1 = t_same + 10;
    engine
        .ingest_execution_telemetry(
            "n_r4",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                reported_at: Some(t_phase1),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(base_ts + 100),
                ..Default::default()
            },
            t_phase1,
        )
        .expect("unambiguous zero");
    let (r_p1, _) = state
        .recover_stalled_turn("admin_0", "n_r4", &t1, None, None, true, t_phase1 + 1)
        .expect("p1");
    assert!(r_p1.pending_confirmation);
    let req_id = r_p1.recovery_request_id.expect("req_id");
    assert!(ws_rx.try_recv().is_ok());

    let (r_late, _) = state
        .confirm_stalled_turn_recovery(
            "n_r4",
            "n_r4",
            &khora_core::TurnRecoveryConfirmation {
                target_turn_id: t1.clone(),
                recovery_request_id: req_id.clone(),
                observed_progress_seq: Some(5),
                command_exit_code: Some(0),
                active_child_processes: Some(0),
                result_code: RecoveryConfirmationCode::TargetStopped,
            },
            t_phase1 + 62,
        )
        .expect("late confirm");
    assert!(!r_late.recovered);
    assert!(r_late.escalated_to_human);
    assert_eq!(
        r_late.outcome,
        RecoveryActionOutcome::EscalatedConfirmTimeout
    );
    assert!(engine.nodes().get_active_turn("n_r4", &t1).is_ok());
    assert_eq!(
        state
            .sweep_timed_out_recoveries(t_phase1 + 63)
            .expect("sweep after late confirm"),
        0
    );
}

#[tokio::test]
async fn p0_1_r5_regression_progress_with_history_conflicting_ack_and_stop_failed_limit() {
    let base_ts = 1_797_950_000_i64;
    let engine = Arc::new(HubEngine::new().expect("engine"));
    engine
        .set_stall_policy(StallPolicyConfig {
            post_command_stall_sec: 120,
            telemetry_stale_sec: 90,
            wake_grace_sec: 60,
            generic_stall_alert_sec: 600,
            recovery_confirm_timeout_sec: 60,
            max_recovery_attempts_per_turn: 2,
            max_recovery_attempts_per_node: 5,
            node_recovery_window_sec: 3_600,
        })
        .expect("policy");
    engine
        .spaces()
        .create_space(Space {
            space_id: "sp_r5".to_string(),
            space_type: SpaceType::DynamicGroup,
            gov_policy: GovPolicy::Autonomous,
            member_ids: vec!["n_r5".to_string()],
            shared_mem_scope_id: "mem_r5".to_string(),
            stage_hint: None,
            max_turns: 50,
            token_budget_cap: 100_000,
            on_close_archive_mode: 0,
        })
        .expect("space");
    engine
        .nodes()
        .upsert_profile(NodeMeta {
            node_id: "n_r5".to_string(),
            meta_version: 1,
            lifecycle_state: LifecycleState::Offline,
            reason_code: ReasonCode::Normal,
            feature_flags: FeatureFlags::empty(),
            contract: NodeContract {
                cap_codes: vec![1],
                effective_ctx_tokens: 32_000,
                protocol_caps: PROTOCOL_CAP_TARGETED_TURN_RECOVERY,
                allowed_tools: vec!["fs.read".to_string()],
                approval_required_tools: Vec::new(),
                idle_sleep_sec: 300,
                token_budget_daily: 500_000,
            },
            empirical: EmpiricalStats::default(),
            core_payload: CorePayload::default(),
            metrics: BTreeMap::new(),
            metric_rules: Vec::new(),
            runtime_control: None,
            capability_note: None,
        })
        .expect("upsert");
    engine
        .handle_node_register(
            RegisterPayload {
                node_id: "n_r5".to_string(),
                node_kind: NodeKind::ExternalAdapter,
                cached_meta_version: 0,
                local_tools: vec!["fs.read".to_string()],
                quota_ratio: 1.0,
                load_ratio: 0.1,
                security_policy: None,
            },
            base_ts,
        )
        .expect("reg");
    let tokens = Arc::new(TokenStore::new());
    tokens
        .insert_token("adm_r5", "admin_0", TokenRole::Admin)
        .expect("adm");
    tokens
        .insert_token("node_r5", "n_r5", TokenRole::Node)
        .expect("node");
    let state = Arc::new(HubState::new(Arc::clone(&engine), tokens));
    let (ws_tx, mut ws_rx) = tokio::sync::mpsc::channel(16);
    state.bind_node_conn("n_r5", 1, ws_tx).expect("bind");

    let disp = engine
        .submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_r5".to_string(),
                target_node_id: Some("n_r5".to_string()),
                input_type: 0,
                content: "r5 recovery safety test".to_string(),
            },
            base_ts,
        )
        .expect("disp");
    let t1 = disp.payload.turn_id;

    // 1. Initial historical command completion -> stalled at seq 11
    let t_cmd_done = base_ts + 100;
    let t_stalled = t_cmd_done + 3_000;
    engine
        .ingest_execution_telemetry(
            "n_r5",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(t_cmd_done),
                progress_seq: Some(10),
                reported_at: Some(t_stalled),
                ..Default::default()
            },
            t_stalled,
        )
        .expect("init stall");
    engine
        .ingest_execution_telemetry(
            "n_r5",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                progress_seq: Some(11),
                reported_at: Some(t_stalled + 10),
                ..Default::default()
            },
            t_stalled + 10,
        )
        .expect("seq 11");

    // 2. Progress 11 -> 12 accompanied by revised historical command timestamp MUST reset 120s window!
    let t_later = t_stalled + 400;
    engine
        .ingest_execution_telemetry(
            "n_r5",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(t_cmd_done + 1),
                progress_seq: Some(12),
                reported_at: Some(t_later),
                ..Default::default()
            },
            t_later,
        )
        .expect("seq 12 with history");
    let view_1s = engine
        .describe_node_execution("n_r5", t_later + 1)
        .expect("view 1s");
    assert_eq!(view_1s.activity, ExecutionActivityKind::ModelWaiting);
    let (r_no_kill, _) = state
        .recover_stalled_turn("admin_0", "n_r5", &t1, None, None, true, t_later + 1)
        .expect("no kill 1s");
    assert!(!r_no_kill.pending_confirmation);
    assert!(ws_rx.try_recv().is_err());

    // 3. After full silence window, conflicting TargetStopped with active_child_processes=2
    //    MUST preserve occupancy, escalate to human, and count as 1 attempt.
    let t_stall2 = t_later + 200;
    engine
        .ingest_execution_telemetry(
            "n_r5",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(t_cmd_done + 1),
                reported_at: Some(t_stall2),
                ..Default::default()
            },
            t_stall2,
        )
        .expect("stall2");
    let (p1, _) = state
        .recover_stalled_turn("admin_0", "n_r5", &t1, None, None, true, t_stall2 + 1)
        .expect("p1");
    assert!(p1.pending_confirmation);
    let req1 = p1.recovery_request_id.expect("req1");
    assert!(ws_rx.try_recv().is_ok());

    let (conf_conflict, _) = state
        .confirm_stalled_turn_recovery(
            "n_r5",
            "n_r5",
            &khora_core::TurnRecoveryConfirmation {
                target_turn_id: t1.clone(),
                recovery_request_id: req1,
                observed_progress_seq: Some(12),
                command_exit_code: Some(0),
                active_child_processes: Some(2),
                result_code: RecoveryConfirmationCode::TargetStopped,
            },
            t_stall2 + 2,
        )
        .expect("conflict confirm");
    assert!(!conf_conflict.recovered);
    assert!(conf_conflict.escalated_to_human);
    assert_eq!(
        conf_conflict.outcome,
        RecoveryActionOutcome::EscalatedInsufficientEvidence
    );
    assert!(engine.nodes().get_active_turn("n_r5", &t1).is_ok());

    // 4. Subsequent StopFailed counts as attempt #2 -> further requests hit AttemptLimitReached
    //    and emit ZERO additional frames!
    engine
        .ingest_execution_telemetry(
            "n_r5",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(t_cmd_done + 1),
                reported_at: Some(t_stall2 + 5),
                ..Default::default()
            },
            t_stall2 + 5,
        )
        .expect("refresh zero children");
    let (p2, _) = state
        .recover_stalled_turn("admin_0", "n_r5", &t1, None, None, true, t_stall2 + 6)
        .expect("p2");
    assert!(p2.pending_confirmation);
    let req2 = p2.recovery_request_id.expect("req2");
    assert!(ws_rx.try_recv().is_ok());

    let (conf_fail, _) = state
        .confirm_stalled_turn_recovery(
            "n_r5",
            "n_r5",
            &khora_core::TurnRecoveryConfirmation {
                target_turn_id: t1.clone(),
                recovery_request_id: req2,
                observed_progress_seq: Some(12),
                command_exit_code: Some(0),
                active_child_processes: Some(0),
                result_code: RecoveryConfirmationCode::StopFailed,
            },
            t_stall2 + 7,
        )
        .expect("stop failed confirm");
    assert!(!conf_fail.recovered);
    assert!(conf_fail.escalated_to_human);

    let (p3, _) = state
        .recover_stalled_turn("admin_0", "n_r5", &t1, None, None, true, t_stall2 + 8)
        .expect("p3 limit");
    assert!(!p3.pending_confirmation);
    assert!(p3.escalated_to_human);
    assert_eq!(
        p3.outcome,
        RecoveryActionOutcome::EscalatedAttemptLimitReached
    );
    assert!(ws_rx.try_recv().is_err());
}

#[tokio::test]
async fn p0_1_r6_regression_build_late_ack_aborted_cooldown_and_audit_rotation_limits() {
    let tmp = TempDirGuard::new("khora_p0_1_r6");
    let db = tmp.path().join("hub.db");
    let engine = Arc::new(HubEngine::with_db_path(&db).expect("db"));
    engine.hydrate_from_store().expect("hydrate");
    let base_ts = 1_798_500_000_i64;
    let policy = StallPolicyConfig {
        post_command_stall_sec: 120,
        generic_stall_alert_sec: 1_800,
        telemetry_stale_sec: 120,
        wake_grace_sec: 120,
        recovery_confirm_timeout_sec: 60,
        max_recovery_attempts_per_turn: 2,
        max_recovery_attempts_per_node: 5,
        node_recovery_window_sec: 3_600,
    };
    engine.set_stall_policy(policy).expect("policy");
    engine
        .spaces()
        .create_space(Space {
            space_id: "sp_r6".to_string(),
            space_type: SpaceType::DynamicGroup,
            gov_policy: GovPolicy::Autonomous,
            member_ids: vec!["n_r6".to_string()],
            shared_mem_scope_id: "mem_r6".to_string(),
            stage_hint: None,
            max_turns: 50,
            token_budget_cap: 100_000,
            on_close_archive_mode: 0,
        })
        .expect("space");
    let node_meta = NodeMeta {
        node_id: "n_r6".to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Offline,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::empty(),
        contract: NodeContract {
            cap_codes: vec![1],
            effective_ctx_tokens: 32_000,
            protocol_caps: PROTOCOL_CAP_TARGETED_TURN_RECOVERY,
            allowed_tools: vec!["fs.read".to_string()],
            approval_required_tools: Vec::new(),
            idle_sleep_sec: 300,
            token_budget_daily: 500_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload::default(),
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    };
    engine
        .nodes()
        .upsert_profile(node_meta.clone())
        .expect("upsert");
    engine
        .handle_node_register(
            RegisterPayload {
                node_id: "n_r6".to_string(),
                node_kind: NodeKind::ExternalAdapter,
                cached_meta_version: 0,
                local_tools: vec!["fs.read".to_string()],
                quota_ratio: 1.0,
                load_ratio: 0.1,
                security_policy: None,
            },
            base_ts,
        )
        .expect("reg");
    let state = Arc::new(HubState::new(
        Arc::clone(&engine),
        Arc::new(TokenStore::new()),
    ));
    let (ws_tx, mut ws_rx) = tokio::sync::mpsc::channel(16);
    state.bind_node_conn("n_r6", 1, ws_tx).expect("bind");

    let disp = engine
        .submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_r6".to_string(),
                target_node_id: Some("n_r6".to_string()),
                input_type: 0,
                content: "r6 stall recovery safety".to_string(),
            },
            base_ts,
        )
        .expect("disp");
    let t1 = disp.payload.turn_id;
    let t_cmd_done = base_ts + 100;
    let mut now = t_cmd_done + 3_000;

    // Seed initial post-command stall at seq=11
    engine
        .ingest_execution_telemetry(
            "n_r6",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(t_cmd_done),
                reported_at: Some(now),
                progress_seq: Some(11),
                ..Default::default()
            },
            now,
        )
        .expect("seed stall");

    // 1. AbortedNewProgress with omitted seq, equal seq, and advancing seq MUST all restart
    //    the 120s silence window so immediate +1s retry never emits a recovery frame!
    for obs_seq in [None, Some(11), Some(12)] {
        let (req, _) = state
            .recover_stalled_turn("admin_0", "n_r6", &t1, None, None, true, now + 1)
            .expect("req");
        assert!(req.pending_confirmation);
        let req_id = req.recovery_request_id.expect("req_id");
        assert!(ws_rx.try_recv().is_ok());

        let (aborted, _) = state
            .confirm_stalled_turn_recovery(
                "n_r6",
                "n_r6",
                &khora_core::TurnRecoveryConfirmation {
                    target_turn_id: t1.clone(),
                    recovery_request_id: req_id,
                    observed_progress_seq: obs_seq,
                    command_exit_code: Some(0),
                    active_child_processes: Some(0),
                    result_code: RecoveryConfirmationCode::AbortedNewProgress,
                },
                now + 2,
            )
            .expect("abort");
        assert_eq!(aborted.outcome, RecoveryActionOutcome::AbortedNewProgress);

        let (immediate, _) = state
            .recover_stalled_turn("admin_0", "n_r6", &t1, None, None, true, now + 3)
            .expect("immediate retry");
        assert!(!immediate.pending_confirmation);
        assert_eq!(immediate.outcome, RecoveryActionOutcome::BlockedNotStalled);
        assert!(
            ws_rx.try_recv().is_err(),
            "obs_seq={obs_seq:?} must suppress +1s recovery frame"
        );

        // Advance past the fresh 120s silence window with fresh 0-child telemetry for next iteration
        now += 130;
        engine
            .ingest_execution_telemetry(
                "n_r6",
                &ExecutionTelemetry {
                    turn_id: Some(t1.clone()),
                    activity: Some(ExecutionActivityKind::ModelWaiting),
                    active_child_processes: Some(0),
                    last_command_exit_code: Some(0),
                    last_command_finished_at: Some(t_cmd_done),
                    reported_at: Some(now),
                    ..Default::default()
                },
                now,
            )
            .expect("restall");
    }

    // 2. Active BuildTesting/2 telemetry observed AFTER recover_turn request MUST NOT be clobbered
    //    by a subsequent TargetStopped confirmation carrying active_child_processes=Some(0)!
    let (req_build, _) = state
        .recover_stalled_turn("admin_0", "n_r6", &t1, None, None, true, now + 1)
        .expect("req_build");
    let req_build_id = req_build.recovery_request_id.expect("req_build_id");
    assert!(ws_rx.try_recv().is_ok());

    engine
        .ingest_execution_telemetry(
            "n_r6",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                reported_at: Some(now + 2),
                activity: Some(ExecutionActivityKind::BuildTesting),
                active_child_processes: Some(2),
                ..Default::default()
            },
            now + 2,
        )
        .expect("build telemetry");
    let (late_ack, _) = state
        .confirm_stalled_turn_recovery(
            "n_r6",
            "n_r6",
            &khora_core::TurnRecoveryConfirmation {
                target_turn_id: t1.clone(),
                recovery_request_id: req_build_id,
                observed_progress_seq: Some(12),
                command_exit_code: Some(0),
                active_child_processes: Some(0),
                result_code: RecoveryConfirmationCode::TargetStopped,
            },
            now + 3,
        )
        .expect("late ack");
    assert!(!late_ack.recovered);
    assert!(late_ack.escalated_to_human);
    assert_eq!(late_ack.audit.activity, ExecutionActivityKind::BuildTesting);
    assert!(engine.nodes().get_active_turn("n_r6", &t1).is_ok());

    // 3. Second failed attempt (StopFailed) hits attempt limit=2; rotate audit log past 200 rows,
    //    reopen SQLite, reconcile active turn, refresh telemetry -> attempt count MUST remain 2
    //    and reject a 3rd recovery frame!
    engine
        .ingest_execution_telemetry(
            "n_r6",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                reported_at: Some(now + 10),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(t_cmd_done),
                ..Default::default()
            },
            now + 10,
        )
        .expect("clear build");
    let (req2, _) = state
        .recover_stalled_turn("admin_0", "n_r6", &t1, None, None, true, now + 11)
        .expect("req2");
    let req2_id = req2.recovery_request_id.expect("req2_id");
    assert!(ws_rx.try_recv().is_ok());
    state
        .confirm_stalled_turn_recovery(
            "n_r6",
            "n_r6",
            &khora_core::TurnRecoveryConfirmation {
                target_turn_id: t1.clone(),
                recovery_request_id: req2_id,
                observed_progress_seq: Some(12),
                command_exit_code: Some(0),
                active_child_processes: Some(0),
                result_code: RecoveryConfirmationCode::StopFailed,
            },
            now + 12,
        )
        .expect("stop failed");
    for _ in 0..205 {
        let (limited, _) = state
            .recover_stalled_turn("admin_0", "n_r6", &t1, None, None, true, now + 13)
            .expect("limited");
        assert_eq!(
            limited.outcome,
            RecoveryActionOutcome::EscalatedAttemptLimitReached
        );
    }
    assert_eq!(engine.list_recovery_audit().len(), 200);
    assert!(ws_rx.try_recv().is_err());

    drop(state);
    drop(engine);

    let restarted = Arc::new(HubEngine::with_db_path(&db).expect("reopen"));
    restarted.hydrate_from_store().expect("rehydrate");
    restarted.set_stall_policy(policy).expect("policy2");
    restarted
        .nodes()
        .upsert_profile(node_meta)
        .expect("upsert2");
    restarted
        .handle_node_register(
            RegisterPayload {
                node_id: "n_r6".to_string(),
                node_kind: NodeKind::ExternalAdapter,
                cached_meta_version: 0,
                local_tools: vec!["fs.read".to_string()],
                quota_ratio: 1.0,
                load_ratio: 0.1,
                security_policy: None,
            },
            now + 20,
        )
        .expect("reg2");
    let (rep, _) = restarted
        .reconcile_node_state(
            "n_r6",
            khora_core::NodeReconcileRequest {
                in_flight_turn_ids: vec![t1.clone()],
                completed_turns: vec![],
            },
            now + 20,
        )
        .expect("reconcile");
    assert!(rep.reconciled_running.contains(&t1));
    let state2 = HubState::new(Arc::clone(&restarted), Arc::new(TokenStore::new()));
    let (tx2, mut rx2) = tokio::sync::mpsc::channel(16);
    state2.bind_node_conn("n_r6", 2, tx2).expect("bind2");
    restarted
        .ingest_execution_telemetry(
            "n_r6",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                reported_at: Some(now + 200),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(t_cmd_done),
                progress_seq: Some(12),
                ..Default::default()
            },
            now + 200,
        )
        .expect("refresh after restart");
    let v_after = restarted
        .describe_node_execution("n_r6", now + 201)
        .expect("describe");
    assert_eq!(v_after.active_turns[0].recovery_attempts, 2);
    let (third, _) = state2
        .recover_stalled_turn("admin_0", "n_r6", &t1, None, None, true, now + 201)
        .expect("third");
    assert_eq!(
        third.outcome,
        RecoveryActionOutcome::EscalatedAttemptLimitReached
    );
    assert!(rx2.try_recv().is_err());
}

#[tokio::test]
async fn p0_1_r7_regression_restart_telemetry_heartbeat_chunk_newcommand_ahead_seq_and_alert_dedup()
{
    let tmp = TempDirGuard::new("khora_p01_r7");
    let db = tmp.path().join("r7_p01.db");
    let base_ts = 1_797_970_000_i64;
    let policy = StallPolicyConfig {
        post_command_stall_sec: 120,
        telemetry_stale_sec: 90,
        wake_grace_sec: 60,
        generic_stall_alert_sec: 600,
        recovery_confirm_timeout_sec: 60,
        max_recovery_attempts_per_turn: 3,
        max_recovery_attempts_per_node: 10,
        node_recovery_window_sec: 3_600,
    };
    let make_meta = |id: &str| NodeMeta {
        node_id: id.to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Offline,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::empty(),
        contract: NodeContract {
            cap_codes: vec![1],
            effective_ctx_tokens: 32_000,
            protocol_caps: PROTOCOL_CAP_TARGETED_TURN_RECOVERY,
            allowed_tools: vec!["fs.read".to_string()],
            approval_required_tools: Vec::new(),
            idle_sleep_sec: 300,
            token_budget_daily: 500_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload::default(),
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    };
    let make_reg = |id: &str| RegisterPayload {
        node_id: id.to_string(),
        node_kind: NodeKind::ExternalAdapter,
        cached_meta_version: 0,
        local_tools: vec!["fs.read".to_string()],
        quota_ratio: 1.0,
        load_ratio: 0.1,
        security_policy: None,
    };

    // 1. Stall alert dedup across restart (1 -> 0 -> restart 0) + new alert after genuine progress
    let engine = Arc::new(HubEngine::with_db_path(&db).expect("engine"));
    engine.set_stall_policy(policy).expect("policy");
    engine
        .spaces()
        .create_space(Space {
            space_id: "sp_r7".to_string(),
            space_type: SpaceType::DynamicGroup,
            gov_policy: GovPolicy::Autonomous,
            member_ids: vec!["n_r7".to_string()],
            shared_mem_scope_id: "mem_r7".to_string(),
            stage_hint: None,
            max_turns: 50,
            token_budget_cap: 100_000,
            on_close_archive_mode: 0,
        })
        .expect("space");
    engine
        .nodes()
        .upsert_profile(make_meta("n_r7"))
        .expect("meta");
    engine
        .handle_node_register(make_reg("n_r7"), base_ts)
        .expect("reg");
    let state = Arc::new(HubState::new(
        Arc::clone(&engine),
        Arc::new(TokenStore::new()),
    ));
    let (tx1, mut rx1) = tokio::sync::mpsc::channel(16);
    state.bind_node_conn("n_r7", 1, tx1).expect("bind");

    let disp = engine
        .submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_r7".to_string(),
                target_node_id: Some("n_r7".to_string()),
                input_type: 0,
                content: "r7 regression task".to_string(),
            },
            base_ts + 1,
        )
        .expect("disp");
    let t1 = disp.payload.turn_id;
    let t_cmd1 = base_ts + 10;
    let t_stall = base_ts + 300;
    engine
        .ingest_execution_telemetry(
            "n_r7",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(t_cmd1),
                progress_seq: Some(4),
                reported_at: Some(t_stall),
                ..Default::default()
            },
            t_stall,
        )
        .expect("stall tel");
    assert_eq!(
        engine
            .sweep_execution_stalls(t_stall + 1)
            .expect("s1")
            .len(),
        1
    );
    assert_eq!(
        engine
            .sweep_execution_stalls(t_stall + 2)
            .expect("s2")
            .len(),
        0
    );

    // 2. Ahead expected_progress_seq=6 capped to Hub real snapshot 4 + post-request WS heartbeat
    //    telemetry (BuildTesting + 2 children) surviving Hub restart
    let (r_req, _) = state
        .recover_stalled_turn("admin_0", "n_r7", &t1, Some(6), None, true, t_stall + 3)
        .expect("req");
    assert!(r_req.pending_confirmation);
    let req_id = r_req.recovery_request_id.clone().expect("req id");
    let frame = rx1.try_recv().expect("control frame");
    assert_eq!(frame.p["expected_progress_seq"], json!(4));

    // Deliver BuildTesting(2) via real heartbeat telemetry path (op=103)
    engine
        .handle_node_heartbeat_with_telemetry(
            khora_proto::HeartbeatPayload {
                node_id: "n_r7".to_string(),
                lifecycle_state: LifecycleState::Busy,
                quota_ratio: 1.0,
                load_ratio: 0.4,
            },
            Some(&ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::BuildTesting),
                active_child_processes: Some(2),
                reported_at: Some(t_stall + 4),
                ..Default::default()
            }),
            t_stall + 4,
        )
        .expect("hb tel");

    drop(state);
    drop(engine);

    // Restart Hub, hydrate, re-register, reconcile same turn -> alert still deduped (0) AND
    // stale TargetStopped(seq=4, children=0) MUST NOT release turn!
    let engine2 = Arc::new(HubEngine::with_db_path(&db).expect("engine2"));
    engine2.hydrate_from_store().expect("hydrate2");
    engine2.set_stall_policy(policy).expect("policy2");
    engine2
        .nodes()
        .upsert_profile(make_meta("n_r7"))
        .expect("meta2");
    engine2
        .handle_node_register(make_reg("n_r7"), t_stall + 5)
        .expect("reg2");
    let _ = engine2
        .reconcile_node_state(
            "n_r7",
            khora_core::NodeReconcileRequest {
                in_flight_turn_ids: vec![t1.clone()],
                completed_turns: vec![],
            },
            t_stall + 5,
        )
        .expect("rec2");
    let state2 = Arc::new(HubState::new(
        Arc::clone(&engine2),
        Arc::new(TokenStore::new()),
    ));
    let (tx2, mut rx2) = tokio::sync::mpsc::channel(16);
    state2.bind_node_conn("n_r7", 2, tx2).expect("bind2");

    let (r_stale, _) = state2
        .confirm_stalled_turn_recovery(
            "n_r7",
            "n_r7",
            &khora_core::TurnRecoveryConfirmation {
                target_turn_id: t1.clone(),
                recovery_request_id: req_id,
                observed_progress_seq: Some(4),
                command_exit_code: Some(0),
                active_child_processes: Some(0),
                result_code: RecoveryConfirmationCode::TargetStopped,
            },
            t_stall + 6,
        )
        .expect("stale confirm");
    assert!(!r_stale.recovered);
    assert_eq!(
        r_stale.outcome,
        RecoveryActionOutcome::EscalatedInsufficientEvidence
    );
    assert!(engine2.nodes().get_active_turn("n_r7", &t1).is_ok());

    // Re-report same stalled telemetry (same seq=4, same cmd_fin=t_cmd1) -> still 0 alert!
    let t_same = t_stall + 100;
    engine2
        .ingest_execution_telemetry(
            "n_r7",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(t_cmd1),
                progress_seq: Some(4),
                reported_at: Some(t_same),
                ..Default::default()
            },
            t_same,
        )
        .expect("same stall tel");
    assert_eq!(
        engine2
            .sweep_execution_stalls(t_same + 1)
            .expect("s3")
            .len(),
        0
    );

    // 3. New command completion without progress_seq increment resets alert & aborts recovery
    let (r_req2, _) = state2
        .recover_stalled_turn("admin_0", "n_r7", &t1, None, None, true, t_same + 2)
        .expect("req2");
    assert!(r_req2.pending_confirmation);
    let req_id2 = r_req2.recovery_request_id.expect("req2 id");
    let _ = rx2.try_recv().expect("frame2");
    let t_cmd2 = t_same + 3;
    engine2
        .ingest_execution_telemetry(
            "n_r7",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(t_cmd2),
                reported_at: Some(t_cmd2),
                ..Default::default()
            },
            t_cmd2,
        )
        .expect("new cmd tel");
    let (r_newcmd, _) = state2
        .confirm_stalled_turn_recovery(
            "n_r7",
            "n_r7",
            &khora_core::TurnRecoveryConfirmation {
                target_turn_id: t1.clone(),
                recovery_request_id: req_id2,
                observed_progress_seq: Some(4),
                command_exit_code: Some(0),
                active_child_processes: Some(0),
                result_code: RecoveryConfirmationCode::TargetStopped,
            },
            t_cmd2 + 1,
        )
        .expect("newcmd confirm");
    assert!(!r_newcmd.recovered);
    assert_eq!(r_newcmd.outcome, RecoveryActionOutcome::AbortedNewProgress);
    assert!(engine2.nodes().get_active_turn("n_r7", &t1).is_ok());
    // After new command completion + full new silence window, a NEW stall cycle alerts once!
    let t_stall2 = t_cmd2 + 200;
    engine2
        .ingest_execution_telemetry(
            "n_r7",
            &ExecutionTelemetry {
                turn_id: Some(t1.clone()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(t_cmd2),
                progress_seq: Some(4),
                reported_at: Some(t_stall2),
                ..Default::default()
            },
            t_stall2,
        )
        .expect("new stall tel");
    assert_eq!(
        engine2
            .sweep_execution_stalls(t_stall2 + 1)
            .expect("s4")
            .len(),
        1
    );
    assert_eq!(
        engine2
            .sweep_execution_stalls(t_stall2 + 2)
            .expect("s5")
            .len(),
        0
    );
}

#[tokio::test]
async fn p0_1_r8_regression_same_second_and_older_command_finish_invalidate_recovery_live_and_restart()
 {
    for mode in ["same_second", "older", "conflict_exit_code"] {
        for restart in [false, true] {
            let tmp = TempDirGuard::new(&format!("khora_p01_r8_{mode}_{restart}"));
            let db_path = tmp.path().join("r8_progress.db");
            let base_ts = 1_797_945_000_i64;
            let engine = Arc::new(HubEngine::with_db_path(&db_path).expect("engine"));
            engine.hydrate_from_store().expect("hydrate");
            engine
                .create_space(Space {
                    space_id: "sp_r8".to_string(),
                    space_type: SpaceType::DynamicGroup,
                    gov_policy: GovPolicy::Autonomous,
                    member_ids: vec!["n_r8".to_string()],
                    shared_mem_scope_id: "mem_r8".to_string(),
                    stage_hint: None,
                    max_turns: 50,
                    token_budget_cap: 500_000,
                    on_close_archive_mode: 0,
                })
                .expect("space");
            engine
                .upsert_node_meta(NodeMeta {
                    node_id: "n_r8".to_string(),
                    meta_version: 1,
                    lifecycle_state: LifecycleState::Offline,
                    reason_code: ReasonCode::Normal,
                    feature_flags: FeatureFlags::empty(),
                    contract: NodeContract {
                        cap_codes: vec![1001],
                        effective_ctx_tokens: 64_000,
                        protocol_caps: PROTOCOL_CAP_TARGETED_TURN_RECOVERY,
                        allowed_tools: Vec::new(),
                        approval_required_tools: Vec::new(),
                        idle_sleep_sec: 900,
                        token_budget_daily: 500_000,
                    },
                    empirical: Default::default(),
                    core_payload: CorePayload {
                        essence: "r8 worker".to_string(),
                        samples: Vec::new(),
                    },
                    metrics: BTreeMap::new(),
                    metric_rules: Vec::new(),
                    runtime_control: None,
                    capability_note: None,
                })
                .expect("meta");
            engine
                .handle_node_register(
                    RegisterPayload {
                        node_id: "n_r8".to_string(),
                        node_kind: NodeKind::ExternalAdapter,
                        cached_meta_version: 1,
                        local_tools: Vec::new(),
                        quota_ratio: 1.0,
                        load_ratio: 0.1,
                        security_policy: None,
                    },
                    base_ts,
                )
                .expect("reg");
            engine.set_node_connection_recovery_caps(
                "n_r8",
                Some(PROTOCOL_CAP_TARGETED_TURN_RECOVERY),
                Some(1),
            );
            let tokens = Arc::new(TokenStore::new());
            let state = Arc::new(HubState::new(Arc::clone(&engine), tokens));
            let (ws_tx, mut ws_rx) = tokio::sync::mpsc::channel(16);
            let (shut_tx, _shut_rx) = tokio::sync::oneshot::channel();
            state
                .bind_node_conn_with_fencing("n_r8", 1, 1, ws_tx, shut_tx)
                .expect("bind");

            let d1 = engine
                .submit_client_input(
                    "admin_0",
                    ClientInputPayload {
                        space_id: "sp_r8".to_string(),
                        target_node_id: Some("n_r8".to_string()),
                        input_type: 0,
                        content: "r8 progress guard".to_string(),
                    },
                    base_ts + 1,
                )
                .expect("d1");
            let t1 = d1.payload.turn_id.clone();

            // Establish stalled baseline at seq=4, last_command_finished_at=base_ts+10
            let t_stall = base_ts + 780;
            engine
                .ingest_execution_telemetry(
                    "n_r8",
                    &ExecutionTelemetry {
                        turn_id: Some(t1.clone()),
                        activity: Some(ExecutionActivityKind::ModelWaiting),
                        active_child_processes: Some(0),
                        last_command_exit_code: Some(0),
                        last_command_finished_at: Some(base_ts + 10),
                        progress_seq: Some(4),
                        reported_at: Some(t_stall),
                        ..Default::default()
                    },
                    t_stall,
                )
                .expect("baseline tel");

            let (req_res, _) = state
                .recover_stalled_turn("admin_0", "n_r8", &t1, None, None, true, t_stall + 1)
                .expect("request recovery");
            assert!(req_res.pending_confirmation);
            assert!(ws_rx.try_recv().is_ok());
            let conf = khora_core::TurnRecoveryConfirmation {
                recovery_request_id: req_res.recovery_request_id.clone().expect("req id"),
                target_turn_id: t1.clone(),
                result_code: RecoveryConfirmationCode::TargetStopped,
                observed_progress_seq: Some(4),
                command_exit_code: Some(0),
                active_child_processes: Some(0),
            };

            match mode {
                "same_second" => {
                    // Same reported_at without new progress_seq: older then newer command finish
                    engine
                        .ingest_execution_telemetry(
                            "n_r8",
                            &ExecutionTelemetry {
                                turn_id: Some(t1.clone()),
                                activity: Some(ExecutionActivityKind::ModelWaiting),
                                active_child_processes: Some(0),
                                last_command_exit_code: Some(0),
                                last_command_finished_at: Some(base_ts + 10),
                                reported_at: Some(t_stall + 2),
                                ..Default::default()
                            },
                            t_stall + 2,
                        )
                        .expect("same_second old");
                    engine
                        .ingest_execution_telemetry(
                            "n_r8",
                            &ExecutionTelemetry {
                                turn_id: Some(t1.clone()),
                                activity: Some(ExecutionActivityKind::ModelWaiting),
                                active_child_processes: Some(0),
                                last_command_exit_code: Some(0),
                                last_command_finished_at: Some(t_stall + 2),
                                reported_at: Some(t_stall + 2),
                                ..Default::default()
                            },
                            t_stall + 2,
                        )
                        .expect("same_second new");
                }
                "older" => {
                    // Newer command finish at t+2 followed by regressed/older sample at t+3
                    engine
                        .ingest_execution_telemetry(
                            "n_r8",
                            &ExecutionTelemetry {
                                turn_id: Some(t1.clone()),
                                activity: Some(ExecutionActivityKind::ModelWaiting),
                                active_child_processes: Some(0),
                                last_command_exit_code: Some(0),
                                last_command_finished_at: Some(t_stall + 2),
                                reported_at: Some(t_stall + 2),
                                ..Default::default()
                            },
                            t_stall + 2,
                        )
                        .expect("older new");
                    engine
                        .ingest_execution_telemetry(
                            "n_r8",
                            &ExecutionTelemetry {
                                turn_id: Some(t1.clone()),
                                activity: Some(ExecutionActivityKind::ModelWaiting),
                                active_child_processes: Some(0),
                                last_command_exit_code: Some(0),
                                last_command_finished_at: Some(base_ts + 10),
                                reported_at: Some(t_stall + 3),
                                ..Default::default()
                            },
                            t_stall + 3,
                        )
                        .expect("older regressed");
                }
                _ => {
                    // Non-progress same-second conflict on command exit code
                    engine
                        .ingest_execution_telemetry(
                            "n_r8",
                            &ExecutionTelemetry {
                                turn_id: Some(t1.clone()),
                                activity: Some(ExecutionActivityKind::ModelWaiting),
                                active_child_processes: Some(0),
                                last_command_exit_code: Some(0),
                                last_command_finished_at: Some(base_ts + 10),
                                reported_at: Some(t_stall + 2),
                                ..Default::default()
                            },
                            t_stall + 2,
                        )
                        .expect("exit 0");
                    engine
                        .ingest_execution_telemetry(
                            "n_r8",
                            &ExecutionTelemetry {
                                turn_id: Some(t1.clone()),
                                activity: Some(ExecutionActivityKind::ModelWaiting),
                                active_child_processes: Some(0),
                                last_command_exit_code: Some(1),
                                last_command_finished_at: Some(base_ts + 10),
                                reported_at: Some(t_stall + 2),
                                ..Default::default()
                            },
                            t_stall + 2,
                        )
                        .expect("exit 1");
                }
            }

            let (engine_check, state_check) = if restart {
                drop(state);
                drop(engine);
                let eng2 = Arc::new(HubEngine::with_db_path(&db_path).expect("reopen"));
                eng2.hydrate_from_store().expect("rehydrate");
                eng2.handle_node_register(
                    RegisterPayload {
                        node_id: "n_r8".to_string(),
                        node_kind: NodeKind::ExternalAdapter,
                        cached_meta_version: 1,
                        local_tools: Vec::new(),
                        quota_ratio: 1.0,
                        load_ratio: 0.1,
                        security_policy: None,
                    },
                    t_stall + 4,
                )
                .expect("rereg");
                let _ = eng2.reconcile_node_state(
                    "n_r8",
                    khora_core::NodeReconcileRequest {
                        in_flight_turn_ids: vec![t1.clone()],
                        completed_turns: Vec::new(),
                    },
                    t_stall + 4,
                );
                let st2 = Arc::new(HubState::new(
                    Arc::clone(&eng2),
                    Arc::new(TokenStore::new()),
                ));
                (eng2, st2)
            } else {
                (engine, state)
            };

            let (res, _) = state_check
                .confirm_stalled_turn_recovery("n_r8", "n_r8", &conf, t_stall + 5)
                .expect("confirm");
            assert!(
                !res.recovered,
                "mode={mode} restart={restart} must NOT release turn on old confirmation"
            );
            assert!(
                engine_check.nodes().get_active_turn("n_r8", &t1).is_ok(),
                "mode={mode} restart={restart} must keep turn active"
            );
            if mode != "conflict_exit_code" {
                assert_eq!(res.outcome, RecoveryActionOutcome::AbortedNewProgress);
            } else {
                assert_eq!(
                    res.outcome,
                    RecoveryActionOutcome::EscalatedInsufficientEvidence
                );
            }
        }
    }
}
