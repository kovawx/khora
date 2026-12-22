#![allow(clippy::expect_used, clippy::unwrap_used)]
//! P1-1 End-to-End Regression Suite:
//! - Multi-step subtask checkpointing and interruption resume (skipping verified steps,
//!   re-running remaining/expired/drifted/baseline-mismatched steps, surviving Hub restart).
//! - Full attempt traceability (attempt_no, executor_node_id, code_baseline, change_ref/digest,
//!   command exit codes, live artifact digests, independent verification verdicts).
//! - Guard preventing missing, expired, stale-baseline, failing-command, or drifted-artifact
//!   evidence from passing acceptance.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use khora_core::{
    ArtifactEvidenceRef, CheckpointStepSpec, CommandEvidence, ConfirmCheckpointStepRequest,
    EvidenceFailureReason, HubEngine, RecordDeliveryEvidenceRequest,
};
use khora_proto::{
    CorePayload, CreateGoalBody, CreateSubtaskBody, EmpiricalStats, ErrCode, FeatureFlags,
    GovPolicy, LifecycleState, NodeContract, NodeKind, NodeMeta, ReasonCode, RegisterPayload,
    Space, SpaceType, SubtaskStatus, TokenRole, TurnDonePayload, UsageStats,
};
use khorad::{HubState, TokenStore, build_router};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::net::TcpListener;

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

fn make_node(node_id: &str, caps: &str) -> NodeMeta {
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Offline,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::empty(),
        contract: NodeContract {
            cap_codes: vec![1],
            effective_ctx_tokens: 64_000,
            protocol_caps: 0,
            allowed_tools: vec![],
            approval_required_tools: vec![],
            idle_sleep_sec: 900,
            token_budget_daily: 0,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: format!("worker {node_id}"),
            samples: vec![],
        },
        metrics: BTreeMap::new(),
        metric_rules: vec![],
        capability_note: Some(caps.to_string()),
        runtime_control: None,
    }
}

fn make_space(space_id: &str, members: Vec<&str>) -> Space {
    Space {
        space_id: space_id.to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::Autonomous,
        member_ids: members.into_iter().map(str::to_string).collect(),
        shared_mem_scope_id: format!("mem_{space_id}"),
        stage_hint: None,
        max_turns: 0,
        token_budget_cap: 0,
        on_close_archive_mode: 0,
    }
}

fn register_online_node(engine: &HubEngine, node_id: &str, caps: &str, now_ts: i64) {
    engine
        .upsert_node_meta(make_node(node_id, caps))
        .expect("upsert node");
    engine
        .handle_node_register(
            RegisterPayload {
                node_id: node_id.to_string(),
                node_kind: NodeKind::ExternalAdapter,
                cached_meta_version: 0,
                local_tools: vec![],
                quota_ratio: 1.0,
                load_ratio: 0.1,
                security_policy: None,
            },
            now_ts,
        )
        .expect("register node");
}

async fn spawn_http(engine: Arc<HubEngine>, tokens: TokenStore) -> String {
    let state = Arc::new(HubState::new(engine, Arc::new(tokens)));
    let app = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

async fn http_json(
    base_url: &str,
    method: &str,
    uri: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let client = reqwest::Client::new();
    let url = format!("{base_url}{uri}");
    let req = client
        .request(method.parse().expect("valid HTTP method"), url)
        .bearer_auth(token);
    let req = if let Some(b) = body {
        req.json(&b)
    } else {
        req
    };
    let resp = req.send().await.expect("http send");
    let status = resp.status();
    let val: Value = resp.json().await.expect("json parse");
    (status, val)
}

#[tokio::test]
async fn p1_1_multi_step_checkpoint_resume_skips_verified_and_reruns_invalidated() {
    let tmp = TempDirGuard::new("khora_p1_1_ckpt");
    let db_path = tmp.path().join("hub.db");
    let now_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    // Boot #1: create goal, subtask, 4-step checkpoint plan, confirm steps 1 & 2, then interrupt.
    let (goal_id, subtask_id, s2_art_hash) = {
        let engine = Arc::new(HubEngine::with_db_path(&db_path).expect("open db"));
        engine
            .create_space(make_space("sp_p1", vec!["n_worker", "n_reviewer"]))
            .expect("create space");
        register_online_node(&engine, "n_worker", "windows rust", now_ts);
        register_online_node(&engine, "n_reviewer", "mac review", now_ts);

        let goal = engine
            .create_goal(
                "admin",
                CreateGoalBody {
                    goal_id: Some("g_ckpt_1".into()),
                    space_id: "sp_p1".into(),
                    objective: "P1-1 checkpoint resume".into(),
                    acceptance_criteria: Some("skip verified steps on resume".into()),
                    max_retries: Some(2),
                },
                now_ts,
            )
            .expect("create goal");

        let (st, sweep) = engine
            .add_subtask(
                &goal.goal_id,
                CreateSubtaskBody {
                    subtask_id: Some("st_multi".into()),
                    owner_node_id: Some("n_worker".into()),
                    verifier_node_id: Some("n_reviewer".into()),
                    depends_on: vec![],
                    required_caps: vec!["windows".into()],
                    resource_locks: vec![],
                    reasoning_effort: None,
                    content: "Multi-step build and test".into(),
                    max_retries: Some(2),
                },
                now_ts,
            )
            .expect("add subtask");
        assert_eq!(sweep.dispatches.len(), 1);
        let first_turn_id = sweep.dispatches[0].payload.turn_id.clone();

        // Publish real shared artifact for step 2 via Hub ext_docs (`world.artifacts`).
        let art_hash = khora_proto::compute_stable_hash_hex("build-output-v1");
        engine
            .put_ext_doc(
                khora_core::WORLD_ARTIFACTS_EXT_NS,
                "art_s2_build",
                json!({
                    "artifact_id": "art_s2_build",
                    "title": "Build output",
                    "version": 1,
                    "content_hash": art_hash,
                    "content": "build-output-v1",
                }),
                now_ts,
            )
            .expect("put artifact");

        engine
            .upsert_subtask_checkpoint_plan(
                &st.subtask_id,
                "base_sha_100",
                vec![
                    CheckpointStepSpec {
                        step_id: "s1_fetch".into(),
                        title: "Fetch baseline".into(),
                        depends_on_steps: vec![],
                    },
                    CheckpointStepSpec {
                        step_id: "s2_build".into(),
                        title: "Compile workspace".into(),
                        depends_on_steps: vec!["s1_fetch".into()],
                    },
                    CheckpointStepSpec {
                        step_id: "s3_test".into(),
                        title: "Run regression suite".into(),
                        depends_on_steps: vec!["s2_build".into()],
                    },
                    CheckpointStepSpec {
                        step_id: "s4_bundle".into(),
                        title: "Bundle evidence".into(),
                        depends_on_steps: vec!["s3_test".into()],
                    },
                ],
                now_ts,
            )
            .expect("upsert plan");

        engine
            .confirm_subtask_checkpoint_step(
                &st.subtask_id,
                ConfirmCheckpointStepRequest {
                    step_id: "s1_fetch".into(),
                    executor_node_id: "n_worker".into(),
                    attempt_no: 1,
                    baseline_ref: "base_sha_100".into(),
                    command: Some("git fetch".into()),
                    command_exit_code: Some(0),
                    artifact_id: None,
                    artifact_digest: None,
                    output_digest: Some("fetch_ok".into()),
                    expires_at: Some(now_ts + 3600),
                },
                now_ts + 5,
            )
            .expect("confirm s1");

        engine
            .confirm_subtask_checkpoint_step(
                &st.subtask_id,
                ConfirmCheckpointStepRequest {
                    step_id: "s2_build".into(),
                    executor_node_id: "n_worker".into(),
                    attempt_no: 1,
                    baseline_ref: "base_sha_100".into(),
                    command: Some("cargo build --locked".into()),
                    command_exit_code: Some(0),
                    artifact_id: Some("art_s2_build".into()),
                    artifact_digest: Some(art_hash.clone()),
                    output_digest: Some("build_ok".into()),
                    expires_at: Some(now_ts + 3600),
                },
                now_ts + 15,
            )
            .expect("confirm s2");

        // Simulate abrupt interruption during step 3 (non-zero turn failure -> auto-retry Ready).
        let dispatches = engine
            .handle_turn_done_with_flows(
                "n_worker",
                TurnDonePayload {
                    turn_id: first_turn_id,
                    status_code: 500,
                    output: "interrupted during s3_test".into(),
                    usage: UsageStats {
                        in_tokens: 1000,
                        cached_in_tokens: 0,
                        out_tokens: 200,
                        latency_ms: 400,
                    },
                    phases: vec![],
                },
                now_ts + 20,
            )
            .expect("handle interrupted turn");
        assert_eq!(dispatches.len(), 1);
        // Verify resumed turn payload carries checkpoint_resume_plan skipping s1 & s2!
        let resumed_prompt: Value =
            serde_json::from_str(&dispatches[0].payload.input.content).expect("prompt json");
        let plan_in_prompt = &resumed_prompt["checkpoint_resume_plan"];
        assert_eq!(
            plan_in_prompt["skipped_step_ids"],
            json!(["s1_fetch", "s2_build"])
        );
        assert_eq!(
            plan_in_prompt["remaining_step_ids"],
            json!(["s3_test", "s4_bundle"])
        );
        assert_eq!(plan_in_prompt["resume_from_step_id"], json!("s3_test"));

        (goal.goal_id, st.subtask_id, art_hash)
    };

    // Boot #2: Full Hub restart from SQLite, verify HTTP resume-plan survives restart and detects drift/expiry!
    let engine2 = Arc::new(HubEngine::with_db_path(&db_path).expect("reopen db"));
    let tokens = TokenStore::new();
    tokens
        .insert_token("tok_admin", "admin", TokenRole::Admin)
        .expect("tok");
    let base_url = spawn_http(Arc::clone(&engine2), tokens).await;

    let (status, body) = http_json(
        &base_url,
        "GET",
        &format!("/v1/subtasks/{subtask_id}/checkpoints/resume-plan?baseline=base_sha_100"),
        "tok_admin",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["resume_plan"]["skipped_step_ids"],
        json!(["s1_fetch", "s2_build"])
    );
    assert_eq!(
        body["resume_plan"]["remaining_step_ids"],
        json!(["s3_test", "s4_bundle"])
    );
    assert_eq!(body["resume_plan"]["resume_from_step_id"], json!("s3_test"));

    // Baseline change invalidates all prior steps
    let (status_new_base, body_new_base) = http_json(
        &base_url,
        "GET",
        &format!("/v1/subtasks/{subtask_id}/checkpoints/resume-plan?baseline=base_sha_200"),
        "tok_admin",
        None,
    )
    .await;
    assert_eq!(status_new_base, StatusCode::OK);
    assert_eq!(body_new_base["resume_plan"]["skipped_step_ids"], json!([]));
    assert_eq!(
        body_new_base["resume_plan"]["resume_from_step_id"],
        json!("s1_fetch")
    );

    // Artifact drift on s2 invalidates s2 (and downstream s3/s4) while s1 stays verified & skipped!
    let drifted_hash = khora_proto::compute_stable_hash_hex("build-output-mutated");
    assert_ne!(drifted_hash, s2_art_hash);
    engine2
        .put_ext_doc(
            khora_core::WORLD_ARTIFACTS_EXT_NS,
            "art_s2_build",
            json!({
                "artifact_id": "art_s2_build",
                "title": "Build output",
                "version": 2,
                "content_hash": drifted_hash,
                "content": "build-output-mutated",
            }),
            now_ts + 30,
        )
        .expect("mutate artifact");

    let resume_after_drift = engine2
        .get_subtask_checkpoint_resume_plan(&subtask_id, Some("base_sha_100"), now_ts + 35)
        .expect("resume drift")
        .expect("some plan");
    assert_eq!(resume_after_drift.skipped_step_ids, vec!["s1_fetch"]);
    assert_eq!(
        resume_after_drift.remaining_step_ids,
        vec!["s2_build", "s3_test", "s4_bundle"]
    );
    assert_eq!(
        resume_after_drift.resume_from_step_id.as_deref(),
        Some("s2_build")
    );
    assert!(
        resume_after_drift.decisions[1]
            .reason
            .contains("artifact_digest_drifted")
    );

    // Expired checkpoints cannot be skipped
    let resume_expired = engine2
        .get_subtask_checkpoint_resume_plan(&subtask_id, Some("base_sha_100"), now_ts + 5000)
        .expect("resume expired")
        .expect("some plan");
    assert!(resume_expired.skipped_step_ids.is_empty());
    assert_eq!(resume_expired.decisions[0].reason, "checkpoint_expired");
    let _ = goal_id;
}

#[tokio::test]
async fn p1_1_delivery_evidence_traceability_and_stale_missing_guard() {
    let tmp = TempDirGuard::new("khora_p1_1_ev");
    let db_path = tmp.path().join("hub.db");
    let now_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let engine = Arc::new(HubEngine::with_db_path(&db_path).expect("open db"));
    engine
        .create_space(make_space("sp_ev", vec!["n_dev", "n_ver"]))
        .expect("space");
    register_online_node(&engine, "n_dev", "windows", now_ts);
    register_online_node(&engine, "n_ver", "mac", now_ts);

    let tokens = TokenStore::new();
    tokens
        .insert_token("tok_admin", "admin", TokenRole::Admin)
        .expect("tok");
    tokens
        .insert_token("tok_dev", "n_dev", TokenRole::Node)
        .expect("tok");
    let base_url = spawn_http(Arc::clone(&engine), tokens).await;

    let goal = engine
        .create_goal(
            "admin",
            CreateGoalBody {
                goal_id: Some("g_ev_1".into()),
                space_id: "sp_ev".into(),
                objective: "P1-1 evidence gate".into(),
                acceptance_criteria: Some("fresh non-expired evidence required".into()),
                max_retries: Some(2),
            },
            now_ts,
        )
        .expect("goal");
    let (st, sweep) = engine
        .add_subtask(
            &goal.goal_id,
            CreateSubtaskBody {
                subtask_id: Some("st_ev_1".into()),
                owner_node_id: Some("n_dev".into()),
                verifier_node_id: Some("n_ver".into()),
                depends_on: vec![],
                required_caps: vec!["windows".into()],
                resource_locks: vec![],
                reasoning_effort: None,
                content: "Deliver traceable evidence".into(),
                max_retries: Some(2),
            },
            now_ts,
        )
        .expect("subtask");
    let dev_turn = sweep.dispatches[0].payload.turn_id.clone();

    // Configure mandatory evidence policy pinned to expected_baseline = "sha_v2" via HTTP.
    // Worker nodes MUST NOT be able to weaken or alter evidence policy (403).
    let (pol_node_denied, _) = http_json(
        &base_url,
        "PUT",
        &format!("/v1/subtasks/{}/evidence-policy", st.subtask_id),
        "tok_dev",
        Some(json!({ "require_evidence": false })),
    )
    .await;
    assert_eq!(pol_node_denied, StatusCode::FORBIDDEN);

    let (pol_st, _) = http_json(
        &base_url,
        "PUT",
        &format!("/v1/subtasks/{}/evidence-policy", st.subtask_id),
        "tok_admin",
        Some(json!({
            "require_evidence": true,
            "expected_baseline": "sha_v2",
        })),
    )
    .await;
    assert_eq!(pol_st, StatusCode::OK);

    // Worker node MUST NOT spoof another executor_node_id when submitting evidence (403).
    let (spoof_st, _) = http_json(
        &base_url,
        "POST",
        &format!("/v1/subtasks/{}/evidence", st.subtask_id),
        "tok_dev",
        Some(json!(RecordDeliveryEvidenceRequest {
            turn_id: Some(dev_turn.clone()),
            executor_node_id: "n_ver".into(),
            code_baseline: "sha_v2".into(),
            change_ref: "feat/spoof".into(),
            change_digest: "diff_spoof".into(),
            summary: "spoofed".into(),
            commands: vec![],
            artifacts: vec![],
            expires_at: None,
        })),
    )
    .await;
    assert_eq!(spoof_st, StatusCode::FORBIDDEN);

    // Move subtask to InReview without recording any evidence yet.
    let (completed, _) = engine
        .complete_subtask(
            "n_dev",
            &st.subtask_id,
            true,
            "done without evidence".into(),
            now_ts + 5,
        )
        .expect("complete");
    assert_eq!(completed.status, SubtaskStatus::InReview);

    // Gate 1: Missing evidence MUST block approval!
    let err_missing = engine
        .verify_subtask(
            "n_ver",
            &st.subtask_id,
            true,
            "try pass without evidence".into(),
            now_ts + 10,
        )
        .unwrap_err();
    assert_eq!(err_missing, ErrCode::InvalidPayload);
    assert_eq!(
        engine
            .get_subtask(&st.subtask_id)
            .expect("get")
            .unwrap()
            .status,
        SubtaskStatus::InReview
    );

    // Gate 2: Stale baseline + expired + failing exit code + missing artifact MUST block approval!
    let (rec1_st, _) = http_json(
        &base_url,
        "POST",
        &format!("/v1/subtasks/{}/evidence", st.subtask_id),
        "tok_dev",
        Some(json!(RecordDeliveryEvidenceRequest {
            turn_id: Some(dev_turn.clone()),
            executor_node_id: "n_dev".into(),
            code_baseline: "sha_v1_stale".into(),
            change_ref: "feat/p1-attempt1".into(),
            change_digest: "diff_sha_1".into(),
            summary: "attempt 1 stale".into(),
            commands: vec![CommandEvidence {
                command: "cargo test".into(),
                exit_code: 101,
                duration_ms: 950,
                recorded_at: now_ts + 12,
                output_digest: Some("fail_log".into()),
            }],
            artifacts: vec![ArtifactEvidenceRef {
                artifact_id: "art_missing_report".into(),
                version: 1,
                content_hash: "missing_hash".into(),
                title: Some("Missing Report".into()),
            }],
            expires_at: Some(now_ts + 15),
        })),
    )
    .await;
    assert_eq!(rec1_st, StatusCode::OK);

    let err_stale = engine
        .verify_subtask(
            "n_ver",
            &st.subtask_id,
            true,
            "try pass stale".into(),
            now_ts + 20,
        )
        .unwrap_err();
    assert_eq!(err_stale, ErrCode::InvalidPayload);

    let val1 = engine
        .validate_subtask_delivery_evidence(&st.subtask_id, None, now_ts + 20)
        .expect("validate");
    assert!(!val1.valid);
    assert!(
        val1.failure_reasons
            .iter()
            .any(|r| matches!(r, EvidenceFailureReason::StaleBaseline { .. }))
    );
    assert!(
        val1.failure_reasons
            .iter()
            .any(|r| matches!(r, EvidenceFailureReason::ExpiredEvidence { .. }))
    );
    assert!(val1.failure_reasons.iter().any(|r| matches!(
        r,
        EvidenceFailureReason::FailedCommandExitCode { exit_code: 101, .. }
    )));
    assert!(
        val1.failure_reasons
            .iter()
            .any(|r| matches!(r, EvidenceFailureReason::ArtifactMissing { .. }))
    );

    // Gate 3: Publish real live Hub artifact and record fresh, passing Attempt 2 evidence.
    let report_hash = khora_proto::compute_stable_hash_hex("verified-p1-evidence-v2");
    engine
        .put_ext_doc(
            khora_core::WORLD_ARTIFACTS_EXT_NS,
            "art_p1_report",
            json!({
                "artifact_id": "art_p1_report",
                "title": "P1 Verification Evidence",
                "version": 2,
                "content_hash": report_hash,
                "content": "verified-p1-evidence-v2",
            }),
            now_ts + 25,
        )
        .expect("put live artifact");

    let (rec2_st, _) = http_json(
        &base_url,
        "POST",
        &format!("/v1/subtasks/{}/evidence", st.subtask_id),
        "tok_dev",
        Some(json!(RecordDeliveryEvidenceRequest {
            turn_id: Some(dev_turn),
            executor_node_id: "n_dev".into(),
            code_baseline: "sha_v2".into(),
            change_ref: "feat/p1-attempt2".into(),
            change_digest: "diff_sha_2".into(),
            summary: "attempt 2 fresh passing".into(),
            commands: vec![CommandEvidence {
                command: "cargo test --locked".into(),
                exit_code: 0,
                duration_ms: 820,
                recorded_at: now_ts + 28,
                output_digest: Some("pass_log_hash".into()),
            }],
            artifacts: vec![ArtifactEvidenceRef {
                artifact_id: "art_p1_report".into(),
                version: 2,
                content_hash: report_hash.clone(),
                title: Some("P1 Verification Evidence".into()),
            }],
            expires_at: Some(now_ts + 3600),
        })),
    )
    .await;
    assert_eq!(rec2_st, StatusCode::OK);

    // Independent verifier approval now succeeds!
    let (passed, _) = engine
        .verify_subtask(
            "n_ver",
            &st.subtask_id,
            true,
            "evidence verified ok".into(),
            now_ts + 30,
        )
        .expect("approve with fresh evidence");
    assert_eq!(passed.status, SubtaskStatus::Done);

    // Verify full traceability survives full Hub restart!
    drop(engine);
    let engine_restarted = Arc::new(HubEngine::with_db_path(&db_path).expect("reopen"));
    let tokens2 = TokenStore::new();
    tokens2
        .insert_token("tok_admin", "admin", TokenRole::Admin)
        .expect("tok");
    let base_url2 = spawn_http(Arc::clone(&engine_restarted), tokens2).await;

    let (del_st, del_body) = http_json(
        &base_url2,
        "GET",
        &format!("/v1/subtasks/{}/delivery", st.subtask_id),
        "tok_admin",
        None,
    )
    .await;
    assert_eq!(del_st, StatusCode::OK);
    let attempts = del_body["delivery"]["ledger"]["attempts"]
        .as_array()
        .expect("attempts array");
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0]["attempt_no"], json!(1));
    assert_eq!(attempts[0]["commands"][0]["exit_code"], json!(101));
    assert_eq!(attempts[1]["attempt_no"], json!(2));
    assert_eq!(attempts[1]["code_baseline"], json!("sha_v2"));
    assert_eq!(attempts[1]["commands"][0]["exit_code"], json!(0));
    assert_eq!(
        attempts[1]["artifacts"][0]["content_hash"],
        json!(report_hash)
    );
    assert_eq!(
        attempts[1]["verification"]["verifier_node_id"],
        json!("n_ver")
    );
    assert_eq!(attempts[1]["verification"]["verdict"], json!("approved"));
}

#[tokio::test]
async fn p1_1_unproven_checkpoint_failed_attempt_binding_and_http_scope_guard() {
    let tmp = TempDirGuard::new("khora_p1_1_r2_guard");
    let db_path = tmp.path().join("hub.db");
    let now_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let (subtask_id, retry_turn_id) = {
        let engine = Arc::new(HubEngine::with_db_path(&db_path).expect("open db"));
        engine
            .create_space(make_space("sp_r2", vec!["n_dev", "n_ver"]))
            .expect("space");
        register_online_node(&engine, "n_dev", "windows", now_ts);
        register_online_node(&engine, "n_ver", "mac", now_ts);
        register_online_node(&engine, "n_outsider", "windows", now_ts);

        let tokens = TokenStore::new();
        tokens
            .insert_token("tok_dev", "n_dev", TokenRole::Node)
            .expect("tok dev");
        tokens
            .insert_token("tok_ver", "n_ver", TokenRole::Node)
            .expect("tok ver");
        tokens
            .insert_token("tok_outsider", "n_outsider", TokenRole::Node)
            .expect("tok outsider");
        let base_url = spawn_http(Arc::clone(&engine), tokens).await;

        let goal = engine
            .create_goal(
                "admin",
                CreateGoalBody {
                    goal_id: Some("g_r2_guard".into()),
                    space_id: "sp_r2".into(),
                    objective: "D1+D2+scope guard".into(),
                    acceptance_criteria: Some("proof & attempt binding".into()),
                    max_retries: Some(2),
                },
                now_ts,
            )
            .expect("goal");
        let (st, sweep) = engine
            .add_subtask(
                &goal.goal_id,
                CreateSubtaskBody {
                    subtask_id: Some("st_r2_guard".into()),
                    owner_node_id: Some("n_dev".into()),
                    verifier_node_id: Some("n_ver".into()),
                    depends_on: vec![],
                    required_caps: vec!["windows".into()],
                    resource_locks: vec![],
                    reasoning_effort: None,
                    content: "Build and verify".into(),
                    max_retries: Some(2),
                },
                now_ts,
            )
            .expect("subtask");
        let turn_1 = sweep.dispatches[0].payload.turn_id.clone();

        // Cross-space outsider & non-owner verifier MUST NOT write checkpoints or evidence (403).
        for tok in ["tok_outsider", "tok_ver"] {
            let (st_ckpt, _) = http_json(
                &base_url,
                "POST",
                &format!("/v1/subtasks/{}/checkpoints", st.subtask_id),
                tok,
                Some(json!({
                    "code_baseline": "v1",
                    "steps": [{ "step_id": "build", "title": "Build", "depends_on_steps": [] }]
                })),
            )
            .await;
            assert_eq!(st_ckpt, StatusCode::FORBIDDEN);

            let (st_ev, _) = http_json(
                &base_url,
                "POST",
                &format!("/v1/subtasks/{}/evidence", st.subtask_id),
                tok,
                Some(json!(RecordDeliveryEvidenceRequest {
                    turn_id: Some(turn_1.clone()),
                    executor_node_id: if tok == "tok_ver" {
                        "n_ver"
                    } else {
                        "n_outsider"
                    }
                    .into(),
                    code_baseline: "v1".into(),
                    change_ref: "feat/unauth".into(),
                    change_digest: "diff".into(),
                    summary: "unauth".into(),
                    commands: vec![],
                    artifacts: vec![],
                    expires_at: None,
                })),
            )
            .await;
            assert_eq!(st_ev, StatusCode::FORBIDDEN);
        }

        // D1: Unproven checkpoint step (empty command/exit/artifact/output) MUST be rejected.
        engine
            .upsert_subtask_checkpoint_plan(
                &st.subtask_id,
                "v1",
                vec![CheckpointStepSpec {
                    step_id: "build".into(),
                    title: "Build".into(),
                    depends_on_steps: vec![],
                }],
                now_ts,
            )
            .expect("upsert plan");
        let empty_confirm = engine.confirm_subtask_checkpoint_step(
            &st.subtask_id,
            ConfirmCheckpointStepRequest {
                step_id: "build".into(),
                executor_node_id: "n_dev".into(),
                attempt_no: 1,
                baseline_ref: "v1".into(),
                command: None,
                command_exit_code: None,
                artifact_id: None,
                artifact_digest: None,
                output_digest: None,
                expires_at: None,
            },
            now_ts + 1,
        );
        assert_eq!(empty_confirm.unwrap_err(), ErrCode::InvalidPayload);

        // D2: Enable mandatory evidence; t_1 records valid evidence, then t_1 FAILS (500).
        engine
            .configure_subtask_evidence_policy(&st.subtask_id, true, Some("v1".into()), now_ts + 1)
            .expect("policy");
        engine
            .record_subtask_delivery_evidence(
                &st.subtask_id,
                RecordDeliveryEvidenceRequest {
                    turn_id: Some(turn_1.clone()),
                    executor_node_id: "n_dev".into(),
                    code_baseline: "v1".into(),
                    change_ref: "feat/t1".into(),
                    change_digest: "diff_t1".into(),
                    summary: "t1 proof".into(),
                    commands: vec![CommandEvidence {
                        command: "cargo test".into(),
                        exit_code: 0,
                        duration_ms: 10,
                        recorded_at: now_ts + 2,
                        output_digest: Some("d1".into()),
                    }],
                    artifacts: vec![],
                    expires_at: None,
                },
                now_ts + 2,
            )
            .expect("record t1");

        let retry_dispatches = engine
            .handle_turn_done_with_flows(
                "n_dev",
                TurnDonePayload {
                    turn_id: turn_1.clone(),
                    status_code: 500,
                    output: "t1 crashed".into(),
                    usage: UsageStats {
                        in_tokens: 100,
                        ..Default::default()
                    },
                    phases: vec![],
                },
                now_ts + 3,
            )
            .expect("t1 fail");
        assert_eq!(retry_dispatches.len(), 1);
        let turn_2 = retry_dispatches[0].payload.turn_id.clone();
        assert_ne!(turn_2, turn_1);
        // Resume plan in t_2 MUST still require `build` (never skipped without proof).
        let prompt_v: Value =
            serde_json::from_str(&retry_dispatches[0].payload.input.content).expect("json");
        assert_eq!(
            prompt_v["checkpoint_resume_plan"]["remaining_step_ids"],
            json!(["build"])
        );

        // t_2 completes WITHOUT submitting new evidence -> verifier approval MUST fail!
        let (in_review, _) = engine
            .complete_subtask(
                "n_dev",
                &st.subtask_id,
                true,
                "t2 no proof".into(),
                now_ts + 4,
            )
            .expect("complete t2");
        assert_eq!(in_review.status, SubtaskStatus::InReview);
        assert_eq!(in_review.retries, 1);

        let err_before_restart = engine
            .verify_subtask(
                "n_ver",
                &st.subtask_id,
                true,
                "try approve".into(),
                now_ts + 5,
            )
            .unwrap_err();
        assert_eq!(err_before_restart, ErrCode::InvalidPayload);

        (st.subtask_id, turn_2)
    };

    // Restart Hub from SQLite: failed t_1 evidence MUST STILL be rejected after restart,
    // while same-attempt supplemental evidence for t_2 MUST allow approval!
    let engine2 = HubEngine::with_db_path(&db_path).expect("reopen");
    let err_after_restart = engine2
        .verify_subtask(
            "n_ver",
            &subtask_id,
            true,
            "try after restart".into(),
            now_ts + 6,
        )
        .unwrap_err();
    assert_eq!(err_after_restart, ErrCode::InvalidPayload);

    // Same-attempt supplemental evidence (even with turn_id: None auto-bound to dev_completed t_2)
    let (att2, _) = engine2
        .record_subtask_delivery_evidence(
            &subtask_id,
            RecordDeliveryEvidenceRequest {
                turn_id: None,
                executor_node_id: "n_dev".into(),
                code_baseline: "v1".into(),
                change_ref: "feat/t2".into(),
                change_digest: "diff_t2".into(),
                summary: "t2 supplemental proof".into(),
                commands: vec![CommandEvidence {
                    command: "cargo test".into(),
                    exit_code: 0,
                    duration_ms: 12,
                    recorded_at: now_ts + 7,
                    output_digest: Some("d2".into()),
                }],
                artifacts: vec![],
                expires_at: None,
            },
            now_ts + 7,
        )
        .expect("supplement t2");
    assert_eq!(att2.turn_id.as_deref(), Some(retry_turn_id.as_str()));
    assert_eq!(att2.subtask_retry, Some(1));

    let (done_st, _) = engine2
        .verify_subtask("n_ver", &subtask_id, true, "pass t2".into(), now_ts + 8)
        .expect("approve t2 after supplemental proof");
    assert_eq!(done_st.status, SubtaskStatus::Done);
}
