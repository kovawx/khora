//! Background 24/7 maintenance loop for `khorad`:
//! heartbeat watchdog (`reason=302`), idle auto-sleep (`2 -> 5`), and periodic 0-Token memory decay.

use std::collections::{BTreeMap, VecDeque};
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

/// Default offline alert debounce delay in seconds (`KHORA_NODE_OFFLINE_DEBOUNCE_SEC`; absorbs brief reconnects/restarts).
pub const DEFAULT_NODE_OFFLINE_DEBOUNCE_SEC: u64 = 15;

/// Default online alert debounce delay in seconds (`KHORA_NODE_ONLINE_DEBOUNCE_SEC`; symmetric with offline debounce so brief connect-and-drop blips never emit false online notices).
pub const DEFAULT_NODE_ONLINE_DEBOUNCE_SEC: u64 = 15;

/// Default Hub startup grace window in seconds (`KHORA_NODE_STARTUP_GRACE_SEC`; suppresses false `node_online` bursts when existing nodes reconnect right after a Hub restart).
pub const DEFAULT_NODE_STARTUP_GRACE_SEC: u64 = 30;

/// Default sliding window in seconds for detecting node connection flapping (`KHORA_NODE_FLAP_WINDOW_SEC`).
pub const DEFAULT_NODE_FLAP_WINDOW_SEC: u64 = 120;

/// Default offline transition count inside the flap window before muting individual alerts (`KHORA_NODE_FLAP_THRESHOLD`; `0` disables).
pub const DEFAULT_NODE_FLAP_THRESHOLD: usize = 3;

/// Default cooldown in seconds between aggregated flapping alerts per node (`KHORA_NODE_FLAP_COOLDOWN_SEC`).
pub const DEFAULT_NODE_FLAP_COOLDOWN_SEC: u64 = 300;

/// Default continuous online duration in seconds required to exit flapping suppression (`KHORA_NODE_FLAP_STABLE_SEC`).
pub const DEFAULT_NODE_FLAP_STABLE_SEC: u64 = 120;

/// Timing configuration for the `khorad` background maintenance task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaintenanceConfig {
    pub tick_interval_sec: u64,
    pub heartbeat_timeout_sec: u64,
    pub decay_interval_sec: u64,
    pub autonomous_pulse_sec: u64,
    pub turn_stall_alert_sec: u64,
    pub node_offline_debounce_sec: u64,
    pub node_online_debounce_sec: u64,
    pub node_startup_grace_sec: u64,
    pub node_flap_window_sec: u64,
    pub node_flap_threshold: usize,
    pub node_flap_cooldown_sec: u64,
    pub node_flap_stable_sec: u64,
}

impl Default for MaintenanceConfig {
    fn default() -> Self {
        Self {
            tick_interval_sec: DEFAULT_MAINT_TICK_SEC,
            heartbeat_timeout_sec: DEFAULT_HEARTBEAT_TIMEOUT_SEC,
            decay_interval_sec: DEFAULT_DECAY_INTERVAL_SEC,
            autonomous_pulse_sec: DEFAULT_AUTONOMOUS_PULSE_SEC,
            turn_stall_alert_sec: DEFAULT_TURN_STALL_ALERT_SEC,
            node_offline_debounce_sec: DEFAULT_NODE_OFFLINE_DEBOUNCE_SEC,
            node_online_debounce_sec: DEFAULT_NODE_ONLINE_DEBOUNCE_SEC,
            node_startup_grace_sec: DEFAULT_NODE_STARTUP_GRACE_SEC,
            node_flap_window_sec: DEFAULT_NODE_FLAP_WINDOW_SEC,
            node_flap_threshold: DEFAULT_NODE_FLAP_THRESHOLD,
            node_flap_cooldown_sec: DEFAULT_NODE_FLAP_COOLDOWN_SEC,
            node_flap_stable_sec: DEFAULT_NODE_FLAP_STABLE_SEC,
        }
    }
}

impl MaintenanceConfig {
    /// Parses `KHORA_MAINT_TICK_SEC`, `KHORA_HEARTBEAT_TIMEOUT_SEC`, `KHORA_DECAY_INTERVAL_SEC`,
    /// optional `KHORA_AUTONOMOUS_PULSE_SEC`, `KHORA_TURN_STALL_ALERT_SEC`, and node presence
    /// debounce / flap suppression settings.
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
        let pulse = parse_nonneg_u64_opt(
            env::var("KHORA_AUTONOMOUS_PULSE_SEC").ok().as_deref(),
            DEFAULT_AUTONOMOUS_PULSE_SEC,
        )?;
        let turn_stall = parse_nonneg_u64_opt(
            env::var("KHORA_TURN_STALL_ALERT_SEC").ok().as_deref(),
            DEFAULT_TURN_STALL_ALERT_SEC,
        )?;
        let node_offline_debounce_sec = parse_nonneg_u64_opt(
            env::var("KHORA_NODE_OFFLINE_DEBOUNCE_SEC").ok().as_deref(),
            DEFAULT_NODE_OFFLINE_DEBOUNCE_SEC,
        )?;
        let node_online_debounce_sec = parse_nonneg_u64_opt(
            env::var("KHORA_NODE_ONLINE_DEBOUNCE_SEC").ok().as_deref(),
            DEFAULT_NODE_ONLINE_DEBOUNCE_SEC,
        )?;
        let node_startup_grace_sec = parse_nonneg_u64_opt(
            env::var("KHORA_NODE_STARTUP_GRACE_SEC").ok().as_deref(),
            DEFAULT_NODE_STARTUP_GRACE_SEC,
        )?;
        let node_flap_window_sec = parse_positive_u64_opt(
            env::var("KHORA_NODE_FLAP_WINDOW_SEC").ok().as_deref(),
            DEFAULT_NODE_FLAP_WINDOW_SEC,
        )?;
        let node_flap_threshold = usize::try_from(parse_nonneg_u64_opt(
            env::var("KHORA_NODE_FLAP_THRESHOLD").ok().as_deref(),
            DEFAULT_NODE_FLAP_THRESHOLD as u64,
        )?)
        .map_err(|_| ErrCode::InvalidPayload)?;
        let node_flap_cooldown_sec = parse_positive_u64_opt(
            env::var("KHORA_NODE_FLAP_COOLDOWN_SEC").ok().as_deref(),
            DEFAULT_NODE_FLAP_COOLDOWN_SEC,
        )?;
        let node_flap_stable_sec = parse_positive_u64_opt(
            env::var("KHORA_NODE_FLAP_STABLE_SEC").ok().as_deref(),
            DEFAULT_NODE_FLAP_STABLE_SEC,
        )?;
        Ok(Self {
            tick_interval_sec: tick,
            heartbeat_timeout_sec: hb_timeout,
            decay_interval_sec: decay,
            autonomous_pulse_sec: pulse,
            turn_stall_alert_sec: turn_stall,
            node_offline_debounce_sec,
            node_online_debounce_sec,
            node_startup_grace_sec,
            node_flap_window_sec,
            node_flap_threshold,
            node_flap_cooldown_sec,
            node_flap_stable_sec,
        })
    }
}

fn parse_nonneg_u64_opt(raw: Option<&str>, default_val: u64) -> Result<u64, ErrCode> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default_val);
    };
    s.parse::<u64>().map_err(|_| ErrCode::InvalidPayload)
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
    if cfg.turn_stall_alert_sec > 0 {
        let mut stall_policy = state.engine().stall_policy();
        stall_policy.generic_stall_alert_sec = cfg.turn_stall_alert_sec;
        let _ = state.engine().set_stall_policy(stall_policy);
    }
    let bridge_state = Arc::clone(&state);
    let presence_cfg = NodePresenceGuardConfig::from_maintenance(&cfg);
    tokio::spawn(async move {
        let mut rx = bridge_state.engine().events().subscribe();
        let mut presence_guard = NodePresenceAlertGuard::new(presence_cfg, bridge_state.now_ts());
        let mut presence_ticker = interval(Duration::from_secs(2));
        presence_ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        presence_ticker.tick().await;
        loop {
            let received = tokio::select! {
                ev = rx.recv() => Some(ev),
                _ = presence_ticker.tick() => {
                    let now_ts = bridge_state.now_ts();
                    for notice in presence_guard.flush_due(now_ts) {
                        emit_presence_notice(&bridge_state, notice);
                    }
                    None
                }
            };
            let Some(received) = received else {
                continue;
            };
            match received {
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
                Ok(HubEvent::WorldStimulus(ws)) if ws.trajectory_kind == "subtask_needs_decision" => {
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
                    let rounds = ws
                        .data
                        .get("review_rounds")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0);
                    let max_rounds = ws
                        .data
                        .get("max_review_rounds")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(4);
                    let brief = ws
                        .data
                        .get("decision_brief")
                        .and_then(serde_json::Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            format!(
                                "Review checkpoint reached for `{st_id}` ({rounds}/{max_rounds} rounds) in `{gid}`. Reply `/continue 2 [directive]`, `/accept`, or `/drop`."
                            )
                        });
                    bridge_state.emit_webhook_event(
                        "subtask_needs_decision",
                        format!("Review Checkpoint (Needs Decision): {st_id} ({rounds}/{max_rounds})"),
                        brief,
                        ws.data.clone(),
                    );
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
                Ok(HubEvent::NodeState(sc)) => {
                    let now_ts = bridge_state.now_ts();
                    for notice in presence_guard.on_node_state(
                        &sc.node_id,
                        sc.prev_state,
                        sc.next_state,
                        sc.reason_code,
                        now_ts,
                    ) {
                        emit_presence_notice(&bridge_state, notice);
                    }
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

fn emit_presence_notice(state: &HubState, notice: PresenceWebhookEvent) {
    let is_online = notice.event == "node_online";
    let peer_node_id = notice
        .data
        .get("node_id")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    state.emit_webhook_event(notice.event, notice.title, notice.summary, notice.data);
    // Only emit peer_online world stimulus after the presence guard confirms a stable
    // online transition (post startup grace + online debounce + flap guard) AND the node
    // is not actively draining for handoff/offline shutdown.
    if is_online
        && let Some(node_id) = peer_node_id
        && !state.engine().is_node_draining(&node_id)
    {
        state.notify_peers_of_world_event(
            &node_id,
            khora_proto::StimulusKind::PeerEnteredRoom,
            None,
            serde_json::json!({
                "event": "peer_online",
                "peer_node_id": node_id,
            }),
            900,
        );
    }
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

/// Configuration for `NodePresenceAlertGuard` (symmetric offline/online debounce + flapping suppression).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NodePresenceGuardConfig {
    offline_debounce_sec: i64,
    online_debounce_sec: i64,
    startup_grace_sec: i64,
    flap_window_sec: i64,
    flap_threshold: usize,
    flap_cooldown_sec: i64,
    flap_stable_sec: i64,
}

impl NodePresenceGuardConfig {
    fn from_maintenance(cfg: &MaintenanceConfig) -> Self {
        Self {
            offline_debounce_sec: i64::try_from(cfg.node_offline_debounce_sec).unwrap_or(i64::MAX),
            online_debounce_sec: i64::try_from(cfg.node_online_debounce_sec).unwrap_or(i64::MAX),
            startup_grace_sec: i64::try_from(cfg.node_startup_grace_sec).unwrap_or(i64::MAX),
            flap_window_sec: i64::try_from(cfg.node_flap_window_sec).unwrap_or(i64::MAX),
            flap_threshold: cfg.node_flap_threshold,
            flap_cooldown_sec: i64::try_from(cfg.node_flap_cooldown_sec).unwrap_or(i64::MAX),
            flap_stable_sec: i64::try_from(cfg.node_flap_stable_sec).unwrap_or(i64::MAX),
        }
    }
}

/// Outbound webhook payload produced by `NodePresenceAlertGuard`.
#[derive(Debug, Clone, PartialEq)]
struct PresenceWebhookEvent {
    event: &'static str,
    title: String,
    summary: String,
    data: serde_json::Value,
}

#[derive(Debug, Clone, Copy)]
struct PendingOfflineAlert {
    due_ts: i64,
    prev_state: u8,
    reason_code: u16,
    reason: &'static str,
}

#[derive(Debug, Clone, Copy)]
struct PendingOnlineAlert {
    due_ts: i64,
    prev_state: u8,
    reason_code: u16,
}

#[derive(Debug, Default)]
struct NodePresenceState {
    recent_offline_ts: VecDeque<i64>,
    pending_offline: Option<PendingOfflineAlert>,
    pending_online: Option<PendingOnlineAlert>,
    announced_offline: bool,
    flapping: bool,
    last_flap_alert_ts: Option<i64>,
    suppressed_transitions: u32,
    online_since_ts: Option<i64>,
    last_quota_alert_ts: Option<i64>,
}

/// Anti-storm guard for `node_alert` and `node_online` webhooks.
///
/// 1. Symmetrically debounces transient disconnects (`offline_debounce_sec`) and transient
///    reconnects (`online_debounce_sec`) so brief restarts, upgrades, or connect-and-drop blips
///    produce zero channel noise.
/// 2. Suppresses false `node_online` bursts during Hub restart (`startup_grace_sec`) when
///    already-registered nodes automatically reconnect without any prior offline alert.
/// 3. Detects rapid flapping (`>= flap_threshold` disconnects within `flap_window_sec`),
///    emits a single aggregated flapping `node_alert` (rate-limited by `flap_cooldown_sec`),
///    and mutes individual offline/online pings until the node stays continuously online for
///    `flap_stable_sec`, at which point a single recovery `node_online` is emitted.
#[derive(Debug)]
struct NodePresenceAlertGuard {
    cfg: NodePresenceGuardConfig,
    started_at_ts: i64,
    nodes: BTreeMap<String, NodePresenceState>,
}

impl NodePresenceAlertGuard {
    fn new(cfg: NodePresenceGuardConfig, started_at_ts: i64) -> Self {
        Self {
            cfg,
            started_at_ts,
            nodes: BTreeMap::new(),
        }
    }

    fn on_node_state(
        &mut self,
        node_id: &str,
        prev_state: LifecycleState,
        next_state: LifecycleState,
        reason_code: ReasonCode,
        now_ts: i64,
    ) -> Vec<PresenceWebhookEvent> {
        let mut out = Vec::new();
        let entry = self.nodes.entry(node_id.to_string()).or_default();

        if reason_code == ReasonCode::QuotaExhausted {
            let cooldown_ok = entry
                .last_quota_alert_ts
                .is_none_or(|t| now_ts.saturating_sub(t) >= self.cfg.flap_cooldown_sec);
            if cooldown_ok {
                entry.last_quota_alert_ts = Some(now_ts);
                let reason = offline_reason_text(reason_code);
                out.push(PresenceWebhookEvent {
                    event: "node_alert",
                    title: format!("Node {node_id} paused ({reason})"),
                    summary: format!(
                        "node_id={node_id} | prev_state={} | reason_code={}",
                        prev_state as u8, reason_code as u16
                    ),
                    data: json!({
                        "node_id": node_id,
                        "prev_state": prev_state as u8,
                        "reason_code": reason_code as u16,
                        "reason": reason,
                    }),
                });
            }
            return out;
        }

        if should_emit_node_offline_alert(prev_state, next_state, reason_code) {
            entry.online_since_ts = None;
            let cancelled_pending_online = entry.pending_online.take().is_some();
            let cutoff = now_ts.saturating_sub(self.cfg.flap_window_sec);
            while entry
                .recent_offline_ts
                .front()
                .is_some_and(|&ts| ts < cutoff)
            {
                let _ = entry.recent_offline_ts.pop_front();
            }
            entry.recent_offline_ts.push_back(now_ts);

            let reason = offline_reason_text(reason_code);
            let flap_triggered =
                self.cfg.flap_threshold > 0 && entry.recent_offline_ts.len() >= self.cfg.flap_threshold;

            if flap_triggered || entry.flapping {
                entry.flapping = true;
                entry.pending_offline = None;
                entry.pending_online = None;
                let cooldown_ok = entry
                    .last_flap_alert_ts
                    .is_none_or(|t| now_ts.saturating_sub(t) >= self.cfg.flap_cooldown_sec);
                if flap_triggered && cooldown_ok {
                    let count = entry.recent_offline_ts.len();
                    entry.last_flap_alert_ts = Some(now_ts);
                    entry.announced_offline = true;
                    entry.suppressed_transitions = 0;
                    out.push(PresenceWebhookEvent {
                        event: "node_alert",
                        title: format!(
                            "Node {node_id} is flapping ({count}x in {}s; alerts muted)",
                            self.cfg.flap_window_sec
                        ),
                        summary: format!(
                            "node_id={node_id} | disconnects={count} | window_sec={} | reason={reason} | individual online/offline alerts muted until connection stabilizes",
                            self.cfg.flap_window_sec
                        ),
                        data: json!({
                            "node_id": node_id,
                            "prev_state": prev_state as u8,
                            "reason_code": reason_code as u16,
                            "reason": reason,
                            "flapping": true,
                            "flap_count": count,
                            "window_sec": self.cfg.flap_window_sec,
                        }),
                    });
                } else {
                    entry.suppressed_transitions = entry.suppressed_transitions.saturating_add(1);
                }
                return out;
            }

            if cancelled_pending_online {
                // Node dropped again before its online notice matured: cancel the false online
                // notice without emitting an unpaired or duplicate offline alert.
                return out;
            }

            if self.cfg.offline_debounce_sec <= 0 {
                entry.announced_offline = true;
                out.push(PresenceWebhookEvent {
                    event: "node_alert",
                    title: format!("Node {node_id} went offline ({reason})"),
                    summary: format!(
                        "node_id={node_id} | prev_state={} | reason_code={}",
                        prev_state as u8, reason_code as u16
                    ),
                    data: json!({
                        "node_id": node_id,
                        "prev_state": prev_state as u8,
                        "reason_code": reason_code as u16,
                        "reason": reason,
                    }),
                });
            } else {
                entry.pending_offline = Some(PendingOfflineAlert {
                    due_ts: now_ts.saturating_add(self.cfg.offline_debounce_sec),
                    prev_state: prev_state as u8,
                    reason_code: reason_code as u16,
                    reason,
                });
            }
            return out;
        }

        let came_online = matches!(
            next_state,
            LifecycleState::Idle | LifecycleState::Busy | LifecycleState::Sleeping
        ) && matches!(
            prev_state,
            LifecycleState::Offline | LifecycleState::Unregistered
        );

        if came_online {
            entry.online_since_ts = Some(now_ts);
            if entry.flapping {
                entry.suppressed_transitions = entry.suppressed_transitions.saturating_add(1);
                return out;
            }
            if entry.pending_offline.take().is_some() {
                // Transient disconnect resolved inside the debounce window: stay silent.
                return out;
            }
            let in_startup_grace = prev_state == LifecycleState::Offline
                && !entry.announced_offline
                && self.cfg.startup_grace_sec > 0
                && now_ts.saturating_sub(self.started_at_ts) < self.cfg.startup_grace_sec;
            if in_startup_grace {
                // Existing node reconnected right after a Hub restart (no prior offline alert):
                // treat as silent seamless recovery instead of flooding online notices.
                return out;
            }
            if matches!(next_state, LifecycleState::Idle | LifecycleState::Busy) {
                if self.cfg.online_debounce_sec <= 0 {
                    entry.announced_offline = false;
                    out.push(PresenceWebhookEvent {
                        event: "node_online",
                        title: format!("Node {node_id} is online and ready"),
                        summary: format!("node_id={node_id} | prev_state={}", prev_state as u8),
                        data: json!({
                            "node_id": node_id,
                            "prev_state": prev_state as u8,
                            "reason_code": reason_code as u16,
                        }),
                    });
                } else {
                    entry.pending_online = Some(PendingOnlineAlert {
                        due_ts: now_ts.saturating_add(self.cfg.online_debounce_sec),
                        prev_state: prev_state as u8,
                        reason_code: reason_code as u16,
                    });
                }
            }
        }

        out
    }

    fn flush_due(&mut self, now_ts: i64) -> Vec<PresenceWebhookEvent> {
        let mut out = Vec::new();
        for (node_id, entry) in &mut self.nodes {
            if let Some(pending) = entry.pending_offline
                && now_ts >= pending.due_ts
            {
                entry.pending_offline = None;
                entry.announced_offline = true;
                out.push(PresenceWebhookEvent {
                    event: "node_alert",
                    title: format!("Node {node_id} went offline ({})", pending.reason),
                    summary: format!(
                        "node_id={node_id} | prev_state={} | reason_code={}",
                        pending.prev_state, pending.reason_code
                    ),
                    data: json!({
                        "node_id": node_id,
                        "prev_state": pending.prev_state,
                        "reason_code": pending.reason_code,
                        "reason": pending.reason,
                    }),
                });
            }

            if let Some(pending_on) = entry.pending_online
                && now_ts >= pending_on.due_ts
            {
                entry.pending_online = None;
                entry.announced_offline = false;
                out.push(PresenceWebhookEvent {
                    event: "node_online",
                    title: format!("Node {node_id} is online and ready"),
                    summary: format!("node_id={node_id} | prev_state={}", pending_on.prev_state),
                    data: json!({
                        "node_id": node_id,
                        "prev_state": pending_on.prev_state,
                        "reason_code": pending_on.reason_code,
                    }),
                });
            }

            if entry.flapping
                && let Some(since) = entry.online_since_ts
                && now_ts.saturating_sub(since) >= self.cfg.flap_stable_sec
            {
                entry.flapping = false;
                entry.announced_offline = false;
                entry.recent_offline_ts.clear();
                let suppressed = std::mem::take(&mut entry.suppressed_transitions);
                out.push(PresenceWebhookEvent {
                    event: "node_online",
                    title: format!("Node {node_id} connection stabilized"),
                    summary: format!(
                        "node_id={node_id} | recovered from flapping ({suppressed} suppressed transitions)"
                    ),
                    data: json!({
                        "node_id": node_id,
                        "prev_state": LifecycleState::Offline as u8,
                        "reason_code": ReasonCode::Normal as u16,
                        "recovered_from_flapping": true,
                        "suppressed_transitions": suppressed,
                    }),
                });
            }
        }
        out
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

    #[test]
    fn presence_guard_suppresses_brief_reconnect_blip_and_alerts_real_outage() {
        let mut guard = NodePresenceAlertGuard::new(
            NodePresenceGuardConfig::from_maintenance(&MaintenanceConfig::default()),
            0,
        );

        // 1) Transient 5s reconnect inside the 15s debounce window -> 0 notifications.
        assert!(
            guard
                .on_node_state(
                    "n_deepseek",
                    LifecycleState::Idle,
                    LifecycleState::Offline,
                    ReasonCode::GracefulDisconnect,
                    1_000,
                )
                .is_empty()
        );
        assert!(guard.flush_due(1_004).is_empty());
        assert!(
            guard
                .on_node_state(
                    "n_deepseek",
                    LifecycleState::Offline,
                    LifecycleState::Idle,
                    ReasonCode::Normal,
                    1_005,
                )
                .is_empty()
        );
        assert!(guard.flush_due(1_020).is_empty());

        // 2) Persistent outage (>= 15s) -> 1 offline alert + 1 symmetrically debounced online recovery alert.
        assert!(
            guard
                .on_node_state(
                    "n_gemini",
                    LifecycleState::Busy,
                    LifecycleState::Offline,
                    ReasonCode::HeartbeatTimeout,
                    2_000,
                )
                .is_empty()
        );
        assert!(guard.flush_due(2_014).is_empty());
        let due = guard.flush_due(2_015);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].event, "node_alert");
        assert!(due[0].title.contains("n_gemini"));

        assert!(
            guard
                .on_node_state(
                    "n_gemini",
                    LifecycleState::Offline,
                    LifecycleState::Idle,
                    ReasonCode::Normal,
                    2_100,
                )
                .is_empty()
        );
        assert!(guard.flush_due(2_114).is_empty());
        let rec = guard.flush_due(2_115);
        assert_eq!(rec.len(), 1);
        assert_eq!(rec[0].event, "node_online");
        assert!(rec[0].title.contains("n_gemini"));
    }

    #[test]
    fn presence_guard_suppresses_hub_startup_reconnect_flood_and_short_online_blips() {
        let mut guard = NodePresenceAlertGuard::new(
            NodePresenceGuardConfig::from_maintenance(&MaintenanceConfig::default()),
            1_000,
        );

        // 1) Existing node reconnecting within 30s of Hub restart -> 0 bogus online notices.
        assert!(
            guard
                .on_node_state(
                    "n_mac_codex",
                    LifecycleState::Offline,
                    LifecycleState::Idle,
                    ReasonCode::Normal,
                    1_003,
                )
                .is_empty()
        );
        assert!(guard.flush_due(1_050).is_empty());

        // 2) Brand-new node (`Unregistered -> Idle`) is NOT suppressed by startup grace,
        //    but still waits 15s online debounce before announcing.
        assert!(
            guard
                .on_node_state(
                    "n_brand_new",
                    LifecycleState::Unregistered,
                    LifecycleState::Idle,
                    ReasonCode::Normal,
                    1_005,
                )
                .is_empty()
        );
        assert!(guard.flush_due(1_019).is_empty());
        let new_on = guard.flush_due(1_020);
        assert_eq!(new_on.len(), 1);
        assert_eq!(new_on[0].event, "node_online");
        assert_eq!(new_on[0].data["node_id"], "n_brand_new");

        // 3) Real outage -> brief 4s reconnect that drops immediately -> cancels pending online,
        //    emitting ZERO false online notice and ZERO duplicate offline alert.
        assert!(
            guard
                .on_node_state(
                    "n_mac_codex",
                    LifecycleState::Idle,
                    LifecycleState::Offline,
                    ReasonCode::HeartbeatTimeout,
                    2_000,
                )
                .is_empty()
        );
        let off = guard.flush_due(2_015);
        assert_eq!(off.len(), 1);
        assert_eq!(off[0].event, "node_alert");

        assert!(
            guard
                .on_node_state(
                    "n_mac_codex",
                    LifecycleState::Offline,
                    LifecycleState::Idle,
                    ReasonCode::Normal,
                    2_050,
                )
                .is_empty()
        );
        assert!(
            guard
                .on_node_state(
                    "n_mac_codex",
                    LifecycleState::Idle,
                    LifecycleState::Offline,
                    ReasonCode::GracefulDisconnect,
                    2_054,
                )
                .is_empty()
        );
        assert!(guard.flush_due(2_080).is_empty());

        // 4) Stable reconnect later (>= 15s) -> emits 1 clean paired online notice.
        assert!(
            guard
                .on_node_state(
                    "n_mac_codex",
                    LifecycleState::Offline,
                    LifecycleState::Idle,
                    ReasonCode::Normal,
                    2_100,
                )
                .is_empty()
        );
        let recovered = guard.flush_due(2_115);
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].event, "node_online");
        assert_eq!(recovered[0].data["node_id"], "n_mac_codex");
    }

    #[test]
    fn presence_guard_collapses_rapid_flapping_storm_and_emits_single_recovery() {
        let mut guard = NodePresenceAlertGuard::new(
            NodePresenceGuardConfig::from_maintenance(&MaintenanceConfig::default()),
            0,
        );

        let mut emitted = Vec::new();
        // Simulate 10 rapid 4-second disconnect/reconnect cycles (20 transitions in 40s).
        for cycle in 0..10_i64 {
            let off_ts = 10_000 + cycle * 4;
            let on_ts = off_ts + 2;
            emitted.extend(guard.on_node_state(
                "n_deepseek",
                LifecycleState::Idle,
                LifecycleState::Offline,
                ReasonCode::GracefulDisconnect,
                off_ts,
            ));
            emitted.extend(guard.flush_due(off_ts + 1));
            emitted.extend(guard.on_node_state(
                "n_deepseek",
                LifecycleState::Offline,
                LifecycleState::Idle,
                ReasonCode::Normal,
                on_ts,
            ));
            emitted.extend(guard.flush_due(on_ts + 1));
        }

        // Entire 20-transition storm collapses into EXACTLY 1 flapping alert!
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].event, "node_alert");
        assert_eq!(emitted[0].data["flapping"], true);
        assert_eq!(emitted[0].data["flap_count"], 3);

        // Another node experiencing a real outage is unaffected by n_deepseek flapping.
        assert!(
            guard
                .on_node_state(
                    "n_mac_codex",
                    LifecycleState::Idle,
                    LifecycleState::Offline,
                    ReasonCode::HeartbeatTimeout,
                    10_050,
                )
                .is_empty()
        );
        let codex_due = guard.flush_due(10_065);
        assert_eq!(codex_due.len(), 1);
        assert_eq!(codex_due[0].data["node_id"], "n_mac_codex");

        // n_deepseek stays online from t=10_038; before 120s -> still muted; at +120s -> 1 stabilized recovery!
        assert!(guard.flush_due(10_157).is_empty());
        let stabilized = guard.flush_due(10_158);
        assert_eq!(stabilized.len(), 1);
        assert_eq!(stabilized[0].event, "node_online");
        assert_eq!(stabilized[0].data["node_id"], "n_deepseek");
        assert_eq!(stabilized[0].data["recovered_from_flapping"], true);
        assert!(
            stabilized[0].data["suppressed_transitions"]
                .as_u64()
                .unwrap_or(0)
                >= 10
        );
    }

    #[test]
    fn presence_guard_rate_limits_quota_exhausted_alerts() {
        let mut guard = NodePresenceAlertGuard::new(
            NodePresenceGuardConfig::from_maintenance(&MaintenanceConfig::default()),
            0,
        );

        let first = guard.on_node_state(
            "n_deepseek",
            LifecycleState::Idle,
            LifecycleState::Blocked,
            ReasonCode::QuotaExhausted,
            5_000,
        );
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].event, "node_alert");

        // Second quota hit inside 300s cooldown is suppressed.
        let second = guard.on_node_state(
            "n_deepseek",
            LifecycleState::Idle,
            LifecycleState::Blocked,
            ReasonCode::QuotaExhausted,
            5_100,
        );
        assert!(second.is_empty());

        // After cooldown elapses, quota alert fires again.
        let third = guard.on_node_state(
            "n_deepseek",
            LifecycleState::Idle,
            LifecycleState::Blocked,
            ReasonCode::QuotaExhausted,
            5_300,
        );
        assert_eq!(third.len(), 1);
    }
}
