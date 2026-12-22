#![allow(clippy::expect_used, clippy::unwrap_used)]
//! P1-2 End-to-End Regression Suite:
//! - Full reproducible defect lifecycle: reject -> feedback -> fix -> re-verify -> downstream unlock.
//! - Verifier offline MUST NOT fall back to author self-verification.
//! - No qualified verifier available MUST retain `InReview` (待验), never silently passing `Done`.
//! - Four delivery stages (`dev_completed`, `independent_verified`, `merged`, `released`) are
//!   tracked separately with monotonic gating.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use khora_core::{
    ArtifactEvidenceRef, CommandEvidence, HubEngine, RecordDeliveryEvidenceRequest,
    VerificationStageStatus,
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
            essence: format!("agent {node_id}"),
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

fn register_online(engine: &HubEngine, node_id: &str, caps: &str, now_ts: i64) {
    engine
        .upsert_node_meta(make_node(node_id, caps))
        .expect("upsert");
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
        .expect("register");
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
    let resp = req.send().await.expect("send");
    let status = resp.status();
    let val: Value = resp.json().await.expect("json");
    (status, val)
}

#[tokio::test]
async fn p1_2_reproducible_defect_reject_feedback_fix_reverify_unlock_and_four_stages() {
    let tmp = TempDirGuard::new("khora_p1_2_flow");
    let db_path = tmp.path().join("hub.db");
    let now_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let engine = Arc::new(HubEngine::with_db_path(&db_path).expect("db"));
    engine
        .create_space(make_space("sp_verify", vec!["n_dev", "n_qa"]))
        .expect("space");
    register_online(&engine, "n_dev", "windows rust", now_ts);
    register_online(&engine, "n_qa", "mac verifier", now_ts);

    let tokens = TokenStore::new();
    tokens
        .insert_token("tok_admin", "admin", TokenRole::Admin)
        .expect("tok");
    let base_url = spawn_http(Arc::clone(&engine), tokens).await;

    let goal = engine
        .create_goal(
            "admin",
            CreateGoalBody {
                goal_id: Some("g_p1_2".into()),
                space_id: "sp_verify".into(),
                objective: "P1-2 independent verification demo".into(),
                acceptance_criteria: Some("reject defect, fix, reverify, unlock downstream".into()),
                max_retries: Some(2),
            },
            now_ts,
        )
        .expect("goal");

    // Upstream subtask + downstream dependent subtask
    let (up, up_sweep) = engine
        .add_subtask(
            &goal.goal_id,
            CreateSubtaskBody {
                subtask_id: Some("st_up".into()),
                owner_node_id: Some("n_dev".into()),
                verifier_node_id: Some("n_qa".into()),
                depends_on: vec![],
                required_caps: vec!["windows".into()],
                resource_locks: vec![],
                reasoning_effort: None,
                content: "Implement boundary parser".into(),
                max_retries: Some(2),
            },
            now_ts,
        )
        .expect("add up");
    assert_eq!(up_sweep.dispatches.len(), 1);
    let dev_turn_1 = up_sweep.dispatches[0].payload.turn_id.clone();

    let (down, down_sweep) = engine
        .add_subtask(
            &goal.goal_id,
            CreateSubtaskBody {
                subtask_id: Some("st_down".into()),
                owner_node_id: Some("n_dev".into()),
                verifier_node_id: Some("n_qa".into()),
                depends_on: vec![up.subtask_id.clone()],
                required_caps: vec!["windows".into()],
                resource_locks: vec![],
                reasoning_effort: None,
                content: "Downstream packaging after upstream verification".into(),
                max_retries: Some(2),
            },
            now_ts,
        )
        .expect("add down");
    assert!(down_sweep.dispatches.is_empty());
    assert_eq!(down.status, SubtaskStatus::Pending);

    // Attempt 1: Dev submits code containing a reproducible defect ("empty slice panic").
    let hash_v1 = khora_proto::compute_stable_hash_hex("patch-v1-buggy-empty-slice");
    engine
        .put_ext_doc(
            khora_core::WORLD_ARTIFACTS_EXT_NS,
            "art_patch_v1",
            json!({
                "artifact_id": "art_patch_v1",
                "version": 1,
                "content_hash": hash_v1,
                "content": "patch-v1-buggy-empty-slice",
            }),
            now_ts + 5,
        )
        .expect("art v1");
    engine
        .record_subtask_delivery_evidence(
            &up.subtask_id,
            RecordDeliveryEvidenceRequest {
                turn_id: Some(dev_turn_1.clone()),
                executor_node_id: "n_dev".into(),
                code_baseline: "sha_base_a".into(),
                change_ref: "feat/parser-v1".into(),
                change_digest: "diff_v1".into(),
                summary: "v1 candidate".into(),
                commands: vec![CommandEvidence {
                    command: "cargo test parser".into(),
                    exit_code: 0,
                    duration_ms: 300,
                    recorded_at: now_ts + 6,
                    output_digest: Some("v1_out".into()),
                }],
                artifacts: vec![ArtifactEvidenceRef {
                    artifact_id: "art_patch_v1".into(),
                    version: 1,
                    content_hash: hash_v1,
                    title: Some("Patch v1".into()),
                }],
                expires_at: Some(now_ts + 3600),
            },
            now_ts + 6,
        )
        .expect("record ev 1");

    let (st_review_1, verify_dispatches_1) = engine
        .complete_subtask(
            "n_dev",
            &up.subtask_id,
            true,
            "submitted v1".into(),
            now_ts + 8,
        )
        .expect("complete v1");
    assert_eq!(st_review_1.status, SubtaskStatus::InReview);
    assert_eq!(verify_dispatches_1.len(), 1);
    assert_eq!(verify_dispatches_1[0].target_node_id, "n_qa");
    let ver_turn_1 = verify_dispatches_1[0].payload.turn_id.clone();

    // Finish dev turn 1 so n_dev becomes Idle and ready for potential rework.
    engine
        .handle_turn_done(
            "n_dev",
            TurnDonePayload {
                turn_id: dev_turn_1,
                status_code: 0,
                output: "v1 ready".into(),
                usage: UsageStats::default(),
                phases: vec![],
            },
            now_ts + 9,
        )
        .expect("dev turn 1 done");

    // Stage check after dev completion: dev_completed=true, independent_verified=pending, merged=false, released=false
    let rep_dev = engine
        .get_subtask_delivery_report(&up.subtask_id, None, now_ts + 9)
        .expect("report");
    assert!(rep_dev.lifecycle.dev_completed.done);
    assert_eq!(
        rep_dev.lifecycle.independent_verified.status,
        VerificationStageStatus::PendingVerifier
    );
    assert!(!rep_dev.lifecycle.merged.done);
    assert!(!rep_dev.lifecycle.released.done);

    // Author self-verification MUST be blocked!
    let self_err = engine
        .verify_subtask(
            "n_dev",
            &up.subtask_id,
            true,
            "self approve".into(),
            now_ts + 10,
        )
        .unwrap_err();
    assert_eq!(self_err, ErrCode::PermissionDenied);

    // Premature merge & release BEFORE independent verification MUST be denied (403)!
    let (m_early, _) = http_json(
        &base_url,
        "POST",
        &format!("/v1/subtasks/{}/merge", up.subtask_id),
        "tok_admin",
        Some(json!({ "target_branch": "main", "merge_commit_sha": "abc123" })),
    )
    .await;
    assert_eq!(m_early, StatusCode::FORBIDDEN);
    let (r_early, _) = http_json(
        &base_url,
        "POST",
        &format!("/v1/subtasks/{}/release", up.subtask_id),
        "tok_admin",
        Some(json!({ "release_tag": "v0.1.0" })),
    )
    .await;
    assert_eq!(r_early, StatusCode::FORBIDDEN);

    // Independent verifier rejects Attempt 1 with concrete reproducible defect feedback.
    let defect_feedback =
        "REJECTED: reproducible panic on empty slice input (`parse_slice(&[])` panics at index 0)";
    let (st_rejected, rework_dispatches) = engine
        .verify_subtask(
            "n_qa",
            &up.subtask_id,
            false,
            defect_feedback.into(),
            now_ts + 12,
        )
        .expect("reject v1");
    assert_eq!(st_rejected.retries, 1);
    assert_eq!(st_rejected.status, SubtaskStatus::Running);
    assert_eq!(rework_dispatches.len(), 1);
    assert_eq!(rework_dispatches[0].target_node_id, "n_dev");
    assert!(
        rework_dispatches[0]
            .payload
            .input
            .content
            .contains("reproducible panic on empty slice")
    );
    let dev_turn_2 = rework_dispatches[0].payload.turn_id.clone();

    // Downstream MUST still remain locked (Pending)!
    assert_eq!(
        engine
            .get_subtask(&down.subtask_id)
            .expect("down")
            .unwrap()
            .status,
        SubtaskStatus::Pending
    );

    // Finish verifier turn 1 so n_qa is Idle for round 2 re-verification.
    engine
        .handle_turn_done(
            "n_qa",
            TurnDonePayload {
                turn_id: ver_turn_1,
                status_code: 0,
                output: defect_feedback.into(),
                usage: UsageStats::default(),
                phases: vec![],
            },
            now_ts + 13,
        )
        .expect("ver turn 1 done");

    let rep_rej = engine
        .get_subtask_delivery_report(&up.subtask_id, None, now_ts + 13)
        .expect("report rej");
    assert!(!rep_rej.lifecycle.dev_completed.done);
    assert_eq!(
        rep_rej.lifecycle.independent_verified.status,
        VerificationStageStatus::Rejected
    );
    assert_eq!(rep_rej.lifecycle.independent_verified.rejection_count, 1);

    // Stale/rejected Attempt 1 evidence MUST fail validation so it cannot be reused without a new attempt!
    let val_after_rej = engine
        .validate_subtask_delivery_evidence(&up.subtask_id, None, now_ts + 14)
        .expect("validate after reject");
    assert!(!val_after_rej.valid);
    assert!(val_after_rej.failure_reasons.iter().any(|r| matches!(
        r,
        khora_core::EvidenceFailureReason::AttemptAlreadyRejected { attempt_no: 1 }
    )));

    // Attempt 2: Dev fixes defect, uploads v2 artifact & evidence, submits for re-verification.
    let hash_v2 = khora_proto::compute_stable_hash_hex("patch-v2-fixed-empty-slice");
    engine
        .put_ext_doc(
            khora_core::WORLD_ARTIFACTS_EXT_NS,
            "art_patch_v2",
            json!({
                "artifact_id": "art_patch_v2",
                "version": 1,
                "content_hash": hash_v2,
                "content": "patch-v2-fixed-empty-slice",
            }),
            now_ts + 20,
        )
        .expect("art v2");
    engine
        .record_subtask_delivery_evidence(
            &up.subtask_id,
            RecordDeliveryEvidenceRequest {
                turn_id: Some(dev_turn_2.clone()),
                executor_node_id: "n_dev".into(),
                code_baseline: "sha_base_a".into(),
                change_ref: "feat/parser-v2".into(),
                change_digest: "diff_v2".into(),
                summary: "fixed empty slice guard + regression test".into(),
                commands: vec![CommandEvidence {
                    command: "cargo test parser_empty_slice".into(),
                    exit_code: 0,
                    duration_ms: 280,
                    recorded_at: now_ts + 21,
                    output_digest: Some("v2_out".into()),
                }],
                artifacts: vec![ArtifactEvidenceRef {
                    artifact_id: "art_patch_v2".into(),
                    version: 1,
                    content_hash: hash_v2,
                    title: Some("Patch v2".into()),
                }],
                expires_at: Some(now_ts + 3600),
            },
            now_ts + 21,
        )
        .expect("record ev 2");

    let (st_review_2, verify_dispatches_2) = engine
        .complete_subtask(
            "n_dev",
            &up.subtask_id,
            true,
            "fixed empty slice".into(),
            now_ts + 22,
        )
        .expect("complete v2");
    assert_eq!(st_review_2.status, SubtaskStatus::InReview);
    assert_eq!(verify_dispatches_2.len(), 1);
    assert_eq!(verify_dispatches_2[0].target_node_id, "n_qa");

    // Finish dev turn 2 so n_dev becomes Idle and can accept the downstream unlocked task!
    engine
        .handle_turn_done(
            "n_dev",
            TurnDonePayload {
                turn_id: dev_turn_2,
                status_code: 0,
                output: "v2 ready".into(),
                usage: UsageStats::default(),
                phases: vec![],
            },
            now_ts + 23,
        )
        .expect("dev turn 2 done");

    // Independent verifier re-verifies and APPROVES -> downstream MUST automatically unlock & dispatch!
    let (st_done, unlock_dispatches) = engine
        .verify_subtask(
            "n_qa",
            &up.subtask_id,
            true,
            "PASS: empty slice regression verified on v2".into(),
            now_ts + 25,
        )
        .expect("approve v2");
    assert_eq!(st_done.status, SubtaskStatus::Done);
    assert_eq!(unlock_dispatches.len(), 1);
    assert!(
        unlock_dispatches[0]
            .payload
            .input
            .content
            .contains("st_down")
    );
    assert_eq!(
        engine
            .get_subtask(&down.subtask_id)
            .expect("down")
            .unwrap()
            .status,
        SubtaskStatus::Running
    );

    // 4-Stage Separation check: dev_completed=true, independent_verified=Passed, merged=FALSE, released=FALSE!
    let rep_pass = engine
        .get_subtask_delivery_report(&up.subtask_id, None, now_ts + 26)
        .expect("report pass");
    assert!(rep_pass.lifecycle.dev_completed.done);
    assert_eq!(
        rep_pass.lifecycle.independent_verified.status,
        VerificationStageStatus::Passed
    );
    assert_eq!(rep_pass.lifecycle.independent_verified.rounds, 2);
    assert_eq!(rep_pass.lifecycle.independent_verified.rejection_count, 1);
    assert!(!rep_pass.lifecycle.merged.done);
    assert!(!rep_pass.lifecycle.released.done);

    // Release BEFORE merge MUST still be denied (403)!
    let (r_before_merge, _) = http_json(
        &base_url,
        "POST",
        &format!("/v1/subtasks/{}/release", up.subtask_id),
        "tok_admin",
        Some(json!({ "release_tag": "v0.1.0" })),
    )
    .await;
    assert_eq!(r_before_merge, StatusCode::FORBIDDEN);

    // Explicit Stage 3: Merge -> 200 OK, released still false
    let (m_ok, m_body) = http_json(
        &base_url,
        "POST",
        &format!("/v1/subtasks/{}/merge", up.subtask_id),
        "tok_admin",
        Some(json!({
            "target_branch": "main",
            "merge_commit_sha": "deadbeef01234567",
            "note": "merged after independent verification"
        })),
    )
    .await;
    assert_eq!(m_ok, StatusCode::OK);
    assert_eq!(m_body["lifecycle"]["merged"]["done"], json!(true));
    assert_eq!(m_body["lifecycle"]["released"]["done"], json!(false));

    // Explicit Stage 4: Release -> 200 OK, all 4 stages distinctly marked
    let (r_ok, r_body) = http_json(
        &base_url,
        "POST",
        &format!("/v1/subtasks/{}/release", up.subtask_id),
        "tok_admin",
        Some(json!({
            "release_tag": "v0.2.0-rc1",
            "artifact_digest": "sha256:abcdef",
            "note": "staged release candidate"
        })),
    )
    .await;
    assert_eq!(r_ok, StatusCode::OK);
    assert_eq!(r_body["lifecycle"]["dev_completed"]["done"], json!(true));
    assert_eq!(
        r_body["lifecycle"]["independent_verified"]["status"],
        json!("passed")
    );
    assert_eq!(r_body["lifecycle"]["merged"]["done"], json!(true));
    assert_eq!(r_body["lifecycle"]["released"]["done"], json!(true));
    assert_eq!(
        r_body["lifecycle"]["released"]["release_tag"],
        json!("v0.2.0-rc1")
    );
}

#[tokio::test]
async fn p1_2_verifier_offline_and_no_qualified_verifier_never_fallback_to_self() {
    let now_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let engine = HubEngine::new().expect("engine");
    engine
        .set_independent_verify_required(true, now_ts)
        .expect("require independent verify");

    // Case A: Explicit verifier n_qa_offline is registered as Offline.
    engine
        .create_space(make_space("sp_off", vec!["n_dev", "n_qa_offline"]))
        .expect("space off");
    register_online(&engine, "n_dev", "windows", now_ts);
    engine
        .upsert_node_meta(make_node("n_qa_offline", "mac"))
        .expect("upsert offline verifier");

    let g_off = engine
        .create_goal(
            "admin",
            CreateGoalBody {
                goal_id: Some("g_off_ver".into()),
                space_id: "sp_off".into(),
                objective: "Offline verifier must not self-verify".into(),
                acceptance_criteria: None,
                max_retries: Some(1),
            },
            now_ts,
        )
        .expect("goal off");
    let (st_off, _) = engine
        .add_subtask(
            &g_off.goal_id,
            CreateSubtaskBody {
                subtask_id: Some("st_off_ver".into()),
                owner_node_id: Some("n_dev".into()),
                verifier_node_id: Some("n_qa_offline".into()),
                depends_on: vec![],
                required_caps: vec![],
                resource_locks: vec![],
                reasoning_effort: None,
                content: "Wait for offline verifier".into(),
                max_retries: Some(1),
            },
            now_ts,
        )
        .expect("st off");

    let (after_comp, dispatches) = engine
        .complete_subtask("n_dev", &st_off.subtask_id, true, "done".into(), now_ts + 5)
        .expect("complete off");
    assert_eq!(after_comp.status, SubtaskStatus::InReview);
    assert!(dispatches.is_empty());
    assert!(after_comp.active_turn_id.is_none());

    let rep_off = engine
        .get_subtask_delivery_report(&st_off.subtask_id, None, now_ts + 5)
        .expect("rep off");
    assert_eq!(
        rep_off.lifecycle.independent_verified.status,
        VerificationStageStatus::WaitingVerifierOffline
    );
    // Author attempting to self-verify while verifier is offline MUST be denied!
    assert_eq!(
        engine
            .verify_subtask("n_dev", &st_off.subtask_id, true, "self".into(), now_ts + 6)
            .unwrap_err(),
        ErrCode::PermissionDenied
    );
    // Once offline verifier comes online, sweep automatically dispatches verification to it!
    register_online(&engine, "n_qa_offline", "mac", now_ts + 10);
    let sweep = engine.sweep_goal_boards(now_ts + 10).expect("sweep");
    assert_eq!(sweep.dispatches.len(), 1);
    assert_eq!(sweep.dispatches[0].target_node_id, "n_qa_offline");

    // Case B: Solo space with NO other qualified verifier at all (even if verifier_node_id == None or self).
    engine
        .create_space(make_space("sp_solo", vec!["n_solo"]))
        .expect("space solo");
    register_online(&engine, "n_solo", "windows", now_ts + 20);

    let g_solo = engine
        .create_goal(
            "admin",
            CreateGoalBody {
                goal_id: Some("g_solo".into()),
                space_id: "sp_solo".into(),
                objective: "No verifier available".into(),
                acceptance_criteria: None,
                max_retries: Some(1),
            },
            now_ts + 20,
        )
        .expect("goal solo");
    let (st_solo, _) = engine
        .add_subtask(
            &g_solo.goal_id,
            CreateSubtaskBody {
                subtask_id: Some("st_solo".into()),
                owner_node_id: Some("n_solo".into()),
                verifier_node_id: Some("n_solo".into()), // Deliberate self-verifier attempt!
                depends_on: vec![],
                required_caps: vec![],
                resource_locks: vec![],
                reasoning_effort: None,
                content: "Solo work must stay InReview".into(),
                max_retries: Some(1),
            },
            now_ts + 20,
        )
        .expect("st solo");

    let (solo_done, solo_dispatches) = engine
        .complete_subtask(
            "n_solo",
            &st_solo.subtask_id,
            true,
            "done solo".into(),
            now_ts + 25,
        )
        .expect("complete solo");
    assert_eq!(solo_done.status, SubtaskStatus::InReview);
    assert!(solo_done.verifier_node_id.is_none());
    assert!(solo_dispatches.is_empty());

    let rep_solo = engine
        .get_subtask_delivery_report(&st_solo.subtask_id, None, now_ts + 25)
        .expect("rep solo");
    assert_eq!(
        rep_solo.lifecycle.independent_verified.status,
        VerificationStageStatus::WaitingNoQualifiedVerifier
    );
    assert_eq!(
        engine
            .verify_subtask(
                "n_solo",
                &st_solo.subtask_id,
                true,
                "self".into(),
                now_ts + 26
            )
            .unwrap_err(),
        ErrCode::PermissionDenied
    );

    // Once a qualified distinct verifier joins the space, sweep auto-binds and dispatches to it!
    engine
        .create_space(make_space("sp_solo", vec!["n_solo", "n_peer_qa"]))
        .expect("add peer to space");
    register_online(&engine, "n_peer_qa", "mac", now_ts + 30);
    let sweep2 = engine.sweep_goal_boards(now_ts + 30).expect("sweep2");
    assert_eq!(sweep2.dispatches.len(), 1);
    assert_eq!(sweep2.dispatches[0].target_node_id, "n_peer_qa");
}
