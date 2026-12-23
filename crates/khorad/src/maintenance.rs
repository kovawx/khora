//! Background 24/7 maintenance loop for `khorad`:
//! heartbeat watchdog (`reason=302`), idle auto-sleep (`2 -> 5`), and periodic 0-Token memory decay.

use std::env;
use std::sync::Arc;
use std::time::Duration;

use khora_core::HubEvent;
use khora_proto::{ErrCode, LifecycleState, ReasonCode};
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinHandle;
use tokio::time::{MissedTickBehavior, interval};

use crate::state::HubState;

/// Default maintenance tick interval in seconds (`KHORA_MAINT_TICK_SEC`).
pub const DEFAULT_MAINT_TICK_SEC: u64 = 10;

/// Default heartbeat timeout threshold in seconds (`KHORA_HEARTBEAT_TIMEOUT_SEC`).
pub const DEFAULT_HEARTBEAT_TIMEOUT_SEC: u64 = 90;

/// Default 0-Token memory decay sweep interval in seconds (`KHORA_DECAY_INTERVAL_SEC`).
pub const DEFAULT_DECAY_INTERVAL_SEC: u64 = 3_600;

/// Default 0-Token storage retention & inactive-token cleanup interval in seconds (6 hours).
pub const DEFAULT_RETENTION_SWEEP_INTERVAL_SEC: u64 = 21_600;

/// Default autonomous world pulse interval (`KHORA_AUTONOMOUS_PULSE_SEC`; `0` = disabled by default).
pub const DEFAULT_AUTONOMOUS_PULSE_SEC: u64 = 0;

/// Default 0-Token turn-stall alert threshold in seconds (`KHORA_TURN_STALL_ALERT_SEC`; 30 min, `0` disables).
pub const DEFAULT_TURN_STALL_ALERT_SEC: u64 = 1_800;

/// Timing configuration for the `khorad` background maintenance task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaintenanceConfig {
    pub tick_interval_sec: u64,
    pub heartbeat_timeout_sec: u64,
    pub decay_interval_sec: u64,
    pub autonomous_pulse_sec: u64,
    pub turn_stall_alert_sec: u64,
}

impl Default for MaintenanceConfig {
    fn default() -> Self {
        Self {
            tick_interval_sec: DEFAULT_MAINT_TICK_SEC,
            heartbeat_timeout_sec: DEFAULT_HEARTBEAT_TIMEOUT_SEC,
            decay_interval_sec: DEFAULT_DECAY_INTERVAL_SEC,
            autonomous_pulse_sec: DEFAULT_AUTONOMOUS_PULSE_SEC,
            turn_stall_alert_sec: DEFAULT_TURN_STALL_ALERT_SEC,
        }
    }
}

impl MaintenanceConfig {
    /// Parses `KHORA_MAINT_TICK_SEC`, `KHORA_HEARTBEAT_TIMEOUT_SEC`, `KHORA_DECAY_INTERVAL_SEC`,
    /// optional `KHORA_AUTONOMOUS_PULSE_SEC`, and optional `KHORA_TURN_STALL_ALERT_SEC`.
    pub fn from_env() -> Result<Self, ErrCode> {
        let tick = parse_positive_u64_opt(
            env::var("KHORA_MAINT_TICK_SEC").ok().as_deref(),
            DEFAULT_MAINT_TICK_SEC,
        )?;
        let hb_timeout = parse_positive_u64_opt(
            env::var("KHORA_HEARTBEAT_TIMEOUT_SEC").ok().as_deref(),
            DEFAULT_HEARTBEAT_TIMEOUT_SEC,
        )?;
        let decay = parse_positive_u64_opt(
            env::var("KHORA_DECAY_INTERVAL_SEC").ok().as_deref(),
            DEFAULT_DECAY_INTERVAL_SEC,
        )?;
        let pulse = match env::var("KHORA_AUTONOMOUS_PULSE_SEC") {
            Ok(raw) if !raw.trim().is_empty() => raw
                .trim()
                .parse::<u64>()
                .map_err(|_| ErrCode::InvalidPayload)?,
            _ => DEFAULT_AUTONOMOUS_PULSE_SEC,
        };
        let turn_stall = match env::var("KHORA_TURN_STALL_ALERT_SEC") {
            Ok(raw) if !raw.trim().is_empty() => raw
                .trim()
                .parse::<u64>()
                .map_err(|_| ErrCode::InvalidPayload)?,
            _ => DEFAULT_TURN_STALL_ALERT_SEC,
        };
        Ok(Self {
            tick_interval_sec: tick,
            heartbeat_timeout_sec: hb_timeout,
            decay_interval_sec: decay,
            autonomous_pulse_sec: pulse,
            turn_stall_alert_sec: turn_stall,
        })
    }
}

fn parse_positive_u64_opt(raw: Option<&str>, default_val: u64) -> Result<u64, ErrCode> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default_val);
    };
    let parsed = s.parse::<u64>().map_err(|_| ErrCode::InvalidPayload)?;
    if parsed == 0 {
        return Err(ErrCode::InvalidPayload);
    }
    Ok(parsed)
}

/// Spawns the lightweight background maintenance loop for a live `HubState`,
/// including the real-time EventBus -> Human-Awareness Webhook bridge.
#[must_use]
pub fn spawn_maintenance_loop(state: Arc<HubState>, cfg: MaintenanceConfig) -> JoinHandle<()> {
    let bridge_state = Arc::clone(&state);
    tokio::spawn(async move {
        let mut rx = bridge_state.engine().events().subscribe();
        loop {
            match rx.recv().await {
                Ok(HubEvent::ApprovalPending(ap)) => {
                    let st = Arc::clone(&bridge_state);
                    tokio::spawn(async move {
                        let triage = crate::decision::evaluate_approval_risk(
                            &st,
                            &ap.node_id,
                            ap.space_id.as_deref(),
                            &ap.tool_id,
                            &ap.args,
                        )
                        .await;
                        if triage.auto_allow {
                            let _ = st.resolve_approval(
                                "jev_decision",
                                khora_proto::ApprovalDecisionPayload {
                                    approval_id: ap.approval_id.clone(),
                                    decision: khora_proto::ApprovalDecision::AllowOnce,
                                },
                            );
                            return;
                        }
                        let risk_note = if triage.used_jev {
                            format!(
                                " | risk={}({:.2}, safe={:.0}%)",
                                triage.risk_label,
                                triage.risk_score.unwrap_or(0.0),
                                triage.safe_probability.unwrap_or(0.0) * 100.0
                            )
                        } else {
                            String::new()
                        };
                        st.emit_webhook_event(
                            "approval_pending",
                            format!("Approval required: {} -> {}", ap.node_id, ap.tool_id),
                            format!(
                                "approval_id={} | space={} | args={}{risk_note}",
                                ap.approval_id,
                                ap.space_id.as_deref().unwrap_or("global"),
                                ap.args
                            ),
                            json!({
                                "approval_id": ap.approval_id,
                                "node_id": ap.node_id,
                                "space_id": ap.space_id,
                                "tool_id": ap.tool_id,
                                "args": ap.args,
                                "jev_risk_label": triage.risk_label,
                                "jev_risk_score": triage.risk_score,
                                "jev_safe_prob": triage.safe_probability,
                            }),
                        );
                    });
                }
                Ok(HubEvent::WorldStimulus(ws))
                    if ws.trajectory_kind == "handoff_loop_reminder" =>
                {
                    let st = Arc::clone(&bridge_state);
                    tokio::spawn(async move {
                        let space_id = ws
                            .data
                            .get("space_id")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("sp_global")
                            .to_string();
                        let from_id = ws
                            .data
                            .get("from_node_id")
                            .and_then(serde_json::Value::as_str)
                            .or(ws.source_node_id.as_deref())
                            .unwrap_or("agent")
                            .to_string();
                        let to_id = ws
                            .data
                            .get("to_node_id")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or(ws.target_node_id.as_str())
                            .to_string();
                        let bounces = ws
                            .data
                            .get("pair_bounces")
                            .and_then(serde_json::Value::as_u64)
                            .unwrap_or(0);
                        let hops = ws
                            .data
                            .get("recent_space_hops")
                            .and_then(serde_json::Value::as_u64)
                            .unwrap_or(bounces);

                        let sup = crate::decision::evaluate_handoff_loop(
                            &st, &space_id, &from_id, &to_id, bounces, hops,
                        )
                        .await;
                        match sup.action {
                            crate::decision::HandoffAction::AllowContinue => {
                                tracing::info!(
                                    space_id = %space_id,
                                    from_id = %from_id,
                                    to_id = %to_id,
                                    summary = %sup.summary,
                                    "jev_handoff_loop_suppressed_productive"
                                );
                            }
                            crate::decision::HandoffAction::PauseAutonomy => {
                                let _ = st.engine().set_autonomy_paused(true, st.now_ts());
                                let mut payload = ws.data.clone();
                                if let Some(obj) = payload.as_object_mut() {
                                    obj.insert(
                                        "jev_assessment".to_string(),
                                        serde_json::Value::String(sup.summary.clone()),
                                    );
                                    obj.insert(
                                        "autonomy_paused".to_string(),
                                        serde_json::Value::Bool(true),
                                    );
                                }
                                st.emit_webhook_event(
                                    "handoff_loop_reminder",
                                    format!(
                                        "Autonomy paused on unproductive loop: {from_id} <-> {to_id}"
                                    ),
                                    format!(
                                        "pair_bounces={bounces} | recent_space_hops={hops} | paused_by=system_one ({})",
                                        sup.summary
                                    ),
                                    payload,
                                );
                            }
                            crate::decision::HandoffAction::RemindHuman => {
                                let mut payload = ws.data.clone();
                                if sup.used_jev
                                    && let Some(obj) = payload.as_object_mut()
                                {
                                    obj.insert(
                                        "jev_assessment".to_string(),
                                        serde_json::Value::String(sup.summary.clone()),
                                    );
                                }
                                st.emit_webhook_event(
                                    "handoff_loop_reminder",
                                    format!("High-frequency handoff reminder: {from_id} <-> {to_id}"),
                                    format!(
                                        "pair_bounces={bounces} | recent_space_hops={hops} | {}",
                                        sup.summary
                                    ),
                                    payload,
                                );
                            }
                        }
                    });
                }
                Ok(HubEvent::WorldStimulus(ws)) if ws.trajectory_kind == "subtask_blocked" => {
                    let gid = ws
                        .data
                        .get("goal_id")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unknown");
                    let st_id = ws
                        .data
                        .get("subtask_id")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unknown");
                    let owner = ws
                        .data
                        .get("owner_node_id")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unassigned");
                    let fb = ws
                        .data
                        .get("feedback")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("retry limit exhausted");
                    let short_fb: String = fb.chars().take(240).collect();
                    bridge_state.emit_webhook_event(
                        "subtask_blocked",
                        format!("Subtask blocked (retries exhausted): {st_id} in {gid}"),
                        format!(
                            "goal_id={gid} | subtask_id={st_id} | owner={owner} | reason={short_fb} | action: open Goals drawer to [+1 Retry] or [Accept & Unblock]"
                        ),
                        ws.data.clone(),
                    );
                }
                Ok(HubEvent::WorldStimulus(ws))
                    if ws.trajectory_kind == "goal_budget_exceeded"
                        || ws.trajectory_kind == "goal_budget_warning" =>
                {
                    let gid = ws
                        .data
                        .get("goal_id")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unknown");
                    let spent = ws
                        .data
                        .get("spent_usd")
                        .and_then(serde_json::Value::as_f64)
                        .unwrap_or(0.0);
                    let cap = ws
                        .data
                        .get("hard_usd")
                        .and_then(serde_json::Value::as_f64)
                        .unwrap_or(0.0);
                    let is_hard = ws.trajectory_kind == "goal_budget_exceeded";
                    bridge_state.emit_webhook_event(
                        if is_hard {
                            "goal_budget_exceeded"
                        } else {
                            "goal_budget_warning"
                        },
                        if is_hard {
                            format!("Goal {gid} paused: USD budget cap reached (${spent:.2} / ${cap:.2})")
                        } else {
                            format!("Goal {gid} budget warning (${spent:.2})")
                        },
                        format!("goal_id={gid} | spent_usd={spent:.4} | hard_usd={cap:.2}"),
                        ws.data.clone(),
                    );
                }
                Ok(HubEvent::WorldStimulus(ws)) if ws.trajectory_kind == "human_notice" => {
                    let from_id = ws
                        .data
                        .get("from_node_id")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or(ws.target_node_id.as_str());
                    let title = ws
                        .data
                        .get("title")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("Agent notice");
                    let message = ws
                        .data
                        .get("message")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    let urgency = ws
                        .data
                        .get("urgency")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("info");
                    bridge_state.emit_webhook_event(
                        "agent_notify_human",
                        format!("[{from_id} · {urgency}] {title}"),
                        message.to_string(),
                        ws.data.clone(),
                    );
                }
                Ok(HubEvent::NodeState(sc))
                    if should_emit_node_offline_alert(
                        sc.prev_state,
                        sc.next_state,
                        sc.reason_code,
                    ) =>
                {
                    let reason = offline_reason_text(sc.reason_code);
                    bridge_state.emit_webhook_event(
                        "node_alert",
                        format!("Node {} went offline ({reason})", sc.node_id),
                        format!(
                            "node_id={} | prev_state={} | reason_code={}",
                            sc.node_id, sc.prev_state as u8, sc.reason_code as u16
                        ),
                        json!({
                            "node_id": sc.node_id,
                            "prev_state": sc.prev_state as u8,
                            "reason_code": sc.reason_code as u16,
                            "reason": reason,
                        }),
                    );
                }
                Ok(HubEvent::NodeState(sc))
                    if sc.next_state == LifecycleState::Idle
                        && matches!(
                            sc.prev_state,
                            LifecycleState::Offline | LifecycleState::Unregistered
                        ) =>
                {
                    bridge_state.emit_webhook_event(
                        "node_online",
                        format!("Node {} is online and ready", sc.node_id),
                        format!(
                            "node_id={} | prev_state={}",
                            sc.node_id, sc.prev_state as u8
                        ),
                        json!({
                            "node_id": sc.node_id,
                            "prev_state": sc.prev_state as u8,
                            "reason_code": sc.reason_code as u16,
                        }),
                    );
                }
                Ok(_) => {}
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    });

    tokio::spawn(async move {
        let mut ticker = interval(Duration::from_secs(cfg.tick_interval_sec.max(1)));
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        // Consume the immediate first tick so sweeps run after each full interval.
        ticker.tick().await;

        let decay_interval_i64 = i64::try_from(cfg.decay_interval_sec).unwrap_or(i64::MAX);
        let retention_interval_i64 =
            i64::try_from(DEFAULT_RETENTION_SWEEP_INTERVAL_SEC).unwrap_or(21_600);
        let mut last_decay_ts = state.now_ts();
        let mut last_retention_ts = state.now_ts();

        loop {
            ticker.tick().await;
            let now_ts = state.now_ts();
            let expired_guests = crate::access::sweep_expired_guest_passes(&state, now_ts);
            if expired_guests > 0 {
                tracing::info!(expired_guests, "maintenance_expired_guest_passes_swept");
            }
            match state.sweep_heartbeat_timeouts(now_ts, cfg.heartbeat_timeout_sec) {
                Ok(changes) if !changes.is_empty() => {
                    tracing::info!(
                        timed_out_count = changes.len(),
                        "maintenance_heartbeat_timeout_sweep"
                    );
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(
                        err_code = err as u16,
                        "maintenance_heartbeat_timeout_sweep_failed"
                    );
                }
            }
            let sleep_state = Arc::clone(&state);
            match tokio::task::spawn_blocking(move || sleep_state.sweep_idle_sleep(now_ts)).await {
                Ok(Ok(changes)) if !changes.is_empty() => {
                    tracing::info!(slept_count = changes.len(), "maintenance_idle_sleep_sweep");
                }
                Ok(Ok(_)) => {}
                Ok(Err(err)) => {
                    tracing::warn!(err_code = err as u16, "maintenance_idle_sleep_sweep_failed");
                }
                Err(join_err) => {
                    tracing::warn!(error = %join_err, "maintenance_idle_sleep_task_failed");
                }
            }
            match state.sweep_pending_memory_consolidations(now_ts) {
                Ok(dispatched) if dispatched > 0 => {
                    tracing::info!(dispatched, "maintenance_memory_consolidation_dispatched");
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(
                        err_code = err as u16,
                        "maintenance_memory_consolidation_sweep_failed"
                    );
                }
            }
            if now_ts.saturating_sub(last_decay_ts) >= decay_interval_i64 {
                match state.run_memory_decay_sweep(now_ts) {
                    Ok(demoted) => {
                        tracing::debug!(demoted, "maintenance_memory_decay_sweep");
                    }
                    Err(err) => {
                        tracing::warn!(
                            err_code = err as u16,
                            "maintenance_memory_decay_sweep_failed"
                        );
                    }
                }
                last_decay_ts = now_ts;
            }
            if now_ts.saturating_sub(last_retention_ts) >= retention_interval_i64 {
                let policy = state.engine().get_retention_policy();
                let pass_purge = if policy.inactive_pass_retention_days > 0 {
                    crate::access::purge_inactive_access_passes(
                        &state,
                        Some(i64::from(policy.inactive_pass_retention_days) * 86_400),
                        now_ts,
                    )
                    .ok()
                } else {
                    None
                };
                match state.engine().prune_storage(now_ts, false) {
                    Ok(mut report) => {
                        if let Some(pp) = pass_purge {
                            report.pruned_passes = pp.deleted_passes;
                            report.pruned_renewals = pp.deleted_renewals;
                            report.purged_guest_nodes = pp.purged_guest_nodes;
                        }
                        if report.pruned_events > 0
                            || report.pruned_artifacts > 0
                            || report.pruned_proposals > 0
                            || report.pruned_cold_cards > 0
                            || report.pruned_passes > 0
                            || report.pruned_orphan_synapses > 0
                        {
                            tracing::info!(
                                pruned_events = report.pruned_events,
                                pruned_artifacts = report.pruned_artifacts,
                                pruned_passes = report.pruned_passes,
                                pruned_orphan_synapses = report.pruned_orphan_synapses,
                                "maintenance_storage_retention_sweep"
                            );
                        }
                    }
                    Err(err) => {
                        tracing::warn!(
                            err_code = err as u16,
                            "maintenance_storage_retention_sweep_failed"
                        );
                    }
                }
                last_retention_ts = now_ts;
            }
            match state.sweep_approval_timeouts(now_ts) {
                Ok(resolved) if resolved > 0 => {
                    tracing::info!(resolved, "maintenance_approval_timeout_sweep");
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(
                        err_code = err as u16,
                        "maintenance_approval_timeout_sweep_failed"
                    );
                }
            }
            match state.sweep_scheduled_tasks(now_ts) {
                Ok(outcome) if !outcome.dispatches.is_empty() => {
                    tracing::info!(
                        dispatched = outcome.dispatches.len(),
                        "maintenance_scheduled_tasks_sweep"
                    );
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(
                        err_code = err as u16,
                        "maintenance_scheduled_tasks_sweep_failed"
                    );
                }
            }
            let _ = crate::decision::suggest_and_assign_goal_subtasks(&state, None).await;
            match state.sweep_goal_boards(now_ts) {
                Ok(outcome)
                    if !outcome.dispatches.is_empty()
                        || !outcome.completed_goal_ids.is_empty()
                        || !outcome.failed_goal_ids.is_empty() =>
                {
                    tracing::info!(
                        dispatched = outcome.dispatches.len(),
                        completed = outcome.completed_goal_ids.len(),
                        failed = outcome.failed_goal_ids.len(),
                        "maintenance_goal_boards_sweep"
                    );
                    for gid in outcome
                        .completed_goal_ids
                        .iter()
                        .chain(outcome.failed_goal_ids.iter())
                    {
                        let _ = state.emit_goal_terminal_webhook(gid, now_ts);
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(
                        err_code = err as u16,
                        "maintenance_goal_boards_sweep_failed"
                    );
                }
            }
            match state.sweep_world_laws(false, now_ts) {
                Ok(summary)
                    if summary
                        .get("applied_laws")
                        .and_then(serde_json::Value::as_array)
                        .is_some_and(|a| !a.is_empty()) =>
                {
                    tracing::info!(
                        applied = summary["applied_laws"].as_array().map_or(0, Vec::len),
                        alerts = summary["alerts_dispatched"].as_u64().unwrap_or(0),
                        "maintenance_world_laws_sweep"
                    );
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(err_code = err as u16, "maintenance_world_laws_sweep_failed");
                }
            }
            match state.sweep_timed_out_recoveries(now_ts) {
                Ok(expired) if expired > 0 => {
                    tracing::warn!(expired, "maintenance_recovery_confirm_timeouts_escalated");
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(
                        err_code = err as u16,
                        "maintenance_recovery_confirm_timeout_sweep_failed"
                    );
                }
            }
            let swept_im = crate::channels::inbound::sweep_orphaned_channel_replies(&state, now_ts);
            if swept_im > 0 {
                tracing::info!(swept_im, "maintenance_orphaned_channel_replies_swept");
            }
            for drained in state.engine().collect_newly_completed_drains(now_ts) {
                state.emit_webhook_event(
                    "node_drain_completed",
                    format!("Node {} handover complete", drained.node_id),
                    format!(
                        "Node `{}` finished handing off all active subtasks (reason: `{}`) and is now safe to go offline.",
                        drained.node_id, drained.reason
                    ),
                    serde_json::json!({
                        "node_id": drained.node_id,
                        "from_node_id": drained.node_id,
                        "reason": drained.reason,
                    }),
                );
            }
            if cfg.turn_stall_alert_sec > 0 {
                match state.sweep_execution_stalls(now_ts) {
                    Ok(alerted) if alerted > 0 => {
                        tracing::warn!(alerted, "maintenance_execution_stall_alerts_emitted");
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!(
                            err_code = err as u16,
                            "maintenance_execution_stall_sweep_failed"
                        );
                    }
                }
            }
            if let Some(cost_alert) = state.check_daily_cost_guardrail(now_ts) {
                tracing::warn!(
                    hard_cap = cost_alert.hard_cap_triggered,
                    spent_usd = cost_alert.spent_usd,
                    threshold_usd = cost_alert.threshold_usd,
                    "maintenance_daily_cost_guardrail_triggered"
                );
            }
            if cfg.autonomous_pulse_sec > 0 {
                match state.run_autonomous_pulse(now_ts, cfg.autonomous_pulse_sec) {
                    Ok(pulsed) if pulsed > 0 => {
                        tracing::info!(pulsed, "maintenance_autonomous_world_pulse");
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!(
                            err_code = err as u16,
                            "maintenance_autonomous_world_pulse_failed"
                        );
                    }
                }
            }
        }
    })
}

fn should_emit_node_offline_alert(
    prev_state: LifecycleState,
    next_state: LifecycleState,
    reason_code: ReasonCode,
) -> bool {
    if reason_code == ReasonCode::QuotaExhausted {
        return true;
    }
    next_state == LifecycleState::Offline
        && !matches!(
            prev_state,
            LifecycleState::Offline | LifecycleState::Unregistered | LifecycleState::Offboarded
        )
}

fn offline_reason_text(reason_code: ReasonCode) -> &'static str {
    match reason_code {
        ReasonCode::QuotaExhausted => "daily_budget_or_quota_exhausted (201)",
        ReasonCode::GracefulDisconnect => "graceful_disconnect (301)",
        ReasonCode::HeartbeatTimeout => "heartbeat_timeout (302)",
        _ => "disconnected",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maintenance_config_defaults_and_parser_validate_positive_values() -> Result<(), ErrCode> {
        let def = MaintenanceConfig::default();
        assert_eq!(def.tick_interval_sec, 10);
        assert_eq!(def.heartbeat_timeout_sec, 90);
        assert_eq!(def.decay_interval_sec, 3_600);

        assert_eq!(parse_positive_u64_opt(None, 42)?, 42);
        assert_eq!(parse_positive_u64_opt(Some("  "), 42)?, 42);
        assert_eq!(parse_positive_u64_opt(Some("15"), 42)?, 15);
        assert_eq!(
            parse_positive_u64_opt(Some("0"), 42),
            Err(ErrCode::InvalidPayload)
        );
        assert_eq!(
            parse_positive_u64_opt(Some("bad"), 42),
            Err(ErrCode::InvalidPayload)
        );
        Ok(())
    }

    #[test]
    fn node_offline_alert_fires_for_graceful_and_timeout_disconnects() {
        assert!(should_emit_node_offline_alert(
            LifecycleState::Idle,
            LifecycleState::Offline,
            ReasonCode::GracefulDisconnect,
        ));
        assert!(should_emit_node_offline_alert(
            LifecycleState::Busy,
            LifecycleState::Offline,
            ReasonCode::HeartbeatTimeout,
        ));
        assert!(should_emit_node_offline_alert(
            LifecycleState::Sleeping,
            LifecycleState::Offline,
            ReasonCode::GracefulDisconnect,
        ));
        assert!(should_emit_node_offline_alert(
            LifecycleState::Idle,
            LifecycleState::Blocked,
            ReasonCode::QuotaExhausted,
        ));
        assert!(!should_emit_node_offline_alert(
            LifecycleState::Offline,
            LifecycleState::Offline,
            ReasonCode::GracefulDisconnect,
        ));
        assert!(!should_emit_node_offline_alert(
            LifecycleState::Unregistered,
            LifecycleState::Offline,
            ReasonCode::GracefulDisconnect,
        ));
        assert_eq!(
            offline_reason_text(ReasonCode::GracefulDisconnect),
            "graceful_disconnect (301)"
        );
        assert_eq!(
            offline_reason_text(ReasonCode::HeartbeatTimeout),
            "heartbeat_timeout (302)"
        );
        assert_eq!(
            offline_reason_text(ReasonCode::QuotaExhausted),
            "daily_budget_or_quota_exhausted (201)"
        );
    }
}
