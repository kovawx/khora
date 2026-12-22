//! P1-3 Node Capability, Scheduling Quality & Cost Accounting Ledger.
//!
//! Provides:
//! - Structured scheduling dispatch & defer decisions with wait-time tracking
//!   (`capability_mismatch`, `node_offline`, `resource_lock_conflict`, `node_budget_exhausted`,
//!   `goal_budget_exceeded`, `node_busy`, `verifier_offline`, `no_qualified_verifier`).
//! - Explicit `PricingStatus` (`Known` vs `Unknown`) so missing/unconfigured pricing NEVER
//!   silently defaults to `$0.00`.
//! - Turn-ID-deduplicated billing ledger that ignores duplicate `TurnDone` receipts while
//!   accurately preserving every actual retry attempt's token and USD cost.
//! - Reconcilable per-task and per-node reporting where task sums match node sums.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use khora_proto::{ErrCode, NodePricing, SubtaskRecord, SubtaskStatus, UsageStats};
use serde::{Deserialize, Serialize};

/// Ext-doc namespace for scheduling quality & cost accounting (`world.scheduling_cost`).
pub const WORLD_SCHEDULING_COST_EXT_NS: &str = "world.scheduling_cost";

/// Ext-doc key for the persisted scheduling & cost ledger snapshot.
pub const SCHEDULING_COST_LEDGER_KEY: &str = "ledger";

// ============================================================================
// Pricing & Cost Estimation (Never Default Unknown Pricing to $0.00)
// ============================================================================

/// Explicit pricing availability status for a node or turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PricingStatus {
    Known,
    Unknown,
}

/// Exact cost estimation result for a single turn.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TurnCostEstimate {
    pub pricing_status: PricingStatus,
    /// `Some(usd)` only when `pricing_status == PricingStatus::Known`; `None` when pricing is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    pub effective_cost_bps: u16,
    pub uncached_in_tokens: u64,
}

/// Computes uncached input tokens supporting both inclusive (`in >= cached`) and split usage layouts.
#[must_use]
pub const fn compute_uncached_input_tokens(in_tokens: u64, cached_in_tokens: u64) -> u64 {
    if cached_in_tokens > in_tokens {
        in_tokens
    } else {
        in_tokens.saturating_sub(cached_in_tokens)
    }
}

/// Returns `true` iff `pricing` has explicit non-zero input or output rate configured.
#[must_use]
pub const fn is_pricing_known(pricing: &NodePricing) -> bool {
    pricing.base_in_micros_per_1m > 0 || pricing.base_out_micros_per_1m > 0
}

/// Evaluates turn cost in USD applying active time-of-day `PricingWindow` multipliers.
/// When pricing is unknown (`base_in == 0 && base_out == 0`), returns `PricingStatus::Unknown`
/// and `cost_usd = None` — NEVER defaulting unknown pricing to `$0.00`.
#[must_use]
pub fn evaluate_turn_cost(
    usage: &UsageStats,
    pricing: &NodePricing,
    unix_ts: i64,
) -> TurnCostEstimate {
    let uncached_in = compute_uncached_input_tokens(usage.in_tokens, usage.cached_in_tokens);
    let effective_cost_bps = pricing.current_cost_bps(unix_ts);
    if !is_pricing_known(pricing) {
        return TurnCostEstimate {
            pricing_status: PricingStatus::Unknown,
            cost_usd: None,
            effective_cost_bps,
            uncached_in_tokens: uncached_in,
        };
    }

    let in_rate = pricing.base_in_micros_per_1m as f64;
    let cached_rate = if pricing.base_cached_in_micros_per_1m > 0 {
        pricing.base_cached_in_micros_per_1m as f64
    } else {
        in_rate * 0.25
    };
    let out_rate = pricing.base_out_micros_per_1m as f64;
    let multiplier = f64::from(effective_cost_bps) / 10_000.0;
    let raw_usd = ((uncached_in as f64 * in_rate
        + usage.cached_in_tokens as f64 * cached_rate
        + usage.out_tokens as f64 * out_rate)
        / 1_000_000_000_000.0)
        * multiplier;
    let rounded_usd = (raw_usd * 1_000_000.0).round() / 1_000_000.0;
    TurnCostEstimate {
        pricing_status: PricingStatus::Known,
        cost_usd: Some(rounded_usd),
        effective_cost_bps,
        uncached_in_tokens: uncached_in,
    }
}

/// Returns a human-readable cost tier label for scheduling rationales.
#[must_use]
pub fn classify_pricing_tier(pricing: &NodePricing, unix_ts: i64) -> &'static str {
    if !is_pricing_known(pricing) {
        return "unknown_pricing";
    }
    let bps = f64::from(pricing.current_cost_bps(unix_ts)) / 10_000.0;
    let effective_blended_micros =
        (pricing.base_in_micros_per_1m as f64 + pricing.base_out_micros_per_1m as f64) * 0.5 * bps;
    if effective_blended_micros <= 1_000_000.0 {
        "known_low"
    } else if effective_blended_micros <= 8_000_000.0 {
        "known_standard"
    } else {
        "known_high"
    }
}

// ============================================================================
// Scheduling Decisions & Wait-Time Telemetry
// ============================================================================

/// Outcome of a single scheduler evaluation on a subtask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchedulingOutcomeKind {
    Dispatched,
    Deferred,
}

/// Structured reason why a Ready/InReview subtask was deferred during scheduling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum SchedulingDeferReason {
    CapabilityMismatch {
        required_caps: Vec<String>,
    },
    NodeOffline {
        candidate_nodes: Vec<String>,
    },
    ResourceLockConflict {
        conflicting_locks: Vec<String>,
    },
    NodeBudgetExhausted {
        node_id: String,
    },
    GoalBudgetExceeded {
        goal_id: String,
        spent_usd: f64,
        hard_usd: f64,
    },
    NodeBusy {
        node_id: String,
    },
    VerifierOffline {
        verifier_node_id: String,
    },
    NoQualifiedVerifier,
}

impl SchedulingDeferReason {
    #[must_use]
    pub fn dedup_tag(&self) -> String {
        match self {
            Self::CapabilityMismatch { required_caps } => {
                format!("capability_mismatch:{}", required_caps.join(","))
            }
            Self::NodeOffline { candidate_nodes } => {
                format!("node_offline:{}", candidate_nodes.join(","))
            }
            Self::ResourceLockConflict { conflicting_locks } => {
                format!("resource_lock_conflict:{}", conflicting_locks.join(","))
            }
            Self::NodeBudgetExhausted { node_id } => format!("node_budget_exhausted:{node_id}"),
            Self::GoalBudgetExceeded { goal_id, .. } => format!("goal_budget_exceeded:{goal_id}"),
            Self::NodeBusy { node_id } => format!("node_busy:{node_id}"),
            Self::VerifierOffline { verifier_node_id } => {
                format!("verifier_offline:{verifier_node_id}")
            }
            Self::NoQualifiedVerifier => "no_qualified_verifier".to_string(),
        }
    }
}

/// Immutable audit record for one scheduling dispatch or deferral decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchedulingDecision {
    pub decision_id: String,
    pub goal_id: String,
    pub subtask_id: String,
    pub outcome: SchedulingOutcomeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub rationale: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defer_reason: Option<SchedulingDeferReason>,
    pub wait_time_sec: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing_tier: Option<String>,
    pub ts: i64,
}

// ============================================================================
// Deduplicated Turn Billing & Reconcilable Task/Node Cost Summaries
// ============================================================================

/// Persisted billing record keyed uniquely by `turn_id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BilledTurnRecord {
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtask_id: Option<String>,
    pub node_id: String,
    pub attempt_no: u32,
    pub is_retry: bool,
    pub status_code: u16,
    pub in_tokens: u64,
    pub uncached_in_tokens: u64,
    pub cached_in_tokens: u64,
    pub out_tokens: u64,
    pub total_tokens: u64,
    pub latency_ms: u64,
    pub pricing_status: PricingStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    pub billed_at: i64,
    #[serde(default)]
    pub duplicate_receipts_ignored: u32,
}

/// Task-dimension summary within a Goal scheduling & cost report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskSchedulingCostSummary {
    pub subtask_id: String,
    pub status: SubtaskStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_node_id: Option<String>,
    pub attempts: u64,
    pub retry_turns: u64,
    pub subtask_retries: u8,
    pub wait_time_sec: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_dispatch_rationale: Option<String>,
    #[serde(default)]
    pub defer_reasons: Vec<String>,
    pub total_tokens: u64,
    pub retry_tokens: u64,
    pub known_cost_usd: f64,
    pub retry_known_cost_usd: f64,
    pub unknown_price_turns: u64,
    pub unknown_price_tokens: u64,
    pub cost_complete: bool,
    /// `Some(known_cost_usd)` only when `cost_complete == true`; `None` if any turn had unknown pricing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_cost_usd: Option<f64>,
    pub duplicate_receipts_ignored: u64,
}

/// Node-dimension summary within a Goal scheduling & cost report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeSchedulingCostSummary {
    pub node_id: String,
    pub turns: u64,
    pub retry_turns: u64,
    pub success_turns: u64,
    pub failed_turns: u64,
    pub total_tokens: u64,
    pub retry_tokens: u64,
    pub known_cost_usd: f64,
    pub retry_known_cost_usd: f64,
    pub unknown_price_turns: u64,
    pub unknown_price_tokens: u64,
    pub cost_complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_cost_usd: Option<f64>,
    pub duplicate_receipts_ignored: u64,
}

/// Cross-check verifying task-dimension totals reconcile identically with node-dimension totals.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CostReconciliationCheck {
    pub task_tokens_sum: u64,
    pub node_tokens_sum: u64,
    pub task_retry_tokens_sum: u64,
    pub node_retry_tokens_sum: u64,
    pub task_known_cost_usd: f64,
    pub node_known_cost_usd: f64,
    pub task_unknown_price_turns: u64,
    pub node_unknown_price_turns: u64,
    pub reconciled: bool,
}

/// Full P1-3 Goal scheduling quality & cost audit report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoalSchedulingCostReport {
    pub goal_id: String,
    pub generated_at: i64,
    pub total_subtasks: usize,
    pub completed_subtasks: usize,
    pub failed_subtasks: usize,
    pub pending_or_running_subtasks: usize,
    pub success_rate: f64,
    pub total_turns: u64,
    pub total_retry_turns: u64,
    pub total_duplicate_receipts_ignored: u64,
    pub avg_wait_time_sec: f64,
    pub max_wait_time_sec: i64,
    pub total_tokens: u64,
    pub retry_tokens: u64,
    pub known_cost_usd: f64,
    pub retry_known_cost_usd: f64,
    pub unknown_price_turns: u64,
    pub unknown_price_tokens: u64,
    pub cost_complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_cost_usd: Option<f64>,
    pub by_task: Vec<TaskSchedulingCostSummary>,
    pub by_node: Vec<NodeSchedulingCostSummary>,
    pub reconciliation: CostReconciliationCheck,
    pub decisions: Vec<SchedulingDecision>,
}

/// Serializable persisted snapshot of the scheduling & cost ledger.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SchedulingCostSnapshot {
    #[serde(default)]
    pub ready_since_ts: HashMap<String, i64>,
    #[serde(default)]
    pub last_wait_sec: HashMap<String, i64>,
    #[serde(default)]
    pub decisions: Vec<SchedulingDecision>,
    #[serde(default)]
    pub billed_turns: HashMap<String, BilledTurnRecord>,
    #[serde(default)]
    pub decision_seq: u64,
}

/// Thread-safe scheduling quality & cost accounting manager persisted via SQLite `ext_docs`.
#[derive(Debug, Default)]
pub struct SchedulingCostTracker {
    state: Mutex<SchedulingCostSnapshot>,
}

impl SchedulingCostTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn hydrate(&self, snapshot: SchedulingCostSnapshot) {
        if let Ok(mut g) = self.state.lock() {
            *g = snapshot;
        }
    }

    pub fn snapshot(&self) -> Result<SchedulingCostSnapshot, ErrCode> {
        self.state
            .lock()
            .map(|g| g.clone())
            .map_err(|_| ErrCode::InternalError)
    }

    /// Marks the timestamp when a subtask first entered `Ready` (idempotent per active ready cycle).
    pub fn mark_subtask_ready(&self, subtask_id: &str, now_ts: i64) {
        if let Ok(mut g) = self.state.lock() {
            g.ready_since_ts
                .entry(subtask_id.to_string())
                .or_insert(now_ts);
        }
    }

    /// Records a scheduling dispatch decision and computes wait time since `ready_since_ts`.
    #[allow(clippy::too_many_arguments)]
    pub fn record_dispatch(
        &self,
        goal_id: &str,
        subtask_id: &str,
        selected_node_id: &str,
        turn_id: &str,
        rationale: String,
        pricing_tier: Option<String>,
        now_ts: i64,
    ) -> Result<(SchedulingDecision, SchedulingCostSnapshot), ErrCode> {
        let mut g = self.state.lock().map_err(|_| ErrCode::InternalError)?;
        let ready_since = g.ready_since_ts.remove(subtask_id).unwrap_or(now_ts);
        let wait_time_sec = now_ts.saturating_sub(ready_since).max(0);
        g.last_wait_sec
            .insert(subtask_id.to_string(), wait_time_sec);
        g.decision_seq = g.decision_seq.saturating_add(1);
        let decision = SchedulingDecision {
            decision_id: format!("sched_{}", g.decision_seq),
            goal_id: goal_id.to_string(),
            subtask_id: subtask_id.to_string(),
            outcome: SchedulingOutcomeKind::Dispatched,
            selected_node_id: Some(selected_node_id.to_string()),
            turn_id: Some(turn_id.to_string()),
            rationale,
            defer_reason: None,
            wait_time_sec,
            pricing_tier,
            ts: now_ts,
        };
        g.decisions.push(decision.clone());
        if g.decisions.len() > 2_000 {
            let drain_n = g.decisions.len().saturating_sub(2_000);
            g.decisions.drain(0..drain_n);
        }
        Ok((decision, g.clone()))
    }

    /// Records a scheduling deferral with structured reason, deduplicating consecutive identical
    /// deferral tags for the same subtask while updating `wait_time_sec`.
    pub fn record_defer(
        &self,
        goal_id: &str,
        subtask_id: &str,
        reason: SchedulingDeferReason,
        rationale: String,
        now_ts: i64,
    ) -> Result<Option<SchedulingCostSnapshot>, ErrCode> {
        let mut g = self.state.lock().map_err(|_| ErrCode::InternalError)?;
        let ready_since = *g
            .ready_since_ts
            .entry(subtask_id.to_string())
            .or_insert(now_ts);
        let wait_time_sec = now_ts.saturating_sub(ready_since).max(0);
        g.last_wait_sec
            .insert(subtask_id.to_string(), wait_time_sec);

        let tag = reason.dedup_tag();
        if let Some(last) = g
            .decisions
            .iter_mut()
            .rev()
            .find(|d| d.subtask_id == subtask_id)
            && last.outcome == SchedulingOutcomeKind::Deferred
            && last
                .defer_reason
                .as_ref()
                .is_some_and(|r| r.dedup_tag() == tag)
        {
            last.wait_time_sec = wait_time_sec;
            last.ts = now_ts;
            return Ok(None);
        }

        g.decision_seq = g.decision_seq.saturating_add(1);
        let decision_id = format!("sched_{}", g.decision_seq);
        g.decisions.push(SchedulingDecision {
            decision_id,
            goal_id: goal_id.to_string(),
            subtask_id: subtask_id.to_string(),
            outcome: SchedulingOutcomeKind::Deferred,
            selected_node_id: None,
            turn_id: None,
            rationale,
            defer_reason: Some(reason),
            wait_time_sec,
            pricing_tier: None,
            ts: now_ts,
        });
        if g.decisions.len() > 2_000 {
            let drain_n = g.decisions.len().saturating_sub(2_000);
            g.decisions.drain(0..drain_n);
        }
        Ok(Some(g.clone()))
    }

    /// Records billing for a completed turn keyed uniquely by `turn_id`.
    /// If `turn_id` was already billed, increments `duplicate_receipts_ignored` without
    /// adding any tokens or USD cost (strict idempotent billing).
    #[allow(clippy::too_many_arguments)]
    pub fn record_billed_turn(
        &self,
        turn_id: &str,
        goal_id: Option<&str>,
        subtask_id: Option<&str>,
        node_id: &str,
        attempt_no: u32,
        is_retry: bool,
        status_code: u16,
        usage: &UsageStats,
        pricing: &NodePricing,
        now_ts: i64,
    ) -> Result<(BilledTurnRecord, bool, SchedulingCostSnapshot), ErrCode> {
        let mut g = self.state.lock().map_err(|_| ErrCode::InternalError)?;
        if let Some(existing) = g.billed_turns.get_mut(turn_id) {
            existing.duplicate_receipts_ignored =
                existing.duplicate_receipts_ignored.saturating_add(1);
            let rec = existing.clone();
            return Ok((rec, true, g.clone()));
        }

        let est = evaluate_turn_cost(usage, pricing, now_ts);
        let rec = BilledTurnRecord {
            turn_id: turn_id.to_string(),
            goal_id: goal_id.map(ToString::to_string),
            subtask_id: subtask_id.map(ToString::to_string),
            node_id: node_id.to_string(),
            attempt_no: attempt_no.max(1),
            is_retry,
            status_code,
            in_tokens: usage.in_tokens,
            uncached_in_tokens: est.uncached_in_tokens,
            cached_in_tokens: usage.cached_in_tokens,
            out_tokens: usage.out_tokens,
            total_tokens: usage.in_tokens.saturating_add(usage.out_tokens),
            latency_ms: usage.latency_ms,
            pricing_status: est.pricing_status,
            cost_usd: est.cost_usd,
            billed_at: now_ts,
            duplicate_receipts_ignored: 0,
        };
        g.billed_turns.insert(turn_id.to_string(), rec.clone());
        Ok((rec, false, g.clone()))
    }

    /// Marks an already-billed `turn_id` as having received a duplicate `TurnDone` receipt
    /// without altering tokens or USD cost.
    pub fn record_duplicate_receipt_ignored(
        &self,
        turn_id: &str,
    ) -> Result<Option<SchedulingCostSnapshot>, ErrCode> {
        let mut g = self.state.lock().map_err(|_| ErrCode::InternalError)?;
        let Some(rec) = g.billed_turns.get_mut(turn_id) else {
            return Ok(None);
        };
        rec.duplicate_receipts_ignored = rec.duplicate_receipts_ignored.saturating_add(1);
        Ok(Some(g.clone()))
    }

    /// Builds a reconcilable task-dimension & node-dimension scheduling & cost report for `goal_id`.
    pub fn build_goal_report(
        &self,
        goal_id: &str,
        subtasks: &[SubtaskRecord],
        now_ts: i64,
    ) -> Result<GoalSchedulingCostReport, ErrCode> {
        let g = self.state.lock().map_err(|_| ErrCode::InternalError)?;
        let goal_decisions: Vec<SchedulingDecision> = g
            .decisions
            .iter()
            .filter(|d| d.goal_id == goal_id)
            .cloned()
            .collect();
        let goal_turns: Vec<&BilledTurnRecord> = g
            .billed_turns
            .values()
            .filter(|t| t.goal_id.as_deref() == Some(goal_id))
            .collect();

        let mut by_task = Vec::with_capacity(subtasks.len());
        let mut wait_samples: Vec<i64> = Vec::new();
        let mut task_tokens_sum: u64 = 0;
        let mut task_retry_tokens_sum: u64 = 0;
        let mut task_known_cost_sum: f64 = 0.0;
        let mut task_retry_known_cost_sum: f64 = 0.0;
        let mut task_unknown_turns_sum: u64 = 0;
        let mut task_unknown_tokens_sum: u64 = 0;
        let mut total_dup_ignored: u64 = 0;

        for st in subtasks {
            let st_turns: Vec<&BilledTurnRecord> = goal_turns
                .iter()
                .copied()
                .filter(|t| t.subtask_id.as_deref() == Some(st.subtask_id.as_str()))
                .collect();
            let st_decisions: Vec<&SchedulingDecision> = goal_decisions
                .iter()
                .filter(|d| d.subtask_id == st.subtask_id)
                .collect();

            let mut total_tokens: u64 = 0;
            let mut retry_tokens: u64 = 0;
            let mut retry_turns: u64 = 0;
            let mut known_cost_usd: f64 = 0.0;
            let mut retry_known_cost_usd: f64 = 0.0;
            let mut unknown_price_turns: u64 = 0;
            let mut unknown_price_tokens: u64 = 0;
            let mut dup_ignored: u64 = 0;

            for t in &st_turns {
                total_tokens = total_tokens.saturating_add(t.total_tokens);
                dup_ignored = dup_ignored.saturating_add(u64::from(t.duplicate_receipts_ignored));
                if t.is_retry {
                    retry_turns = retry_turns.saturating_add(1);
                    retry_tokens = retry_tokens.saturating_add(t.total_tokens);
                }
                match t.cost_usd {
                    Some(c) => {
                        known_cost_usd += c;
                        if t.is_retry {
                            retry_known_cost_usd += c;
                        }
                    }
                    None => {
                        unknown_price_turns = unknown_price_turns.saturating_add(1);
                        unknown_price_tokens = unknown_price_tokens.saturating_add(t.total_tokens);
                    }
                }
            }

            let wait_time_sec = g
                .last_wait_sec
                .get(&st.subtask_id)
                .copied()
                .or_else(|| {
                    g.ready_since_ts
                        .get(&st.subtask_id)
                        .map(|ts| now_ts.saturating_sub(*ts).max(0))
                })
                .unwrap_or(0);
            wait_samples.push(wait_time_sec);

            let last_dispatch_rationale = st_decisions
                .iter()
                .rev()
                .find(|d| d.outcome == SchedulingOutcomeKind::Dispatched)
                .map(|d| d.rationale.clone());
            let mut defer_reasons: Vec<String> = Vec::new();
            for d in &st_decisions {
                if let Some(ref r) = d.defer_reason {
                    let tag = r.dedup_tag();
                    if !defer_reasons.contains(&tag) {
                        defer_reasons.push(tag);
                    }
                }
            }

            let known_rounded = round_usd6(known_cost_usd);
            let retry_known_rounded = round_usd6(retry_known_cost_usd);
            let cost_complete = unknown_price_turns == 0;
            task_tokens_sum = task_tokens_sum.saturating_add(total_tokens);
            task_retry_tokens_sum = task_retry_tokens_sum.saturating_add(retry_tokens);
            task_known_cost_sum += known_cost_usd;
            task_retry_known_cost_sum += retry_known_cost_usd;
            task_unknown_turns_sum = task_unknown_turns_sum.saturating_add(unknown_price_turns);
            task_unknown_tokens_sum = task_unknown_tokens_sum.saturating_add(unknown_price_tokens);
            total_dup_ignored = total_dup_ignored.saturating_add(dup_ignored);

            by_task.push(TaskSchedulingCostSummary {
                subtask_id: st.subtask_id.clone(),
                status: st.status,
                owner_node_id: st.owner_node_id.clone(),
                attempts: u64::try_from(st_turns.len()).unwrap_or(0),
                retry_turns,
                subtask_retries: st.retries,
                wait_time_sec,
                last_dispatch_rationale,
                defer_reasons,
                total_tokens,
                retry_tokens,
                known_cost_usd: known_rounded,
                retry_known_cost_usd: retry_known_rounded,
                unknown_price_turns,
                unknown_price_tokens,
                cost_complete,
                total_cost_usd: cost_complete.then_some(known_rounded),
                duplicate_receipts_ignored: dup_ignored,
            });
        }

        // Group billed turns by node_id (only turns attributed to subtasks in this goal so
        // task sums and node sums reconcile identically).
        let subtask_ids: std::collections::HashSet<&str> =
            subtasks.iter().map(|s| s.subtask_id.as_str()).collect();
        let mut node_map: BTreeMap<String, Vec<&BilledTurnRecord>> = BTreeMap::new();
        for t in &goal_turns {
            if t.subtask_id
                .as_deref()
                .is_some_and(|sid| subtask_ids.contains(sid))
            {
                node_map.entry(t.node_id.clone()).or_default().push(t);
            }
        }

        let mut by_node = Vec::with_capacity(node_map.len());
        let mut node_tokens_sum: u64 = 0;
        let mut node_retry_tokens_sum: u64 = 0;
        let mut node_known_cost_sum: f64 = 0.0;
        let mut node_unknown_turns_sum: u64 = 0;
        let mut total_turns: u64 = 0;
        let mut total_retry_turns: u64 = 0;

        for (node_id, turns) in node_map {
            let mut total_tokens: u64 = 0;
            let mut retry_tokens: u64 = 0;
            let mut retry_turns: u64 = 0;
            let mut success_turns: u64 = 0;
            let mut failed_turns: u64 = 0;
            let mut known_cost_usd: f64 = 0.0;
            let mut retry_known_cost_usd: f64 = 0.0;
            let mut unknown_price_turns: u64 = 0;
            let mut unknown_price_tokens: u64 = 0;
            let mut dup_ignored: u64 = 0;

            for t in &turns {
                total_tokens = total_tokens.saturating_add(t.total_tokens);
                dup_ignored = dup_ignored.saturating_add(u64::from(t.duplicate_receipts_ignored));
                if t.status_code == 0 {
                    success_turns = success_turns.saturating_add(1);
                } else {
                    failed_turns = failed_turns.saturating_add(1);
                }
                if t.is_retry {
                    retry_turns = retry_turns.saturating_add(1);
                    retry_tokens = retry_tokens.saturating_add(t.total_tokens);
                }
                match t.cost_usd {
                    Some(c) => {
                        known_cost_usd += c;
                        if t.is_retry {
                            retry_known_cost_usd += c;
                        }
                    }
                    None => {
                        unknown_price_turns = unknown_price_turns.saturating_add(1);
                        unknown_price_tokens = unknown_price_tokens.saturating_add(t.total_tokens);
                    }
                }
            }

            let turn_count = u64::try_from(turns.len()).unwrap_or(0);
            total_turns = total_turns.saturating_add(turn_count);
            total_retry_turns = total_retry_turns.saturating_add(retry_turns);
            node_tokens_sum = node_tokens_sum.saturating_add(total_tokens);
            node_retry_tokens_sum = node_retry_tokens_sum.saturating_add(retry_tokens);
            node_known_cost_sum += known_cost_usd;
            node_unknown_turns_sum = node_unknown_turns_sum.saturating_add(unknown_price_turns);

            let known_rounded = round_usd6(known_cost_usd);
            let retry_known_rounded = round_usd6(retry_known_cost_usd);
            let cost_complete = unknown_price_turns == 0;
            by_node.push(NodeSchedulingCostSummary {
                node_id,
                turns: turn_count,
                retry_turns,
                success_turns,
                failed_turns,
                total_tokens,
                retry_tokens,
                known_cost_usd: known_rounded,
                retry_known_cost_usd: retry_known_rounded,
                unknown_price_turns,
                unknown_price_tokens,
                cost_complete,
                total_cost_usd: cost_complete.then_some(known_rounded),
                duplicate_receipts_ignored: dup_ignored,
            });
        }

        let completed_subtasks = subtasks
            .iter()
            .filter(|s| s.status == SubtaskStatus::Done)
            .count();
        let failed_subtasks = subtasks
            .iter()
            .filter(|s| s.status == SubtaskStatus::Failed)
            .count();
        let total_subtasks = subtasks.len();
        let pending_or_running_subtasks =
            total_subtasks.saturating_sub(completed_subtasks + failed_subtasks);
        let success_rate = if total_subtasks > 0 {
            ((completed_subtasks as f64 / total_subtasks as f64) * 10_000.0).round() / 10_000.0
        } else {
            0.0
        };
        let max_wait_time_sec = wait_samples.iter().copied().max().unwrap_or(0);
        let avg_wait_time_sec = if wait_samples.is_empty() {
            0.0
        } else {
            let sum: i64 = wait_samples.iter().copied().sum();
            ((sum as f64 / wait_samples.len() as f64) * 100.0).round() / 100.0
        };

        let task_known_rounded = round_usd6(task_known_cost_sum);
        let node_known_rounded = round_usd6(node_known_cost_sum);
        let retry_known_rounded = round_usd6(task_retry_known_cost_sum);
        let cost_complete = task_unknown_turns_sum == 0;
        let reconciled = task_tokens_sum == node_tokens_sum
            && task_retry_tokens_sum == node_retry_tokens_sum
            && task_unknown_turns_sum == node_unknown_turns_sum
            && (task_known_rounded - node_known_rounded).abs() <= 0.000_002;

        Ok(GoalSchedulingCostReport {
            goal_id: goal_id.to_string(),
            generated_at: now_ts,
            total_subtasks,
            completed_subtasks,
            failed_subtasks,
            pending_or_running_subtasks,
            success_rate,
            total_turns,
            total_retry_turns,
            total_duplicate_receipts_ignored: total_dup_ignored,
            avg_wait_time_sec,
            max_wait_time_sec,
            total_tokens: task_tokens_sum,
            retry_tokens: task_retry_tokens_sum,
            known_cost_usd: task_known_rounded,
            retry_known_cost_usd: retry_known_rounded,
            unknown_price_turns: task_unknown_turns_sum,
            unknown_price_tokens: task_unknown_tokens_sum,
            cost_complete,
            total_cost_usd: cost_complete.then_some(task_known_rounded),
            by_task,
            by_node,
            reconciliation: CostReconciliationCheck {
                task_tokens_sum,
                node_tokens_sum,
                task_retry_tokens_sum,
                node_retry_tokens_sum,
                task_known_cost_usd: task_known_rounded,
                node_known_cost_usd: node_known_rounded,
                task_unknown_price_turns: task_unknown_turns_sum,
                node_unknown_price_turns: node_unknown_turns_sum,
                reconciled,
            },
            decisions: goal_decisions,
        })
    }
}

fn round_usd6(val: f64) -> f64 {
    (val * 1_000_000.0).round() / 1_000_000.0
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;
    use khora_proto::PricingWindow;

    #[test]
    fn unknown_pricing_never_defaults_to_zero() {
        let usage = UsageStats {
            in_tokens: 100_000,
            cached_in_tokens: 0,
            out_tokens: 20_000,
            latency_ms: 800,
        };
        let unknown = NodePricing::default();
        let est = evaluate_turn_cost(&usage, &unknown, 1_700_000_000);
        assert_eq!(est.pricing_status, PricingStatus::Unknown);
        assert_eq!(est.cost_usd, None);

        let known = NodePricing {
            base_in_micros_per_1m: 2_000_000, // $2 / 1M
            base_cached_in_micros_per_1m: 500_000,
            base_out_micros_per_1m: 8_000_000, // $8 / 1M
            windows: vec![PricingWindow {
                start_min_utc: 0,
                end_min_utc: 1440,
                cost_bps: 5_000, // 50% off-peak
            }],
        };
        let est_known = evaluate_turn_cost(&usage, &known, 1_700_000_000);
        assert_eq!(est_known.pricing_status, PricingStatus::Known);
        // Unscaled: 0.1 * $2 + 0.02 * $8 = $0.36; at 50% off-peak = $0.18
        assert_eq!(est_known.cost_usd, Some(0.18));
    }

    #[test]
    fn duplicate_receipts_never_double_bill_and_retry_cost_reconciles() {
        let tracker = SchedulingCostTracker::new();
        let known = NodePricing {
            base_in_micros_per_1m: 1_000_000,
            base_cached_in_micros_per_1m: 250_000,
            base_out_micros_per_1m: 4_000_000,
            windows: vec![],
        };
        let unknown = NodePricing::default();
        let u1 = UsageStats {
            in_tokens: 500_000,
            cached_in_tokens: 0,
            out_tokens: 100_000,
            latency_ms: 500,
        };
        // Attempt 1 (failed): $0.5 + $0.4 = $0.9
        let (_, dup1, _) = tracker
            .record_billed_turn(
                "t_1",
                Some("g_1"),
                Some("st_1"),
                "n_a",
                1,
                false,
                500,
                &u1,
                &known,
                100,
            )
            .expect("bill t_1");
        assert!(!dup1);

        // Duplicate receipt for t_1: must NOT double-bill
        let (rec_dup, dup2, _) = tracker
            .record_billed_turn(
                "t_1",
                Some("g_1"),
                Some("st_1"),
                "n_a",
                1,
                false,
                500,
                &u1,
                &known,
                105,
            )
            .expect("dup t_1");
        assert!(dup2);
        assert_eq!(rec_dup.duplicate_receipts_ignored, 1);

        // Attempt 2 (retry succeeded on n_a): $0.9
        let (_, dup3, _) = tracker
            .record_billed_turn(
                "t_2",
                Some("g_1"),
                Some("st_1"),
                "n_a",
                2,
                true,
                0,
                &u1,
                &known,
                120,
            )
            .expect("bill t_2");
        assert!(!dup3);

        // Task 2 on n_unknown (unknown pricing)
        let (_, dup4, _) = tracker
            .record_billed_turn(
                "t_3",
                Some("g_1"),
                Some("st_2"),
                "n_unknown",
                1,
                false,
                0,
                &u1,
                &unknown,
                130,
            )
            .expect("bill t_3");
        assert!(!dup4);

        let subtasks = vec![
            SubtaskRecord {
                subtask_id: "st_1".into(),
                goal_id: "g_1".into(),
                space_id: "sp_1".into(),
                owner_node_id: Some("n_a".into()),
                verifier_node_id: None,
                depends_on: vec![],
                required_caps: vec![],
                resource_locks: vec![],
                reasoning_effort: None,
                content: "task 1".into(),
                status: SubtaskStatus::Done,
                retries: 1,
                max_retries: 2,
                active_turn_id: None,
                last_feedback: None,
                result_summary: None,
                created_at: 90,
                updated_at: 120,
            },
            SubtaskRecord {
                subtask_id: "st_2".into(),
                goal_id: "g_1".into(),
                space_id: "sp_1".into(),
                owner_node_id: Some("n_unknown".into()),
                verifier_node_id: None,
                depends_on: vec![],
                required_caps: vec![],
                resource_locks: vec![],
                reasoning_effort: None,
                content: "task 2".into(),
                status: SubtaskStatus::Done,
                retries: 0,
                max_retries: 2,
                active_turn_id: None,
                last_feedback: None,
                result_summary: None,
                created_at: 90,
                updated_at: 130,
            },
        ];

        let report = tracker
            .build_goal_report("g_1", &subtasks, 140)
            .expect("report");
        assert!(report.reconciliation.reconciled);
        assert_eq!(report.total_turns, 3);
        assert_eq!(report.total_retry_turns, 1);
        assert_eq!(report.total_duplicate_receipts_ignored, 1);
        assert_eq!(report.known_cost_usd, 1.8);
        assert_eq!(report.retry_known_cost_usd, 0.9);
        assert_eq!(report.unknown_price_turns, 1);
        assert_eq!(report.unknown_price_tokens, 600_000);
        assert!(!report.cost_complete);
        assert_eq!(report.total_cost_usd, None);
    }
}
