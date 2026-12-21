//! Pluggable advisory supervisor hook for `HubEngine`.
//!
//! Today this runs the lightweight deterministic [`DeterministicSupervisor`] (non-blocking
//! human awareness reminders on high-frequency handoff bouncing). In the future, an
//! LLM-backed engine model (e.g. `jev`) can implement [`EngineSupervisor`] and attach via
//! `HubEngine::with_supervisor` without modifying core dispatch paths.

/// Structured observation passed to [`EngineSupervisor`] on peer handoffs / wake-ups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffObservation {
    pub space_id: String,
    pub from_node_id: String,
    pub to_node_id: String,
    pub pair_bounces: usize,
    pub recent_space_hops: usize,
    pub is_bidirectional: bool,
    pub ts: i64,
}

/// Non-blocking advisory decision returned by [`EngineSupervisor`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupervisorDecision {
    /// Normal collaboration; no human reminder needed.
    Allow,
    /// Allow handoff to proceed, and emit a non-blocking human-awareness reminder.
    RemindHuman { reason: String },
}

/// Pluggable engine-level observer/advisor trait (future attachment point for `jev`).
pub trait EngineSupervisor: Send + Sync {
    fn evaluate_handoff(&self, obs: &HandoffObservation) -> SupervisorDecision;
}

/// Default deterministic, zero-token supervisor.
#[derive(Debug, Default, Clone, Copy)]
pub struct DeterministicSupervisor {
    pub pair_bounce_threshold: usize,
    pub space_hop_threshold: usize,
}

impl DeterministicSupervisor {
    #[must_use]
    pub const fn new(pair_bounce_threshold: usize, space_hop_threshold: usize) -> Self {
        Self {
            pair_bounce_threshold,
            space_hop_threshold,
        }
    }
}

impl EngineSupervisor for DeterministicSupervisor {
    fn evaluate_handoff(&self, obs: &HandoffObservation) -> SupervisorDecision {
        if (obs.is_bidirectional && obs.pair_bounces >= self.pair_bounce_threshold)
            || obs.recent_space_hops >= self.space_hop_threshold
        {
            return SupervisorDecision::RemindHuman {
                reason: format!(
                    "pair_bounces={} recent_space_hops={}",
                    obs.pair_bounces, obs.recent_space_hops
                ),
            };
        }
        SupervisorDecision::Allow
    }
}
