//! Provider-agnostic inbound command & chat router for pluggable Khora IM channels.
//!
//! Any built-in channel driver (DingTalk Stream, Feishu Event Webhook, Generic HTTP) or
//! external plugin calling `POST /v1/world/channels/inbound` feeds an [`InboundMessage`]
//! through this module without hardcoding provider protocols, node IDs, or space IDs.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use khora_core::HubEvent;
use khora_proto::{
    ApprovalDecision, ApprovalDecisionPayload, ClientInputPayload, CreateGoalBody, LifecycleState,
    PhaseCode, StreamEventKind,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::media::{MediaRecord, compose_message_with_attachments};
use crate::state::HubState;

const AGENT_REPLY_TIMEOUT_SECS: u64 = 180;
/// Minimum interval between live streaming card/message updates across all channel providers.
pub const STREAM_UPDATE_MIN_INTERVAL_MS: u64 = 450;

/// Normalized provider-agnostic inbound message arriving from any channel driver or external plugin.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InboundMessage {
    pub channel_id: String,
    pub provider: String,
    pub sender_id: String,
    pub text: String,
    /// Optional explicit space override (used only by programmatic API callers; IM channels leave `None`).
    #[serde(default)]
    pub explicit_space_id: Option<String>,
    /// Optional explicit target node override (used only by programmatic API callers; IM channels leave `None`).
    #[serde(default)]
    pub explicit_node_id: Option<String>,
    #[serde(default)]
    pub allowed_sender_ids: Vec<String>,
    /// Optional media attachments (images, stickers, files, audio) captured by the channel driver.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MediaRecord>,
}

/// Real-time provider-agnostic progress event emitted while a channel chat turn is executing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum InboundProgress {
    /// Chat turn was accepted and dispatched to `node_id`.
    Accepted {
        node_id: String,
        turn_id: String,
        space_id: String,
        attachment_count: usize,
    },
    /// Intermediate execution phase trace (reasoning / tool invocation / verification).
    Phase {
        node_id: String,
        turn_id: String,
        phase_code: PhaseCode,
        summary: String,
    },
    /// Streaming accumulated Markdown/text output produced so far.
    Delta {
        node_id: String,
        turn_id: String,
        accumulated: String,
    },
}

/// Provider-agnostic reply transport sink implemented by any channel driver (DingTalk, Feishu,
/// Slack, Telegram, generic plugins) to receive uniform status acknowledgements, throttled
/// streaming updates, and final responses without duplicating orchestration logic.
pub trait ChannelReplySink: Send {
    /// Called immediately when a chat turn is accepted and dispatched to an agent.
    /// Returns `true` if a live mutable streaming surface (e.g. AI Card / patchable card) was
    /// opened and should receive throttled `on_stream_update` frames.
    fn on_accepted<'a>(
        &'a mut self,
        node_id: &'a str,
        turn_id: &'a str,
        initial_md: &'a str,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>>;

    /// Called at most once per `STREAM_UPDATE_MIN_INTERVAL_MS` while the turn is running
    /// (only invoked if `on_accepted` returned `true`).
    fn on_stream_update<'a>(
        &'a mut self,
        seq: u64,
        markdown: &'a str,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>>;

    /// Called once when execution finishes (for both instant commands and completed chat turns).
    fn on_final<'a>(
        &'a mut self,
        seq: u64,
        reply: &'a InboundReply,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}

/// Formats a provider-agnostic single-line status label for intermediate turn phases.
#[must_use]
pub fn format_phase_status(phase_code: PhaseCode, summary: &str) -> String {
    let clean: String = summary
        .replace(['\r', '\n'], " ")
        .trim()
        .chars()
        .take(64)
        .collect();
    match phase_code {
        PhaseCode::Reasoning => {
            if clean.is_empty() {
                "Thinking...".to_string()
            } else {
                format!("Thinking: {clean}")
            }
        }
        PhaseCode::ToolExec => {
            if clean.is_empty() {
                "Running tool...".to_string()
            } else {
                format!("Tool: {clean}")
            }
        }
        PhaseCode::Verification => {
            if clean.is_empty() {
                "Verifying...".to_string()
            } else {
                format!("Verifying: {clean}")
            }
        }
        PhaseCode::OutputDelta => "Writing reply...".to_string(),
    }
}

/// Formats the initial status-confirmation Markdown shared across all channel drivers.
#[must_use]
pub fn format_accepted_markdown(
    node_id: &str,
    turn_id: &str,
    attachment_count: usize,
) -> String {
    let att_note = if attachment_count > 0 {
        format!(" ({attachment_count} attachment(s))")
    } else {
        String::new()
    };
    format!("**{node_id}** (`{turn_id}`){att_note}\n\n> Processing request...")
}

/// Formats live streaming Markdown combining current phase status and accumulated output.
#[must_use]
pub fn compose_streaming_markdown(
    node_id: &str,
    turn_id: &str,
    phase: Option<&str>,
    accumulated: &str,
) -> String {
    let mut out = format!("**{node_id}** (`{turn_id}`)");
    if let Some(ph) = phase.filter(|s| !s.trim().is_empty()) {
        out.push_str(&format!("\n\n> {ph}"));
    }
    if !accumulated.trim().is_empty() {
        out.push_str("\n\n");
        out.push_str(accumulated.trim());
    }
    out
}

/// Runs an [`InboundMessage`] against [`HubState`] and drives any [`ChannelReplySink`] with
/// immediate status acknowledgement, throttled live streaming updates, and final delivery.
pub async fn deliver_inbound_with_sink<S: ChannelReplySink>(
    state: Arc<HubState>,
    msg: InboundMessage,
    mut sink: S,
) -> Option<InboundReply> {
    let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
    let state_exec = Arc::clone(&state);
    let exec_handle = tokio::spawn(async move {
        execute_inbound_message_with_progress(&state_exec, msg, Some(progress_tx)).await
    });

    let mut live_stream_open = false;
    let mut last_push: Option<Instant> = None;
    let mut active_node_id = String::new();
    let mut active_turn_id = String::new();
    let mut latest_phase: Option<String> = None;
    let mut latest_accumulated = String::new();
    let mut stream_seq: u64 = 0;

    while let Some(ev) = progress_rx.recv().await {
        match ev {
            InboundProgress::Accepted {
                node_id,
                turn_id,
                attachment_count,
                ..
            } => {
                active_node_id = node_id.clone();
                active_turn_id = turn_id.clone();
                let initial_md = format_accepted_markdown(&node_id, &turn_id, attachment_count);
                live_stream_open = sink.on_accepted(&node_id, &turn_id, &initial_md).await;
                if live_stream_open {
                    last_push = Some(Instant::now());
                }
            }
            InboundProgress::Phase {
                phase_code,
                summary,
                ..
            } => {
                latest_phase = Some(format_phase_status(phase_code, &summary));
                if live_stream_open
                    && last_push.is_none_or(|t| {
                        t.elapsed() >= Duration::from_millis(STREAM_UPDATE_MIN_INTERVAL_MS)
                    })
                {
                    stream_seq += 1;
                    let body = compose_streaming_markdown(
                        &active_node_id,
                        &active_turn_id,
                        latest_phase.as_deref(),
                        &latest_accumulated,
                    );
                    if sink.on_stream_update(stream_seq, &body).await {
                        last_push = Some(Instant::now());
                    }
                }
            }
            InboundProgress::Delta { accumulated, .. } => {
                latest_accumulated = accumulated;
                if live_stream_open
                    && last_push.is_none_or(|t| {
                        t.elapsed() >= Duration::from_millis(STREAM_UPDATE_MIN_INTERVAL_MS)
                    })
                {
                    stream_seq += 1;
                    let body = compose_streaming_markdown(
                        &active_node_id,
                        &active_turn_id,
                        latest_phase.as_deref(),
                        &latest_accumulated,
                    );
                    if sink.on_stream_update(stream_seq, &body).await {
                        last_push = Some(Instant::now());
                    }
                }
            }
        }
    }

    let reply = exec_handle.await.ok()?;
    stream_seq += 1;
    sink.on_final(stream_seq, &reply).await;
    Some(reply)
}

/// Normalized Markdown reply returned to any channel driver or external plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboundReply {
    pub title: String,
    pub markdown: String,
    pub command_kind: String,
    pub authorized: bool,
}

/// Parsed operator command or direct chat message received from any IM channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotCommand {
    Help,
    Status,
    Pause,
    Resume,
    Wake(Option<String>),
    Cancel(String),
    Approve {
        approval_id: Option<String>,
        decision: ApprovalDecision,
    },
    CreateGoal(String),
    Chat {
        target_node: Option<String>,
        content: String,
    },
}

/// Parses a raw channel message string into a structured [`BotCommand`].
#[must_use]
pub fn parse_bot_command(raw: &str) -> BotCommand {
    let text = raw.trim();
    if text.is_empty() {
        return BotCommand::Help;
    }
    if let Some(rest) = text.strip_prefix('/') {
        let mut parts = rest.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        let arg = parts.next().unwrap_or("").trim();
        return match cmd.as_str() {
            "help" | "h" | "?" => BotCommand::Help,
            "status" | "st" => BotCommand::Status,
            "pause" => BotCommand::Pause,
            "resume" | "go" => BotCommand::Resume,
            "wake" => {
                let nid = if arg.is_empty() {
                    None
                } else {
                    Some(arg.to_string())
                };
                BotCommand::Wake(nid)
            }
            "cancel" | "abort" => {
                if arg.is_empty() {
                    BotCommand::Help
                } else {
                    BotCommand::Cancel(arg.to_string())
                }
            }
            "approve" | "allow" | "deny" => {
                let mut tokens = arg.split_whitespace();
                let first = tokens.next();
                let second = tokens.next();
                let (approval_id, decision) = if cmd == "deny" {
                    (first.map(str::to_string), ApprovalDecision::Reject)
                } else {
                    match (first, second) {
                        (None, _) => (None, ApprovalDecision::AllowOnce),
                        (Some("space"), _) => (None, ApprovalDecision::AllowSpace),
                        (Some("deny"), _) => (None, ApprovalDecision::Reject),
                        (Some("allow" | "once"), _) => (None, ApprovalDecision::AllowOnce),
                        (Some(id), Some("space")) => {
                            (Some(id.to_string()), ApprovalDecision::AllowSpace)
                        }
                        (Some(id), Some("deny")) => {
                            (Some(id.to_string()), ApprovalDecision::Reject)
                        }
                        (Some(id), _) => (Some(id.to_string()), ApprovalDecision::AllowOnce),
                    }
                };
                BotCommand::Approve {
                    approval_id,
                    decision,
                }
            }
            "goal" => {
                if arg.is_empty() {
                    BotCommand::Help
                } else {
                    BotCommand::CreateGoal(arg.to_string())
                }
            }
            other if !arg.is_empty() => BotCommand::Chat {
                target_node: Some(other.to_string()),
                content: arg.to_string(),
            },
            _ => BotCommand::Chat {
                target_node: None,
                content: text.to_string(),
            },
        };
    }

    if let Some(rest) = text.strip_prefix('@') {
        let is_sep = |c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    ',' | ':'
                        | ';'
                        | '!'
                        | '?'
                        | '\u{ff0c}'
                        | '\u{ff1a}'
                        | '\u{3001}'
                        | '\u{ff1b}'
                        | '\u{3002}'
                        | '\u{ff01}'
                        | '\u{ff1f}'
                )
        };
        let mut parts = rest.splitn(2, is_sep);
        let target = parts.next().unwrap_or("").trim();
        let body = parts
            .next()
            .unwrap_or("")
            .trim_start_matches(is_sep)
            .trim();
        if !target.is_empty() && !body.is_empty() {
            return BotCommand::Chat {
                target_node: Some(target.to_string()),
                content: body.to_string(),
            };
        }
    }

    BotCommand::Chat {
        target_node: None,
        content: text.to_string(),
    }
}

/// Resolves a short alias, display name, or model hint (e.g. `codex`, `gpt`, `gemini`, or a
/// node's self-evolved `display_name`) dynamically against live registered nodes without
/// hardcoding any environment-specific node names.
#[must_use]
pub fn resolve_live_node_id(state: &HubState, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let Ok(nodes) = state.engine().list_nodes() else {
        return trimmed.to_string();
    };
    let lower = trimmed.to_lowercase();
    let active: Vec<_> = nodes
        .into_iter()
        .filter(|n| n.lifecycle_state != LifecycleState::Offboarded)
        .collect();

    // 1. Exact node_id match
    if let Some(exact) = active
        .iter()
        .find(|n| n.node_id.eq_ignore_ascii_case(trimmed))
    {
        return exact.node_id.clone();
    }
    // 2. Exact canonical display_name match (supports Unicode/CJK nicknames)
    let display_names: Vec<(String, String)> = active
        .iter()
        .filter_map(|n| {
            state
                .engine()
                .get_node_display_name(&n.node_id)
                .map(|dn| (n.node_id.clone(), dn))
        })
        .collect();
    if let Some((nid, _)) = display_names
        .iter()
        .find(|(_, dn)| dn.to_lowercase() == lower)
    {
        return nid.clone();
    }
    // 3. Unique substring match on node_id
    let id_matches: Vec<&str> = active
        .iter()
        .filter(|n| n.node_id.to_lowercase().contains(&lower))
        .map(|n| n.node_id.as_str())
        .collect();
    if id_matches.len() == 1 {
        return id_matches[0].to_string();
    }
    // 4. Unique substring match on display_name or active/override model (e.g. @gpt -> gpt-6.3-astra)
    let alias_matches: Vec<&str> = active
        .iter()
        .filter(|n| {
            let dn_hit = display_names
                .iter()
                .find(|(nid, _)| nid == &n.node_id)
                .is_some_and(|(_, dn)| dn.to_lowercase().contains(&lower));
            let model_hit = n
                .runtime_control
                .as_ref()
                .and_then(|rc| rc.active_model.as_deref().or(rc.model_override.as_deref()))
                .is_some_and(|m| m.to_lowercase().contains(&lower));
            dn_hit || model_hit
        })
        .map(|n| n.node_id.as_str())
        .collect();
    if alias_matches.len() == 1 {
        return alias_matches[0].to_string();
    }
    // 5. Unique substring match in the opening 60 chars of essence (fallback for legacy nicknames)
    let essence_matches: Vec<&str> = active
        .iter()
        .filter(|n| {
            let head: String = n.core_payload.essence.chars().take(60).collect();
            head.to_lowercase().contains(&lower)
        })
        .map(|n| n.node_id.as_str())
        .collect();
    if essence_matches.len() == 1 {
        return essence_matches[0].to_string();
    }
    trimmed.to_string()
}

/// Resolves target space automatically inside the engine:
/// explicit override -> active non-global space containing `target_node` -> first non-global space -> `sp_global`.
#[must_use]
pub fn resolve_engine_space_id(
    state: &HubState,
    explicit: Option<&str>,
    target_node: Option<&str>,
) -> String {
    if let Some(s) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return s.to_string();
    }
    if let Ok(spaces) = state.engine().spaces().list_spaces() {
        if let Some(nid) = target_node.map(str::trim).filter(|s| !s.is_empty())
            && let Some(member_space) = spaces
                .iter()
                .find(|s| s.space_id != "sp_global" && s.member_ids.iter().any(|m| m == nid))
        {
            return member_space.space_id.clone();
        }
        if let Some(non_global) = spaces.iter().find(|s| s.space_id != "sp_global") {
            return non_global.space_id.clone();
        }
        if let Some(first) = spaces.first() {
            return first.space_id.clone();
        }
    }
    "sp_global".to_string()
}

/// Executes a normalized [`InboundMessage`] against [`HubState`] and returns an [`InboundReply`].
pub async fn execute_inbound_message(state: &HubState, msg: InboundMessage) -> InboundReply {
    execute_inbound_message_with_progress(state, msg, None).await
}

/// Executes a normalized [`InboundMessage`] while emitting live [`InboundProgress`] updates for
/// channel drivers that support instant status confirmation and/or streaming card rendering.
pub async fn execute_inbound_message_with_progress(
    state: &HubState,
    msg: InboundMessage,
    progress_tx: Option<mpsc::UnboundedSender<InboundProgress>>,
) -> InboundReply {
    if !msg.allowed_sender_ids.is_empty() {
        let sender = msg.sender_id.trim();
        let allowed = !sender.is_empty()
            && msg
                .allowed_sender_ids
                .iter()
                .any(|id| id.trim() == sender);
        if !allowed {
            return InboundReply {
                title: "Khora Access".to_string(),
                markdown: format!(
                    "Unauthorized sender `{sender}` for channel `{}`.",
                    msg.channel_id
                ),
                command_kind: "unauthorized".to_string(),
                authorized: false,
            };
        }
    }

    let now_ts = state.now_ts();
    let actor_id = format!(
        "admin_ch_{}",
        msg.provider
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect::<String>()
    );
    let cmd = if msg.text.trim().is_empty() && !msg.attachments.is_empty() {
        BotCommand::Chat {
            target_node: None,
            content: String::new(),
        }
    } else {
        parse_bot_command(&msg.text)
    };

    match cmd {
        BotCommand::Help => InboundReply {
            title: "Khora Commands".to_string(),
            markdown: [
                "### Khora Channel Commands",
                "- `/status` — Fleet state, active goals, and daily cost",
                "- `/pause` | `/resume` — Toggle global autonomy guardrails",
                "- `/wake [node]` — Wake sleeping agent(s) and advance boards",
                "- `/cancel <node>` — Abort stuck turn on a node and re-queue subtask",
                "- `/approve [id] [once|space|deny]` | `/deny [id]` — Resolve pending approval",
                "- `/goal <objective>` — Create a new unattended goal",
                "- `@<node> <message>` / `/<node> <message>` or plain text — Chat with an agent",
            ]
            .join("\n"),
            command_kind: "help".to_string(),
            authorized: true,
        },
        BotCommand::Status => InboundReply {
            title: "Khora Status".to_string(),
            markdown: build_status_markdown(state, now_ts),
            command_kind: "status".to_string(),
            authorized: true,
        },
        BotCommand::Pause => {
            let text = match state.engine().set_autonomy_paused(true, now_ts) {
                Ok(_) => "Autonomy is now **PAUSED** (`autonomy_paused=true`).".to_string(),
                Err(e) => format!("Failed to pause autonomy: `{e:?}`"),
            };
            InboundReply {
                title: "Khora Pause".to_string(),
                markdown: text,
                command_kind: "pause".to_string(),
                authorized: true,
            }
        }
        BotCommand::Resume => {
            let text = match state.engine().set_autonomy_paused(false, now_ts) {
                Ok(_) => {
                    let dispatched = state
                        .sweep_goal_boards(now_ts)
                        .map(|o| o.dispatches.len())
                        .unwrap_or(0);
                    format!(
                        "Autonomy **RESUMED** (`autonomy_paused=false`); swept & dispatched `{dispatched}` task(s)."
                    )
                }
                Err(e) => format!("Failed to resume autonomy: `{e:?}`"),
            };
            InboundReply {
                title: "Khora Resume".to_string(),
                markdown: text,
                command_kind: "resume".to_string(),
                authorized: true,
            }
        }
        BotCommand::Wake(maybe_node) => {
            let targets: Vec<String> = if let Some(raw_nid) = maybe_node {
                vec![resolve_live_node_id(state, &raw_nid)]
            } else {
                state
                    .engine()
                    .list_nodes()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|n| n.lifecycle_state == LifecycleState::Sleeping)
                    .map(|n| n.node_id)
                    .collect()
            };
            let mut woken = Vec::new();
            for nid in targets {
                if state.engine().wake_sleeping_node(&nid, now_ts).is_ok() {
                    woken.push(nid);
                }
            }
            let _ = state.sweep_goal_boards(now_ts);
            let text = if woken.is_empty() {
                "No sleeping nodes needed waking.".to_string()
            } else {
                format!("Woke node(s): `{}`", woken.join(", "))
            };
            InboundReply {
                title: "Khora Wake".to_string(),
                markdown: text,
                command_kind: "wake".to_string(),
                authorized: true,
            }
        }
        BotCommand::Cancel(raw_node_id) => {
            let node_id = resolve_live_node_id(state, &raw_node_id);
            let reason = format!("channel_bot_cancel({})", msg.provider);
            let text = match state.cancel_node_turns(&node_id, Some(&reason), true, now_ts) {
                Ok((ids, dispatched)) => format!(
                    "Cancelled `{}` active turn(s) on `{node_id}` ({:?}); re-dispatched `{dispatched}`.",
                    ids.len(),
                    ids
                ),
                Err(e) => format!("Cancel failed for `{node_id}`: `{e:?}`"),
            };
            InboundReply {
                title: "Khora Cancel".to_string(),
                markdown: text,
                command_kind: "cancel".to_string(),
                authorized: true,
            }
        }
        BotCommand::Approve {
            approval_id,
            decision,
        } => {
            let resolved_id = approval_id.or_else(|| {
                state
                    .engine()
                    .list_pending_approvals()
                    .ok()
                    .and_then(|v| v.into_iter().next().map(|a| a.approval_id))
            });
            let text = match resolved_id {
                Some(aid) => match state.resolve_approval(
                    &actor_id,
                    ApprovalDecisionPayload {
                        approval_id: aid.clone(),
                        decision,
                    },
                ) {
                    Ok(_) => format!("Approval `{aid}` resolved with `{decision:?}`."),
                    Err(e) => format!("Approval `{aid}` failed: `{e:?}`"),
                },
                None => "No pending approvals right now.".to_string(),
            };
            InboundReply {
                title: "Khora Approval".to_string(),
                markdown: text,
                command_kind: "approve".to_string(),
                authorized: true,
            }
        }
        BotCommand::CreateGoal(objective) => {
            let sid = resolve_engine_space_id(state, msg.explicit_space_id.as_deref(), None);
            let text = match state.engine().create_goal(
                &actor_id,
                CreateGoalBody {
                    goal_id: None,
                    space_id: sid.clone(),
                    objective: objective.clone(),
                    acceptance_criteria: None,
                    max_retries: Some(2),
                },
                now_ts,
            ) {
                Ok(goal) => {
                    let plan_note = match state.engine().plan_goal(&goal.goal_id, None, now_ts) {
                        Ok((planner, dispatch)) => {
                            state.forward_handoffs(&[dispatch]);
                            format!("Auto-planning dispatched to `{planner}`.")
                        }
                        Err(_) => "Goal created (add subtasks in Console).".to_string(),
                    };
                    format!(
                        "Created goal `{}` in `{sid}`.\n- Objective: {objective}\n- {plan_note}",
                        goal.goal_id
                    )
                }
                Err(e) => format!("Create goal failed: `{e:?}`"),
            };
            InboundReply {
                title: "Khora Goal".to_string(),
                markdown: text,
                command_kind: "goal".to_string(),
                authorized: true,
            }
        }
        BotCommand::Chat {
            target_node,
            content: msg_text,
        } => {
            let explicit_target = target_node
                .map(|raw| resolve_live_node_id(state, &raw))
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    msg.explicit_node_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|raw| resolve_live_node_id(state, raw))
                });

            let hint_space_id =
                resolve_engine_space_id(state, msg.explicit_space_id.as_deref(), None);
            let mut jev_picked: Option<String> = None;
            if explicit_target.is_none()
                && let Some(route) = crate::decision::decide_inbound_route(
                    state,
                    Some(&hint_space_id),
                    &msg_text,
                    msg.attachments.len(),
                )
                .await
            {
                if route.intent == "world_status" && route.intent_confidence >= 0.80 {
                    return InboundReply {
                        title: "Khora Status".to_string(),
                        markdown: build_status_markdown(state, now_ts),
                        command_kind: "status".to_string(),
                        authorized: true,
                    };
                }
                if route.intent == "create_goal"
                    && route.intent_confidence >= 0.85
                    && !msg_text.trim().is_empty()
                {
                    let sid = resolve_engine_space_id(state, msg.explicit_space_id.as_deref(), None);
                    if let Ok(goal) = state.engine().create_goal(
                        &actor_id,
                        CreateGoalBody {
                            goal_id: None,
                            space_id: sid.clone(),
                            objective: msg_text.clone(),
                            acceptance_criteria: None,
                            max_retries: Some(2),
                        },
                        now_ts,
                    ) {
                        let plan_note = match state.engine().plan_goal(&goal.goal_id, None, now_ts) {
                            Ok((planner, dispatch)) => {
                                state.forward_handoffs(&[dispatch]);
                                format!("Auto-planning dispatched to `{planner}`.")
                            }
                            Err(_) => "Goal created (add subtasks in Console).".to_string(),
                        };
                        return InboundReply {
                            title: "Khora Goal".to_string(),
                            markdown: format!(
                                "Created goal `{}` in `{sid}` (routed by System One).\n- Objective: {msg_text}\n- {plan_note}",
                                goal.goal_id
                            ),
                            command_kind: "goal".to_string(),
                            authorized: true,
                        };
                    }
                }
                jev_picked = route.target_node;
            }

            let chosen_node = explicit_target
                .or(jev_picked)
                .or_else(|| pick_default_chat_node(state));
            let space_id = resolve_engine_space_id(
                state,
                msg.explicit_space_id.as_deref(),
                chosen_node.as_deref(),
            );

            let Some(node_id) = chosen_node else {
                return InboundReply {
                    title: "Khora Chat".to_string(),
                    markdown: "No available online agent node found.".to_string(),
                    command_kind: "chat".to_string(),
                    authorized: true,
                };
            };

            let attachment_count = msg.attachments.len();
            let composed_content = compose_message_with_attachments(&msg_text, &msg.attachments);
            let _ = state.engine().wake_sleeping_node(&node_id, now_ts);

            let mut rx = state.engine().events().subscribe();
            let dispatch = match state.engine().submit_client_input(
                &actor_id,
                ClientInputPayload {
                    space_id: space_id.clone(),
                    target_node_id: Some(node_id.clone()),
                    input_type: 0,
                    content: composed_content,
                },
                now_ts,
            ) {
                Ok(d) => {
                    if let Err(err) = state.send_dispatch(&d) {
                        return InboundReply {
                            title: "Khora Chat".to_string(),
                            markdown: format!(
                                "Node `{node_id}` is not connected over WS: `{err:?}`."
                            ),
                            command_kind: "chat".to_string(),
                            authorized: true,
                        };
                    }
                    d
                }
                Err(err) => {
                    return InboundReply {
                        title: "Khora Chat".to_string(),
                        markdown: format!(
                            "Could not dispatch to `{node_id}`: `{err:?}` (node may be busy or offline)."
                        ),
                        command_kind: "chat".to_string(),
                        authorized: true,
                    };
                }
            };
            let turn_id = dispatch.payload.turn_id.clone();
            if let Some(ref tx) = progress_tx {
                let _ = tx.send(InboundProgress::Accepted {
                    node_id: node_id.clone(),
                    turn_id: turn_id.clone(),
                    space_id: space_id.clone(),
                    attachment_count,
                });
            }

            let reply = tokio::time::timeout(Duration::from_secs(AGENT_REPLY_TIMEOUT_SECS), async {
                let mut accumulated = String::new();
                loop {
                    match rx.recv().await {
                        Ok(HubEvent::TurnStream(ev)) if ev.turn_id == turn_id => {
                            match ev.event_kind {
                                StreamEventKind::Done => {
                                    let final_text = if !ev.delta.trim().is_empty() {
                                        ev.delta
                                    } else {
                                        accumulated
                                    };
                                    return Some(final_text);
                                }
                                StreamEventKind::Chunk => {
                                    if ev.phase_code == PhaseCode::OutputDelta {
                                        accumulated.push_str(&ev.delta);
                                        if let Some(ref tx) = progress_tx {
                                            let _ = tx.send(InboundProgress::Delta {
                                                node_id: node_id.clone(),
                                                turn_id: turn_id.clone(),
                                                accumulated: accumulated.clone(),
                                            });
                                        }
                                    } else if let Some(ref tx) = progress_tx {
                                        let summary: String = ev
                                            .delta
                                            .trim()
                                            .chars()
                                            .take(80)
                                            .collect();
                                        let _ = tx.send(InboundProgress::Phase {
                                            node_id: node_id.clone(),
                                            turn_id: turn_id.clone(),
                                            phase_code: ev.phase_code,
                                            summary,
                                        });
                                    }
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                    }
                }
            })
            .await;

            let body = match reply {
                Ok(Some(text)) if !text.trim().is_empty() => {
                    format!("**{node_id}** (`{turn_id}`):\n\n{}", text.trim())
                }
                Ok(Some(_)) => format!("**{node_id}** completed turn `{turn_id}` (empty output)."),
                Ok(None) => format!("Stream closed while waiting for `{node_id}` (`{turn_id}`)."),
                Err(_) => format!(
                    "**{node_id}** is still working on `{turn_id}` (>{AGENT_REPLY_TIMEOUT_SECS}s). Use `/status` or open Console to inspect progress."
                ),
            };
            InboundReply {
                title: format!("Khora - {node_id}"),
                markdown: body,
                command_kind: "chat".to_string(),
                authorized: true,
            }
        }
    }
}

fn pick_default_chat_node(state: &HubState) -> Option<String> {
    let nodes = state.engine().list_nodes().ok()?;
    nodes
        .into_iter()
        .filter(|n| {
            matches!(
                n.lifecycle_state,
                LifecycleState::Idle | LifecycleState::Sleeping
            )
        })
        .max_by_key(|n| {
            let idle_bonus: u32 = if n.lifecycle_state == LifecycleState::Idle {
                1000
            } else {
                0
            };
            idle_bonus + u32::from(state.engine().node_dispatch_weight(&n.node_id))
        })
        .map(|n| n.node_id)
}

#[must_use]
pub fn build_status_markdown(state: &HubState, now_ts: i64) -> String {
    let mut lines = Vec::new();
    lines.push("### Khora Live Status".to_string());
    if let Ok(gr) = state.engine().world_guardrails_snapshot(now_ts) {
        let paused = gr
            .get("autonomy_paused")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let cost = gr
            .get("total_cost_usd")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let turns = gr
            .get("total_turns")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        lines.push(format!(
            "- Autonomy: **{}** | Today: `${cost:.4}` ({turns} turns)",
            if paused { "PAUSED" } else { "ACTIVE" }
        ));
        if let Some(arr) = gr.get("nodes").and_then(Value::as_array) {
            for n in arr {
                let nid = n.get("node_id").and_then(Value::as_str).unwrap_or("?");
                let st = n.get("lifecycle_state").and_then(Value::as_u64).unwrap_or(0);
                let silent = n.get("busy_silent_sec").and_then(Value::as_i64).unwrap_or(0);
                let st_label = match st {
                    1 => "Offline",
                    2 => "Idle",
                    3 => "Busy",
                    4 => "Blocked",
                    5 => "Sleeping",
                    _ => "Other",
                };
                let extra = if st == 3 && silent > 0 {
                    format!(" (silent {}m)", silent / 60)
                } else {
                    String::new()
                };
                lines.push(format!("- Node `{nid}`: {st_label}{extra}"));
            }
        }
    }
    if let Ok(goals) = state.engine().list_goals(None) {
        let active: Vec<_> = goals
            .into_iter()
            .filter(|g| g.status == khora_proto::GoalStatus::Active)
            .take(3)
            .collect();
        if active.is_empty() {
            lines.push("- Active Goals: none".to_string());
        } else {
            for g in active {
                if let Ok(detail) = state.engine().get_goal_with_subtasks(&g.goal_id) {
                    let done = detail
                        .subtasks
                        .iter()
                        .filter(|s| s.status == khora_proto::SubtaskStatus::Done)
                        .count();
                    let total = detail.subtasks.len();
                    let title: String = g.objective.chars().take(60).collect();
                    lines.push(format!(
                        "- Goal `{}` ({done}/{total} Done): {title}",
                        g.goal_id
                    ));
                }
            }
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_bot_commands_is_generic_and_provider_agnostic() {
        assert_eq!(parse_bot_command("/status"), BotCommand::Status);
        assert_eq!(parse_bot_command("/pause"), BotCommand::Pause);
        assert_eq!(parse_bot_command("/resume"), BotCommand::Resume);
        assert_eq!(
            parse_bot_command("/wake worker_a"),
            BotCommand::Wake(Some("worker_a".to_string()))
        );
        assert_eq!(
            parse_bot_command("/cancel worker_b"),
            BotCommand::Cancel("worker_b".to_string())
        );
        assert_eq!(
            parse_bot_command("/approve ap_1 space"),
            BotCommand::Approve {
                approval_id: Some("ap_1".to_string()),
                decision: ApprovalDecision::AllowSpace,
            }
        );
        assert_eq!(
            parse_bot_command("/goal Ship release"),
            BotCommand::CreateGoal("Ship release".to_string())
        );
        assert_eq!(
            parse_bot_command("/alpha check build status"),
            BotCommand::Chat {
                target_node: Some("alpha".to_string()),
                content: "check build status".to_string(),
            }
        );
        assert_eq!(
            parse_bot_command("@alpha inspect logs"),
            BotCommand::Chat {
                target_node: Some("alpha".to_string()),
                content: "inspect logs".to_string(),
            }
        );
        assert_eq!(
            parse_bot_command("@gpt\u{ff0c}your name is dragon"),
            BotCommand::Chat {
                target_node: Some("gpt".to_string()),
                content: "your name is dragon".to_string(),
            }
        );
        assert_eq!(
            parse_bot_command("@alpha\u{ff1a}check build"),
            BotCommand::Chat {
                target_node: Some("alpha".to_string()),
                content: "check build".to_string(),
            }
        );
        assert_eq!(
            parse_bot_command("hello team"),
            BotCommand::Chat {
                target_node: None,
                content: "hello team".to_string(),
            }
        );
    }
}
