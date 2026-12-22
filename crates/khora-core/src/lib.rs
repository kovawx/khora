//! Headless Khora world kernel: lifecycle state machine, permission gates, budget guards,
//! node registry, space manager, and real-time event bus.

pub mod delivery;
pub mod event_bus;
pub mod execution;
pub mod flow_router;
pub mod hub;
pub mod node_registry;
pub mod reliability;
pub mod scheduling;
pub mod security_boundary;
pub mod space_manager;
pub mod supervisor;
pub mod tools;

pub use delivery::{
    ArtifactEvidenceRef, AttemptVerificationRecord, CheckpointResumePlan, CheckpointStep,
    CheckpointStepSpec, CheckpointStepStatus, CommandEvidence, ConfirmCheckpointStepRequest,
    DeliveryAttemptRecord, DeliveryLifecycleState, DeliveryTracker, DevCompletionStage,
    EvidenceAttemptBinding, EvidenceFailureReason, EvidenceValidationResult,
    IndependentVerificationStage, MergeStage, RecordDeliveryEvidenceRequest, ReleaseStage,
    StepResumeAction, StepResumeDecision, SubtaskCheckpointPlan, SubtaskDeliveryLedger,
    SubtaskDeliveryReport, VerificationStageStatus, VerificationVerdict,
    WORLD_DELIVERY_CHECKPOINTS_EXT_NS, WORLD_DELIVERY_EVIDENCE_EXT_NS,
    WORLD_DELIVERY_LIFECYCLE_EXT_NS,
};

pub use event_bus::{DEFAULT_EVENT_BUS_CAPACITY, EventBus, HubEvent};
pub use execution::{
    ExecutionActivityKind, ExecutionDecisionBasis, ExecutionRuleCode, ExecutionStallAlert,
    ExecutionTelemetry, ExecutionTracker, ExecutionTrackerSnapshot, NodeExecutionView,
    PROTOCOL_CAP_TARGETED_TURN_RECOVERY, PendingTurnRecovery, PersistedNodeRecoveryAttempt,
    PersistedTurnRecoveryCounter, RECOVERY_AUDIT_EXT_KEY, RELIABILITY_EXT_NS,
    RecoveryActionOutcome, RecoveryConfirmationCode, StallPolicyConfig, TurnExecutionView,
    TurnOutcome, TurnOutcomeRecord, TurnRecoveryAuditRecord, TurnRecoveryConfirmation,
    TurnRecoveryResult, classify_command_label,
};
pub use flow_router::FlowRouter;
pub use hub::{
    ApprovalResolutionOutcome, DEFAULT_HEARTBEAT_INTERVAL_SEC, DEFAULT_HISTORY_TOKEN_BUDGET,
    DEFAULT_MAX_HISTORY_TURNS, DEFAULT_RECALL_TOKEN_BUDGET, DISTILLED_KNOWLEDGE_TAG,
    DailyCostGuardrailAlert, DispatchInstruction, GoalBudgetState, GoalFollowupItem,
    GoalSweepOutcome, GuestSandboxPolicy, HeartbeatSweepOutcome, HubEngine, OffboardOutcome,
    PatchSubtaskRequest, SKILL_CARD_TAG, SYSTEM_DECISION_ENGINE_ACTOR_ID, ScheduleSweepOutcome,
    StalledTurnAlert, StopLossOutcome, ToolExecOutcome, ToolExecWithDispatches,
    WORLD_ACCESS_EXT_NS, WORLD_ARTIFACTS_EXT_NS, WORLD_FOLLOWUPS_EXT_NS, WORLD_GOAL_BUDGETS_EXT_NS,
    WORLD_GUARDRAILS_EXT_NS, WORLD_IDENTITIES_EXT_NS, WORLD_MANIFEST_EXT_NS, WORLD_OBJECTS_EXT_NS,
    WORLD_PLACEMENT_EXT_NS, WORLD_RETENTION_EXT_NS, WORLD_RULE_ACTOR_ID, WORLD_SKILLS_EXT_NS,
    WORLD_STIMULUS_ACTOR_ID, WORLD_SUBTASK_PROGRESS_EXT_NS, WORLD_TOOL_ARTIFACT_GET,
    WORLD_TOOL_ARTIFACT_LIST, WORLD_TOOL_ARTIFACT_PUT, WORLD_TOOL_CONVENE_MEETING,
    WORLD_TOOL_DISMISS_MEETING, WORLD_TOOL_EVOLVE_SELF, WORLD_TOOL_EXPRESS_ACTION,
    WORLD_TOOL_GOAL_ADD_SUBTASK, WORLD_TOOL_GOAL_CREATE, WORLD_TOOL_GOAL_STATUS,
    WORLD_TOOL_HANDOFF, WORLD_TOOL_INNER_THOUGHT, WORLD_TOOL_MEM_SEARCH, WORLD_TOOL_MEM_WRITE,
    WORLD_TOOL_MOVE_SPACE, WORLD_TOOL_NOTIFY_HUMAN, WORLD_TOOL_SCHEDULE_CANCEL,
    WORLD_TOOL_SCHEDULE_LIST, WORLD_TOOL_SCHEDULE_TASK, WORLD_TOOL_SCHEDULE_UPDATE,
    WORLD_TOOL_SKILL_PUBLISH, WORLD_TOOL_SKILL_SEARCH, WORLD_TOOL_SPACE_POST, WORLD_TOOL_SPEAK,
    WORLD_TOOL_STEP_ASIDE, WORLD_TOOL_SUBTASK_CLAIM, WORLD_TOOL_SUBTASK_COMPLETE,
    WORLD_TOOL_SUBTASK_PROGRESS, WORLD_TOOL_SUBTASK_VERIFY, WORLD_TOOL_UPDATE_RELATION,
    WORLD_TOOL_WORLD_INTERACT, WORLD_TOOL_WORLD_OBSERVE, WORLD_WEBHOOKS_EXT_NS,
    default_guest_allowed_tools, is_system_service_actor,
};
pub use khora_memory::{
    DecayConfig, NamespaceStorageStat, RuleConsolidator, SleepConsolidator, StoragePruneReport,
    StorageRetentionPolicy, StorageStats,
};
pub use node_registry::{
    HeartbeatOutcome, NodeRecord, NodeRegistry, PendingTurn, RegisterOutcome, SuspendedTurn,
    TransitionOutcome,
};
pub use reliability::{
    DISPATCH_KEYS_EXT_KEY, DispatchDeliveryStatus, DispatchKeyRecord, IN_FLIGHT_TURNS_EXT_KEY,
    IdempotentDispatchOutcome, NodeReconcileReport, NodeReconcileRequest, PersistedInFlightTurn,
    ReliabilityLedger, RetrySafety, SIDE_EFFECTS_EXT_NS, SIDE_EFFECTS_LEDGER_KEY,
    SideEffectDispositionCode, SideEffectHumanResolution, SideEffectRecord,
    SideEffectReserveOutcome, SideEffectReserveRequest, SideEffectStatus, TURN_RECEIPTS_EXT_KEY,
    TURN_SEQ_EXT_KEY, TurnReceipt, compute_client_input_digest, parse_persisted_dispatch_keys,
    parse_turn_seq_from_id,
};
pub use scheduling::{
    BilledTurnRecord, CostReconciliationCheck, GoalSchedulingCostReport, NodeSchedulingCostSummary,
    PricingStatus, SCHEDULING_COST_LEDGER_KEY, SchedulingCostSnapshot, SchedulingCostTracker,
    SchedulingDecision, SchedulingDeferReason, SchedulingOutcomeKind, TaskSchedulingCostSummary,
    TurnCostEstimate, WORLD_SCHEDULING_COST_EXT_NS, classify_pricing_tier,
    compute_uncached_input_tokens, evaluate_turn_cost, is_pricing_known,
};
pub use security_boundary::{
    AuditActorRoleCode, ModelBoundaryVerdict, SECURITY_AUDIT_EXT_KEY, SECURITY_AUDIT_EXT_NS,
    SECURITY_BOUNDARY_EXT_NS, SecurityAuditEntry, SecurityBoundaryManager, SecurityBoundaryPolicy,
    SecurityDecisionCode, SecurityExecResultCode, ToolAuthorizationLevel, check_explicit_deny,
    redact_inline_secrets, sanitize_audit_value,
};
pub use space_manager::{SpaceDispatchContext, SpaceManager, SpaceUsage};
pub use supervisor::{
    DeterministicSupervisor, EngineSupervisor, HandoffObservation, SupervisorDecision,
};
pub use tools::{ApprovalGate, PendingApproval, ToolCatalog};

use khora_proto::{ErrCode, LifecycleState, MetricOp, NodeContract, NodeMeta};

/// Pure deterministic tool permission evaluation result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolGateDecision {
    Allow,
    RequireApproval,
    Deny,
}

/// Validates whether a node lifecycle transition is legal under Khora invariants.
#[must_use]
pub fn can_transition(from: LifecycleState, to: LifecycleState) -> bool {
    if from == to {
        return true;
    }
    match from {
        LifecycleState::Unregistered => matches!(
            to,
            LifecycleState::Offline | LifecycleState::Idle | LifecycleState::Offboarded
        ),
        LifecycleState::Offline => matches!(to, LifecycleState::Idle | LifecycleState::Offboarded),
        LifecycleState::Idle => matches!(
            to,
            LifecycleState::Busy
                | LifecycleState::Blocked
                | LifecycleState::Sleeping
                | LifecycleState::Offline
                | LifecycleState::Offboarded
        ),
        LifecycleState::Busy => matches!(
            to,
            LifecycleState::Idle
                | LifecycleState::Blocked
                | LifecycleState::Offline
                | LifecycleState::Offboarded
        ),
        LifecycleState::Blocked => matches!(
            to,
            LifecycleState::Busy
                | LifecycleState::Idle
                | LifecycleState::Offline
                | LifecycleState::Offboarded
        ),
        LifecycleState::Sleeping => matches!(
            to,
            LifecycleState::Idle | LifecycleState::Offline | LifecycleState::Offboarded
        ),
        LifecycleState::Offboarded => false,
    }
}

/// Deterministic hard permission gate (never relies on LLM prompt compliance).
#[must_use]
pub fn evaluate_tool_gate(contract: &NodeContract, tool_id: &str) -> ToolGateDecision {
    if contract
        .approval_required_tools
        .iter()
        .any(|t| t == tool_id)
    {
        return ToolGateDecision::RequireApproval;
    }
    if contract.allowed_tools.iter().any(|t| t == tool_id) {
        return ToolGateDecision::Allow;
    }
    ToolGateDecision::Deny
}

/// Evaluates threshold-triggered ephemeral hints with 0 cost when within normal bounds.
#[must_use]
pub fn collect_triggered_hints(meta: &NodeMeta) -> Vec<String> {
    if !meta
        .feature_flags
        .contains(khora_proto::FeatureFlags::METRIC_INJECTION)
    {
        return Vec::new();
    }

    let mut hints = Vec::new();
    for rule in &meta.metric_rules {
        if let Some(&val) = meta.metrics.get(&rule.metric_id) {
            let triggered = match rule.op {
                MetricOp::Lt => val < rule.threshold,
                MetricOp::Lte => val <= rule.threshold,
                MetricOp::Gt => val > rule.threshold,
                MetricOp::Gte => val >= rule.threshold,
            };
            if triggered {
                hints.push(rule.ephemeral_hint.clone());
            }
        }
    }
    hints
}

/// Enforces hard token and turn caps before dispatching a turn.
pub fn check_dispatch_guard(
    state: LifecycleState,
    current_turns: u32,
    max_turns: u32,
    spent_tokens: u64,
    token_budget_cap: u64,
) -> Result<(), ErrCode> {
    if state == LifecycleState::Offboarded {
        return Err(ErrCode::NodeNotFound);
    }
    if !matches!(state, LifecycleState::Idle | LifecycleState::Busy) {
        return Err(ErrCode::NodeUnavailable);
    }
    if max_turns > 0 && current_turns >= max_turns {
        return Err(ErrCode::MaxTurnsExceeded);
    }
    if token_budget_cap > 0 && spent_tokens >= token_budget_cap {
        return Err(ErrCode::TokenBudgetExceeded);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offboarded_is_terminal_state() {
        assert!(!can_transition(
            LifecycleState::Offboarded,
            LifecycleState::Idle
        ));
        assert!(can_transition(
            LifecycleState::Idle,
            LifecycleState::Offboarded
        ));
        assert!(can_transition(
            LifecycleState::Busy,
            LifecycleState::Blocked
        ));
    }

    #[test]
    fn hard_permission_gate_enforces_approval_and_deny() {
        let contract = NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 24_000,
            protocol_caps: 7,
            allowed_tools: vec!["fs.read".to_string()],
            approval_required_tools: vec!["net.send".to_string()],
            idle_sleep_sec: 900,
            token_budget_daily: 200_000,
        };

        assert_eq!(
            evaluate_tool_gate(&contract, "fs.read"),
            ToolGateDecision::Allow
        );
        assert_eq!(
            evaluate_tool_gate(&contract, "net.send"),
            ToolGateDecision::RequireApproval
        );
        assert_eq!(
            evaluate_tool_gate(&contract, "fs.delete"),
            ToolGateDecision::Deny
        );
    }

    #[test]
    fn dispatch_guard_blocks_offline_and_over_budget() {
        assert_eq!(
            check_dispatch_guard(LifecycleState::Offline, 0, 10, 0, 1000),
            Err(ErrCode::NodeUnavailable)
        );
        assert_eq!(
            check_dispatch_guard(LifecycleState::Idle, 10, 10, 0, 1000),
            Err(ErrCode::MaxTurnsExceeded)
        );
        assert_eq!(
            check_dispatch_guard(LifecycleState::Idle, 1, 10, 1000, 1000),
            Err(ErrCode::TokenBudgetExceeded)
        );
        assert_eq!(
            check_dispatch_guard(LifecycleState::Idle, 1, 10, 500, 1000),
            Ok(())
        );
    }
}
