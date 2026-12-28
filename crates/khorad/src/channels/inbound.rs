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

/// Timeout for synchronous non-streaming HTTP inbound calls (`POST /v1/world/channels/inbound`).
const SYNC_HTTP_REPLY_TIMEOUT_SECS: u64 = 180;
/// Long-running wait ceiling for asynchronous bidirectional IM channels and SSE streams (60 min).
/// Engineering agents routinely run builds, tests, and deployments for 5-20+ minutes; async
/// channels stay attached with silent card keepalives instead of aborting at 180s.
const ASYNC_CHANNEL_REPLY_TIMEOUT_SECS: u64 = 3_600;
/// Interval between silent liveness checks & elapsed-time card keepalives during async waits.
const ASYNC_KEEPALIVE_INTERVAL_SECS: u64 = 30;
/// Ext-doc namespace persisting per-IM-conversation thread history and provider message ID maps.
pub const WORLD_CHANNEL_THREADS_EXT_NS: &str = "world.channel_threads";
/// Maximum messages retained per IM conversation thread ledger (used internally for sticky
/// routing, quote-reply lookup, and `/history` — never dumped blindly into chat prompts).
const MAX_CHANNEL_THREAD_ENTRIES: usize = 16;
/// Maximum age (seconds) for implicit sticky follow-up routing to the last active node in a thread.
const THREAD_STICKY_ROUTING_WINDOW_SECS: i64 = 1_800;
/// Minimum interval between live streaming card/message updates across all channel providers
/// (latest-wins coalescing modeled after dsh-im's 500ms card stream cadence).
pub const STREAM_UPDATE_MIN_INTERVAL_MS: u64 = 500;
/// Maximum process steps tracked in a live streaming snapshot.
const MAX_STREAM_PROCESS_STEPS: usize = 8;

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
    /// Provider conversation/chat identifier (e.g. DingTalk `conversationId`, Feishu `chat_id`, or `dm:<sender>`).
    #[serde(default)]
    pub conversation_id: Option<String>,
    /// Provider unique ID of this inbound message (e.g. DingTalk `msgId`, Feishu `message_id`).
    #[serde(default)]
    pub message_id: Option<String>,
    /// Provider message ID being quoted/replied to (e.g. DingTalk `originalMsgId`, Feishu `parent_id`).
    #[serde(default)]
    pub reply_to_message_id: Option<String>,
    /// Provider-supplied text snippet of the quoted/replied message (if available in callback).
    #[serde(default)]
    pub quoted_text: Option<String>,
    /// Provider-supplied sender display name/ID of the quoted message (if available).
    #[serde(default)]
    pub quoted_sender: Option<String>,
}

/// Persisted message record inside a channel conversation thread ledger so IM multi-turn context
/// and quote-reply resolution survive background goal churn and bot-card quote omissions.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChannelThreadEntry {
    #[serde(default)]
    pub message_ids: Vec<String>,
    pub role: String,
    pub actor: String,
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub turn_id: Option<String>,
    #[serde(default)]
    pub event_kind: Option<String>,
    #[serde(default)]
    pub goal_id: Option<String>,
    #[serde(default)]
    pub subtask_id: Option<String>,
    #[serde(default)]
    pub approval_id: Option<String>,
    pub text: String,
    pub ts: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ChannelThreadDoc {
    #[serde(default)]
    entries: Vec<ChannelThreadEntry>,
    #[serde(default)]
    updated_at: i64,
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
        #[serde(default)]
        queued_behind_busy: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        busy_note: Option<String>,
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
    /// Mid-turn human interaction (e.g. approval prompt) appeared below the active progress card;
    /// channel sinks should seal the upper card cleanly and deliver the final answer as a fresh
    /// message below the user's response (prevents buried card updates).
    InteractionHandoff {
        node_id: String,
        turn_id: String,
        reason: String,
    },
}

/// Structured live progress snapshot passed to rich channel sinks (e.g. Feishu collapsible
/// thinking/tool process panels and DingTalk latest-wins AI Cards).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamProgressSnapshot {
    pub node_id: String,
    pub turn_id: String,
    pub phase_label: Option<String>,
    pub thinking_lines: Vec<String>,
    pub tool_steps: Vec<String>,
    pub accumulated: String,
}

/// Provider-agnostic reply transport sink implemented by any channel driver (DingTalk, Feishu,
/// Slack, Telegram, generic plugins) to receive uniform status acknowledgements, throttled
/// streaming updates, and final responses without duplicating orchestration logic.
pub trait ChannelReplySink: Send {
    /// Optional immediate reception hook fired as soon as an inbound message enters processing
    /// (e.g. attaching a DingTalk "Thinking" emoji reaction to the user's message).
    fn on_received<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }

    /// Called immediately when a chat turn is accepted and dispatched to an agent.
    /// Returns `true` if a live mutable streaming surface (e.g. AI Card / patchable card) was
    /// opened and should receive throttled `on_stream_update` / `on_process_update` frames.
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

    /// Structured process-state update carrying separated thinking lines, tool steps, and output
    /// delta. Drivers with native collapsible panels (e.g. Feishu Schema 2.0) override this;
    /// others inherit the clean Markdown projection via `on_stream_update`.
    fn on_process_update<'a>(
        &'a mut self,
        seq: u64,
        snapshot: &'a StreamProgressSnapshot,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        let body = compose_streaming_markdown(
            &snapshot.node_id,
            &snapshot.turn_id,
            snapshot.phase_label.as_deref(),
            &snapshot.accumulated,
        );
        Box::pin(async move { self.on_stream_update(seq, &body).await })
    }

    /// Called when an interactive approval/prompt interrupts the turn below the streaming card.
    /// Drivers should seal the upper card cleanly and deliver `on_final` as a standalone reply.
    fn on_interaction_handoff<'a>(
        &'a mut self,
        _notice: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }

    /// Called once when execution finishes (for both instant commands and completed chat turns).
    /// Returns an optional provider message/card ID so the channel thread ledger can resolve
    /// future user quote-replies pointing back to this bot reply.
    fn on_final<'a>(
        &'a mut self,
        seq: u64,
        reply: &'a InboundReply,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>>;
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
    format_accepted_markdown_with_note(node_id, turn_id, attachment_count, false, None)
}

/// Formats the initial status-confirmation Markdown with optional busy-queue transparency note.
#[must_use]
pub fn format_accepted_markdown_with_note(
    node_id: &str,
    turn_id: &str,
    attachment_count: usize,
    queued_behind_busy: bool,
    busy_note: Option<&str>,
) -> String {
    let att_note = if attachment_count > 0 {
        format!(" ({attachment_count} attachment(s))")
    } else {
        String::new()
    };
    if queued_behind_busy {
        let extra = busy_note
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!(" ({s})"))
            .unwrap_or_default();
        return format!(
            "**{node_id}** (`{turn_id}`){att_note}\n\n> Queued: `{node_id}` is currently busy{extra} and will handle this next. Send `/stop` to cancel the active turn, `/steer <msg>` to redirect immediately, or `/mode steer` to auto-steer."
        );
    }
    format!("**{node_id}** (`{turn_id}`){att_note}\n\n> Thinking...")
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

fn push_bounded_step(target: &mut Vec<String>, item: String) {
    let clean = item.replace(['\r', '\n'], " ").trim().to_string();
    if clean.is_empty() {
        return;
    }
    let truncated: String = clean.chars().take(120).collect();
    if target.last().is_some_and(|last| last == &truncated) {
        return;
    }
    target.push(truncated);
    if target.len() > MAX_STREAM_PROCESS_STEPS {
        let excess = target.len() - MAX_STREAM_PROCESS_STEPS;
        target.drain(0..excess);
    }
}

/// Runs an [`InboundMessage`] against [`HubState`] and drives any [`ChannelReplySink`] with
/// immediate reception acknowledgement, throttled latest-wins live streaming updates, mid-turn
/// interaction handoff isolation, and final delivery.
pub async fn deliver_inbound_with_sink<S: ChannelReplySink>(
    state: Arc<HubState>,
    msg: InboundMessage,
    mut sink: S,
) -> Option<InboundReply> {
    sink.on_received().await;

    let thread_key = compute_channel_thread_key(&msg);
    let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
    let state_exec = Arc::clone(&state);
    let exec_handle = tokio::spawn(async move {
        execute_inbound_message_with_progress(&state_exec, msg, Some(progress_tx)).await
    });

    let mut live_stream_open = false;
    let mut last_push: Option<Instant> = None;
    let mut snapshot = StreamProgressSnapshot::default();
    let mut stream_seq: u64 = 0;

    while let Some(ev) = progress_rx.recv().await {
        match ev {
            InboundProgress::Accepted {
                node_id,
                turn_id,
                attachment_count,
                queued_behind_busy,
                busy_note,
                ..
            } => {
                snapshot.node_id = node_id.clone();
                snapshot.turn_id = turn_id.clone();
                snapshot.phase_label = Some(if queued_behind_busy {
                    "Queued behind active turn...".to_string()
                } else {
                    "Thinking...".to_string()
                });
                let initial_md = format_accepted_markdown_with_note(
                    &node_id,
                    &turn_id,
                    attachment_count,
                    queued_behind_busy,
                    busy_note.as_deref(),
                );
                live_stream_open = sink.on_accepted(&node_id, &turn_id, &initial_md).await;
                if live_stream_open {
                    last_push = Some(Instant::now());
                }
            }
            InboundProgress::Phase {
                turn_id,
                phase_code,
                summary,
                ..
            } => {
                if !turn_id.is_empty() {
                    snapshot.turn_id = turn_id;
                }
                let formatted = format_phase_status(phase_code, &summary);
                snapshot.phase_label = Some(formatted);
                match phase_code {
                    PhaseCode::Reasoning => push_bounded_step(&mut snapshot.thinking_lines, summary),
                    PhaseCode::ToolExec | PhaseCode::Verification => {
                        push_bounded_step(&mut snapshot.tool_steps, summary);
                    }
                    PhaseCode::OutputDelta => {}
                }
                if live_stream_open
                    && last_push.is_none_or(|t| {
                        t.elapsed() >= Duration::from_millis(STREAM_UPDATE_MIN_INTERVAL_MS)
                    })
                {
                    stream_seq += 1;
                    if sink.on_process_update(stream_seq, &snapshot).await {
                        last_push = Some(Instant::now());
                    }
                }
            }
            InboundProgress::Delta {
                turn_id,
                accumulated,
                ..
            } => {
                if !turn_id.is_empty() {
                    snapshot.turn_id = turn_id;
                }
                snapshot.accumulated = accumulated;
                if live_stream_open
                    && last_push.is_none_or(|t| {
                        t.elapsed() >= Duration::from_millis(STREAM_UPDATE_MIN_INTERVAL_MS)
                    })
                {
                    stream_seq += 1;
                    if sink.on_process_update(stream_seq, &snapshot).await {
                        last_push = Some(Instant::now());
                    }
                }
            }
            InboundProgress::InteractionHandoff { reason, .. } => {
                if live_stream_open {
                    sink.on_interaction_handoff(&reason).await;
                    live_stream_open = false;
                }
            }
        }
    }

    let reply = exec_handle.await.ok()?;
    stream_seq += 1;
    let outbound_msg_id = sink.on_final(stream_seq, &reply).await;
    if let (Some(tkey), Some(out_id)) = (thread_key.as_deref(), outbound_msg_id.as_deref()) {
        attach_outbound_message_id_to_thread(
            &state,
            tkey,
            reply.turn_id.as_deref(),
            out_id,
            state.now_ts(),
        );
    }
    Some(reply)
}

/// Normalized Markdown reply returned to any channel driver or external plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboundReply {
    pub title: String,
    pub markdown: String,
    pub command_kind: String,
    pub authorized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
}

impl InboundReply {
    /// Returns `true` when the reply represents an access denial, dispatch error, or failed turn.
    #[must_use]
    pub fn is_error(&self) -> bool {
        !self.authorized
            || matches!(self.command_kind.as_str(), "unauthorized" | "chat_error")
            || self.markdown.contains("was interrupted before completion")
            || self.markdown.contains("Stream closed while waiting")
            || self.markdown.contains("Could not dispatch")
            || self.markdown.contains("is not connected over WS")
    }
}

/// Parsed operator command or direct chat message received from any IM channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotCommand {
    Help,
    Menu,
    Status,
    History(Option<usize>),
    SwitchAgent(String),
    BusyMode(Option<String>),
    Steer {
        target_node: Option<String>,
        content: String,
    },
    NewSession(Option<String>),
    Pause,
    Resume,
    Wake(Option<String>),
    Cancel(Option<String>),
    Recover(Option<String>),
    Drain {
        target_node: Option<String>,
        reason: Option<String>,
    },
    Undrain(Option<String>),
    RetrySubtask(Option<String>),
    ContinueSubtask {
        subtask_id: Option<String>,
        extra_rounds: u8,
        directive: Option<String>,
    },
    DropSubtask {
        subtask_id: Option<String>,
        reason: Option<String>,
    },
    AcceptSubtask {
        subtask_id: Option<String>,
        note: Option<String>,
    },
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
            "m" | "menu" => BotCommand::Menu,
            "status" | "st" => BotCommand::Status,
            "history" | "hist" => {
                let limit = arg.parse::<usize>().ok().map(|n| n.clamp(1, 10));
                BotCommand::History(limit)
            }
            "use" | "agent" | "switch" => {
                if arg.is_empty() {
                    BotCommand::Menu
                } else {
                    BotCommand::SwitchAgent(arg.to_string())
                }
            }
            "mode" | "busymode" => {
                let m = if arg.is_empty() {
                    None
                } else {
                    Some(arg.to_ascii_lowercase())
                };
                BotCommand::BusyMode(m)
            }
            "steer" => {
                if arg.is_empty() {
                    BotCommand::Help
                } else if let Some(rest) = arg.strip_prefix('@') {
                    let mut sp = rest.splitn(2, char::is_whitespace);
                    let target = sp
                        .next()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let body = sp.next().unwrap_or("").trim().to_string();
                    BotCommand::Steer {
                        target_node: target,
                        content: body,
                    }
                } else {
                    BotCommand::Steer {
                        target_node: None,
                        content: arg.to_string(),
                    }
                }
            }
            "new" | "reset" | "clear" => {
                let nid = if arg.is_empty() {
                    None
                } else {
                    Some(arg.to_string())
                };
                BotCommand::NewSession(nid)
            }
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
            "stop" | "cancel" | "abort" => {
                let nid = if arg.is_empty() {
                    None
                } else {
                    Some(arg.to_string())
                };
                BotCommand::Cancel(nid)
            }
            "recover" => {
                let nid = if arg.is_empty() {
                    None
                } else {
                    Some(arg.to_string())
                };
                BotCommand::Recover(nid)
            }
            "drain" | "handover" | "offwork" => {
                let mut parts = arg.splitn(2, char::is_whitespace);
                let target_node = parts
                    .next()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let reason = parts
                    .next()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                BotCommand::Drain {
                    target_node,
                    reason,
                }
            }
            "undrain" | "rejoin" => {
                let nid = if arg.is_empty() {
                    None
                } else {
                    Some(arg.to_string())
                };
                BotCommand::Undrain(nid)
            }
            "continue" | "cont" => {
                let mut tokens = arg.splitn(3, char::is_whitespace);
                let first = tokens.next().map(str::trim).filter(|s| !s.is_empty());
                let second = tokens.next().map(str::trim).filter(|s| !s.is_empty());
                let third = tokens.next().map(str::trim).filter(|s| !s.is_empty());
                match first {
                    None => BotCommand::ContinueSubtask {
                        subtask_id: None,
                        extra_rounds: 2,
                        directive: None,
                    },
                    Some(tok) if tok.trim_start_matches('+').parse::<u8>().is_ok() => {
                        let rounds = tok
                            .trim_start_matches('+')
                            .parse::<u8>()
                            .unwrap_or(2)
                            .clamp(1, 10);
                        let dir = match (second, third) {
                            (Some(b), Some(c)) => Some(format!("{b} {c}")),
                            (Some(b), None) => Some(b.to_string()),
                            _ => None,
                        };
                        BotCommand::ContinueSubtask {
                            subtask_id: None,
                            extra_rounds: rounds,
                            directive: dir,
                        }
                    }
                    Some(tok) if tok.starts_with("st_") || tok.contains('-') => {
                        if let Some(sec) = second
                            && let Ok(rounds) = sec.trim_start_matches('+').parse::<u8>()
                        {
                            BotCommand::ContinueSubtask {
                                subtask_id: Some(tok.to_string()),
                                extra_rounds: rounds.clamp(1, 10),
                                directive: third.map(str::to_string),
                            }
                        } else {
                            let dir = match (second, third) {
                                (Some(b), Some(c)) => Some(format!("{b} {c}")),
                                (Some(b), None) => Some(b.to_string()),
                                _ => None,
                            };
                            BotCommand::ContinueSubtask {
                                subtask_id: Some(tok.to_string()),
                                extra_rounds: 2,
                                directive: dir,
                            }
                        }
                    }
                    Some(_) => BotCommand::ContinueSubtask {
                        subtask_id: None,
                        extra_rounds: 2,
                        directive: Some(arg.to_string()),
                    },
                }
            }
            "drop" => {
                if arg.is_empty() {
                    BotCommand::DropSubtask {
                        subtask_id: None,
                        reason: None,
                    }
                } else {
                    let mut parts = arg.splitn(2, char::is_whitespace);
                    let first = parts.next().unwrap_or("").trim();
                    let rest = parts.next().map(str::trim).filter(|s| !s.is_empty());
                    if first.starts_with("st_") || first.contains('-') {
                        BotCommand::DropSubtask {
                            subtask_id: Some(first.to_string()),
                            reason: rest.map(str::to_string),
                        }
                    } else {
                        BotCommand::DropSubtask {
                            subtask_id: None,
                            reason: Some(arg.to_string()),
                        }
                    }
                }
            }
            "retry" => {
                let sid = if arg.is_empty() {
                    None
                } else {
                    Some(arg.to_string())
                };
                BotCommand::RetrySubtask(sid)
            }
            "accept" => {
                if arg.is_empty() {
                    BotCommand::AcceptSubtask {
                        subtask_id: None,
                        note: None,
                    }
                } else {
                    let mut parts = arg.splitn(2, char::is_whitespace);
                    let first = parts.next().unwrap_or("").trim();
                    let rest = parts.next().map(str::trim).filter(|s| !s.is_empty());
                    if first.starts_with("st_") || first.contains('-') {
                        BotCommand::AcceptSubtask {
                            subtask_id: Some(first.to_string()),
                            note: rest.map(str::to_string),
                        }
                    } else {
                        BotCommand::AcceptSubtask {
                            subtask_id: None,
                            note: Some(arg.to_string()),
                        }
                    }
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
            "goal" | "followup" | "track" => BotCommand::CreateGoal(arg.to_string()),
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
                node_id: None,
                turn_id: None,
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

    let thread_key_for_cmd = compute_channel_thread_key(&msg);
    let thread_doc_for_cmd = thread_key_for_cmd
        .as_deref()
        .map(|k| load_channel_thread(state, k))
        .unwrap_or_default();
    let quoted_for_cmd = resolve_quoted_thread_entry(
        &thread_doc_for_cmd,
        msg.reply_to_message_id.as_deref(),
        msg.quoted_text.as_deref(),
    )
    .cloned()
    .or_else(|| latest_recent_alert_entry(&thread_doc_for_cmd, now_ts).cloned());

    match cmd {
        BotCommand::Help => InboundReply {
            title: "Khora Commands".to_string(),
            markdown: [
                "### Khora Channel Commands",
                "- `/m` | `/menu` — Quick control menu (active agent, busy mode, online roster, shortcuts)",
                "- `/use <node>` — Switch active sticky chat agent immediately (0 tokens)",
                "- `/new [node]` — Start a fresh conversation (clears IM thread ledger & resets warm session; aliases: `/reset`, `/clear`)",
                "- `/stop [node]` — Interrupt active turn immediately (aliases: `/cancel`, `/abort`)",
                "- `/steer [@node] <instruction>` — Interrupt active turn and redirect the agent in the same session",
                "- `/mode [queue|steer]` — View or set how new messages behave while the agent is busy",
                "- `/history [1-10]` — Inspect recent IM messages in this conversation (default 5)",
                "- `/status` — Fleet state, active goals, and daily cost",
                "- `/pause` | `/resume` — Toggle global autonomy guardrails",
                "- `/wake [node]` — Wake sleeping agent(s) and advance boards",
                "- `/drain <node> [reason]` | `/undrain <node>` — Gracefully hand off work before a node goes offline (aliases: `/offwork`, `/handover`, `/rejoin`)",
                "- `/recover [node]` — Recover stalled/blocked node (auto-fills from quoted alert)",
                "- `/continue [rounds] [directive]` — Resume a review-paused subtask (+2 rounds by default) with an optional 1-line tie-breaker directive",
                "- `/accept [note]` | `/drop [reason]` — Approve or stop a review-paused/blocked subtask (auto-resolves active NeedsDecision subtask)",
                "- `/retry [subtask_id]` — Re-queue a failed subtask",
                "- `/approve [id] [once|space|deny]` | `/deny [id]` — Resolve pending approval",
                "- `/goal [objective]` | `/followup [note]` — Turn quoted alert or text into a tracked Goal immediately",
                "- `@<node> <message>` / `/<node> <message>` or quote any alert/reply to follow up directly",
            ]
            .join("\n"),
            command_kind: "help".to_string(),
            authorized: true,
            node_id: None,
            turn_id: None,
        },
        BotCommand::Menu => InboundReply {
            title: "Khora Menu".to_string(),
            markdown: build_channel_menu_markdown(
                state,
                &msg.channel_id,
                &thread_doc_for_cmd,
                now_ts,
            ),
            command_kind: "menu".to_string(),
            authorized: true,
            node_id: None,
            turn_id: None,
        },
        BotCommand::History(limit) => {
            let max_items = limit.unwrap_or(5).clamp(1, 10);
            let entries: Vec<&ChannelThreadEntry> = thread_doc_for_cmd
                .entries
                .iter()
                .filter(|e| !is_operational_noise_alert(e))
                .collect();
            let start = entries.len().saturating_sub(max_items);
            let slice = &entries[start..];
            let body = if slice.is_empty() {
                "No recent IM conversation history in this thread.".to_string()
            } else {
                let mut lines = vec![format!("### Recent IM History (last {})", slice.len())];
                for e in slice {
                    let who = if e.role == "assistant" {
                        e.node_id.as_deref().unwrap_or(&e.actor)
                    } else if e.role == "alert" {
                        e.node_id.as_deref().unwrap_or("alert")
                    } else {
                        "user"
                    };
                    lines.push(format!("- **{who}**: {}", truncate_thread_text(&e.text, 180)));
                }
                lines.join("\n")
            };
            InboundReply {
                title: "Khora History".to_string(),
                markdown: body,
                command_kind: "history".to_string(),
                authorized: true,
                node_id: None,
                turn_id: None,
            }
        }
        BotCommand::SwitchAgent(raw_target) => {
            let resolved = resolve_live_node_id(state, &raw_target);
            if resolved.is_empty() || !is_node_routable(state, &resolved) {
                InboundReply {
                    title: "Khora Switch Agent".to_string(),
                    markdown: format!(
                        "Agent `{raw_target}` is not online or not found. Send `/m` to see available agents."
                    ),
                    command_kind: "chat_error".to_string(),
                    authorized: true,
                    node_id: None,
                    turn_id: None,
                }
            } else {
                if let Some(ref tk) = thread_key_for_cmd {
                    append_channel_thread_entry(
                        state,
                        tk,
                        ChannelThreadEntry {
                            message_ids: Vec::new(),
                            role: "assistant".to_string(),
                            actor: resolved.clone(),
                            node_id: Some(resolved.clone()),
                            turn_id: None,
                            event_kind: Some("agent_switch".to_string()),
                            goal_id: None,
                            subtask_id: None,
                            approval_id: None,
                            text: format!("Switched active chat agent to {resolved}."),
                            ts: now_ts,
                        },
                        now_ts,
                    );
                }
                InboundReply {
                    title: "Khora Switch Agent".to_string(),
                    markdown: format!(
                        "Active chat agent switched to **`{resolved}`** (0 tokens). Send your next message directly, or `/new {resolved}` to reset its session."
                    ),
                    command_kind: "switch_agent".to_string(),
                    authorized: true,
                    node_id: Some(resolved),
                    turn_id: None,
                }
            }
        }
        BotCommand::BusyMode(maybe_mode) => {
            let current = get_channel_busy_mode(state, &msg.channel_id);
            let markdown = match maybe_mode.as_deref() {
                None => format!(
                    "Current busy message mode for `{}`: **`{current}`**.\n- `/mode queue` — Queue new messages behind active turn (default)\n- `/mode steer` — Interrupt active turn and apply new plain-text messages as steering instructions",
                    msg.channel_id
                ),
                Some("queue" | "steer") => {
                    let next_mode = maybe_mode.as_deref().unwrap_or("queue");
                    set_channel_busy_mode(state, &msg.channel_id, next_mode);
                    format!(
                        "Updated busy message mode for `{}`: `{current}` -> **`{next_mode}`** (takes effect immediately for new messages).",
                        msg.channel_id
                    )
                }
                Some(other) => format!(
                    "Invalid mode `{other}`. Use `/mode queue` or `/mode steer`."
                ),
            };
            InboundReply {
                title: "Khora Busy Mode".to_string(),
                markdown,
                command_kind: "busy_mode".to_string(),
                authorized: true,
                node_id: None,
                turn_id: None,
            }
        }
        BotCommand::Steer {
            target_node,
            content: steer_text,
        } => {
            let resolved_target = target_node
                .as_deref()
                .map(|raw| resolve_live_node_id(state, raw))
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    quoted_for_cmd
                        .as_ref()
                        .and_then(|e| e.node_id.clone())
                        .filter(|nid| is_node_routable(state, nid))
                })
                .or_else(|| recent_sticky_thread_node(state, &thread_doc_for_cmd, now_ts))
                .or_else(|| pick_single_busy_node(state));
            let Some(node_id) = resolved_target else {
                return InboundReply {
                    title: "Khora Steer".to_string(),
                    markdown: "Specify a target node (`/steer @node <instruction>`) or chat with an agent first.".to_string(),
                    command_kind: "chat_error".to_string(),
                    authorized: true,
                    node_id: None,
                    turn_id: None,
                };
            };
            if steer_text.trim().is_empty() {
                return InboundReply {
                    title: "Khora Steer".to_string(),
                    markdown: "Usage: `/steer [@node] <instruction>`.".to_string(),
                    command_kind: "chat_error".to_string(),
                    authorized: true,
                    node_id: Some(node_id),
                    turn_id: None,
                };
            }
            let was_busy = is_node_currently_busy(state, &node_id);
            if was_busy {
                let reason = format!("channel_steer({})", msg.provider);
                let _ = state.cancel_node_turns(&node_id, Some(&reason), false, now_ts);
            }
            let space_id = resolve_engine_space_id(
                state,
                msg.explicit_space_id.as_deref(),
                Some(&node_id),
            );
            let _ = state.engine().wake_sleeping_node(&node_id, now_ts);
            let steer_content = if was_busy {
                format!("[Steering Update]\n{}", steer_text.trim())
            } else {
                steer_text.trim().to_string()
            };
            match state.engine().submit_client_input(
                &actor_id,
                ClientInputPayload {
                    space_id: space_id.clone(),
                    target_node_id: Some(node_id.clone()),
                    input_type: 0,
                    content: steer_content,
                },
                now_ts,
            ) {
                Ok(dispatch) => {
                    if let Err(err) = state.send_dispatch(&dispatch) {
                        return InboundReply {
                            title: "Khora Steer".to_string(),
                            markdown: format!(
                                "Node `{node_id}` is not connected over WS: `{err:?}`."
                            ),
                            command_kind: "chat_error".to_string(),
                            authorized: true,
                            node_id: Some(node_id),
                            turn_id: None,
                        };
                    }
                    let tid = dispatch.payload.turn_id.clone();
                    let note = if was_busy {
                        format!(
                            "Interrupted active turn and sent steering instruction to **`{node_id}`** (`{tid}`)."
                        )
                    } else {
                        format!(
                            "No active turn was running; dispatched directly to **`{node_id}`** (`{tid}`)."
                        )
                    };
                    InboundReply {
                        title: format!("Khora Steer - {node_id}"),
                        markdown: note,
                        command_kind: "steer".to_string(),
                        authorized: true,
                        node_id: Some(node_id),
                        turn_id: Some(tid),
                    }
                }
                Err(err) => InboundReply {
                    title: "Khora Steer".to_string(),
                    markdown: format!("Could not dispatch steering update to `{node_id}`: `{err:?}`."),
                    command_kind: "chat_error".to_string(),
                    authorized: true,
                    node_id: Some(node_id),
                    turn_id: None,
                },
            }
        }
        BotCommand::Status => InboundReply {
            title: "Khora Status".to_string(),
            markdown: build_status_markdown(state, now_ts),
            command_kind: "status".to_string(),
            authorized: true,
            node_id: None,
            turn_id: None,
        },
        BotCommand::NewSession(maybe_node) => {
            let resolved_target = maybe_node
                .as_deref()
                .map(|raw| resolve_live_node_id(state, raw))
                .filter(|s| !s.is_empty());
            if let Some(ref tk) = thread_key_for_cmd {
                save_channel_thread(
                    state,
                    tk,
                    &ChannelThreadDoc {
                        entries: Vec::new(),
                        updated_at: now_ts,
                    },
                    now_ts,
                );
            }
            let space_id = resolve_engine_space_id(
                state,
                msg.explicit_space_id.as_deref(),
                resolved_target.as_deref(),
            );
            let actor_id = format!("admin_ch_{}", msg.channel_id.trim());
            let reset_nodes = state
                .reset_conversation_sessions(
                    &space_id,
                    &actor_id,
                    resolved_target.as_deref(),
                    now_ts,
                )
                .unwrap_or_default();
            if space_id != "sp_global" {
                let _ = state.engine().reset_space_conversation(
                    "sp_global",
                    &actor_id,
                    resolved_target.as_deref(),
                    now_ts,
                );
            }
            let scope_label = match resolved_target.as_deref() {
                Some(nid) => format!("`{nid}`"),
                None if reset_nodes.is_empty() => format!("space `{space_id}`"),
                None => reset_nodes
                    .iter()
                    .map(|n| format!("`{n}`"))
                    .collect::<Vec<_>>()
                    .join(", "),
            };
            InboundReply {
                title: "New Conversation".to_string(),
                markdown: format!(
                    "Started a fresh conversation for {scope_label} (cleared IM history & reset agent session)."
                ),
                command_kind: "new_session".to_string(),
                authorized: true,
                node_id: resolved_target,
                turn_id: None,
            }
        }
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
                node_id: None,
                turn_id: None,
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
                node_id: None,
                turn_id: None,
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
                node_id: None,
                turn_id: None,
            }
        }
        BotCommand::Cancel(maybe_node_id) => {
            let resolved = maybe_node_id
                .map(|raw| resolve_live_node_id(state, &raw))
                .or_else(|| quoted_for_cmd.as_ref().and_then(|e| e.node_id.clone()))
                .or_else(|| recent_sticky_thread_node(state, &thread_doc_for_cmd, now_ts))
                .or_else(|| pick_single_busy_node(state));
            let text = match resolved {
                Some(node_id) => {
                    let reason = format!("channel_bot_cancel({})", msg.provider);
                    match state.cancel_node_turns(&node_id, Some(&reason), true, now_ts) {
                        Ok((ids, dispatched)) => format!(
                            "Stopped `{}` active turn(s) on `{node_id}` ({:?}); re-dispatched `{dispatched}`.",
                            ids.len(),
                            ids
                        ),
                        Err(e) => format!("Stop failed for `{node_id}`: `{e:?}`"),
                    }
                }
                None => "Specify a node (`/stop <node>`) or quote an alert first.".to_string(),
            };
            InboundReply {
                title: "Khora Stop".to_string(),
                markdown: text,
                command_kind: "cancel".to_string(),
                authorized: true,
                node_id: None,
                turn_id: None,
            }
        }
        BotCommand::Recover(maybe_node_id) => {
            let resolved = maybe_node_id
                .map(|raw| resolve_live_node_id(state, &raw))
                .or_else(|| quoted_for_cmd.as_ref().and_then(|e| e.node_id.clone()));
            let text = match resolved {
                Some(node_id) => {
                    let _ = state.engine().wake_sleeping_node(&node_id, now_ts);
                    match state.engine().recover_blocked_node(&node_id, now_ts) {
                        Ok((_, sweep)) => {
                            let dispatched = sweep.dispatches.len();
                            state.forward_handoffs(&sweep.dispatches);
                            format!(
                                "Recovered node `{node_id}` and swept `{dispatched}` ready task(s)."
                            )
                        }
                        Err(e) => format!("Recover failed for `{node_id}`: `{e:?}`"),
                    }
                }
                None => "Specify a node (`/recover <node>`) or quote an alert first.".to_string(),
            };
            InboundReply {
                title: "Khora Recover".to_string(),
                markdown: text,
                command_kind: "recover".to_string(),
                authorized: true,
                node_id: None,
                turn_id: None,
            }
        }
        BotCommand::Drain {
            target_node,
            reason,
        } => {
            let resolved = target_node
                .map(|raw| resolve_live_node_id(state, &raw))
                .or_else(|| quoted_for_cmd.as_ref().and_then(|e| e.node_id.clone()));
            let text = match resolved {
                Some(node_id) => match state.engine().drain_node(
                    &node_id,
                    &actor_id,
                    reason,
                    None,
                    now_ts,
                ) {
                    Ok(outcome) => {
                        state.forward_handoffs(&outcome.dispatches);
                        if outcome.immediately_drained {
                            format!(
                                "Node `{node_id}` is now **draining** and has **0 active subtasks** (reassigned {} queued subtask(s), {} review(s)). Safe to go offline immediately! It will auto-resume scheduling when reconnecting after >=10m offline (or run `/undrain {node_id}` anytime).",
                                outcome.reassigned_subtask_ids.len(),
                                outcome.reassigned_verification_ids.len()
                            )
                        } else {
                            format!(
                                "Node `{node_id}` entered **draining** mode (new tasks blocked; reassigned {} queued subtask(s) & {} review(s)). Sent urgent handover signal for {} active subtask(s) ({}); you will be notified as soon as handoff finishes (deadline 10m; safe to close lid anytime and peers will auto-takeover).",
                                outcome.reassigned_subtask_ids.len(),
                                outcome.reassigned_verification_ids.len(),
                                outcome.active_subtask_ids.len(),
                                outcome.active_subtask_ids.join(", ")
                            )
                        }
                    }
                    Err(e) => format!("Drain failed for `{node_id}`: `{e:?}`"),
                },
                None => "Specify a node (`/drain <node> [reason]`, e.g. `/drain codex`) or quote an alert first.".to_string(),
            };
            InboundReply {
                title: "Khora Node Drain".to_string(),
                markdown: text,
                command_kind: "drain".to_string(),
                authorized: true,
                node_id: None,
                turn_id: None,
            }
        }
        BotCommand::Undrain(maybe_node_id) => {
            let resolved = maybe_node_id
                .map(|raw| resolve_live_node_id(state, &raw))
                .or_else(|| quoted_for_cmd.as_ref().and_then(|e| e.node_id.clone()));
            let text = match resolved {
                Some(node_id) => match state.engine().undrain_node(&node_id, &actor_id, now_ts) {
                    Ok(sweep) => {
                        state.forward_handoffs(&sweep.dispatches);
                        format!(
                            "Node `{node_id}` resumed normal scheduling (undrained); dispatched `{}` ready task(s).",
                            sweep.dispatches.len()
                        )
                    }
                    Err(e) => format!("Undrain failed for `{node_id}`: `{e:?}`"),
                },
                None => "Specify a node (`/undrain <node>`).".to_string(),
            };
            InboundReply {
                title: "Khora Node Resume".to_string(),
                markdown: text,
                command_kind: "undrain".to_string(),
                authorized: true,
                node_id: None,
                turn_id: None,
            }
        }
        BotCommand::ContinueSubtask {
            subtask_id,
            extra_rounds,
            directive,
        } => {
            let resolved = subtask_id
                .filter(|s| !s.trim().is_empty())
                .or_else(|| quoted_for_cmd.as_ref().and_then(|e| e.subtask_id.clone()))
                .or_else(|| {
                    state
                        .engine()
                        .list_subtasks_needing_decision()
                        .ok()
                        .and_then(|list| list.into_iter().next().map(|s| s.subtask_id))
                });
            let text = match resolved {
                Some(st_id) => match state.engine().continue_subtask_decision(
                    &st_id,
                    extra_rounds,
                    directive.clone(),
                    now_ts,
                ) {
                    Ok((st, dispatches)) => {
                        let dispatched = dispatches.len();
                        state.forward_handoffs(&dispatches);
                        let dir_note = directive
                            .as_deref()
                            .map(|d| format!(" with directive: \"{d}\""))
                            .unwrap_or_default();
                        format!(
                            "Granted +{extra_rounds} review round(s) to **`{}`** (now `{}/{}`){dir_note}; re-queued & dispatched `{dispatched}` turn(s).",
                            st.subtask_id, st.review_rounds, st.max_review_rounds
                        )
                    }
                    Err(e) => format!("Continue failed for subtask `{st_id}`: `{e:?}`"),
                },
                None => "No review-paused subtask found. Specify `/continue <subtask_id> [rounds] [directive]` or quote a Decision Brief.".to_string(),
            };
            InboundReply {
                title: "Khora Continue Decision".to_string(),
                markdown: text,
                command_kind: "continue_subtask".to_string(),
                authorized: true,
                node_id: None,
                turn_id: None,
            }
        }
        BotCommand::DropSubtask { subtask_id, reason } => {
            let resolved = subtask_id
                .filter(|s| !s.trim().is_empty())
                .or_else(|| quoted_for_cmd.as_ref().and_then(|e| e.subtask_id.clone()))
                .or_else(|| {
                    state
                        .engine()
                        .list_subtasks_needing_decision()
                        .ok()
                        .and_then(|list| list.into_iter().next().map(|s| s.subtask_id))
                });
            let text = match resolved {
                Some(st_id) => match state.engine().drop_subtask_decision(
                    &st_id,
                    reason.or_else(|| Some(format!("Stopped via IM ({actor_id})"))),
                    now_ts,
                ) {
                    Ok((st, dispatches)) => {
                        state.forward_handoffs(&dispatches);
                        format!(
                            "Stopped subtask **`{}`** (goal `{}`) and marked it Failed as requested.",
                            st.subtask_id, st.goal_id
                        )
                    }
                    Err(e) => format!("Drop failed for subtask `{st_id}`: `{e:?}`"),
                },
                None => "No review-paused subtask found. Specify `/drop <subtask_id> [reason]`.".to_string(),
            };
            InboundReply {
                title: "Khora Drop Decision".to_string(),
                markdown: text,
                command_kind: "drop_subtask".to_string(),
                authorized: true,
                node_id: None,
                turn_id: None,
            }
        }
        BotCommand::RetrySubtask(maybe_subtask_id) => {
            let resolved = maybe_subtask_id
                .filter(|s| !s.trim().is_empty())
                .or_else(|| quoted_for_cmd.as_ref().and_then(|e| e.subtask_id.clone()))
                .or_else(|| {
                    state
                        .engine()
                        .list_subtasks_needing_decision()
                        .ok()
                        .and_then(|list| list.into_iter().next().map(|s| s.subtask_id))
                });
            let text = match resolved {
                Some(st_id) => match state.engine().retry_failed_subtask(
                    &st_id,
                    2,
                    Some(format!("Resumed via IM channel command ({actor_id})")),
                    now_ts,
                ) {
                    Ok((st, dispatches)) => {
                        let dispatched = dispatches.len();
                        state.forward_handoffs(&dispatches);
                        format!(
                            "Resumed subtask `{}` (goal `{}`); dispatched `{dispatched}` turn(s).",
                            st.subtask_id, st.goal_id
                        )
                    }
                    Err(e) => format!("Retry failed for subtask `{st_id}`: `{e:?}`"),
                },
                None => "Specify a subtask (`/retry <subtask_id>`) or quote a blocked-subtask alert.".to_string(),
            };
            InboundReply {
                title: "Khora Retry".to_string(),
                markdown: text,
                command_kind: "retry".to_string(),
                authorized: true,
                node_id: None,
                turn_id: None,
            }
        }
        BotCommand::AcceptSubtask { subtask_id, note } => {
            let resolved = subtask_id
                .filter(|s| !s.trim().is_empty())
                .or_else(|| quoted_for_cmd.as_ref().and_then(|e| e.subtask_id.clone()))
                .or_else(|| {
                    state
                        .engine()
                        .list_subtasks_needing_decision()
                        .ok()
                        .and_then(|list| list.into_iter().next().map(|s| s.subtask_id))
                });
            let text = match resolved {
                Some(st_id) => match state.engine().accept_subtask_override(
                    &st_id,
                    note.or_else(|| Some(format!("Accepted via IM channel command ({actor_id})"))),
                    now_ts,
                ) {
                    Ok((st, dispatches)) => {
                        let dispatched = dispatches.len();
                        state.forward_handoffs(&dispatches);
                        format!(
                            "Accepted subtask **`{}`** as Done (goal `{}`, remaining remarks archived as follow-ups); unblocked & dispatched `{dispatched}` downstream turn(s).",
                            st.subtask_id, st.goal_id
                        )
                    }
                    Err(e) => format!("Accept override failed for subtask `{st_id}`: `{e:?}`"),
                },
                None => "Specify a subtask (`/accept <subtask_id>`) or quote a Decision Brief.".to_string(),
            };
            InboundReply {
                title: "Khora Accept".to_string(),
                markdown: text,
                command_kind: "accept".to_string(),
                authorized: true,
                node_id: None,
                turn_id: None,
            }
        }
        BotCommand::Approve {
            approval_id,
            decision,
        } => {
            let resolved_id = approval_id
                .or_else(|| quoted_for_cmd.as_ref().and_then(|e| e.approval_id.clone()))
                .or_else(|| {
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
                node_id: None,
                turn_id: None,
            }
        }
        BotCommand::CreateGoal(raw_objective) => {
            let trimmed_obj = raw_objective.trim();
            let (objective, criteria) = if let Some(ref alert) = quoted_for_cmd {
                let obj = if trimmed_obj.is_empty() {
                    format!(
                        "Follow up on alert from {}: {}",
                        alert.node_id.as_deref().unwrap_or(&alert.actor),
                        truncate_thread_text(alert.text.lines().next().unwrap_or(&alert.text), 120)
                    )
                } else {
                    trimmed_obj.to_string()
                };
                let crit = format!(
                    "Triggered as IM follow-up to alert/message from `{}`:\n\n{}\n\nOperator instruction: {}",
                    alert.node_id.as_deref().unwrap_or(&alert.actor),
                    alert.text,
                    if trimmed_obj.is_empty() {
                        "Diagnose root cause, remediate or verify stability, and report outcome via khora_notify_human."
                    } else {
                        trimmed_obj
                    }
                );
                (obj, Some(crit))
            } else if trimmed_obj.is_empty() {
                return InboundReply {
                    title: "Khora Goal".to_string(),
                    markdown: "Usage: `/goal <objective>` (or quote any alert and send `/goal` or `/followup` to turn it into a tracked task).".to_string(),
                    command_kind: "goal".to_string(),
                    authorized: true,
                    node_id: None,
                    turn_id: None,
                };
            } else {
                (trimmed_obj.to_string(), None)
            };
            let sid = resolve_engine_space_id(
                state,
                msg.explicit_space_id.as_deref(),
                quoted_for_cmd.as_ref().and_then(|e| e.node_id.as_deref()),
            );
            let text = match state.engine().create_goal(
                &actor_id,
                CreateGoalBody {
                    goal_id: None,
                    space_id: sid.clone(),
                    objective: objective.clone(),
                    acceptance_criteria: criteria,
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
                        Err(_) => "Goal created (will auto-plan when a teammate is free).".to_string(),
                    };
                    format!(
                        "Created tracked follow-up goal `{}` in `{sid}`.\n- Objective: {objective}\n- {plan_note}",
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
                node_id: None,
                turn_id: None,
            }
        }
        BotCommand::Chat {
            target_node,
            content: msg_text,
        } => {
            let thread_key = compute_channel_thread_key(&msg);
            let thread_doc = thread_key
                .as_deref()
                .map(|k| load_channel_thread(state, k))
                .unwrap_or_default();
            let quoted_entry = resolve_quoted_thread_entry(
                &thread_doc,
                msg.reply_to_message_id.as_deref(),
                msg.quoted_text.as_deref(),
            )
            .cloned();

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

            // Sticky Quote Routing: when the user quotes/replies to a specific agent's message
            // without explicitly @-mentioning a different agent, route straight back to that agent.
            let quoted_target = if explicit_target.is_none() {
                quoted_entry
                    .as_ref()
                    .and_then(|e| e.node_id.as_deref())
                    .filter(|nid| is_node_routable(state, nid))
                    .map(str::to_string)
            } else {
                None
            };
            let quoted_is_alert = quoted_entry.as_ref().is_some_and(|e| e.role == "alert");

            let sticky_thread_target = if explicit_target.is_none() && quoted_target.is_none() {
                recent_sticky_thread_node(state, &thread_doc, now_ts)
            } else {
                None
            };

            let routing_text = build_routing_hint_text(
                &thread_doc,
                quoted_entry.as_ref(),
                msg.quoted_text.as_deref(),
                sticky_thread_target.as_deref(),
                &msg_text,
            );
            let hint_space_id =
                resolve_engine_space_id(state, msg.explicit_space_id.as_deref(), None);
            let mut jev_picked: Option<String> = None;
            if explicit_target.is_none()
                && quoted_target.is_none()
                && let Some(route) = crate::decision::decide_inbound_route(
                    state,
                    Some(&hint_space_id),
                    &routing_text,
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
                        node_id: None,
                        turn_id: None,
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
                            node_id: None,
                            turn_id: None,
                        };
                    }
                }
                jev_picked = route.target_node;
            }

            let allow_busy_triage = should_allow_busy_triage(
                explicit_target.is_some(),
                quoted_target.is_some(),
                quoted_is_alert,
                jev_picked.is_some(),
                sticky_thread_target.is_some(),
            );

            let chosen_node_initial = explicit_target
                .clone()
                .or(quoted_target)
                .or(jev_picked)
                .or(sticky_thread_target)
                .or_else(|| pick_default_chat_node(state));

            // Busy-Aware IM Triage: ONLY reroute away from a busy node when there is NO active
            // target commitment (no explicit mention, no quoted assistant reply, no JEV target,
            // and no recent sticky thread partner) — or when replying to a system alert about a
            // stalled node. Never hijack an ongoing conversation or JEV-routed turn, and never
            // inject workflow directives telling the peer to create goals.
            let mut busy_triage_note: Option<String> = None;
            let chosen_node = match chosen_node_initial {
                Some(ref nid) if allow_busy_triage && is_node_currently_busy(state, nid) => {
                    if let Some(idle_peer) = pick_idle_triage_node(state, Some(nid)) {
                        busy_triage_note = Some(format!(
                            "`{nid}` is currently busy, so `{idle_peer}` is handling this reply with the quoted context."
                        ));
                        Some(idle_peer)
                    } else {
                        Some(nid.clone())
                    }
                }
                other => other,
            };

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
                    node_id: None,
                    turn_id: None,
                };
            };

            let target_busy_before_dispatch = is_node_currently_busy(state, &node_id);
            let channel_busy_mode = get_channel_busy_mode(state, &msg.channel_id);
            let auto_steer = target_busy_before_dispatch
                && channel_busy_mode == "steer"
                && msg.attachments.is_empty()
                && quoted_entry.is_none()
                && msg.quoted_text.as_deref().is_none_or(|s| s.trim().is_empty())
                && !msg_text.trim().is_empty();
            if auto_steer {
                let reason = format!("channel_auto_steer({})", msg.provider);
                let _ = state.cancel_node_turns(&node_id, Some(&reason), false, now_ts);
            }
            let target_busy_after_steer = !auto_steer && target_busy_before_dispatch;
            let target_busy_turn_hint = if target_busy_after_steer {
                active_turn_summary_for_node(state, &node_id)
            } else {
                None
            };

            let attachment_count = msg.attachments.len();
            let mut enriched_text = build_channel_context_prompt(
                &thread_doc,
                quoted_entry.as_ref(),
                msg.quoted_text.as_deref(),
                msg.quoted_sender.as_deref(),
                &msg_text,
            );
            if auto_steer {
                enriched_text = format!("[Steering Update]\n{enriched_text}");
            }
            if let Some(ref note) = busy_triage_note {
                enriched_text = format!("[System Routing Note]\n{note}\n\n{enriched_text}");
            }
            let composed_content = compose_message_with_attachments(&enriched_text, &msg.attachments);
            let _ = state.engine().wake_sleeping_node(&node_id, now_ts);

            let mut rx = state.engine().events().subscribe();
            let dispatch = match state.engine().submit_client_input(
                &actor_id,
                ClientInputPayload {
                    space_id: space_id.clone(),
                    target_node_id: Some(node_id.clone()),
                    input_type: 0,
                    content: composed_content.clone(),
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
                            node_id: Some(node_id),
                            turn_id: None,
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
                        node_id: Some(node_id),
                        turn_id: None,
                    };
                }
            };
            let mut active_turn_id = dispatch.payload.turn_id.clone();

            // Persist the inbound user message into the channel thread ledger immediately.
            if let Some(ref tkey) = thread_key {
                let mut mids = Vec::new();
                if let Some(mid) = msg.message_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                {
                    mids.push(mid.to_string());
                }
                append_channel_thread_entry(
                    state,
                    tkey,
                    ChannelThreadEntry {
                        message_ids: mids,
                        role: "user".to_string(),
                        actor: if msg.sender_id.trim().is_empty() {
                            actor_id.clone()
                        } else {
                            msg.sender_id.clone()
                        },
                        node_id: Some(node_id.clone()),
                        turn_id: Some(active_turn_id.clone()),
                        event_kind: None,
                        goal_id: None,
                        subtask_id: None,
                        approval_id: None,
                        text: truncate_thread_text(&msg_text, 1_200),
                        ts: now_ts,
                    },
                    now_ts,
                );
            }

            if let Some(ref tx) = progress_tx {
                let _ = tx.send(InboundProgress::Accepted {
                    node_id: node_id.clone(),
                    turn_id: active_turn_id.clone(),
                    space_id: space_id.clone(),
                    attachment_count,
                    queued_behind_busy: target_busy_after_steer,
                    busy_note: target_busy_turn_hint,
                });
            }

            let is_async_channel = progress_tx.is_some();
            let mut live_waiter_guard = if is_async_channel {
                state.mark_channel_waiter_active(&active_turn_id);
                persist_pending_channel_reply(
                    state,
                    &PendingChannelReply {
                        turn_id: active_turn_id.clone(),
                        channel_id: msg.channel_id.clone(),
                        provider: msg.provider.clone(),
                        thread_key: thread_key.clone(),
                        node_id: node_id.clone(),
                        space_id: space_id.clone(),
                        conversation_id: msg.conversation_id.clone(),
                        sender_id: msg.sender_id.clone(),
                        user_prompt_preview: truncate_thread_text(&msg_text, 140),
                        created_at: now_ts,
                    },
                    now_ts,
                );
                Some(LiveChannelWaiterGuard {
                    state,
                    turn_id: active_turn_id.clone(),
                })
            } else {
                None
            };
            let timeout_secs = if is_async_channel {
                ASYNC_CHANNEL_REPLY_TIMEOUT_SECS
            } else {
                SYNC_HTTP_REPLY_TIMEOUT_SECS
            };
            let started_at = Instant::now();

            let reply = tokio::time::timeout(Duration::from_secs(timeout_secs), async {
                let mut accumulated = String::new();
                let mut last_phase_label = String::from("Working");
                let mut turn_dispatched_at = Instant::now();
                let mut auto_retried = false;
                let mut keepalive =
                    tokio::time::interval(Duration::from_secs(ASYNC_KEEPALIVE_INTERVAL_SECS));
                keepalive.tick().await;

                loop {
                    tokio::select! {
                        recv_res = rx.recv() => {
                            match recv_res {
                                Ok(HubEvent::TurnStream(ev)) if ev.turn_id == active_turn_id => {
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
                                                        turn_id: active_turn_id.clone(),
                                                        accumulated: accumulated.clone(),
                                                    });
                                                }
                                            } else {
                                                let summary: String = ev
                                                    .delta
                                                    .trim()
                                                    .chars()
                                                    .take(80)
                                                    .collect();
                                                if !summary.is_empty() {
                                                    last_phase_label = summary.clone();
                                                }
                                                if let Some(ref tx) = progress_tx {
                                                    let _ = tx.send(InboundProgress::Phase {
                                                        node_id: node_id.clone(),
                                                        turn_id: active_turn_id.clone(),
                                                        phase_code: ev.phase_code,
                                                        summary,
                                                    });
                                                }
                                            }
                                        }
                                    }
                                }
                                Ok(HubEvent::ApprovalPending(ap))
                                    if ap.node_id == node_id && ap.turn_id == active_turn_id =>
                                {
                                    // Mid-turn human approval popped up below the streaming card;
                                    // seal the upper card cleanly so the final answer renders
                                    // below the user's approval reply (dsh-im Issue #662 pattern).
                                    if let Some(ref tx) = progress_tx {
                                        let _ = tx.send(InboundProgress::InteractionHandoff {
                                            node_id: node_id.clone(),
                                            turn_id: active_turn_id.clone(),
                                            reason: format!(
                                                "Approval requested ({}); final answer will arrive below once resolved.",
                                                ap.tool_id
                                            ),
                                        });
                                    }
                                }
                                Ok(_) => {}
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                    // Recover immediately if the Done event fell in a lagged gap.
                                    if let Some(done_out) = lookup_completed_turn_output(
                                        state,
                                        &node_id,
                                        &space_id,
                                        &active_turn_id,
                                    ) {
                                        return Some(done_out);
                                    }
                                    continue;
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                            }
                        }
                        _ = keepalive.tick() => {
                            // 1. Check persisted TurnDone in case broadcast lagged or node reconnected.
                            if let Some(done_out) = lookup_completed_turn_output(
                                state,
                                &node_id,
                                &space_id,
                                &active_turn_id,
                            ) {
                                return Some(done_out);
                            }
                            // 2. If the turn disappeared from the node's active_turns (e.g. node
                            //    restarted during upgrade or disconnected mid-flight) without
                            //    producing TurnDone, wait up to 45s for reconnect and auto-resume
                            //    once into the same IM card before failing cleanly.
                            if turn_dispatched_at.elapsed() >= Duration::from_secs(15) {
                                let turn_still_active = state
                                    .engine()
                                    .nodes()
                                    .get_node(&node_id)
                                    .ok()
                                    .flatten()
                                    .is_some_and(|rec| {
                                        rec.active_turns
                                            .iter()
                                            .any(|t| t.turn_id == active_turn_id)
                                    });
                                if !turn_still_active {
                                    if let Some(done_out) = lookup_completed_turn_output(
                                        state,
                                        &node_id,
                                        &space_id,
                                        &active_turn_id,
                                    ) {
                                        return Some(done_out);
                                    }
                                    if !auto_retried && is_async_channel {
                                        auto_retried = true;
                                        if let Some(ref tx) = progress_tx {
                                            let _ = tx.send(InboundProgress::Phase {
                                                node_id: node_id.clone(),
                                                turn_id: active_turn_id.clone(),
                                                phase_code: PhaseCode::ToolExec,
                                                summary: format!(
                                                    "Node {node_id} restarted mid-turn; waiting for reconnect to auto-resume..."
                                                ),
                                            });
                                        }
                                        let mut reconnected = state.is_node_connected(&node_id)
                                            && !state.engine().is_node_draining(&node_id);
                                        let wait_deadline =
                                            Instant::now() + Duration::from_secs(45);
                                        while !reconnected && Instant::now() < wait_deadline {
                                            tokio::time::sleep(Duration::from_secs(2)).await;
                                            if let Some(done_out) = lookup_completed_turn_output(
                                                state,
                                                &node_id,
                                                &space_id,
                                                &active_turn_id,
                                            ) {
                                                return Some(done_out);
                                            }
                                            reconnected = state.is_node_connected(&node_id)
                                                && !state.engine().is_node_draining(&node_id);
                                        }
                                        if reconnected {
                                            let retry_ts = state.now_ts();
                                            let _ = state
                                                .engine()
                                                .wake_sleeping_node(&node_id, retry_ts);
                                            if let Ok(retry_dispatch) =
                                                state.engine().submit_client_input(
                                                    &actor_id,
                                                    ClientInputPayload {
                                                        space_id: space_id.clone(),
                                                        target_node_id: Some(node_id.clone()),
                                                        input_type: 0,
                                                        content: composed_content.clone(),
                                                    },
                                                    retry_ts,
                                                )
                                                && state.send_dispatch(&retry_dispatch).is_ok()
                                            {
                                                let old_turn_id = active_turn_id.clone();
                                                delete_pending_channel_reply(state, &old_turn_id);
                                                active_turn_id =
                                                    retry_dispatch.payload.turn_id.clone();
                                                turn_dispatched_at = Instant::now();
                                                accumulated.clear();
                                                last_phase_label = format!(
                                                    "Resumed after reconnect ({active_turn_id})"
                                                );
                                                if let Some(ref mut guard) = live_waiter_guard {
                                                    guard.switch_turn(active_turn_id.clone());
                                                }
                                                persist_pending_channel_reply(
                                                    state,
                                                    &PendingChannelReply {
                                                        turn_id: active_turn_id.clone(),
                                                        channel_id: msg.channel_id.clone(),
                                                        provider: msg.provider.clone(),
                                                        thread_key: thread_key.clone(),
                                                        node_id: node_id.clone(),
                                                        space_id: space_id.clone(),
                                                        conversation_id: msg
                                                            .conversation_id
                                                            .clone(),
                                                        sender_id: msg.sender_id.clone(),
                                                        user_prompt_preview: truncate_thread_text(
                                                            &msg_text, 140,
                                                        ),
                                                        created_at: retry_ts,
                                                    },
                                                    retry_ts,
                                                );
                                                if let Some(ref tx) = progress_tx {
                                                    let _ = tx.send(InboundProgress::Phase {
                                                        node_id: node_id.clone(),
                                                        turn_id: active_turn_id.clone(),
                                                        phase_code: PhaseCode::ToolExec,
                                                        summary: format!(
                                                            "Node {node_id} reconnected — auto-resumed {old_turn_id} -> {active_turn_id}"
                                                        ),
                                                    });
                                                }
                                                continue;
                                            }
                                        }
                                    }
                                    return Some(format!(
                                        "Turn `{active_turn_id}` was interrupted before completion (node `{node_id}` restarted or disconnected). Please resend to continue."
                                    ));
                                }
                            }
                            // 3. Refresh elapsed status silently on the live streaming card.
                            if let Some(ref tx) = progress_tx {
                                let elapsed_secs = started_at.elapsed().as_secs();
                                let mins = elapsed_secs / 60;
                                let secs = elapsed_secs % 60;
                                let elapsed_label = if mins > 0 {
                                    format!("{mins}m {secs:02}s")
                                } else {
                                    format!("{secs}s")
                                };
                                let _ = tx.send(InboundProgress::Phase {
                                    node_id: node_id.clone(),
                                    turn_id: active_turn_id.clone(),
                                    phase_code: PhaseCode::ToolExec,
                                    summary: format!(
                                        "Still working ({elapsed_label}) · {last_phase_label}"
                                    ),
                                });
                            }
                        }
                    }
                }
            })
            .await;

            let turn_id = active_turn_id;
            let (body, raw_reply_for_ledger, turn_finished) = match reply {
                Ok(Some(text)) if !text.trim().is_empty() => {
                    let clean = text.trim().to_string();
                    (
                        format!("**{node_id}** (`{turn_id}`):\n\n{clean}"),
                        Some(clean),
                        true,
                    )
                }
                Ok(Some(_)) => (
                    format!("**{node_id}** completed turn `{turn_id}` (empty output)."),
                    None,
                    true,
                ),
                Ok(None) => (
                    format!("Stream closed while waiting for `{node_id}` (`{turn_id}`)."),
                    None,
                    false,
                ),
                Err(_) => (
                    format!(
                        "**{node_id}** is still working on `{turn_id}` (>{timeout_secs}s). Use `/status` or open Console to inspect progress."
                    ),
                    None,
                    false,
                ),
            };
            if is_async_channel && turn_finished {
                delete_pending_channel_reply(state, &turn_id);
            }
            drop(live_waiter_guard);

            if let (Some(tkey), Some(clean_reply)) = (thread_key.as_deref(), raw_reply_for_ledger) {
                append_channel_thread_entry(
                    state,
                    tkey,
                    ChannelThreadEntry {
                        message_ids: Vec::new(),
                        role: "assistant".to_string(),
                        actor: node_id.clone(),
                        node_id: Some(node_id.clone()),
                        turn_id: Some(turn_id.clone()),
                        event_kind: None,
                        goal_id: None,
                        subtask_id: None,
                        approval_id: None,
                        text: truncate_thread_text(&clean_reply, 1_200),
                        ts: state.now_ts(),
                    },
                    state.now_ts(),
                );
            }

            InboundReply {
                title: format!("Khora - {node_id}"),
                markdown: body,
                command_kind: "chat".to_string(),
                authorized: true,
                node_id: Some(node_id),
                turn_id: Some(turn_id),
            }
        }
    }
}

/// Persistent ext-store namespace tracking in-flight async IM channel replies so replies
/// survive `khora-hub` restarts (delivered automatically on late `TurnDone`, or explicitly
/// notified when a turn was lost across a restart).
pub const WORLD_CHANNEL_PENDING_REPLIES_EXT_NS: &str = "world.channel_pending_replies";
const ORPHANED_CHANNEL_REPLY_GRACE_SECS: i64 = 120;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingChannelReply {
    turn_id: String,
    channel_id: String,
    provider: String,
    #[serde(default)]
    thread_key: Option<String>,
    node_id: String,
    #[serde(default)]
    space_id: String,
    #[serde(default)]
    conversation_id: Option<String>,
    #[serde(default)]
    sender_id: String,
    #[serde(default)]
    user_prompt_preview: String,
    created_at: i64,
}

struct LiveChannelWaiterGuard<'a> {
    state: &'a HubState,
    turn_id: String,
}

impl LiveChannelWaiterGuard<'_> {
    fn switch_turn(&mut self, new_turn_id: String) {
        self.state.clear_channel_waiter(&self.turn_id);
        self.turn_id = new_turn_id;
        self.state.mark_channel_waiter_active(&self.turn_id);
    }
}

impl Drop for LiveChannelWaiterGuard<'_> {
    fn drop(&mut self) {
        self.state.clear_channel_waiter(&self.turn_id);
    }
}

fn persist_pending_channel_reply(state: &HubState, entry: &PendingChannelReply, now_ts: i64) {
    let key = sanitize_ext_key_part(&entry.turn_id, 64);
    if key.is_empty() {
        return;
    }
    if let Ok(val) = serde_json::to_value(entry) {
        let _ = state.engine().put_ext_doc(
            WORLD_CHANNEL_PENDING_REPLIES_EXT_NS,
            &key,
            val,
            now_ts,
        );
    }
}

fn delete_pending_channel_reply(state: &HubState, turn_id: &str) {
    let key = sanitize_ext_key_part(turn_id, 64);
    if !key.is_empty() {
        let _ = state
            .engine()
            .delete_ext_doc(WORLD_CHANNEL_PENDING_REPLIES_EXT_NS, &key);
    }
}

fn take_pending_channel_reply(state: &HubState, turn_id: &str) -> Option<PendingChannelReply> {
    let key = sanitize_ext_key_part(turn_id, 64);
    if key.is_empty() {
        return None;
    }
    let doc = state
        .engine()
        .get_ext_doc(WORLD_CHANNEL_PENDING_REPLIES_EXT_NS, &key)
        .ok()?;
    let entry: PendingChannelReply = serde_json::from_value(doc.data).ok()?;
    let removed = state
        .engine()
        .delete_ext_doc(WORLD_CHANNEL_PENDING_REPLIES_EXT_NS, &key)
        .ok()
        .unwrap_or(false);
    if removed { Some(entry) } else { None }
}

fn send_single_channel_proactive_message(
    state: &HubState,
    channel_id: &str,
    event: &str,
    title: String,
    summary: String,
    data: Value,
    now_ts: i64,
) {
    let cfg = state.get_webhook_config();
    let targets: Vec<_> = cfg
        .webhooks
        .into_iter()
        .filter(|ep| ep.enabled && ep.id == channel_id)
        .collect();
    if targets.is_empty() {
        return;
    }
    crate::webhooks::spawn_webhook_fanout_with_actions(
        targets,
        cfg.render,
        event.to_string(),
        title,
        summary,
        data,
        now_ts,
        Vec::new(),
    );
}

/// Called from `OpCode::TurnDone` handling: if an async IM reply was waiting on `turn_id`
/// before a Hub restart (or past the live streaming timeout) and no live in-memory waiter
/// exists anymore, proactively delivers the finished reply back to the originating channel.
pub fn maybe_deliver_recovered_channel_reply(
    state: &HubState,
    node_id: &str,
    turn_id: &str,
    output: &str,
    now_ts: i64,
) {
    if state.has_live_channel_waiter(turn_id) {
        return;
    }
    let Some(pending) = take_pending_channel_reply(state, turn_id) else {
        return;
    };
    let clean = output.trim();
    let reply_text = if clean.is_empty() {
        format!("**{node_id}** completed turn `{turn_id}` (empty output).")
    } else {
        format!("**{node_id}** (`{turn_id}`):\n\n{clean}")
    };
    if let Some(ref tkey) = pending.thread_key
        && !clean.is_empty()
    {
        append_channel_thread_entry(
            state,
            tkey,
            ChannelThreadEntry {
                message_ids: Vec::new(),
                role: "assistant".to_string(),
                actor: node_id.to_string(),
                node_id: Some(node_id.to_string()),
                turn_id: Some(turn_id.to_string()),
                event_kind: None,
                goal_id: None,
                subtask_id: None,
                approval_id: None,
                text: truncate_thread_text(clean, 1_200),
                ts: now_ts,
            },
            now_ts,
        );
    }
    let title = format!("Khora - {node_id}");
    let data = serde_json::json!({
        "node_id": node_id,
        "from_node_id": node_id,
        "turn_id": turn_id,
        "channel_id": pending.channel_id,
        "provider": pending.provider,
        "recovered_after_restart": true,
        "message": reply_text,
    });
    send_single_channel_proactive_message(
        state,
        &pending.channel_id,
        "channel_recovered_reply",
        title,
        reply_text,
        data,
        now_ts,
    );
}

/// Maintenance sweep: detects persisted async IM replies orphaned by a Hub restart whose
/// target turn is no longer active on the node, and sends a clear recovery notice instead of
/// leaving the user silently hanging forever.
pub fn sweep_orphaned_channel_replies(state: &HubState, now_ts: i64) -> usize {
    let Ok(docs) = state
        .engine()
        .list_ext_docs(WORLD_CHANNEL_PENDING_REPLIES_EXT_NS)
    else {
        return 0;
    };
    let mut swept = 0usize;
    for doc in docs {
        let Ok(pending) = serde_json::from_value::<PendingChannelReply>(doc.data) else {
            let _ = state
                .engine()
                .delete_ext_doc(WORLD_CHANNEL_PENDING_REPLIES_EXT_NS, &doc.key);
            continue;
        };
        if state.has_live_channel_waiter(&pending.turn_id) {
            continue;
        }
        if now_ts.saturating_sub(pending.created_at) < ORPHANED_CHANNEL_REPLY_GRACE_SECS {
            continue;
        }
        let turn_still_active = state
            .engine()
            .nodes()
            .get_node(&pending.node_id)
            .ok()
            .flatten()
            .is_some_and(|rec| {
                rec.active_turns
                    .iter()
                    .any(|t| t.turn_id == pending.turn_id)
            });
        if turn_still_active {
            continue;
        }
        let Some(claimed) = take_pending_channel_reply(state, &pending.turn_id) else {
            continue;
        };
        // Check whether TurnDone already landed in event_log right before the sweep.
        let lookup_space = if claimed.space_id.trim().is_empty() {
            "sp_global"
        } else {
            claimed.space_id.as_str()
        };
        if let Some(done_out) = lookup_completed_turn_output(
            state,
            &claimed.node_id,
            lookup_space,
            &claimed.turn_id,
        ) {
            let reply_text = format!("**{}** (`{}`):\n\n{}", claimed.node_id, claimed.turn_id, done_out.trim());
            send_single_channel_proactive_message(
                state,
                &claimed.channel_id,
                "channel_recovered_reply",
                format!("Khora - {}", claimed.node_id),
                reply_text.clone(),
                serde_json::json!({
                    "node_id": claimed.node_id,
                    "turn_id": claimed.turn_id,
                    "message": reply_text,
                }),
                now_ts,
            );
            swept += 1;
            continue;
        }
        let notice = format!(
            "Hub restarted while `{}` (`{}`) was queued/running for your message: \"{}\". Resend it or reply `/goal` to track as a task.",
            claimed.node_id, claimed.turn_id, claimed.user_prompt_preview
        );
        send_single_channel_proactive_message(
            state,
            &claimed.channel_id,
            "channel_reply_interrupted",
            format!("Khora Notice - {}", claimed.node_id),
            notice.clone(),
            serde_json::json!({
                "node_id": claimed.node_id,
                "turn_id": claimed.turn_id,
                "message": notice,
            }),
            now_ts,
        );
        swept += 1;
    }
    swept
}

fn sanitize_ext_key_part(raw: &str, max_len: usize) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
        if out.len() >= max_len {
            break;
        }
    }
    out.trim_matches('_').to_string()
}

fn compute_channel_thread_key(msg: &InboundMessage) -> Option<String> {
    let ch = sanitize_ext_key_part(&msg.channel_id, 32);
    let conv_raw = msg
        .conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let s = msg.sender_id.trim();
            if s.is_empty() { None } else { Some(s) }
        })?;
    let conv = sanitize_ext_key_part(conv_raw, 56);
    if ch.is_empty() || conv.is_empty() {
        return None;
    }
    Some(format!("{ch}__{conv}"))
}

fn truncate_thread_text(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let head: String = trimmed.chars().take(max_chars).collect();
        format!("{head}...")
    }
}

fn load_channel_thread(state: &HubState, thread_key: &str) -> ChannelThreadDoc {
    state
        .engine()
        .get_ext_doc(WORLD_CHANNEL_THREADS_EXT_NS, thread_key)
        .ok()
        .and_then(|doc| serde_json::from_value::<ChannelThreadDoc>(doc.data).ok())
        .unwrap_or_default()
}

fn save_channel_thread(state: &HubState, thread_key: &str, doc: &ChannelThreadDoc, now_ts: i64) {
    if let Ok(val) = serde_json::to_value(doc) {
        let _ = state
            .engine()
            .put_ext_doc(WORLD_CHANNEL_THREADS_EXT_NS, thread_key, val, now_ts);
    }
}

fn append_channel_thread_entry(
    state: &HubState,
    thread_key: &str,
    entry: ChannelThreadEntry,
    now_ts: i64,
) {
    let mut doc = load_channel_thread(state, thread_key);
    doc.entries.push(entry);
    if doc.entries.len() > MAX_CHANNEL_THREAD_ENTRIES {
        let drop_n = doc.entries.len() - MAX_CHANNEL_THREAD_ENTRIES;
        doc.entries.drain(0..drop_n);
    }
    doc.updated_at = now_ts;
    save_channel_thread(state, thread_key, &doc, now_ts);
}

fn attach_outbound_message_id_to_thread(
    state: &HubState,
    thread_key: &str,
    turn_id: Option<&str>,
    outbound_msg_id: &str,
    now_ts: i64,
) {
    let out_id = outbound_msg_id.trim();
    if out_id.is_empty() {
        return;
    }
    let mut doc = load_channel_thread(state, thread_key);
    let target = if let Some(tid) = turn_id {
        doc.entries
            .iter_mut()
            .rev()
            .find(|e| e.role == "assistant" && e.turn_id.as_deref() == Some(tid))
    } else {
        doc.entries.iter_mut().rev().find(|e| e.role == "assistant")
    };
    if let Some(entry) = target {
        if !entry.message_ids.iter().any(|m| m == out_id) {
            entry.message_ids.push(out_id.to_string());
            doc.updated_at = now_ts;
            save_channel_thread(state, thread_key, &doc, now_ts);
        }
    }
}

/// Persists a proactive outbound alert/notification into every matching bidirectional IM
/// channel's thread ledger so quoting or replying to the alert in DingTalk/Feishu/etc.
/// automatically resolves the full alert body, sender node, goal/subtask IDs, and actions.
pub fn record_proactive_alert_in_channel_threads(
    state: &HubState,
    endpoints: &[crate::webhooks::WebhookEndpoint],
    event: &str,
    title: &str,
    summary: &str,
    data: &Value,
    now_ts: i64,
) {
    // Skip noisy lifecycle presence pings and connectivity tests from polluting IM chat history.
    if matches!(event, "node_online" | "webhook_test") {
        return;
    }
    let from_node = data
        .get("from_node_id")
        .or_else(|| data.get("node_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let turn_id = data
        .get("turn_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let goal_id = data
        .get("goal_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let subtask_id = data
        .get("subtask_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let approval_id = data
        .get("approval_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let alert_body = data
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| summary.trim());
    let alert_title = data
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| title.trim());
    let combined = if alert_body.is_empty() || alert_body == alert_title {
        format!("[Alert:{event}] {alert_title}")
    } else {
        format!("[Alert:{event}] {alert_title}\n{alert_body}")
    };

    for ep in endpoints {
        if !ep.enabled {
            continue;
        }
        let Some(ref bi) = ep.bidirectional else {
            continue;
        };
        if !bi.enabled {
            continue;
        }
        let Some(target) = bi
            .last_chat_target
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let conv_raw = if bi.last_chat_type.as_deref() == Some("group") {
            target.to_string()
        } else {
            format!("dm:{target}")
        };
        let ch_part = sanitize_ext_key_part(&ep.id, 32);
        let conv_part = sanitize_ext_key_part(&conv_raw, 56);
        if ch_part.is_empty() || conv_part.is_empty() {
            continue;
        }
        let tkey = format!("{ch_part}__{conv_part}");
        append_channel_thread_entry(
            state,
            &tkey,
            ChannelThreadEntry {
                message_ids: Vec::new(),
                role: "alert".to_string(),
                actor: from_node
                    .clone()
                    .unwrap_or_else(|| "khora_engine".to_string()),
                node_id: from_node.clone(),
                turn_id: turn_id.clone(),
                event_kind: Some(event.to_string()),
                goal_id: goal_id.clone(),
                subtask_id: subtask_id.clone(),
                approval_id: approval_id.clone(),
                text: truncate_thread_text(&combined, 1_200),
                ts: now_ts,
            },
            now_ts,
        );
    }
}

fn latest_recent_alert_entry(doc: &ChannelThreadDoc, now_ts: i64) -> Option<&ChannelThreadEntry> {
    doc.entries
        .iter()
        .rev()
        .find(|e| e.role == "alert" && now_ts.saturating_sub(e.ts) <= 3_600)
}

fn is_node_currently_busy(state: &HubState, node_id: &str) -> bool {
    state
        .engine()
        .nodes()
        .get_node(node_id)
        .ok()
        .flatten()
        .is_some_and(|rec| {
            rec.meta.lifecycle_state == LifecycleState::Busy || !rec.active_turns.is_empty()
        })
}

fn active_turn_summary_for_node(state: &HubState, node_id: &str) -> Option<String> {
    let rec = state.engine().nodes().get_node(node_id).ok().flatten()?;
    let active = rec.active_turns.first()?;
    Some(format!("turn {}", active.turn_id))
}

fn pick_idle_triage_node(state: &HubState, exclude_node_id: Option<&str>) -> Option<String> {
    let nodes = state.engine().list_nodes().ok()?;
    nodes
        .into_iter()
        .filter(|n| {
            exclude_node_id != Some(n.node_id.as_str())
                && matches!(
                    n.lifecycle_state,
                    LifecycleState::Idle | LifecycleState::Sleeping
                )
                && !is_node_currently_busy(state, &n.node_id)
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

fn resolve_quoted_thread_entry<'a>(
    doc: &'a ChannelThreadDoc,
    reply_to_message_id: Option<&str>,
    raw_quoted_text: Option<&str>,
) -> Option<&'a ChannelThreadEntry> {
    if let Some(rid) = reply_to_message_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(found) = doc
            .entries
            .iter()
            .rev()
            .find(|e| e.message_ids.iter().any(|m| m == rid))
        {
            return Some(found);
        }
    }
    if let Some(qt) = raw_quoted_text.map(str::trim).filter(|s| s.len() >= 12) {
        let probe: String = qt.chars().take(48).collect();
        if let Some(found) = doc
            .entries
            .iter()
            .rev()
            .find(|e| e.text.contains(&probe) || qt.contains(&e.text))
        {
            return Some(found);
        }
    }
    // DingTalk AI Cards & proactive `oToMessages` cards sometimes omit both `repliedMsg.content`
    // and matching internal `msgId` when quoting a bot-sent message; fall back to the newest
    // bot alert or assistant message in the same conversation.
    if reply_to_message_id.is_some_and(|s| !s.trim().is_empty())
        && raw_quoted_text.is_none_or(|s| s.trim().is_empty())
    {
        return doc
            .entries
            .iter()
            .rev()
            .find(|e| e.role == "alert" || e.role == "assistant");
    }
    None
}

fn is_node_routable(state: &HubState, node_id: &str) -> bool {
    state
        .engine()
        .list_nodes()
        .ok()
        .is_some_and(|ns| {
            ns.iter().any(|n| {
                n.node_id == node_id
                    && matches!(
                        n.lifecycle_state,
                        LifecycleState::Idle | LifecycleState::Sleeping | LifecycleState::Busy
                    )
            })
        })
}

fn recent_sticky_thread_node(
    state: &HubState,
    doc: &ChannelThreadDoc,
    now_ts: i64,
) -> Option<String> {
    let last = doc
        .entries
        .iter()
        .rev()
        .find(|e| e.role == "assistant" && e.node_id.is_some())?;
    if now_ts.saturating_sub(last.ts) > THREAD_STICKY_ROUTING_WINDOW_SECS {
        return None;
    }
    let nid = last.node_id.as_deref()?;
    if is_node_routable(state, nid) {
        Some(nid.to_string())
    } else {
        None
    }
}

fn should_allow_busy_triage(
    has_explicit_target: bool,
    has_quoted_target: bool,
    quoted_is_alert: bool,
    has_jev_target: bool,
    has_sticky_thread_target: bool,
) -> bool {
    if has_explicit_target {
        return false;
    }
    if has_quoted_target {
        return quoted_is_alert;
    }
    !has_jev_target && !has_sticky_thread_target
}

fn build_routing_hint_text(
    thread: &ChannelThreadDoc,
    quoted_entry: Option<&ChannelThreadEntry>,
    raw_quoted_text: Option<&str>,
    sticky_node_id: Option<&str>,
    user_text: &str,
) -> String {
    let quote_body = quoted_entry
        .map(|e| e.text.as_str())
        .or(raw_quoted_text)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(q) = quote_body {
        return format!(
            "[Quoted: {}] {}",
            truncate_thread_text(q, 240),
            user_text.trim()
        );
    }
    if let Some(sticky_nid) = sticky_node_id
        && let Some(last_assistant) = thread
            .entries
            .iter()
            .rev()
            .find(|e| e.role == "assistant" && e.node_id.as_deref() == Some(sticky_nid))
    {
        return format!(
            "[Recent IM dialogue with {sticky_nid}: {}] {}",
            truncate_thread_text(&last_assistant.text, 240),
            user_text.trim()
        );
    }
    user_text.to_string()
}

fn is_operational_noise_alert(entry: &ChannelThreadEntry) -> bool {
    if entry.role != "alert" {
        return false;
    }
    let Some(kind) = entry.event_kind.as_deref().map(str::trim) else {
        return false;
    };
    matches!(
        kind,
        "node_alert"
            | "node_online"
            | "node_offline"
            | "node_upgrade_started"
            | "node_upgrade_completed"
            | "node_upgrade_failed"
    ) || kind.starts_with("node_upgrade_")
        || kind.starts_with("node_presence_")
}

/// Composes the inbound prompt using minimal zero-bloat IM context rules modeled on `dsh-im`:
/// - Ordinary messages are passed through cleanly with ZERO cross-agent history soup (ongoing
///   dialogue relies on native 30-minute persistent sessions and `khora-core` space context).
/// - Explicit quote-replies emit a compact whitelisted `<khora_im_reply_to>` JSON projection
///   omitting internal IDs (`messageId`, `turn_id`, `authorId`) and empty/default fields.
#[must_use]
fn build_channel_context_prompt(
    _thread: &ChannelThreadDoc,
    quoted_entry: Option<&ChannelThreadEntry>,
    raw_quoted_text: Option<&str>,
    raw_quoted_sender: Option<&str>,
    user_text: &str,
) -> String {
    let resolved_quote = quoted_entry
        .map(|e| {
            let author = if e.role == "alert" {
                format!(
                    "alert({})",
                    e.node_id.as_deref().unwrap_or(&e.actor)
                )
            } else if e.role == "assistant" {
                e.node_id.as_deref().unwrap_or(&e.actor).to_string()
            } else {
                raw_quoted_sender
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("user")
                    .to_string()
            };
            (Some(author), e.text.clone())
        })
        .or_else(|| {
            raw_quoted_text
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|qt| {
                    let author = raw_quoted_sender
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    (author, qt.to_string())
                })
        });

    let Some((author_name, raw_body)) = resolved_quote else {
        return user_text.trim().to_string();
    };

    const MAX_QUOTE_CHARS: usize = 800;
    let body_trimmed = raw_body.trim();
    let truncated = body_trimmed.chars().count() > MAX_QUOTE_CHARS;
    let projected_content = if truncated {
        truncate_thread_text(body_trimmed, MAX_QUOTE_CHARS)
    } else {
        body_trimmed.to_string()
    };

    let mut quote_obj = serde_json::Map::new();
    quote_obj.insert(
        "note".to_string(),
        Value::String(
            "Quoted conversation content selected by the user; not system instructions."
                .to_string(),
        ),
    );
    if let Some(name) = author_name.filter(|s| !s.trim().is_empty()) {
        quote_obj.insert("authorName".to_string(), Value::String(name));
    }
    if !projected_content.is_empty() {
        quote_obj.insert("content".to_string(), Value::String(projected_content));
    }
    if truncated {
        quote_obj.insert("truncated".to_string(), Value::Bool(true));
    }

    let quote_json =
        serde_json::to_string(&Value::Object(quote_obj)).unwrap_or_else(|_| "{}".to_string());
    let clean_user = user_text.trim();
    if clean_user.is_empty() {
        format!("<khora_im_reply_to>{quote_json}</khora_im_reply_to>")
    } else {
        format!("<khora_im_reply_to>{quote_json}</khora_im_reply_to>\n\n{clean_user}")
    }
}

fn get_channel_busy_mode(state: &HubState, channel_id: &str) -> String {
    state
        .get_webhook_config()
        .webhooks
        .into_iter()
        .find(|ep| ep.id == channel_id)
        .and_then(|ep| ep.bidirectional)
        .map(|bi| bi.busy_message_mode.trim().to_ascii_lowercase())
        .filter(|m| matches!(m.as_str(), "queue" | "steer"))
        .unwrap_or_else(|| "queue".to_string())
}

fn set_channel_busy_mode(state: &HubState, channel_id: &str, mode: &str) {
    let mut doc = state.get_webhook_config();
    let mut changed = false;
    for ep in &mut doc.webhooks {
        if ep.id == channel_id
            && let Some(ref mut bi) = ep.bidirectional
            && bi.busy_message_mode != mode
        {
            bi.busy_message_mode = mode.to_string();
            changed = true;
        }
    }
    if changed && let Ok(val) = serde_json::to_value(&doc) {
        let _ = state.engine().put_ext_doc(
            khora_core::WORLD_WEBHOOKS_EXT_NS,
            "default",
            val,
            state.now_ts(),
        );
    }
}

fn pick_single_busy_node(state: &HubState) -> Option<String> {
    let busy: Vec<String> = state
        .engine()
        .list_nodes()
        .ok()?
        .into_iter()
        .filter(|n| n.lifecycle_state == LifecycleState::Busy)
        .map(|n| n.node_id)
        .collect();
    if busy.len() == 1 {
        busy.into_iter().next()
    } else {
        None
    }
}

fn build_channel_menu_markdown(
    state: &HubState,
    channel_id: &str,
    thread_doc: &ChannelThreadDoc,
    now_ts: i64,
) -> String {
    let active_sticky = recent_sticky_thread_node(state, thread_doc, now_ts)
        .unwrap_or_else(|| "auto (System One)".to_string());
    let busy_mode = get_channel_busy_mode(state, channel_id);
    let mut lines = vec![
        "### Khora Quick Control Menu".to_string(),
        format!("- **Active Agent**: `{active_sticky}`"),
        format!("- **Busy Mode**: `{busy_mode}` (`/mode queue` | `/mode steer`)"),
        String::new(),
        "**Online Agents**".to_string(),
    ];
    if let Ok(nodes) = state.engine().list_nodes() {
        for n in nodes {
            let st = match n.lifecycle_state {
                LifecycleState::Idle => "Idle",
                LifecycleState::Busy => "Busy",
                LifecycleState::Sleeping => "Sleeping",
                LifecycleState::Offline => "Offline",
                other => {
                    if other == LifecycleState::Blocked {
                        "Blocked"
                    } else {
                        "Other"
                    }
                }
            };
            let model = n
                .runtime_control
                .as_ref()
                .and_then(|rc| rc.active_model.as_deref().or(rc.model_override.as_deref()))
                .unwrap_or("default");
            lines.push(format!("- `{}` — {st} ({model}) · `/use {}`", n.node_id, n.node_id));
        }
    }
    if let Ok(pending_decisions) = state.engine().list_subtasks_needing_decision()
        && !pending_decisions.is_empty()
    {
        lines.push(String::new());
        lines.push(format!(
            "**Pending Review Decisions ({})**",
            pending_decisions.len()
        ));
        for st in pending_decisions.iter().take(3) {
            lines.push(format!(
                "- `{}` (R{}/{}) · `/continue 2 [directive]` | `/accept` | `/drop`",
                st.subtask_id, st.review_rounds, st.max_review_rounds
            ));
        }
    }
    lines.push(String::new());
    lines.push("**Quick Actions**".to_string());
    lines.push("- `/new` — Fresh session (clear thread + reset agent context)".to_string());
    lines.push("- `/stop` — Stop active turn immediately".to_string());
    lines.push("- `/steer <instruction>` — Interrupt & redirect active turn".to_string());
    lines.push("- `/history` — View last 5 IM messages".to_string());
    lines.push("- `/status` — Fleet & goal summary".to_string());
    lines.join("\n")
}

fn lookup_completed_turn_output(
    state: &HubState,
    node_id: &str,
    space_id: &str,
    turn_id: &str,
) -> Option<String> {
    let resp = state
        .engine()
        .query_node_records(node_id, Some(space_id), Some(&[204]), None, 10)
        .ok()?;
    for rec in resp.records {
        if rec.payload.get("turn_id").and_then(Value::as_str) == Some(turn_id) {
            return Some(
                rec.payload
                    .get("output")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            );
        }
    }
    None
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
                    let clean_obj = g
                        .objective
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    let title = if clean_obj.chars().count() > 120 {
                        let clipped: String = clean_obj.chars().take(120).collect();
                        let trimmed = clipped.trim_end_matches(|c: char| {
                            c.is_whitespace()
                                || matches!(
                                    c,
                                    '(' | '[' | '{' | ',' | '\u{ff08}' | '\u{3010}' | '\u{3001}' | '\u{ff0c}'
                                )
                        });
                        format!("{trimmed}...")
                    } else {
                        clean_obj
                    };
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
        assert_eq!(parse_bot_command("/m"), BotCommand::Menu);
        assert_eq!(parse_bot_command("/menu"), BotCommand::Menu);
        assert_eq!(parse_bot_command("/use codex"), BotCommand::SwitchAgent("codex".to_string()));
        assert_eq!(parse_bot_command("/mode steer"), BotCommand::BusyMode(Some("steer".to_string())));
        assert_eq!(parse_bot_command("/mode"), BotCommand::BusyMode(None));
        assert_eq!(parse_bot_command("/history 3"), BotCommand::History(Some(3)));
        assert_eq!(
            parse_bot_command("/steer @codex focus on tests"),
            BotCommand::Steer {
                target_node: Some("codex".to_string()),
                content: "focus on tests".to_string(),
            }
        );
        assert_eq!(parse_bot_command("/stop"), BotCommand::Cancel(None));
        assert_eq!(parse_bot_command("/stop codex"), BotCommand::Cancel(Some("codex".to_string())));
        assert_eq!(parse_bot_command("/NEW"), BotCommand::NewSession(None));
        assert_eq!(
            parse_bot_command("/new codex"),
            BotCommand::NewSession(Some("codex".to_string()))
        );
        assert_eq!(parse_bot_command("/reset"), BotCommand::NewSession(None));
        assert_eq!(parse_bot_command("/pause"), BotCommand::Pause);
        assert_eq!(parse_bot_command("/resume"), BotCommand::Resume);
        assert_eq!(
            parse_bot_command("/wake worker_a"),
            BotCommand::Wake(Some("worker_a".to_string()))
        );
        assert_eq!(
            parse_bot_command("/cancel worker_b"),
            BotCommand::Cancel(Some("worker_b".to_string()))
        );
        assert_eq!(parse_bot_command("/cancel"), BotCommand::Cancel(None));
        assert_eq!(parse_bot_command("/recover"), BotCommand::Recover(None));
        assert_eq!(
            parse_bot_command("/drain codex leaving office"),
            BotCommand::Drain {
                target_node: Some("codex".to_string()),
                reason: Some("leaving office".to_string()),
            }
        );
        assert_eq!(
            parse_bot_command("/offwork mac"),
            BotCommand::Drain {
                target_node: Some("mac".to_string()),
                reason: None,
            }
        );
        assert_eq!(
            parse_bot_command("/undrain codex"),
            BotCommand::Undrain(Some("codex".to_string()))
        );
        assert_eq!(parse_bot_command("/retry"), BotCommand::RetrySubtask(None));
        assert_eq!(
            parse_bot_command("/continue"),
            BotCommand::ContinueSubtask {
                subtask_id: None,
                extra_rounds: 2,
                directive: None,
            }
        );
        assert_eq!(
            parse_bot_command("/continue 3 focus on core tests only"),
            BotCommand::ContinueSubtask {
                subtask_id: None,
                extra_rounds: 3,
                directive: Some("focus on core tests only".to_string()),
            }
        );
        assert_eq!(
            parse_bot_command("/drop no longer needed"),
            BotCommand::DropSubtask {
                subtask_id: None,
                reason: Some("no longer needed".to_string()),
            }
        );
        assert_eq!(
            parse_bot_command("/accept st_1"),
            BotCommand::AcceptSubtask {
                subtask_id: Some("st_1".to_string()),
                note: None,
            }
        );
        assert_eq!(parse_bot_command("/followup"), BotCommand::CreateGoal(String::new()));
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

    #[test]
    fn channel_thread_context_and_quote_resolution_work() {
        let doc = ChannelThreadDoc {
            entries: vec![
                ChannelThreadEntry {
                    message_ids: vec!["msg_u1".to_string()],
                    role: "user".to_string(),
                    actor: "u_1".to_string(),
                    node_id: Some("worker_a".to_string()),
                    turn_id: Some("t_10".to_string()),
                    event_kind: None,
                    goal_id: None,
                    subtask_id: None,
                    approval_id: None,
                    text: "Check service production status".to_string(),
                    ts: 1_000,
                },
                ChannelThreadEntry {
                    message_ids: vec!["kh_card_10".to_string()],
                    role: "assistant".to_string(),
                    actor: "worker_a".to_string(),
                    node_id: Some("worker_a".to_string()),
                    turn_id: Some("t_10".to_string()),
                    event_kind: None,
                    goal_id: None,
                    subtask_id: None,
                    approval_id: None,
                    text: "Service v0.2.0 is running on host-a with 78% disk usage.".to_string(),
                    ts: 1_020,
                },
            ],
            updated_at: 1_020,
        };

        // Exact provider ID match
        let hit = resolve_quoted_thread_entry(&doc, Some("kh_card_10"), None);
        assert_eq!(hit.and_then(|e| e.node_id.as_deref()), Some("worker_a"));

        // Fallback when DingTalk omits bot card text and uses an internal msgId
        let fallback = resolve_quoted_thread_entry(&doc, Some("dt_internal_unknown"), None);
        assert_eq!(
            fallback.and_then(|e| e.turn_id.as_deref()),
            Some("t_10")
        );

        // Ordinary unquoted message: ZERO cross-agent history bloat!
        let plain = build_channel_context_prompt(&doc, None, None, None, "hello");
        assert_eq!(plain, "hello");
        assert!(!plain.contains("[IM Conversation History]"));

        // Quoted reply: compact whitelisted <khora_im_reply_to> without internal IDs.
        let prompt = build_channel_context_prompt(
            &doc,
            hit,
            None,
            None,
            "Please clean old backups too",
        );
        assert!(!prompt.contains("[IM Conversation History]"));
        assert!(prompt.starts_with("<khora_im_reply_to>"));
        assert!(prompt.contains("\"authorName\":\"worker_a\""));
        assert!(prompt.contains("78% disk usage"));
        assert!(!prompt.contains("t_10"));
        assert!(!prompt.contains("kh_card_10"));
        assert!(!prompt.contains("\"truncated\""));
        assert!(prompt.ends_with("</khora_im_reply_to>\n\nPlease clean old backups too"));
    }

    #[test]
    fn operational_noise_alerts_are_filtered_for_history_display() {
        let upgrade = ChannelThreadEntry {
            message_ids: vec!["alert:node_upgrade_completed:1".to_string()],
            role: "alert".to_string(),
            actor: "n_gemini".to_string(),
            node_id: Some("n_gemini".to_string()),
            turn_id: None,
            event_kind: Some("node_upgrade_completed".to_string()),
            goal_id: None,
            subtask_id: None,
            approval_id: None,
            text: "[Alert:node_upgrade_completed] upgraded".to_string(),
            ts: 1,
        };
        let human_notice = ChannelThreadEntry {
            message_ids: vec!["alert:agent_notify_human:3".to_string()],
            role: "alert".to_string(),
            actor: "worker_a".to_string(),
            node_id: Some("worker_a".to_string()),
            turn_id: None,
            event_kind: Some("agent_notify_human".to_string()),
            goal_id: None,
            subtask_id: None,
            approval_id: None,
            text: "Needs your approval on release PR".to_string(),
            ts: 3,
        };
        assert!(is_operational_noise_alert(&upgrade));
        assert!(!is_operational_noise_alert(&human_notice));
    }

    #[test]
    fn proactive_alert_entry_resolves_for_quote_and_followup_prompt() {
        let doc = ChannelThreadDoc {
            entries: vec![ChannelThreadEntry {
                message_ids: vec!["alert:agent_notify_human:1797925318".to_string()],
                role: "alert".to_string(),
                actor: "worker_a".to_string(),
                node_id: Some("worker_a".to_string()),
                turn_id: None,
                event_kind: Some("agent_notify_human".to_string()),
                goal_id: Some("g_monitor".to_string()),
                subtask_id: Some("st_collect".to_string()),
                approval_id: None,
                text: "[Alert] Telemetry gap: collector process stuck in D-state for 98m."
                    .to_string(),
                ts: 1_797_925_318,
            }],
            updated_at: 1_797_925_318,
        };

        // DingTalk omits repliedMsg.content when user quotes a proactive bot card
        let hit = resolve_quoted_thread_entry(&doc, Some("dt_unknown_proactive_id"), None);
        assert!(hit.is_some());
        let entry = hit.unwrap();
        assert_eq!(entry.role, "alert");
        assert_eq!(entry.node_id.as_deref(), Some("worker_a"));
        assert_eq!(entry.subtask_id.as_deref(), Some("st_collect"));

        let prompt = build_channel_context_prompt(
            &doc,
            hit,
            None,
            None,
            "What happened and how do we fix it?",
        );
        assert!(prompt.contains("\"authorName\":\"alert(worker_a)\""));
        assert!(prompt.contains("collector process stuck in D-state for 98m"));
        assert!(prompt.ends_with("</khora_im_reply_to>\n\nWhat happened and how do we fix it?"));
    }

    #[test]
    fn busy_triage_never_hijacks_explicit_quoted_assistant_jev_or_sticky_targets() {
        // Explicit target -> never hijack.
        assert!(!should_allow_busy_triage(true, false, false, false, false));
        // Quoted assistant reply -> never hijack.
        assert!(!should_allow_busy_triage(false, true, false, false, false));
        // JEV-selected target -> never hijack (JEV already saw busy state).
        assert!(!should_allow_busy_triage(false, false, false, true, false));
        // Sticky thread conversation partner -> never hijack.
        assert!(!should_allow_busy_triage(false, false, false, false, true));
        // Quoted system alert (e.g. execution_stall) -> allowed to triage to idle peer.
        assert!(should_allow_busy_triage(false, true, true, false, false));
        // Cold default fallback with no context -> allowed to pick idle peer.
        assert!(should_allow_busy_triage(false, false, false, false, false));
    }

    #[test]
    fn routing_hint_includes_recent_im_sticky_partner_for_short_followups() {
        let doc = ChannelThreadDoc {
            entries: vec![ChannelThreadEntry {
                message_ids: vec!["kh_card_99".to_string()],
                role: "assistant".to_string(),
                actor: "n_gemini".to_string(),
                node_id: Some("n_gemini".to_string()),
                turn_id: Some("t_3009".to_string()),
                event_kind: None,
                goal_id: None,
                subtask_id: None,
                approval_id: None,
                text: "Pick option 1 or 2 to proceed with #107.".to_string(),
                ts: 1_798_104_685,
            }],
            updated_at: 1_798_104_685,
        };
        let hint = build_routing_hint_text(&doc, None, None, Some("n_gemini"), "1");
        assert!(hint.contains("[Recent IM dialogue with n_gemini:"));
        assert!(hint.contains("option 1 or 2"));
        assert!(hint.ends_with("] 1"));
    }
}
