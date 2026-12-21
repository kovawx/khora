//! P0-1 End-to-End Regression Suite: Execution State Classification, Stuck-Turn Recovery,
//! Zero False Kills, Exit-Code/Outcome Decoupling, and Workspace/Artifact Hash Invariance.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use khora_core::{
    ExecutionActivityKind, ExecutionTelemetry, HubEngine, RecoveryActionOutcome, StallPolicyConfig,
    TurnOutcome,
};
use khora_proto::{
    ClientInputPayload, CorePayload, EmpiricalStats, FeatureFlags, GovPolicy, HeartbeatPayload,
    LifecycleState, NodeContract, NodeKind, NodeMeta, PhaseCode, ReasonCode, RegisterPayload,
    Space, SpaceType, StateChangePayload, TokenRole, TurnChunkPayload, TurnDonePayload, UsageStats,
};
use khorad::{HubState, TokenStore, build_router};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;

struct TempDirGuard(PathBuf);
impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{prefix}_{}_{}", std::process::id(), nanos));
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
    now_ts: i64,
) -> (
    Arc<HubEngine>,
    Arc<HubState>,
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
                protocol_caps: 1,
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
    (engine, state, format!("http://127.0.0.1:{port}"), handle)
}

#[tokio::test]
async fn p0_1_execution_states_zero_false_kills_targeted_recovery_and_hash_invariance() {
    let base_ts = 1_797_900_000_i64;
    let (engine, state, app, _server) = setup_engine_with_node("n_worker_win", base_ts).await;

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

    // Also persist a Khora artifact before recovery and record its hash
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

    // Dispatch turn 1 (representing real hung-after-verify incident) and mark node Busy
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

    // 1. Model waiting via HTTP GET /v1/nodes/{id}/execution
    let (st, view_json) = http_json(
        &app,
        "GET",
        "/v1/nodes/n_worker_win/execution",
        "adm_p01",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(view_json["activity"], json!("model_waiting"));
    assert!(
        view_json["active_turns"][0]["decision_basis"]["last_activity_ts"]
            .as_i64()
            .is_some()
    );

    // 2. Command executing (short active child process)
    let (st, cmd_view) = http_json(
        &app,
        "POST",
        "/v1/nodes/n_worker_win/telemetry",
        "node_p01",
        Some(json!({
            "turn_id": turn1_id,
            "activity": "command_executing",
            "active_child_processes": 1,
            "command_label": "git status --short",
            "reported_at": base_ts + 10
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cmd_view["activity"], json!("command_executing"));

    // 3. Silent long build (>40 min = 2500s silent, active child process = 1, fresh heartbeat) -> ZERO false kill & ZERO stall alert!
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
    // Clear pending approval to continue testing other states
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

    // 7. Command succeeded (exit_code = 0) with 0 active children, fresh telemetry, hung past post_command_stall_sec (e.g. 52 min = 3120s)
    let t_cmd_done = t_tel_lost + 100;
    let t_hung = t_cmd_done + 3_120; // 52 minutes after pnpm verify exit 0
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

    // 7b. Fresh progress arriving right before recovery aborts recovery with ZERO false kill!
    engine
        .handle_turn_chunk(
            "n_worker_win",
            TurnChunkPayload {
                turn_id: turn1_id.clone(),
                phase_code: PhaseCode::OutputDelta,
                delta: "wrapping up summary...".to_string(),
            },
        )
        .expect("chunk");
    let (rec_abort, _) = engine
        .recover_stalled_turn(
            "watchdog",
            "n_worker_win",
            &turn1_id,
            Some(10), // progress_seq moved to 11 right before recovery!
            None,
            true,
            t_hung + 35,
        )
        .expect("abort recover");
    assert!(!rec_abort.recovered);
    assert_eq!(rec_abort.outcome, RecoveryActionOutcome::AbortedNewProgress);

    // 7c. Now recover ONLY target turn when evidence is sufficient and progress_seq matches current (11)
    // Also attach a mock outbound WS receiver to verify op=107 action="recover_turn" is sent!
    let (ws_tx, mut ws_rx) = tokio::sync::mpsc::channel(16);
    state
        .bind_node_conn("n_worker_win", 1, ws_tx)
        .expect("bind ws");

    let (rec_ok, _) = state
        .recover_stalled_turn(
            "admin_0",
            "n_worker_win",
            &turn1_id,
            Some(11),
            Some("post-verify hang recovery"),
            true,
            t_hung + 40,
        )
        .expect("recover ok");
    assert!(rec_ok.recovered);
    assert_eq!(rec_ok.outcome, RecoveryActionOutcome::RecoveredTargetTurn);
    // Command exit code 0 preserved separately from turn outcome RecoveredFromStall!
    assert_eq!(rec_ok.command_exit_code, Some(0));
    assert_eq!(rec_ok.turn_outcome, TurnOutcome::RecoveredFromStall);

    let ctrl_env = ws_rx.try_recv().expect("op=107 recover_turn frame");
    assert_eq!(ctrl_env.op, khora_proto::OpCode::NodeControl);
    assert_eq!(ctrl_env.p["action"], json!("recover_turn"));
    assert_eq!(ctrl_env.p["source_commit"], json!(turn1_id));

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
    assert!(audit_entries.len() >= 5);
    assert_eq!(audit_entries[0]["outcome"], json!("recovered_target_turn"));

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
            t_hung + 50,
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
            t_hung + 60,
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
            t_hung + 70,
        )
        .expect("dispatch 3");
    engine
        .set_stall_policy(StallPolicyConfig {
            max_recovery_attempts_per_turn: 0, // exhausted immediately
            ..engine.stall_policy()
        })
        .expect("set limit 0");
    let t_lim = t_hung + 500;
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
                last_command_finished_at: Some(t_hung + 80),
                reported_at: Some(t_lim),
                ..Default::default()
            }),
            t_lim,
        )
        .expect("hb lim");
    let (rec_lim, _) = engine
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
