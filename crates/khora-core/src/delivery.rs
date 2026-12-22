//! P1-1 Checkpoints & Delivery Evidence + P1-2 Independent Verification & 4-Stage Delivery Lifecycle.
//!
//! All types are transport-agnostic, cross-platform, and persisted via `ext_docs` so Hub restarts
//! preserve multi-step checkpoint resume plans, immutable attempt evidence ledgers, and separated
//! delivery lifecycle states (`dev_completed`, `independent_verified`, `merged`, `released`).

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use khora_proto::{ErrCode, compute_stable_hash_hex};
use serde::{Deserialize, Serialize};

/// Ext-doc namespace for structured multi-step subtask checkpoints (`world.delivery_checkpoints/<subtask_id>`).
pub const WORLD_DELIVERY_CHECKPOINTS_EXT_NS: &str = "world.delivery_checkpoints";

/// Ext-doc namespace for immutable delivery attempt & evidence ledgers (`world.delivery_evidence/<subtask_id>`).
pub const WORLD_DELIVERY_EVIDENCE_EXT_NS: &str = "world.delivery_evidence";

/// Ext-doc namespace for separated 4-stage delivery lifecycle states (`world.delivery_lifecycle/<subtask_id>`).
pub const WORLD_DELIVERY_LIFECYCLE_EXT_NS: &str = "world.delivery_lifecycle";

// ============================================================================
// P1-1: Structured Multi-Step Checkpoints & Verifiable Resume Plan
// ============================================================================

/// Execution status of a single step within a multi-step subtask checkpoint plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointStepStatus {
    #[default]
    Pending,
    InProgress,
    Confirmed,
    Invalidated,
}

/// Definition input when initializing or updating a multi-step checkpoint plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointStepSpec {
    pub step_id: String,
    pub title: String,
    #[serde(default)]
    pub depends_on_steps: Vec<String>,
}

/// Persisted checkpoint record for one step in a multi-step subtask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointStep {
    pub step_id: String,
    pub title: String,
    #[serde(default)]
    pub depends_on_steps: Vec<String>,
    #[serde(default)]
    pub status: CheckpointStepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor_node_id: Option<String>,
    #[serde(default)]
    pub attempt_no: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_digest: Option<String>,
    #[serde(default)]
    pub baseline_ref: String,
    #[serde(default)]
    pub evidence_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}

impl CheckpointStep {
    /// Computes the canonical tamper-evident digest binding step identity, baseline,
    /// command exit code, artifact digest, and output digest.
    #[must_use]
    pub fn compute_evidence_hash(&self) -> String {
        let canonical = format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.step_id,
            self.baseline_ref,
            self.attempt_no,
            self.executor_node_id.as_deref().unwrap_or(""),
            self.command.as_deref().unwrap_or(""),
            self.command_exit_code
                .map_or_else(String::new, |c| c.to_string()),
            self.artifact_id.as_deref().unwrap_or(""),
            self.artifact_digest.as_deref().unwrap_or(""),
            self.output_digest.as_deref().unwrap_or(""),
        );
        compute_stable_hash_hex(&canonical)
    }
}

/// Request payload to confirm completion of a single checkpoint step with verifiable evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmCheckpointStepRequest {
    pub step_id: String,
    pub executor_node_id: String,
    pub attempt_no: u32,
    pub baseline_ref: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}

/// Persisted checkpoint state for a multi-step subtask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtaskCheckpointPlan {
    pub subtask_id: String,
    pub goal_id: String,
    pub code_baseline: String,
    pub steps: Vec<CheckpointStep>,
    pub updated_at: i64,
}

/// Action decided by the resume planner for a single checkpoint step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepResumeAction {
    SkipVerified,
    Execute,
}

/// Per-step decision explaining why a step is skipped or must be executed on resume.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepResumeDecision {
    pub step_id: String,
    pub action: StepResumeAction,
    pub reason: String,
}

/// Deterministic resume plan computed when an interrupted multi-step subtask resumes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointResumePlan {
    pub subtask_id: String,
    pub current_baseline: String,
    pub evaluated_at: i64,
    pub skipped_step_ids: Vec<String>,
    pub remaining_step_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_from_step_id: Option<String>,
    pub decisions: Vec<StepResumeDecision>,
}

impl SubtaskCheckpointPlan {
    /// Computes which steps are confirmed AND still verifiable (thus safely skippable)
    /// vs which steps must be executed or re-run after interruption.
    #[must_use]
    pub fn compute_resume_plan(
        &self,
        current_baseline: &str,
        live_artifact_hashes: &HashMap<String, String>,
        now_ts: i64,
    ) -> CheckpointResumePlan {
        let mut skipped_step_ids = Vec::new();
        let mut remaining_step_ids = Vec::new();
        let mut decisions = Vec::new();
        let mut verified_set: HashSet<String> = HashSet::new();

        for step in &self.steps {
            let reason_if_unskippable: Option<String> = if step.status
                != CheckpointStepStatus::Confirmed
            {
                Some(format!("step_status_{:?}", step.status).to_ascii_lowercase())
            } else if step
                .depends_on_steps
                .iter()
                .any(|dep| !verified_set.contains(dep))
            {
                Some("upstream_step_not_verified".to_string())
            } else if step.baseline_ref.trim().is_empty()
                || (!current_baseline.trim().is_empty()
                    && step.baseline_ref != current_baseline.trim())
            {
                Some(format!(
                    "baseline_mismatch(expected={},recorded={})",
                    current_baseline.trim(),
                    step.baseline_ref
                ))
            } else if step.expires_at.is_some_and(|exp| now_ts > exp) {
                Some("checkpoint_expired".to_string())
            } else if step.command_exit_code.is_some_and(|code| code != 0) {
                Some(format!(
                    "command_nonzero_exit({})",
                    step.command_exit_code.unwrap_or(-1)
                ))
            } else if step.evidence_hash.is_empty()
                || step.evidence_hash != step.compute_evidence_hash()
            {
                Some("evidence_hash_mismatch".to_string())
            } else if let Some(ref art_id) = step.artifact_id {
                match (
                    live_artifact_hashes
                        .get(art_id)
                        .map(String::as_str)
                        .filter(|h| !h.trim().is_empty()),
                    step.artifact_digest
                        .as_deref()
                        .filter(|h| !h.trim().is_empty()),
                ) {
                    (Some(live_hash), Some(recorded_hash)) if live_hash == recorded_hash => None,
                    (None, _) => Some(format!("artifact_missing({art_id})")),
                    (Some(_), None) => Some(format!("artifact_digest_unrecorded({art_id})")),
                    (Some(_), Some(_)) => Some(format!("artifact_digest_drifted({art_id})")),
                }
            } else {
                None
            };

            if let Some(reason) = reason_if_unskippable {
                remaining_step_ids.push(step.step_id.clone());
                decisions.push(StepResumeDecision {
                    step_id: step.step_id.clone(),
                    action: StepResumeAction::Execute,
                    reason,
                });
            } else {
                verified_set.insert(step.step_id.clone());
                skipped_step_ids.push(step.step_id.clone());
                decisions.push(StepResumeDecision {
                    step_id: step.step_id.clone(),
                    action: StepResumeAction::SkipVerified,
                    reason: "confirmed_and_verifiable".to_string(),
                });
            }
        }

        let resume_from_step_id = remaining_step_ids.first().cloned();
        CheckpointResumePlan {
            subtask_id: self.subtask_id.clone(),
            current_baseline: current_baseline.to_string(),
            evaluated_at: now_ts,
            skipped_step_ids,
            remaining_step_ids,
            resume_from_step_id,
            decisions,
        }
    }
}

// ============================================================================
// P1-1: Immutable Attempt & Delivery Evidence Traceability Ledger
// ============================================================================

/// Recorded command execution proof attached to a delivery attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandEvidence {
    pub command: String,
    pub exit_code: i32,
    #[serde(default)]
    pub duration_ms: u64,
    pub recorded_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_digest: Option<String>,
}

/// Reference to a shared Hub artifact whose version and digest are verified at acceptance time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactEvidenceRef {
    pub artifact_id: String,
    pub version: u32,
    pub content_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Independent verifier verdict recorded against a specific delivery attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationVerdict {
    Approved,
    ApprovedWithFollowups,
    Rejected,
}

/// Machine-readable reason why delivery evidence failed validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum EvidenceFailureReason {
    MissingEvidence,
    MissingBaseline,
    StaleBaseline {
        expected: String,
        actual: String,
    },
    ExpiredEvidence {
        expires_at: i64,
        now_ts: i64,
    },
    MissingChangeDigest,
    MissingCommandEvidence,
    FailedCommandExitCode {
        command: String,
        exit_code: i32,
    },
    ArtifactMissing {
        artifact_id: String,
    },
    ArtifactDigestMismatch {
        artifact_id: String,
        expected_hash: String,
        actual_hash: String,
    },
    AttemptAlreadyRejected {
        attempt_no: u32,
    },
}

/// Validation outcome ensuring expired, missing, or drifted evidence never passes as valid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceValidationResult {
    pub valid: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_no: Option<u32>,
    #[serde(default)]
    pub failure_reasons: Vec<EvidenceFailureReason>,
    pub checked_at: i64,
}

/// Verification record linked to a delivery attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptVerificationRecord {
    pub verifier_node_id: String,
    pub verdict: VerificationVerdict,
    pub feedback: String,
    #[serde(default)]
    pub followups: Vec<String>,
    pub verified_at: i64,
    pub evidence_validation: EvidenceValidationResult,
}

/// Complete traceable record for a single execution attempt of a subtask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryAttemptRecord {
    pub attempt_no: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub executor_node_id: String,
    pub code_baseline: String,
    pub change_ref: String,
    pub change_digest: String,
    pub summary: String,
    #[serde(default)]
    pub commands: Vec<CommandEvidence>,
    #[serde(default)]
    pub artifacts: Vec<ArtifactEvidenceRef>,
    pub recorded_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<AttemptVerificationRecord>,
}

/// Input payload to record traceable delivery evidence for an attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordDeliveryEvidenceRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub executor_node_id: String,
    pub code_baseline: String,
    pub change_ref: String,
    pub change_digest: String,
    pub summary: String,
    #[serde(default)]
    pub commands: Vec<CommandEvidence>,
    #[serde(default)]
    pub artifacts: Vec<ArtifactEvidenceRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}

/// Persisted delivery evidence ledger for a subtask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtaskDeliveryLedger {
    pub subtask_id: String,
    pub goal_id: String,
    #[serde(default)]
    pub require_evidence: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_baseline: Option<String>,
    #[serde(default)]
    pub attempts: Vec<DeliveryAttemptRecord>,
    pub updated_at: i64,
}

impl SubtaskDeliveryLedger {
    /// Validates the latest recorded delivery attempt against freshness, baseline, command
    /// exit codes, and live Hub artifact digests.
    #[must_use]
    pub fn validate_latest_evidence(
        &self,
        required_baseline: Option<&str>,
        live_artifacts: &HashMap<String, (u32, String)>,
        now_ts: i64,
    ) -> EvidenceValidationResult {
        let Some(latest) = self.attempts.last() else {
            return EvidenceValidationResult {
                valid: false,
                attempt_no: None,
                failure_reasons: vec![EvidenceFailureReason::MissingEvidence],
                checked_at: now_ts,
            };
        };

        let mut reasons = Vec::new();
        if latest
            .verification
            .as_ref()
            .is_some_and(|v| v.verdict == VerificationVerdict::Rejected)
        {
            reasons.push(EvidenceFailureReason::AttemptAlreadyRejected {
                attempt_no: latest.attempt_no,
            });
        }
        let baseline = latest.code_baseline.trim();
        if baseline.is_empty() {
            reasons.push(EvidenceFailureReason::MissingBaseline);
        } else if let Some(expected) = required_baseline
            .or(self.expected_baseline.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && baseline != expected
        {
            reasons.push(EvidenceFailureReason::StaleBaseline {
                expected: expected.to_string(),
                actual: baseline.to_string(),
            });
        }

        if let Some(exp) = latest.expires_at
            && now_ts > exp
        {
            reasons.push(EvidenceFailureReason::ExpiredEvidence {
                expires_at: exp,
                now_ts,
            });
        }

        if latest.change_digest.trim().is_empty() {
            reasons.push(EvidenceFailureReason::MissingChangeDigest);
        }

        if latest.commands.is_empty() {
            reasons.push(EvidenceFailureReason::MissingCommandEvidence);
        } else {
            for cmd in &latest.commands {
                if cmd.exit_code != 0 {
                    reasons.push(EvidenceFailureReason::FailedCommandExitCode {
                        command: cmd.command.clone(),
                        exit_code: cmd.exit_code,
                    });
                }
            }
        }

        for art in &latest.artifacts {
            let expected_hash = art.content_hash.trim();
            match live_artifacts.get(&art.artifact_id) {
                None => reasons.push(EvidenceFailureReason::ArtifactMissing {
                    artifact_id: art.artifact_id.clone(),
                }),
                Some((_, live_hash))
                    if expected_hash.is_empty()
                        || live_hash.trim().is_empty()
                        || live_hash.trim() != expected_hash =>
                {
                    reasons.push(EvidenceFailureReason::ArtifactDigestMismatch {
                        artifact_id: art.artifact_id.clone(),
                        expected_hash: expected_hash.to_string(),
                        actual_hash: live_hash.clone(),
                    });
                }
                Some(_) => {}
            }
        }

        EvidenceValidationResult {
            valid: reasons.is_empty(),
            attempt_no: Some(latest.attempt_no),
            failure_reasons: reasons,
            checked_at: now_ts,
        }
    }
}

// ============================================================================
// P1-2: 4-Stage Delivery Lifecycle (Dev / Independent Verify / Merge / Release)
// ============================================================================

/// Independent verification stage status, keeping offline / missing-verifier waits distinct
/// from rejection and final pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VerificationStageStatus {
    #[default]
    NotStarted,
    PendingVerifier,
    WaitingVerifierOffline,
    WaitingNoQualifiedVerifier,
    Rejected,
    Passed,
}

/// Stage 1: Development completion marker (distinct from verification, merge, and release).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevCompletionStage {
    pub done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_no: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_baseline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// Stage 2: Independent cross-verification marker (never self-verified by author).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndependentVerificationStage {
    #[serde(default)]
    pub status: VerificationStageStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verifier_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    #[serde(default)]
    pub rounds: u32,
    #[serde(default)]
    pub rejection_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_valid: Option<bool>,
}

/// Stage 3: Merge marker (requires independent verification passed).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeStage {
    pub done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_commit_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Stage 4: Release marker (requires independent verification passed AND merged).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseStage {
    pub done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Separated 4-stage delivery status for a subtask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryLifecycleState {
    pub subtask_id: String,
    pub goal_id: String,
    #[serde(default)]
    pub dev_completed: DevCompletionStage,
    #[serde(default)]
    pub independent_verified: IndependentVerificationStage,
    #[serde(default)]
    pub merged: MergeStage,
    #[serde(default)]
    pub released: ReleaseStage,
    pub updated_at: i64,
}

impl DeliveryLifecycleState {
    #[must_use]
    pub fn new(subtask_id: String, goal_id: String, now_ts: i64) -> Self {
        Self {
            subtask_id,
            goal_id,
            dev_completed: DevCompletionStage::default(),
            independent_verified: IndependentVerificationStage::default(),
            merged: MergeStage::default(),
            released: ReleaseStage::default(),
            updated_at: now_ts,
        }
    }
}

/// Combined P1-1 / P1-2 snapshot returned by delivery traceability queries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtaskDeliveryReport {
    pub subtask_id: String,
    pub goal_id: String,
    pub lifecycle: DeliveryLifecycleState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoints: Option<SubtaskCheckpointPlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_plan: Option<CheckpointResumePlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ledger: Option<SubtaskDeliveryLedger>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_evidence_validation: Option<EvidenceValidationResult>,
}

// ============================================================================
// Thread-Safe In-Memory Manager (Synced with SQLite `ext_docs` by HubEngine)
// ============================================================================

#[derive(Debug, Default)]
pub struct DeliveryTracker {
    checkpoints: Mutex<HashMap<String, SubtaskCheckpointPlan>>,
    ledgers: Mutex<HashMap<String, SubtaskDeliveryLedger>>,
    lifecycles: Mutex<HashMap<String, DeliveryLifecycleState>>,
}

impl DeliveryTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn hydrate(
        &self,
        checkpoints: Vec<SubtaskCheckpointPlan>,
        ledgers: Vec<SubtaskDeliveryLedger>,
        lifecycles: Vec<DeliveryLifecycleState>,
    ) {
        if let Ok(mut g) = self.checkpoints.lock() {
            g.clear();
            for item in checkpoints {
                g.insert(item.subtask_id.clone(), item);
            }
        }
        if let Ok(mut g) = self.ledgers.lock() {
            g.clear();
            for item in ledgers {
                g.insert(item.subtask_id.clone(), item);
            }
        }
        if let Ok(mut g) = self.lifecycles.lock() {
            g.clear();
            for item in lifecycles {
                g.insert(item.subtask_id.clone(), item);
            }
        }
    }

    /// Initializes or updates a subtask's multi-step checkpoint plan.
    /// Existing confirmed steps whose `step_id` still exists are preserved so re-planning
    /// does not wipe already verified checkpoints.
    pub fn upsert_checkpoint_plan(
        &self,
        subtask_id: &str,
        goal_id: &str,
        code_baseline: &str,
        specs: Vec<CheckpointStepSpec>,
        now_ts: i64,
    ) -> Result<SubtaskCheckpointPlan, ErrCode> {
        if subtask_id.trim().is_empty() || specs.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let mut g = self
            .checkpoints
            .lock()
            .map_err(|_| ErrCode::InternalError)?;
        let existing_by_id: HashMap<String, CheckpointStep> = g
            .get(subtask_id)
            .map(|plan| {
                plan.steps
                    .iter()
                    .map(|s| (s.step_id.clone(), s.clone()))
                    .collect()
            })
            .unwrap_or_default();

        let mut seen = HashSet::new();
        let mut steps = Vec::with_capacity(specs.len());
        for spec in specs {
            let sid = spec.step_id.trim().to_string();
            let title = spec.title.trim().to_string();
            if sid.is_empty() || title.is_empty() || !seen.insert(sid.clone()) {
                return Err(ErrCode::InvalidPayload);
            }
            if let Some(mut prev) = existing_by_id.get(&sid).cloned() {
                prev.title = title;
                prev.depends_on_steps = spec.depends_on_steps;
                steps.push(prev);
            } else {
                steps.push(CheckpointStep {
                    step_id: sid,
                    title,
                    depends_on_steps: spec.depends_on_steps,
                    status: CheckpointStepStatus::Pending,
                    executor_node_id: None,
                    attempt_no: 0,
                    command: None,
                    command_exit_code: None,
                    artifact_id: None,
                    artifact_digest: None,
                    output_digest: None,
                    baseline_ref: code_baseline.trim().to_string(),
                    evidence_hash: String::new(),
                    confirmed_at: None,
                    expires_at: None,
                });
            }
        }

        let plan = SubtaskCheckpointPlan {
            subtask_id: subtask_id.to_string(),
            goal_id: goal_id.to_string(),
            code_baseline: code_baseline.trim().to_string(),
            steps,
            updated_at: now_ts,
        };
        g.insert(subtask_id.to_string(), plan.clone());
        Ok(plan)
    }

    /// Confirms one step in an existing checkpoint plan and seals its `evidence_hash`.
    pub fn confirm_checkpoint_step(
        &self,
        subtask_id: &str,
        req: ConfirmCheckpointStepRequest,
        now_ts: i64,
    ) -> Result<SubtaskCheckpointPlan, ErrCode> {
        let mut g = self
            .checkpoints
            .lock()
            .map_err(|_| ErrCode::InternalError)?;
        let plan = g.get_mut(subtask_id).ok_or(ErrCode::InvalidPayload)?;
        let step = plan
            .steps
            .iter_mut()
            .find(|s| s.step_id == req.step_id)
            .ok_or(ErrCode::InvalidPayload)?;
        step.executor_node_id = Some(req.executor_node_id);
        step.attempt_no = req.attempt_no.max(1);
        step.baseline_ref = req.baseline_ref.trim().to_string();
        step.command = req.command;
        step.command_exit_code = req.command_exit_code;
        step.artifact_id = req.artifact_id;
        step.artifact_digest = req.artifact_digest;
        step.output_digest = req.output_digest;
        step.expires_at = req.expires_at;
        if step.command_exit_code.is_some_and(|c| c != 0) {
            step.status = CheckpointStepStatus::Invalidated;
            step.confirmed_at = None;
        } else {
            step.status = CheckpointStepStatus::Confirmed;
            step.confirmed_at = Some(now_ts);
        }
        step.evidence_hash = step.compute_evidence_hash();
        plan.updated_at = now_ts;
        Ok(plan.clone())
    }

    #[must_use]
    pub fn get_checkpoint_plan(&self, subtask_id: &str) -> Option<SubtaskCheckpointPlan> {
        self.checkpoints
            .lock()
            .ok()
            .and_then(|g| g.get(subtask_id).cloned())
    }

    /// Configures whether delivery evidence validation is mandatory before acceptance
    /// and optionally pins the expected `code_baseline`.
    pub fn configure_evidence_policy(
        &self,
        subtask_id: &str,
        goal_id: &str,
        require_evidence: bool,
        expected_baseline: Option<String>,
        now_ts: i64,
    ) -> Result<SubtaskDeliveryLedger, ErrCode> {
        let mut g = self.ledgers.lock().map_err(|_| ErrCode::InternalError)?;
        let ledger = g
            .entry(subtask_id.to_string())
            .or_insert_with(|| SubtaskDeliveryLedger {
                subtask_id: subtask_id.to_string(),
                goal_id: goal_id.to_string(),
                require_evidence,
                expected_baseline: None,
                attempts: Vec::new(),
                updated_at: now_ts,
            });
        ledger.require_evidence = require_evidence;
        if let Some(base) = expected_baseline {
            let trimmed = base.trim();
            ledger.expected_baseline = (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
        ledger.updated_at = now_ts;
        Ok(ledger.clone())
    }

    /// Appends an immutable attempt evidence record to the subtask's delivery ledger.
    pub fn record_attempt_evidence(
        &self,
        subtask_id: &str,
        goal_id: &str,
        req: RecordDeliveryEvidenceRequest,
        now_ts: i64,
    ) -> Result<(DeliveryAttemptRecord, SubtaskDeliveryLedger), ErrCode> {
        let mut g = self.ledgers.lock().map_err(|_| ErrCode::InternalError)?;
        let ledger = g
            .entry(subtask_id.to_string())
            .or_insert_with(|| SubtaskDeliveryLedger {
                subtask_id: subtask_id.to_string(),
                goal_id: goal_id.to_string(),
                require_evidence: true,
                expected_baseline: None,
                attempts: Vec::new(),
                updated_at: now_ts,
            });
        ledger.require_evidence = true;
        let attempt_no = u32::try_from(ledger.attempts.len() + 1).unwrap_or(u32::MAX);
        let record = DeliveryAttemptRecord {
            attempt_no,
            turn_id: req.turn_id,
            executor_node_id: req.executor_node_id,
            code_baseline: req.code_baseline.trim().to_string(),
            change_ref: req.change_ref.trim().to_string(),
            change_digest: req.change_digest.trim().to_string(),
            summary: req.summary,
            commands: req.commands,
            artifacts: req.artifacts,
            recorded_at: now_ts,
            expires_at: req.expires_at,
            verification: None,
        };
        ledger.attempts.push(record.clone());
        ledger.updated_at = now_ts;
        Ok((record, ledger.clone()))
    }

    /// Attaches an independent verifier's verdict to the latest attempt in the ledger.
    pub fn attach_attempt_verification(
        &self,
        subtask_id: &str,
        record: AttemptVerificationRecord,
        now_ts: i64,
    ) -> Result<Option<SubtaskDeliveryLedger>, ErrCode> {
        let mut g = self.ledgers.lock().map_err(|_| ErrCode::InternalError)?;
        let Some(ledger) = g.get_mut(subtask_id) else {
            return Ok(None);
        };
        if let Some(latest) = ledger.attempts.last_mut()
            && latest.verification.is_none()
        {
            latest.verification = Some(record);
            ledger.updated_at = now_ts;
        }
        Ok(Some(ledger.clone()))
    }

    #[must_use]
    pub fn get_delivery_ledger(&self, subtask_id: &str) -> Option<SubtaskDeliveryLedger> {
        self.ledgers
            .lock()
            .ok()
            .and_then(|g| g.get(subtask_id).cloned())
    }

    #[must_use]
    pub fn get_lifecycle(&self, subtask_id: &str) -> Option<DeliveryLifecycleState> {
        self.lifecycles
            .lock()
            .ok()
            .and_then(|g| g.get(subtask_id).cloned())
    }

    pub fn update_lifecycle<F>(
        &self,
        subtask_id: &str,
        goal_id: &str,
        now_ts: i64,
        f: F,
    ) -> Result<DeliveryLifecycleState, ErrCode>
    where
        F: FnOnce(&mut DeliveryLifecycleState),
    {
        let mut g = self.lifecycles.lock().map_err(|_| ErrCode::InternalError)?;
        let entry = g.entry(subtask_id.to_string()).or_insert_with(|| {
            DeliveryLifecycleState::new(subtask_id.to_string(), goal_id.to_string(), now_ts)
        });
        f(entry);
        entry.updated_at = now_ts;
        Ok(entry.clone())
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_resume_skips_verified_and_reruns_stale_or_drifted() {
        let tracker = DeliveryTracker::new();
        let specs = vec![
            CheckpointStepSpec {
                step_id: "s1_build".into(),
                title: "Build crate".into(),
                depends_on_steps: vec![],
            },
            CheckpointStepSpec {
                step_id: "s2_test".into(),
                title: "Run unit tests".into(),
                depends_on_steps: vec!["s1_build".into()],
            },
            CheckpointStepSpec {
                step_id: "s3_package".into(),
                title: "Package report".into(),
                depends_on_steps: vec!["s2_test".into()],
            },
        ];
        tracker
            .upsert_checkpoint_plan("st_1", "g_1", "sha_base_1", specs, 1000)
            .expect("init plan");
        tracker
            .confirm_checkpoint_step(
                "st_1",
                ConfirmCheckpointStepRequest {
                    step_id: "s1_build".into(),
                    executor_node_id: "n_worker".into(),
                    attempt_no: 1,
                    baseline_ref: "sha_base_1".into(),
                    command: Some("cargo build".into()),
                    command_exit_code: Some(0),
                    artifact_id: Some("art_build".into()),
                    artifact_digest: Some("hash_a".into()),
                    output_digest: Some("out_1".into()),
                    expires_at: Some(2000),
                },
                1010,
            )
            .expect("confirm s1");

        let mut live = HashMap::new();
        live.insert("art_build".to_string(), "hash_a".to_string());

        let plan = tracker.get_checkpoint_plan("st_1").expect("plan");
        // Fresh resume: s1 skipped, s2 and s3 remain
        let resume = plan.compute_resume_plan("sha_base_1", &live, 1500);
        assert_eq!(resume.skipped_step_ids, vec!["s1_build"]);
        assert_eq!(resume.remaining_step_ids, vec!["s2_test", "s3_package"]);
        assert_eq!(resume.resume_from_step_id.as_deref(), Some("s2_test"));

        // Expired resume: s1 can no longer be skipped
        let expired = plan.compute_resume_plan("sha_base_1", &live, 2001);
        assert!(expired.skipped_step_ids.is_empty());
        assert_eq!(
            expired.remaining_step_ids,
            vec!["s1_build", "s2_test", "s3_package"]
        );

        // Drifted artifact digest: s1 invalidated
        live.insert("art_build".to_string(), "hash_drifted".to_string());
        let drifted = plan.compute_resume_plan("sha_base_1", &live, 1500);
        assert!(drifted.skipped_step_ids.is_empty());
        assert!(
            drifted.decisions[0]
                .reason
                .contains("artifact_digest_drifted")
        );
    }

    #[test]
    fn evidence_validation_blocks_missing_expired_stale_and_failed_commands() {
        let tracker = DeliveryTracker::new();
        tracker
            .configure_evidence_policy("st_e", "g_1", true, Some("sha_v2".into()), 1000)
            .expect("policy");

        let empty_live = HashMap::new();
        let ledger0 = tracker.get_delivery_ledger("st_e").expect("ledger");
        let res0 = ledger0.validate_latest_evidence(None, &empty_live, 1005);
        assert!(!res0.valid);
        assert!(
            res0.failure_reasons
                .contains(&EvidenceFailureReason::MissingEvidence)
        );

        // Record stale baseline + failing exit code + expired
        tracker
            .record_attempt_evidence(
                "st_e",
                "g_1",
                RecordDeliveryEvidenceRequest {
                    turn_id: Some("t_1".into()),
                    executor_node_id: "n_a".into(),
                    code_baseline: "sha_v1".into(),
                    change_ref: "feat/demo".into(),
                    change_digest: "diff_hash_1".into(),
                    summary: "attempt 1".into(),
                    commands: vec![CommandEvidence {
                        command: "cargo test".into(),
                        exit_code: 101,
                        duration_ms: 500,
                        recorded_at: 1010,
                        output_digest: None,
                    }],
                    artifacts: vec![ArtifactEvidenceRef {
                        artifact_id: "art_1".into(),
                        version: 1,
                        content_hash: "h_1".into(),
                        title: None,
                    }],
                    expires_at: Some(1050),
                },
                1010,
            )
            .expect("record bad");

        let ledger1 = tracker.get_delivery_ledger("st_e").expect("ledger");
        let res1 = ledger1.validate_latest_evidence(None, &empty_live, 1100);
        assert!(!res1.valid);
        assert!(res1.failure_reasons.len() >= 4);

        // Record valid attempt 2
        let mut live = HashMap::new();
        live.insert("art_1".to_string(), (2, "h_2".to_string()));
        tracker
            .record_attempt_evidence(
                "st_e",
                "g_1",
                RecordDeliveryEvidenceRequest {
                    turn_id: Some("t_2".into()),
                    executor_node_id: "n_a".into(),
                    code_baseline: "sha_v2".into(),
                    change_ref: "feat/demo".into(),
                    change_digest: "diff_hash_2".into(),
                    summary: "attempt 2".into(),
                    commands: vec![CommandEvidence {
                        command: "cargo test".into(),
                        exit_code: 0,
                        duration_ms: 420,
                        recorded_at: 1120,
                        output_digest: Some("ok_digest".into()),
                    }],
                    artifacts: vec![ArtifactEvidenceRef {
                        artifact_id: "art_1".into(),
                        version: 2,
                        content_hash: "h_2".into(),
                        title: Some("Report".into()),
                    }],
                    expires_at: Some(2000),
                },
                1120,
            )
            .expect("record good");

        let ledger2 = tracker.get_delivery_ledger("st_e").expect("ledger");
        let res2 = ledger2.validate_latest_evidence(None, &live, 1200);
        assert!(res2.valid);
        assert_eq!(res2.attempt_no, Some(2));
    }
}
