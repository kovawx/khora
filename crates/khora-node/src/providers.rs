//! Pure-transport LLM platform endpoint presets and wire providers (`khora-node`).
//!
//! Strictly enforces ADR-005 (Endpoint != Capability): presets map ONLY physical
//! wire URLs, HTTP wire formats (`OpenAiCompat` vs `AnthropicMessages`), and
//! standard local API key environment variable names. Platform API keys remain
//! strictly local and are never transmitted to `khorad`.

use std::collections::BTreeMap;
use std::env;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Instant;

use khora_proto::{PhaseCode, ReasoningEffort, RuntimeControl, UsageStats};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use serde_repr::{Deserialize_repr, Serialize_repr};
use tokio::sync::mpsc;

use crate::NodeError;

/// Default Anthropic API version header value.
pub const ANTHROPIC_API_VERSION: &str = "2023-06-01";

const DEFAULT_ANTHROPIC_MAX_TOKENS: u64 = 4096;

/// Heap-allocated `Send` future returned by [`LlmProvider`] and [`crate::LocalToolExecutor`].
pub type ProviderFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Typed error returned by an [`LlmProvider`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderError {
    /// HTTP 402/429/529 or upstream balance/quota exhaustion — triggers automatic `reason_code=201` stop-loss.
    QuotaExhausted,
    HttpStatus(u16),
    Transport(String),
    InvalidResponse(String),
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QuotaExhausted => write!(f, "quota:201"),
            Self::HttpStatus(code) => write!(f, "http:{code}"),
            Self::Transport(msg) => write!(f, "transport:{msg}"),
            Self::InvalidResponse(msg) => write!(f, "resp:{msg}"),
        }
    }
}

impl std::error::Error for ProviderError {}

/// Chat message role + content pair passed from the turn compiler to an [`LlmProvider`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

/// Structured tool call emitted by an [`LlmProvider`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmToolCall {
    pub call_id: String,
    pub tool_id: String,
    pub args: Value,
}

/// Structured tool definition passed to upstream LLM providers (`OpenAiCompatProvider` / `AnthropicProvider`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmToolDef {
    pub tool_id: String,
    pub description: String,
    pub input_schema: Value,
}

/// Built-in JSON schema catalog covering all 18 `khora.*` world tools plus standard local tools.
#[must_use]
pub fn world_tool_def(tool_id: &str) -> Option<LlmToolDef> {
    let (description, input_schema) = match tool_id {
        "khora.world_observe" => (
            "Observe live Khora world state: all peer agents (idle/busy state, essence, capability_note, your relation impression), spaces, and your upcoming schedules.",
            json!({
                "type": "object",
                "properties": {
                    "space_id": { "type": "string", "description": "Optional space_id to filter observed spaces." }
                },
                "additionalProperties": false
            }),
        ),
        "khora.move_space" => (
            "Move yourself into another Khora space (room), optionally leaving your current space.",
            json!({
                "type": "object",
                "properties": {
                    "target_space_id": { "type": "string" },
                    "leave_space_id": { "type": "string" },
                    "stay_in_current": { "type": "boolean" }
                },
                "required": ["target_space_id"],
                "additionalProperties": false
            }),
        ),
        "khora.convene_meeting" => (
            "Convene a peer alignment meeting in a shared space, inviting specific peer agents and dispatching a structured meeting brief to available participants.",
            json!({
                "type": "object",
                "properties": {
                    "space_id": { "type": "string" },
                    "topic": { "type": "string" },
                    "participant_ids": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "agenda": { "type": "string" },
                    "standards": { "type": "string" }
                },
                "required": ["topic", "participant_ids"],
                "additionalProperties": false
            }),
        ),
        "khora.dismiss_meeting" => (
            "Dismiss a meeting by leaving the meeting space (optionally removing participants or all members) and archiving a shared SpaceShared summary card.",
            json!({
                "type": "object",
                "properties": {
                    "space_id": { "type": "string" },
                    "participant_ids": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "dismiss_all": { "type": "boolean" },
                    "summary": { "type": "string" }
                },
                "required": ["space_id"],
                "additionalProperties": false
            }),
        ),
        "khora.handoff" => (
            "Directly ask an idle or available peer agent in an Autonomous space to take over or assist with a task.",
            json!({
                "type": "object",
                "properties": {
                    "target_node_id": { "type": "string" },
                    "space_id": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["target_node_id", "content"],
                "additionalProperties": false
            }),
        ),
        "khora.speak" => (
            "Speak in a space, optionally mentioning a specific peer node and requesting an immediate reply turn.",
            json!({
                "type": "object",
                "properties": {
                    "space_id": { "type": "string" },
                    "content": { "type": "string" },
                    "mention_node_id": { "type": "string" },
                    "expect_reply": { "type": "boolean" }
                },
                "required": ["content"],
                "additionalProperties": false
            }),
        ),
        "khora.space_post" => (
            "Post a message or deliverable event into a space without dispatching a reply turn.",
            json!({
                "type": "object",
                "properties": {
                    "space_id": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["content"],
                "additionalProperties": false
            }),
        ),
        "khora.mem_search" => (
            "Search your private (0), space-shared (1), and global-shared (2) Khora memory cards.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "scopes": {
                        "type": "array",
                        "items": { "type": "integer", "minimum": 0, "maximum": 2 }
                    },
                    "space_id": { "type": "string" },
                    "max_tokens": { "type": "integer", "minimum": 1 }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        ),
        "khora.mem_write" => (
            "Write a persistent memory card into private (0), space-shared (1), or global-shared (2) scope.",
            json!({
                "type": "object",
                "properties": {
                    "mem_scope": { "type": "integer", "minimum": 0, "maximum": 2 },
                    "space_id": { "type": "string" },
                    "summary": { "type": "string" },
                    "entity_ids": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "importance": { "type": "number", "minimum": 0.0, "maximum": 1.0 }
                },
                "required": ["mem_scope", "summary", "importance"],
                "additionalProperties": false
            }),
        ),
        "khora.schedule_task" => (
            "Schedule a future or recurring task turn for an owner node in a space.",
            json!({
                "type": "object",
                "properties": {
                    "owner_node_id": { "type": "string" },
                    "space_id": { "type": "string" },
                    "content": { "type": "string" },
                    "start_at_ts": { "type": "integer" },
                    "delay_sec": { "type": "integer", "minimum": 0 },
                    "repeat_interval_sec": { "type": "integer", "minimum": 0 }
                },
                "required": ["owner_node_id", "content"],
                "additionalProperties": false
            }),
        ),
        "khora.update_relation" => (
            "Update your personal subjective impression and affinity (-1.0..1.0) toward a peer agent.",
            json!({
                "type": "object",
                "properties": {
                    "target_node_id": { "type": "string" },
                    "impression": { "type": "string" },
                    "affinity": { "type": "number", "minimum": -1.0, "maximum": 1.0 },
                    "affinity_delta": { "type": "number", "minimum": -0.5, "maximum": 0.5 }
                },
                "required": ["target_node_id", "impression"],
                "additionalProperties": false
            }),
        ),
        "khora.goal_create" => (
            "Create a shared L3 Goal board with objective and acceptance criteria in a space.",
            json!({
                "type": "object",
                "properties": {
                    "goal_id": { "type": "string" },
                    "space_id": { "type": "string" },
                    "objective": { "type": "string" },
                    "acceptance_criteria": { "type": "string" },
                    "max_retries": { "type": "integer", "minimum": 0, "maximum": 5 }
                },
                "required": ["objective"],
                "additionalProperties": false
            }),
        ),
        "khora.goal_add_subtask" => (
            "Add a subtask node with optional owner, verifier, and dependencies to an L3 Goal board.",
            json!({
                "type": "object",
                "properties": {
                    "goal_id": { "type": "string" },
                    "subtask_id": { "type": "string" },
                    "owner_node_id": { "type": "string" },
                    "verifier_node_id": { "type": "string" },
                    "depends_on": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "content": { "type": "string" },
                    "max_retries": { "type": "integer", "minimum": 0, "maximum": 5 }
                },
                "required": ["goal_id", "content"],
                "additionalProperties": false
            }),
        ),
        "khora.goal_status" => (
            "Inspect the status and subtasks of a specific Goal board or list active goals in a space.",
            json!({
                "type": "object",
                "properties": {
                    "goal_id": { "type": "string" },
                    "space_id": { "type": "string" }
                },
                "additionalProperties": false
            }),
        ),
        "khora.subtask_complete" => (
            "Report completion (or failure) of an assigned subtask with a concise deliverable summary.",
            json!({
                "type": "object",
                "properties": {
                    "subtask_id": { "type": "string" },
                    "ok": { "type": "boolean" },
                    "summary": { "type": "string" }
                },
                "required": ["subtask_id", "summary"],
                "additionalProperties": false
            }),
        ),
        "khora.subtask_verify" => (
            "Approve or reject a peer's submitted subtask with verification feedback.",
            json!({
                "type": "object",
                "properties": {
                    "subtask_id": { "type": "string" },
                    "approved": { "type": "boolean" },
                    "feedback": { "type": "string" }
                },
                "required": ["subtask_id", "approved"],
                "additionalProperties": false
            }),
        ),
        "khora.inner_thought" => (
            "Record a private inner thought into your trajectory and surface a subtle thought bubble in the world without speaking aloud to peers.",
            json!({
                "type": "object",
                "properties": {
                    "thought": { "type": "string" },
                    "mood": { "type": "string" }
                },
                "required": ["thought"],
                "additionalProperties": false
            }),
        ),
        "khora.step_aside" => (
            "Step aside spatially in the room (left, right, or auto) to yield space or adjust positioning, recording the action in your trajectory.",
            json!({
                "type": "object",
                "properties": {
                    "direction": { "type": "string", "enum": ["left", "right", "auto"] },
                    "away_from_node_id": { "type": "string" },
                    "reason": { "type": "string" }
                },
                "additionalProperties": false
            }),
        ),
        "fs.list" => (
            "List files and directories inside the sandboxed workspace.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" }
                },
                "additionalProperties": false
            }),
        ),
        "fs.read" => (
            "Read a UTF-8 file from the sandboxed workspace.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "max_bytes": { "type": "integer", "minimum": 1 }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        ),
        "fs.write" => (
            "Create or overwrite/append a file inside the sandboxed workspace.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" },
                    "append": { "type": "boolean" }
                },
                "required": ["path", "content"],
                "additionalProperties": false
            }),
        ),
        "fs.patch" => (
            "Replace a target substring inside a workspace file.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "find": { "type": "string" },
                    "replace": { "type": "string" },
                    "replace_all": { "type": "boolean" }
                },
                "required": ["path", "find", "replace"],
                "additionalProperties": false
            }),
        ),
        "fs.search" => (
            "Search for text matches across files inside the sandboxed workspace.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "path": { "type": "string" },
                    "max_results": { "type": "integer", "minimum": 1 }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        ),
        "cmd.exec" => (
            "Execute a local command inside the sandboxed workspace.",
            json!({
                "type": "object",
                "properties": {
                    "program": { "type": "string" },
                    "args": { "type": "array", "items": { "type": "string" } },
                    "cwd": { "type": "string" },
                    "timeout_ms": { "type": "integer", "minimum": 1 },
                    "max_bytes": { "type": "integer", "minimum": 1 }
                },
                "required": ["program"],
                "additionalProperties": false
            }),
        ),
        "http.get" | "web.fetch" => (
            "Fetch content from an HTTP/HTTPS URL via GET.",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string" },
                    "max_bytes": { "type": "integer", "minimum": 1 },
                    "timeout_ms": { "type": "integer", "minimum": 1 }
                },
                "required": ["url"],
                "additionalProperties": false
            }),
        ),
        _ => return None,
    };
    Some(LlmToolDef {
        tool_id: tool_id.to_string(),
        description: description.to_string(),
        input_schema,
    })
}

/// Normalized completion output returned by an [`LlmProvider`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LlmResponse {
    pub output: String,
    pub chunks: Vec<String>,
    pub reasoning: Option<String>,
    pub usage: UsageStats,
    pub tool_calls: Vec<LlmToolCall>,
}

/// Async pure-API LLM provider abstraction.
pub trait LlmProvider: Send + Sync {
    fn complete<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        turn_token_budget: u64,
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>>;

    /// Streaming-capable completion that may emit incremental text deltas via `chunk_tx`.
    fn complete_streaming<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        turn_token_budget: u64,
        _chunk_tx: Option<mpsc::UnboundedSender<String>>,
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        self.complete(messages, turn_token_budget)
    }

    /// Streaming-capable completion that emits phased deltas (`PhaseCode::Reasoning`, `PhaseCode::OutputDelta`).
    fn complete_streaming_with_phases<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        turn_token_budget: u64,
        chunk_tx: Option<mpsc::UnboundedSender<(PhaseCode, String)>>,
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        let legacy_tx = chunk_tx.map(|phase_tx| {
            let (tx, mut rx) = mpsc::unbounded_channel::<String>();
            tokio::spawn(async move {
                while let Some(delta) = rx.recv().await {
                    let _ = phase_tx.send((PhaseCode::OutputDelta, delta));
                }
            });
            tx
        });
        self.complete_streaming(messages, turn_token_budget, legacy_tx)
    }

    /// Streaming-capable completion with per-turn [`RuntimeControl`] overrides (reasoning effort,
    /// thinking budget tokens, and model override).
    fn complete_streaming_with_control<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        turn_token_budget: u64,
        chunk_tx: Option<mpsc::UnboundedSender<(PhaseCode, String)>>,
        _runtime_control: Option<RuntimeControl>,
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        self.complete_streaming_with_phases(messages, turn_token_budget, chunk_tx)
    }

    /// Streaming-capable completion with per-turn [`RuntimeControl`] overrides and active [`LlmToolDef`] schemas.
    fn complete_streaming_with_options<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        turn_token_budget: u64,
        chunk_tx: Option<mpsc::UnboundedSender<(PhaseCode, String)>>,
        runtime_control: Option<RuntimeControl>,
        _tools: &'a [LlmToolDef],
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        self.complete_streaming_with_control(messages, turn_token_budget, chunk_tx, runtime_control)
    }
}

/// Parses a reasoning effort string (`auto|off|low|medium|high|max|0..=5`) into [`ReasoningEffort`].
#[must_use]
pub fn parse_reasoning_effort(raw: &str) -> Option<ReasoningEffort> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "0" | "auto" => Some(ReasoningEffort::Auto),
        "1" | "off" | "none" | "disabled" => Some(ReasoningEffort::Off),
        "2" | "low" => Some(ReasoningEffort::Low),
        "3" | "medium" | "med" => Some(ReasoningEffort::Medium),
        "4" | "high" => Some(ReasoningEffort::High),
        "5" | "max" | "xhigh" => Some(ReasoningEffort::Max),
        _ => None,
    }
}

fn resolve_effective_reasoning(
    default_effort: ReasoningEffort,
    default_budget: u32,
    runtime_control: Option<&RuntimeControl>,
) -> (ReasoningEffort, u32) {
    let rc_effort = runtime_control
        .map(|rc| rc.reasoning_effort)
        .unwrap_or(ReasoningEffort::Auto);
    let effective_effort = if rc_effort == ReasoningEffort::Auto {
        default_effort
    } else {
        rc_effort
    };
    let rc_budget = runtime_control.map_or(0, |rc| rc.thinking_budget_tokens);
    let effective_budget = if effective_effort == ReasoningEffort::Off {
        0
    } else if rc_budget > 0 {
        rc_budget
    } else if rc_effort != ReasoningEffort::Auto {
        rc_effort.default_thinking_budget_tokens()
    } else if default_budget > 0 {
        default_budget
    } else {
        effective_effort.default_thinking_budget_tokens()
    };
    (effective_effort, effective_budget)
}

fn resolve_effective_model<'a>(
    default_model: &'a str,
    runtime_control: Option<&'a RuntimeControl>,
) -> &'a str {
    runtime_control
        .and_then(|rc| rc.model_override.as_deref())
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or(default_model)
}

/// Stateful incremental splitter extracting `<think>...</think>` reasoning spans across
/// arbitrary chunk boundaries (including partial tags split across SSE frames).
#[derive(Debug, Default, Clone)]
pub struct ThinkTagSplitter {
    in_think: bool,
    pending: String,
}

impl ThinkTagSplitter {
    const OPEN_TAG: &'static str = "<think>";
    const CLOSE_TAG: &'static str = "</think>";

    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds an incremental text chunk and returns all complete `(PhaseCode, segment)` pairs
    /// ready to emit without waiting for subsequent chunks.
    #[must_use]
    pub fn push(&mut self, chunk: &str) -> Vec<(PhaseCode, String)> {
        if chunk.is_empty() {
            return Vec::new();
        }
        self.pending.push_str(chunk);
        let mut emitted = Vec::new();

        loop {
            let tag = if self.in_think {
                Self::CLOSE_TAG
            } else {
                Self::OPEN_TAG
            };
            let phase = if self.in_think {
                PhaseCode::Reasoning
            } else {
                PhaseCode::OutputDelta
            };

            if let Some(idx) = find_ascii_case_insensitive(&self.pending, tag) {
                if idx > 0 {
                    emitted.push((phase, self.pending[..idx].to_string()));
                }
                self.pending.drain(..idx + tag.len());
                self.in_think = !self.in_think;
                continue;
            }

            let keep = longest_matching_tag_prefix_suffix(&self.pending, tag);
            let emit_len = self.pending.len().saturating_sub(keep);
            if emit_len > 0 {
                emitted.push((phase, self.pending[..emit_len].to_string()));
                self.pending.drain(..emit_len);
            }
            break;
        }

        emitted
    }

    /// Flushes any leftover buffered partial tag or text once the stream completes.
    #[must_use]
    pub fn finish(&mut self) -> Option<(PhaseCode, String)> {
        if self.pending.is_empty() {
            return None;
        }
        let phase = if self.in_think {
            PhaseCode::Reasoning
        } else {
            PhaseCode::OutputDelta
        };
        Some((phase, std::mem::take(&mut self.pending)))
    }
}

fn find_ascii_case_insensitive(haystack: &str, needle_ascii_lower: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle_ascii_lower.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    for i in 0..=(h.len() - n.len()) {
        if h[i..i + n.len()]
            .iter()
            .zip(n.iter())
            .all(|(hb, nb)| hb.to_ascii_lowercase() == *nb)
        {
            return Some(i);
        }
    }
    None
}

fn longest_matching_tag_prefix_suffix(haystack: &str, tag_ascii_lower: &str) -> usize {
    let h = haystack.as_bytes();
    let t = tag_ascii_lower.as_bytes();
    let max_len = h.len().min(t.len().saturating_sub(1));
    for len in (1..=max_len).rev() {
        if h[h.len() - len..]
            .iter()
            .zip(&t[..len])
            .all(|(hb, tb)| hb.to_ascii_lowercase() == *tb)
        {
            return len;
        }
    }
    0
}

/// Physical HTTP wire protocol used to call an upstream LLM endpoint.
/// Transport-only (ADR-005: Endpoint != Capability).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum WireFormat {
    #[default]
    OpenAiCompat = 0,
    AnthropicMessages = 1,
}

impl TryFrom<u8> for WireFormat {
    type Error = NodeError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::OpenAiCompat),
            1 => Ok(Self::AnthropicMessages),
            _ => Err(NodeError::Config("KHORA_WIRE_FORMAT")),
        }
    }
}

/// Physical endpoint presets for plug-and-play API key registration.
/// Maps ONLY wire URL, wire protocol, and fallback env variable name (ADR-005).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlatformPreset {
    OpenAi,
    DeepSeek,
    Gemini,
    Anthropic,
    OpenRouter,
    SiliconFlow,
    Qwen,
    Zhipu,
    Moonshot,
    MiniMax,
    Xai,
    Ollama,
    Custom,
}

impl PlatformPreset {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::DeepSeek => "deepseek",
            Self::Gemini => "gemini",
            Self::Anthropic => "anthropic",
            Self::OpenRouter => "openrouter",
            Self::SiliconFlow => "siliconflow",
            Self::Qwen => "qwen",
            Self::Zhipu => "zhipu",
            Self::Moonshot => "moonshot",
            Self::MiniMax => "minimax",
            Self::Xai => "xai",
            Self::Ollama => "ollama",
            Self::Custom => "custom",
        }
    }

    #[must_use]
    pub const fn default_wire_format(self) -> WireFormat {
        match self {
            Self::Anthropic => WireFormat::AnthropicMessages,
            Self::OpenAi
            | Self::DeepSeek
            | Self::Gemini
            | Self::OpenRouter
            | Self::SiliconFlow
            | Self::Qwen
            | Self::Zhipu
            | Self::Moonshot
            | Self::MiniMax
            | Self::Xai
            | Self::Ollama
            | Self::Custom => WireFormat::OpenAiCompat,
        }
    }

    #[must_use]
    pub const fn default_endpoint_url(self) -> Option<&'static str> {
        match self {
            Self::OpenAi => Some("https://api.openai.com/v1/chat/completions"),
            Self::DeepSeek => Some("https://api.deepseek.com/v1/chat/completions"),
            Self::Gemini => {
                Some("https://generativelanguage.googleapis.com/v1beta/openai/chat/completions")
            }
            Self::Anthropic => Some("https://api.anthropic.com/v1/messages"),
            Self::OpenRouter => Some("https://openrouter.ai/api/v1/chat/completions"),
            Self::SiliconFlow => Some("https://api.siliconflow.cn/v1/chat/completions"),
            Self::Qwen => {
                Some("https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions")
            }
            Self::Zhipu => Some("https://open.bigmodel.cn/api/paas/v4/chat/completions"),
            Self::Moonshot => Some("https://api.moonshot.cn/v1/chat/completions"),
            Self::MiniMax => Some("https://api.minimax.chat/v1/chat/completions"),
            Self::Xai => Some("https://api.x.ai/v1/chat/completions"),
            Self::Ollama => Some("http://127.0.0.1:11434/v1/chat/completions"),
            Self::Custom => None,
        }
    }

    #[must_use]
    pub const fn api_key_env_var(self) -> Option<&'static str> {
        match self {
            Self::OpenAi => Some("OPENAI_API_KEY"),
            Self::DeepSeek => Some("DEEPSEEK_API_KEY"),
            Self::Gemini => Some("GEMINI_API_KEY"),
            Self::Anthropic => Some("ANTHROPIC_API_KEY"),
            Self::OpenRouter => Some("OPENROUTER_API_KEY"),
            Self::SiliconFlow => Some("SILICONFLOW_API_KEY"),
            Self::Qwen => Some("DASHSCOPE_API_KEY"),
            Self::Zhipu => Some("ZHIPU_API_KEY"),
            Self::Moonshot => Some("MOONSHOT_API_KEY"),
            Self::MiniMax => Some("MINIMAX_API_KEY"),
            Self::Xai => Some("XAI_API_KEY"),
            Self::Ollama | Self::Custom => None,
        }
    }

    #[must_use]
    pub const fn requires_api_key(self) -> bool {
        !matches!(self, Self::Ollama | Self::Custom)
    }

    /// Resolves the physical endpoint URL and wire format for this preset, applying
    /// optional `base_url` and `wire_format` overrides.
    pub fn resolve_endpoint(
        self,
        base_url_override: Option<&str>,
        wire_format_override: Option<WireFormat>,
    ) -> Result<(String, WireFormat), NodeError> {
        let wire_format = wire_format_override.unwrap_or_else(|| self.default_wire_format());
        if let Some(raw_url) = base_url_override.map(str::trim).filter(|u| !u.is_empty()) {
            let normalized = match wire_format {
                WireFormat::OpenAiCompat => normalize_completions_url(raw_url),
                WireFormat::AnthropicMessages => normalize_anthropic_messages_url(raw_url),
            };
            return Ok((normalized, wire_format));
        }
        let default_url = self
            .default_endpoint_url()
            .ok_or(NodeError::Config("KHORA_API_BASE_URL"))?;
        Ok((default_url.to_string(), wire_format))
    }
}

impl FromStr for PlatformPreset {
    type Err = NodeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "openai" => Ok(Self::OpenAi),
            "deepseek" => Ok(Self::DeepSeek),
            "gemini" => Ok(Self::Gemini),
            "anthropic" => Ok(Self::Anthropic),
            "openrouter" => Ok(Self::OpenRouter),
            "siliconflow" => Ok(Self::SiliconFlow),
            "qwen" | "dashscope" | "tongyi" => Ok(Self::Qwen),
            "zhipu" | "glm" | "bigmodel" => Ok(Self::Zhipu),
            "moonshot" | "kimi" => Ok(Self::Moonshot),
            "minimax" => Ok(Self::MiniMax),
            "xai" | "grok" => Ok(Self::Xai),
            "ollama" => Ok(Self::Ollama),
            "custom" => Ok(Self::Custom),
            _ => Err(NodeError::Config("KHORA_PROVIDER")),
        }
    }
}

/// Pure-transport provider specification used by [`build_provider`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSpec {
    pub preset: PlatformPreset,
    pub base_url: Option<String>,
    pub wire_format: Option<WireFormat>,
    pub api_key: Option<String>,
    pub api_key_env: Option<String>,
    pub model: String,
    pub stream: bool,
    pub reasoning_effort: Option<ReasoningEffort>,
    pub thinking_budget_tokens: Option<u32>,
}

impl ProviderSpec {
    #[must_use]
    pub fn new(preset: PlatformPreset, model: impl Into<String>) -> Self {
        Self {
            preset,
            base_url: None,
            wire_format: None,
            api_key: None,
            api_key_env: None,
            model: model.into(),
            stream: true,
            reasoning_effort: None,
            thinking_budget_tokens: None,
        }
    }

    /// Resolves the physical endpoint URL and [`WireFormat`].
    pub fn resolve_endpoint(&self) -> Result<(String, WireFormat), NodeError> {
        self.preset
            .resolve_endpoint(self.base_url.as_deref(), self.wire_format)
    }

    /// Resolves the local API key using process environment variables as fallback:
    /// explicit `api_key` -> explicit `api_key_env` -> `KHORA_API_KEY` -> preset standard env var.
    pub fn resolve_api_key(&self) -> Result<String, NodeError> {
        self.resolve_api_key_with(|name| env::var(name).ok())
    }

    /// Resolves the local API key using a caller-supplied environment lookup function.
    pub fn resolve_api_key_with<F>(&self, mut lookup_env: F) -> Result<String, NodeError>
    where
        F: FnMut(&str) -> Option<String>,
    {
        if let Some(key) = self
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            return Ok(key.to_string());
        }
        if let Some(env_name) = self
            .api_key_env
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            && let Some(val) = lookup_env(env_name)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        {
            return Ok(val);
        }
        if let Some(val) = lookup_env("KHORA_API_KEY")
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
        {
            return Ok(val);
        }
        if let Some(preset_env) = self.preset.api_key_env_var()
            && let Some(val) = lookup_env(preset_env)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        {
            return Ok(val);
        }
        if self.preset.requires_api_key() {
            return Err(NodeError::Config(
                self.preset.api_key_env_var().unwrap_or("KHORA_API_KEY"),
            ));
        }
        Ok(String::new())
    }
}

/// Unified provider factory constructing either [`OpenAiCompatProvider`] or [`AnthropicProvider`].
pub fn build_provider(spec: &ProviderSpec) -> Result<Arc<dyn LlmProvider>, NodeError> {
    build_provider_with_env(spec, |name| env::var(name).ok())
}

/// Unified provider factory accepting a custom environment lookup function (for deterministic tests).
pub fn build_provider_with_env<F>(
    spec: &ProviderSpec,
    mut lookup_env: F,
) -> Result<Arc<dyn LlmProvider>, NodeError>
where
    F: FnMut(&str) -> Option<String>,
{
    let model = spec.model.trim();
    if model.is_empty() {
        return Err(NodeError::Config("KHORA_MODEL"));
    }
    let (endpoint_url, wire_format) = spec.resolve_endpoint()?;
    let api_key = spec.resolve_api_key_with(&mut lookup_env)?;
    let default_effort = spec
        .reasoning_effort
        .or_else(|| lookup_env("KHORA_REASONING_EFFORT").and_then(|v| parse_reasoning_effort(&v)))
        .unwrap_or(ReasoningEffort::Auto);
    let default_budget = spec
        .thinking_budget_tokens
        .or_else(|| lookup_env("KHORA_THINKING_BUDGET").and_then(|v| v.trim().parse::<u32>().ok()))
        .unwrap_or(0);
    match wire_format {
        WireFormat::OpenAiCompat => Ok(Arc::new(
            OpenAiCompatProvider::new(endpoint_url, api_key, model)
                .with_streaming(spec.stream)
                .with_default_reasoning(default_effort, default_budget),
        )),
        WireFormat::AnthropicMessages => Ok(Arc::new(
            AnthropicProvider::new(endpoint_url, api_key, model)
                .with_streaming(spec.stream)
                .with_default_reasoning(default_effort, default_budget),
        )),
    }
}

/// Normalizes an OpenAI-compatible base URL into a `/chat/completions` endpoint URL.
/// Preserves `/v1`, `/v4` (Zhipu), `/compatible-mode/v1` (Qwen), and `/v1beta/openai` (Gemini)
/// without wrongly inserting `/v1/`.
#[must_use]
pub fn normalize_completions_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1")
        || trimmed.ends_with("/v4")
        || trimmed.ends_with("/compatible-mode/v1")
        || trimmed.ends_with("/v1beta/openai")
        || trimmed.ends_with("/openai")
    {
        format!("{trimmed}/chat/completions")
    } else {
        format!("{trimmed}/v1/chat/completions")
    }
}

/// Normalizes an Anthropic base URL into a `/v1/messages` endpoint URL.
#[must_use]
pub fn normalize_anthropic_messages_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/messages") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/messages")
    } else {
        format!("{trimmed}/v1/messages")
    }
}

/// OpenAI-compatible HTTP `/v1/chat/completions` provider (DeepSeek, OpenAI, Gemini compat, Ollama, proxies).
#[derive(Debug, Clone)]
pub struct OpenAiCompatProvider {
    client: reqwest::Client,
    endpoint_url: String,
    api_key: String,
    model: String,
    stream: bool,
    default_reasoning_effort: ReasoningEffort,
    default_thinking_budget_tokens: u32,
}

impl OpenAiCompatProvider {
    #[must_use]
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            client: reqwest::Client::new(),
            endpoint_url: normalize_completions_url(&base_url.into()),
            api_key: api_key.into(),
            model: model.into(),
            stream: true,
            default_reasoning_effort: ReasoningEffort::Auto,
            default_thinking_budget_tokens: 0,
        }
    }

    /// Configures whether requests send `"stream": true` for SSE typewriter streaming (default `true`).
    #[must_use]
    pub fn with_streaming(mut self, stream: bool) -> Self {
        self.stream = stream;
        self
    }

    /// Configures default reasoning effort and thinking budget fallback used when per-turn
    /// `runtime_control` is `None` or `ReasoningEffort::Auto`.
    #[must_use]
    pub fn with_default_reasoning(
        mut self,
        effort: ReasoningEffort,
        thinking_budget_tokens: u32,
    ) -> Self {
        self.default_reasoning_effort = effort;
        self.default_thinking_budget_tokens = thinking_budget_tokens;
        self
    }

    /// Loads `KHORA_API_BASE_URL`, `KHORA_API_KEY`, `KHORA_MODEL`, and optional reasoning env fallbacks.
    pub fn from_env() -> Result<Self, NodeError> {
        let base_url = env::var("KHORA_API_BASE_URL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .ok_or(NodeError::Config("KHORA_API_BASE_URL"))?;
        let api_key = env::var("KHORA_API_KEY").unwrap_or_default();
        let model = env::var("KHORA_MODEL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .ok_or(NodeError::Config("KHORA_MODEL"))?;
        let effort = env::var("KHORA_REASONING_EFFORT")
            .ok()
            .and_then(|v| parse_reasoning_effort(&v))
            .unwrap_or(ReasoningEffort::Auto);
        let budget = env::var("KHORA_THINKING_BUDGET")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(0);
        Ok(Self::new(base_url, api_key, model).with_default_reasoning(effort, budget))
    }

    #[must_use]
    pub fn endpoint_url(&self) -> &str {
        &self.endpoint_url
    }

    #[must_use]
    pub fn is_streaming(&self) -> bool {
        self.stream
    }
}

#[derive(Debug, Serialize)]
struct OpenAiStreamOptions {
    include_usage: bool,
}

#[derive(Debug, Serialize)]
struct OpenAiToolFunctionSpec<'a> {
    name: &'a str,
    description: &'a str,
    parameters: &'a Value,
}

#[derive(Debug, Serialize)]
struct OpenAiToolSpec<'a> {
    #[serde(rename = "type")]
    tool_type: &'static str,
    function: OpenAiToolFunctionSpec<'a>,
}

#[derive(Debug, Serialize)]
struct OpenAiWireToolCallFunction {
    name: String,
    arguments: String,
}

#[derive(Debug, Serialize)]
struct OpenAiWireToolCall {
    id: String,
    #[serde(rename = "type")]
    tool_type: &'static str,
    function: OpenAiWireToolCallFunction,
}

#[derive(Debug, Serialize)]
struct OpenAiWireMessage {
    role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<Vec<OpenAiWireToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
}

fn compile_openai_wire_messages(messages: Vec<ChatMessage>) -> Vec<OpenAiWireMessage> {
    let mut out: Vec<OpenAiWireMessage> = Vec::with_capacity(messages.len());
    let mut i = 0;
    while i < messages.len() {
        if messages[i].role != "tool" {
            let msg = &messages[i];
            out.push(OpenAiWireMessage {
                role: msg.role.clone(),
                content: Some(msg.content.clone()),
                tool_calls: None,
                tool_call_id: None,
            });
            i += 1;
            continue;
        }

        // Group contiguous tool messages so OpenAI-compatible APIs always see a preceding
        // assistant message with matching `tool_calls` before the `role: "tool"` replies.
        let mut paired_calls: Vec<OpenAiWireToolCall> = Vec::new();
        let mut paired_results: Vec<OpenAiWireMessage> = Vec::new();
        let mut fallback_results: Vec<OpenAiWireMessage> = Vec::new();

        while i < messages.len() && messages[i].role == "tool" {
            let msg = &messages[i];
            let parsed_call = serde_json::from_str::<Value>(&msg.content)
                .ok()
                .and_then(|v| {
                    let call_id = v.get("call_id")?.as_str()?.trim().to_string();
                    let tool_id = v.get("tool_id")?.as_str()?.trim().to_string();
                    if call_id.is_empty() || tool_id.is_empty() {
                        return None;
                    }
                    Some((call_id, tool_id))
                });
            if let Some((call_id, tool_id)) = parsed_call {
                paired_calls.push(OpenAiWireToolCall {
                    id: call_id.clone(),
                    tool_type: "function",
                    function: OpenAiWireToolCallFunction {
                        name: tool_id,
                        arguments: "{}".to_string(),
                    },
                });
                paired_results.push(OpenAiWireMessage {
                    role: "tool".to_string(),
                    content: Some(msg.content.clone()),
                    tool_calls: None,
                    tool_call_id: Some(call_id),
                });
            } else {
                fallback_results.push(OpenAiWireMessage {
                    role: "user".to_string(),
                    content: Some(format!("[tool_result] {}", msg.content)),
                    tool_calls: None,
                    tool_call_id: None,
                });
            }
            i += 1;
        }

        if !paired_calls.is_empty() {
            if let Some(last) = out.last_mut()
                && last.role == "assistant"
                && last.tool_calls.is_none()
            {
                last.tool_calls = Some(paired_calls);
            } else {
                out.push(OpenAiWireMessage {
                    role: "assistant".to_string(),
                    content: None,
                    tool_calls: Some(paired_calls),
                    tool_call_id: None,
                });
            }
            out.extend(paired_results);
        }
        out.extend(fallback_results);
    }
    out
}

#[derive(Debug, Serialize)]
struct OpenAiChatRequest<'a> {
    model: &'a str,
    messages: Vec<OpenAiWireMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<OpenAiStreamOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_tier: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<OpenAiToolSpec<'a>>,
}

fn openai_reasoning_effort_str(effort: ReasoningEffort) -> Option<&'static str> {
    match effort {
        ReasoningEffort::Low => Some("low"),
        ReasoningEffort::Medium => Some("medium"),
        ReasoningEffort::High | ReasoningEffort::Max => Some("high"),
        ReasoningEffort::Auto | ReasoningEffort::Off => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_openai_chat_request<'a>(
    default_model: &'a str,
    stream: bool,
    default_effort: ReasoningEffort,
    default_budget: u32,
    messages: Vec<ChatMessage>,
    turn_token_budget: u64,
    runtime_control: Option<&'a RuntimeControl>,
    tools: &'a [LlmToolDef],
) -> OpenAiChatRequest<'a> {
    let model = resolve_effective_model(default_model, runtime_control);
    let (effective_effort, _) =
        resolve_effective_reasoning(default_effort, default_budget, runtime_control);
    let wire_tools = tools
        .iter()
        .map(|t| OpenAiToolSpec {
            tool_type: "function",
            function: OpenAiToolFunctionSpec {
                name: t.tool_id.as_str(),
                description: t.description.as_str(),
                parameters: &t.input_schema,
            },
        })
        .collect();
    OpenAiChatRequest {
        model,
        messages: compile_openai_wire_messages(messages),
        max_tokens: (turn_token_budget > 0).then_some(turn_token_budget),
        stream: stream.then_some(true),
        stream_options: stream.then_some(OpenAiStreamOptions {
            include_usage: true,
        }),
        reasoning_effort: openai_reasoning_effort_str(effective_effort),
        service_tier: runtime_control
            .and_then(|rc| rc.service_tier.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty() && !matches!(*s, "default" | "auto")),
        tools: wire_tools,
    }
}

#[derive(Debug, Deserialize)]
struct OpenAiChatResponse {
    #[serde(default)]
    choices: Vec<OpenAiChoice>,
    #[serde(default)]
    usage: Option<OpenAiUsage>,
}

#[derive(Debug, Deserialize)]
struct OpenAiChoice {
    message: OpenAiMessageContent,
}

#[derive(Debug, Deserialize)]
struct OpenAiMessageContent {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<OpenAiToolCall>>,
}

#[derive(Debug, Deserialize)]
struct OpenAiToolCall {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<OpenAiToolCallFunction>,
}

#[derive(Debug, Deserialize)]
struct OpenAiToolCallFunction {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAiStreamChunk {
    #[serde(default)]
    choices: Vec<OpenAiStreamChoice>,
    #[serde(default)]
    usage: Option<OpenAiUsage>,
}

#[derive(Debug, Deserialize)]
struct OpenAiStreamChoice {
    #[serde(default)]
    delta: Option<OpenAiStreamDelta>,
}

#[derive(Debug, Deserialize)]
struct OpenAiStreamDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<OpenAiToolCallDelta>>,
}

#[derive(Debug, Deserialize)]
struct OpenAiToolCallDelta {
    #[serde(default)]
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<OpenAiToolCallFunction>,
}

#[derive(Debug, Default)]
struct PartialToolCall {
    call_id: String,
    tool_id: String,
    arguments: String,
}

#[derive(Debug, Deserialize)]
struct OpenAiUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    prompt_tokens_details: Option<OpenAiPromptTokensDetails>,
}

#[derive(Debug, Deserialize)]
struct OpenAiPromptTokensDetails {
    #[serde(default)]
    cached_tokens: u64,
}

fn parse_tool_args(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Value::Object(Map::new());
    }
    serde_json::from_str(trimmed).unwrap_or_else(|_| Value::Object(Map::new()))
}

fn build_usage_stats(usage: Option<OpenAiUsage>, latency_ms: u64) -> UsageStats {
    match usage {
        Some(u) => UsageStats {
            in_tokens: u.prompt_tokens,
            cached_in_tokens: u
                .prompt_tokens_details
                .map_or(0, |details| details.cached_tokens),
            out_tokens: u.completion_tokens,
            latency_ms,
        },
        None => UsageStats {
            in_tokens: 0,
            cached_in_tokens: 0,
            out_tokens: 0,
            latency_ms,
        },
    }
}

fn parse_non_stream_json_response(
    body: &[u8],
    latency_ms: u64,
) -> Result<LlmResponse, ProviderError> {
    let parsed: OpenAiChatResponse = serde_json::from_slice(body)
        .map_err(|err| ProviderError::InvalidResponse(err.to_string()))?;
    let first = parsed
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| ProviderError::InvalidResponse("missing_choice".to_string()))?;

    let tool_calls: Vec<LlmToolCall> = first
        .message
        .tool_calls
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .filter_map(|(idx, tc)| {
            let func = tc.function?;
            let tool_id = func.name?.trim().to_string();
            if tool_id.is_empty() {
                return None;
            }
            let call_id = tc.id.unwrap_or_else(|| format!("call_{idx}"));
            let args = parse_tool_args(func.arguments.as_deref().unwrap_or(""));
            Some(LlmToolCall {
                call_id,
                tool_id,
                args,
            })
        })
        .collect();

    let explicit_reasoning = first
        .message
        .reasoning_content
        .or(first.message.reasoning)
        .filter(|s| !s.is_empty());

    let raw_content = match first.message.content {
        Some(text) => text,
        None if !tool_calls.is_empty() || explicit_reasoning.is_some() => String::new(),
        None => {
            return Err(ProviderError::InvalidResponse("missing_choice".to_string()));
        }
    };

    let mut output = String::new();
    let mut reasoning_acc = explicit_reasoning.unwrap_or_default();
    if !raw_content.is_empty() {
        let mut splitter = ThinkTagSplitter::new();
        for (phase, seg) in splitter.push(&raw_content) {
            match phase {
                PhaseCode::Reasoning => reasoning_acc.push_str(&seg),
                PhaseCode::OutputDelta | PhaseCode::ToolExec | PhaseCode::Verification => {
                    output.push_str(&seg);
                }
            }
        }
        if let Some((phase, seg)) = splitter.finish() {
            match phase {
                PhaseCode::Reasoning => reasoning_acc.push_str(&seg),
                PhaseCode::OutputDelta | PhaseCode::ToolExec | PhaseCode::Verification => {
                    output.push_str(&seg);
                }
            }
        }
    }

    let reasoning = (!reasoning_acc.is_empty()).then_some(reasoning_acc);
    let usage = build_usage_stats(parsed.usage, latency_ms);
    let chunks = if output.is_empty() {
        Vec::new()
    } else {
        vec![output.clone()]
    };

    Ok(LlmResponse {
        output,
        chunks,
        reasoning,
        usage,
        tool_calls,
    })
}

fn emit_split_segment(
    phase: PhaseCode,
    seg: String,
    output: &mut String,
    chunks: &mut Vec<String>,
    reasoning: &mut String,
    chunk_tx: Option<&mpsc::UnboundedSender<(PhaseCode, String)>>,
) {
    if seg.is_empty() {
        return;
    }
    match phase {
        PhaseCode::Reasoning => {
            reasoning.push_str(&seg);
            if let Some(tx) = chunk_tx {
                let _ = tx.send((PhaseCode::Reasoning, seg));
            }
        }
        PhaseCode::OutputDelta | PhaseCode::ToolExec | PhaseCode::Verification => {
            output.push_str(&seg);
            chunks.push(seg.clone());
            if let Some(tx) = chunk_tx {
                let _ = tx.send((PhaseCode::OutputDelta, seg));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn process_sse_line(
    line: &str,
    output: &mut String,
    chunks: &mut Vec<String>,
    reasoning: &mut String,
    think_splitter: &mut ThinkTagSplitter,
    tool_calls_acc: &mut BTreeMap<usize, PartialToolCall>,
    latest_usage: &mut Option<OpenAiUsage>,
    chunk_tx: Option<&mpsc::UnboundedSender<(PhaseCode, String)>>,
) -> Result<bool, ProviderError> {
    let trimmed = line.trim();
    let Some(raw_data) = trimmed.strip_prefix("data:") else {
        return Ok(false);
    };
    let data = raw_data.trim();
    if data.is_empty() {
        return Ok(false);
    }
    if data == "[DONE]" {
        return Ok(true);
    }

    let parsed: OpenAiStreamChunk = serde_json::from_str(data)
        .map_err(|err| ProviderError::InvalidResponse(err.to_string()))?;
    if let Some(u) = parsed.usage {
        *latest_usage = Some(u);
    }
    if let Some(choice) = parsed.choices.into_iter().next()
        && let Some(delta) = choice.delta
    {
        if let Some(reason_text) = delta.reasoning_content.or(delta.reasoning)
            && !reason_text.is_empty()
        {
            reasoning.push_str(&reason_text);
            if let Some(tx) = chunk_tx {
                let _ = tx.send((PhaseCode::Reasoning, reason_text));
            }
        }
        if let Some(text) = delta.content
            && !text.is_empty()
        {
            for (phase, seg) in think_splitter.push(&text) {
                emit_split_segment(phase, seg, output, chunks, reasoning, chunk_tx);
            }
        }
        if let Some(tc_deltas) = delta.tool_calls {
            for tc_delta in tc_deltas {
                let entry = tool_calls_acc.entry(tc_delta.index).or_default();
                if let Some(id) = tc_delta.id
                    && !id.is_empty()
                {
                    entry.call_id = id;
                }
                if let Some(func) = tc_delta.function {
                    if let Some(name) = func.name
                        && !name.is_empty()
                    {
                        entry.tool_id.push_str(&name);
                    }
                    if let Some(args) = func.arguments {
                        entry.arguments.push_str(&args);
                    }
                }
            }
        }
    }
    Ok(false)
}

fn finalize_streamed_tool_calls(acc: BTreeMap<usize, PartialToolCall>) -> Vec<LlmToolCall> {
    acc.into_iter()
        .filter_map(|(idx, partial)| {
            let tool_id = partial.tool_id.trim().to_string();
            if tool_id.is_empty() {
                return None;
            }
            let call_id = if partial.call_id.trim().is_empty() {
                format!("call_{idx}")
            } else {
                partial.call_id
            };
            let args = parse_tool_args(&partial.arguments);
            Some(LlmToolCall {
                call_id,
                tool_id,
                args,
            })
        })
        .collect()
}

impl LlmProvider for OpenAiCompatProvider {
    fn complete<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        turn_token_budget: u64,
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        self.complete_streaming_with_phases(messages, turn_token_budget, None)
    }

    fn complete_streaming<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        turn_token_budget: u64,
        chunk_tx: Option<mpsc::UnboundedSender<String>>,
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        let phase_tx = chunk_tx.map(|out_tx| {
            let (tx, mut rx) = mpsc::unbounded_channel::<(PhaseCode, String)>();
            tokio::spawn(async move {
                while let Some((phase, delta)) = rx.recv().await {
                    if phase == PhaseCode::OutputDelta {
                        let _ = out_tx.send(delta);
                    }
                }
            });
            tx
        });
        self.complete_streaming_with_phases(messages, turn_token_budget, phase_tx)
    }

    fn complete_streaming_with_phases<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        turn_token_budget: u64,
        chunk_tx: Option<mpsc::UnboundedSender<(PhaseCode, String)>>,
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        self.complete_streaming_with_control(messages, turn_token_budget, chunk_tx, None)
    }

    fn complete_streaming_with_control<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        turn_token_budget: u64,
        chunk_tx: Option<mpsc::UnboundedSender<(PhaseCode, String)>>,
        runtime_control: Option<RuntimeControl>,
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        self.complete_streaming_with_options(
            messages,
            turn_token_budget,
            chunk_tx,
            runtime_control,
            &[],
        )
    }

    fn complete_streaming_with_options<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        turn_token_budget: u64,
        chunk_tx: Option<mpsc::UnboundedSender<(PhaseCode, String)>>,
        runtime_control: Option<RuntimeControl>,
        tools: &'a [LlmToolDef],
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        Box::pin(async move {
            let start = Instant::now();
            let req_body = build_openai_chat_request(
                &self.model,
                self.stream,
                self.default_reasoning_effort,
                self.default_thinking_budget_tokens,
                messages,
                turn_token_budget,
                runtime_control.as_ref(),
                tools,
            );

            let mut req = self.client.post(&self.endpoint_url).json(&req_body);
            if !self.api_key.trim().is_empty() {
                req = req.bearer_auth(&self.api_key);
            }

            let mut resp = req
                .send()
                .await
                .map_err(|err| ProviderError::Transport(err.to_string()))?;
            let status = resp.status();

            if status == StatusCode::PAYMENT_REQUIRED || status == StatusCode::TOO_MANY_REQUESTS {
                return Err(ProviderError::QuotaExhausted);
            }
            if !status.is_success() {
                return Err(ProviderError::HttpStatus(status.as_u16()));
            }

            let is_sse = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));

            if self.stream && is_sse {
                let mut output = String::new();
                let mut chunks = Vec::new();
                let mut reasoning = String::new();
                let mut think_splitter = ThinkTagSplitter::new();
                let mut tool_calls_acc: BTreeMap<usize, PartialToolCall> = BTreeMap::new();
                let mut latest_usage: Option<OpenAiUsage> = None;
                let mut line_buf: Vec<u8> = Vec::new();
                let mut done = false;

                while !done {
                    let Some(bytes) = resp
                        .chunk()
                        .await
                        .map_err(|err| ProviderError::Transport(err.to_string()))?
                    else {
                        break;
                    };
                    line_buf.extend_from_slice(&bytes);
                    while let Some(pos) = line_buf.iter().position(|&b| b == b'\n') {
                        let raw_line: Vec<u8> = line_buf.drain(..=pos).collect();
                        let line = String::from_utf8_lossy(&raw_line);
                        if process_sse_line(
                            &line,
                            &mut output,
                            &mut chunks,
                            &mut reasoning,
                            &mut think_splitter,
                            &mut tool_calls_acc,
                            &mut latest_usage,
                            chunk_tx.as_ref(),
                        )? {
                            done = true;
                            break;
                        }
                    }
                }

                if !done && !line_buf.is_empty() {
                    let line = String::from_utf8_lossy(&line_buf);
                    let _ = process_sse_line(
                        &line,
                        &mut output,
                        &mut chunks,
                        &mut reasoning,
                        &mut think_splitter,
                        &mut tool_calls_acc,
                        &mut latest_usage,
                        chunk_tx.as_ref(),
                    )?;
                }

                if let Some((phase, seg)) = think_splitter.finish() {
                    emit_split_segment(
                        phase,
                        seg,
                        &mut output,
                        &mut chunks,
                        &mut reasoning,
                        chunk_tx.as_ref(),
                    );
                }

                let latency_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
                let usage = build_usage_stats(latest_usage, latency_ms);
                let tool_calls = finalize_streamed_tool_calls(tool_calls_acc);
                return Ok(LlmResponse {
                    output,
                    chunks,
                    reasoning: (!reasoning.is_empty()).then_some(reasoning),
                    usage,
                    tool_calls,
                });
            }

            // Graceful fallback for non-SSE JSON responses (even when stream: true was requested).
            let body = resp
                .bytes()
                .await
                .map_err(|err| ProviderError::Transport(err.to_string()))?;
            let latency_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
            parse_non_stream_json_response(&body, latency_ms)
        })
    }
}

/// Native Anthropic HTTP `/v1/messages` provider with native ephemeral Prompt Caching
/// on message 0 (`system` immutable prefix), real SSE streaming, and quota stop-loss mapping.
#[derive(Debug, Clone)]
pub struct AnthropicProvider {
    client: reqwest::Client,
    endpoint_url: String,
    api_key: String,
    model: String,
    anthropic_version: String,
    stream: bool,
    default_reasoning_effort: ReasoningEffort,
    default_thinking_budget_tokens: u32,
}

impl AnthropicProvider {
    #[must_use]
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            client: reqwest::Client::new(),
            endpoint_url: normalize_anthropic_messages_url(&base_url.into()),
            api_key: api_key.into(),
            model: model.into(),
            anthropic_version: ANTHROPIC_API_VERSION.to_string(),
            stream: true,
            default_reasoning_effort: ReasoningEffort::Auto,
            default_thinking_budget_tokens: 0,
        }
    }

    /// Configures whether requests send `"stream": true` for SSE typewriter streaming (default `true`).
    #[must_use]
    pub fn with_streaming(mut self, stream: bool) -> Self {
        self.stream = stream;
        self
    }

    /// Configures default reasoning effort and thinking budget fallback used when per-turn
    /// `runtime_control` is `None` or `ReasoningEffort::Auto`.
    #[must_use]
    pub fn with_default_reasoning(
        mut self,
        effort: ReasoningEffort,
        thinking_budget_tokens: u32,
    ) -> Self {
        self.default_reasoning_effort = effort;
        self.default_thinking_budget_tokens = thinking_budget_tokens;
        self
    }

    #[must_use]
    pub fn endpoint_url(&self) -> &str {
        &self.endpoint_url
    }

    #[must_use]
    pub fn is_streaming(&self) -> bool {
        self.stream
    }
}

#[derive(Debug, Serialize)]
struct AnthropicCacheControl {
    #[serde(rename = "type")]
    cache_type: &'static str,
}

#[derive(Debug, Serialize)]
struct AnthropicThinkingConfig {
    #[serde(rename = "type")]
    thinking_type: &'static str,
    budget_tokens: u32,
}

#[derive(Debug, Serialize)]
struct AnthropicSystemBlock {
    #[serde(rename = "type")]
    block_type: &'static str,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_control: Option<AnthropicCacheControl>,
}

#[derive(Debug, Serialize)]
struct AnthropicMessage {
    role: &'static str,
    content: String,
}

#[derive(Debug, Serialize)]
struct AnthropicToolSpec<'a> {
    name: &'a str,
    description: &'a str,
    input_schema: &'a Value,
}

#[derive(Debug, Serialize)]
struct AnthropicMessagesRequest<'a> {
    model: &'a str,
    max_tokens: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    system: Vec<AnthropicSystemBlock>,
    messages: Vec<AnthropicMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<AnthropicThinkingConfig>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<AnthropicToolSpec<'a>>,
}

#[allow(clippy::too_many_arguments)]
fn build_anthropic_messages_request<'a>(
    default_model: &'a str,
    stream: bool,
    default_effort: ReasoningEffort,
    default_budget: u32,
    messages: Vec<ChatMessage>,
    turn_token_budget: u64,
    runtime_control: Option<&'a RuntimeControl>,
    tools: &'a [LlmToolDef],
) -> AnthropicMessagesRequest<'a> {
    let model = resolve_effective_model(default_model, runtime_control);
    let (system, dialog) = split_anthropic_messages(messages);
    let mut max_tokens = if turn_token_budget > 0 {
        turn_token_budget
    } else {
        DEFAULT_ANTHROPIC_MAX_TOKENS
    };
    let (effective_effort, effective_budget) =
        resolve_effective_reasoning(default_effort, default_budget, runtime_control);
    let thinking = if effective_effort != ReasoningEffort::Off
        && (matches!(
            effective_effort,
            ReasoningEffort::Low
                | ReasoningEffort::Medium
                | ReasoningEffort::High
                | ReasoningEffort::Max
        ) || effective_budget > 0)
    {
        let budget = if effective_budget > 0 {
            effective_budget.max(1_024)
        } else {
            effective_effort.default_thinking_budget_tokens().max(1_024)
        };
        max_tokens = max_tokens.max(u64::from(budget).saturating_add(2_048));
        Some(AnthropicThinkingConfig {
            thinking_type: "enabled",
            budget_tokens: budget,
        })
    } else {
        None
    };

    let wire_tools = tools
        .iter()
        .map(|t| AnthropicToolSpec {
            name: t.tool_id.as_str(),
            description: t.description.as_str(),
            input_schema: &t.input_schema,
        })
        .collect();

    AnthropicMessagesRequest {
        model,
        max_tokens,
        system,
        messages: dialog,
        stream: stream.then_some(true),
        thinking,
        tools: wire_tools,
    }
}

#[derive(Debug, Deserialize, Default, Clone)]
struct AnthropicUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
}

#[derive(Debug, Deserialize)]
struct AnthropicContentBlock {
    #[serde(rename = "type", default)]
    block_type: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    input: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct AnthropicMessagesResponse {
    #[serde(default)]
    content: Vec<AnthropicContentBlock>,
    #[serde(default)]
    usage: Option<AnthropicUsage>,
}

#[derive(Debug, Deserialize)]
struct AnthropicErrorEnvelope {
    #[serde(default)]
    error: Option<AnthropicErrorDetail>,
}

#[derive(Debug, Deserialize)]
struct AnthropicErrorDetail {
    #[serde(rename = "type", default)]
    error_type: String,
    #[serde(default)]
    message: String,
}

#[derive(Debug, Deserialize)]
struct AnthropicStreamEvent {
    #[serde(rename = "type", default)]
    event_type: String,
    #[serde(default)]
    index: usize,
    #[serde(default)]
    message: Option<AnthropicStreamMessage>,
    #[serde(default)]
    content_block: Option<AnthropicContentBlock>,
    #[serde(default)]
    delta: Option<AnthropicStreamDelta>,
    #[serde(default)]
    usage: Option<AnthropicUsage>,
    #[serde(default)]
    error: Option<AnthropicErrorDetail>,
}

#[derive(Debug, Deserialize)]
struct AnthropicStreamMessage {
    #[serde(default)]
    usage: Option<AnthropicUsage>,
}

#[derive(Debug, Deserialize)]
struct AnthropicStreamDelta {
    #[serde(rename = "type", default)]
    delta_type: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    partial_json: Option<String>,
}

fn split_anthropic_messages(
    messages: Vec<ChatMessage>,
) -> (Vec<AnthropicSystemBlock>, Vec<AnthropicMessage>) {
    let mut system_blocks = Vec::new();
    let mut dialog: Vec<AnthropicMessage> = Vec::new();

    for (idx, msg) in messages.into_iter().enumerate() {
        if msg.role == "system" {
            if !msg.content.is_empty() {
                let cache_control = (idx == 0).then_some(AnthropicCacheControl {
                    cache_type: "ephemeral",
                });
                system_blocks.push(AnthropicSystemBlock {
                    block_type: "text",
                    text: msg.content,
                    cache_control,
                });
            }
            continue;
        }

        let role = if msg.role == "assistant" {
            "assistant"
        } else {
            "user"
        };
        if let Some(last) = dialog.last_mut()
            && last.role == role
        {
            if !last.content.is_empty() && !msg.content.is_empty() {
                last.content.push('\n');
            }
            last.content.push_str(&msg.content);
        } else {
            dialog.push(AnthropicMessage {
                role,
                content: msg.content,
            });
        }
    }

    if dialog.is_empty() {
        dialog.push(AnthropicMessage {
            role: "user",
            content: String::new(),
        });
    }

    (system_blocks, dialog)
}

fn build_anthropic_usage_stats(usage: Option<&AnthropicUsage>, latency_ms: u64) -> UsageStats {
    match usage {
        Some(u) => UsageStats {
            in_tokens: u
                .input_tokens
                .saturating_add(u.cache_read_input_tokens)
                .saturating_add(u.cache_creation_input_tokens),
            cached_in_tokens: u.cache_read_input_tokens,
            out_tokens: u.output_tokens,
            latency_ms,
        },
        None => UsageStats {
            in_tokens: 0,
            cached_in_tokens: 0,
            out_tokens: 0,
            latency_ms,
        },
    }
}

fn is_anthropic_quota_error(error_type: &str, message: &str) -> bool {
    let ty = error_type.trim().to_ascii_lowercase();
    if matches!(
        ty.as_str(),
        "overloaded_error" | "rate_limit_error" | "billing_error"
    ) {
        return true;
    }
    let msg = message.to_ascii_lowercase();
    msg.contains("credit balance")
        || msg.contains("insufficient")
        || msg.contains("quota")
        || msg.contains("rate limit")
        || msg.contains("overloaded")
}

fn parse_anthropic_non_stream_response(
    body: &[u8],
    latency_ms: u64,
) -> Result<LlmResponse, ProviderError> {
    let parsed: AnthropicMessagesResponse = serde_json::from_slice(body)
        .map_err(|err| ProviderError::InvalidResponse(err.to_string()))?;

    let mut output = String::new();
    let mut chunks = Vec::new();
    let mut reasoning = String::new();
    let mut tool_calls = Vec::new();

    for (idx, block) in parsed.content.into_iter().enumerate() {
        match block.block_type.as_str() {
            "thinking" => {
                if let Some(thinking) = block.thinking.or(block.text)
                    && !thinking.is_empty()
                {
                    reasoning.push_str(&thinking);
                }
            }
            "text" => {
                if let Some(text) = block.text
                    && !text.is_empty()
                {
                    output.push_str(&text);
                    chunks.push(text);
                }
            }
            "tool_use" => {
                if let Some(name) = block
                    .name
                    .map(|n| n.trim().to_string())
                    .filter(|n| !n.is_empty())
                {
                    let call_id = block.id.unwrap_or_else(|| format!("toolu_{idx}"));
                    let args = block.input.unwrap_or_else(|| Value::Object(Map::new()));
                    tool_calls.push(LlmToolCall {
                        call_id,
                        tool_id: name,
                        args,
                    });
                }
            }
            _ => {}
        }
    }

    let usage = build_anthropic_usage_stats(parsed.usage.as_ref(), latency_ms);
    Ok(LlmResponse {
        output,
        chunks,
        reasoning: (!reasoning.is_empty()).then_some(reasoning),
        usage,
        tool_calls,
    })
}

fn process_anthropic_sse_line(
    line: &str,
    output: &mut String,
    chunks: &mut Vec<String>,
    reasoning: &mut String,
    tool_calls_acc: &mut BTreeMap<usize, PartialToolCall>,
    usage_acc: &mut AnthropicUsage,
    chunk_tx: Option<&mpsc::UnboundedSender<(PhaseCode, String)>>,
) -> Result<bool, ProviderError> {
    let trimmed = line.trim();
    let Some(raw_data) = trimmed.strip_prefix("data:") else {
        return Ok(false);
    };
    let data = raw_data.trim();
    if data.is_empty() {
        return Ok(false);
    }

    let event: AnthropicStreamEvent = serde_json::from_str(data)
        .map_err(|err| ProviderError::InvalidResponse(err.to_string()))?;

    match event.event_type.as_str() {
        "message_start" => {
            if let Some(msg) = event.message
                && let Some(u) = msg.usage
            {
                usage_acc.input_tokens = u.input_tokens;
                usage_acc.cache_read_input_tokens = u.cache_read_input_tokens;
                usage_acc.cache_creation_input_tokens = u.cache_creation_input_tokens;
                if u.output_tokens > 0 {
                    usage_acc.output_tokens = u.output_tokens;
                }
            }
        }
        "content_block_start" => {
            if let Some(block) = event.content_block {
                match block.block_type.as_str() {
                    "thinking" => {
                        if let Some(thinking) = block.thinking.or(block.text)
                            && !thinking.is_empty()
                        {
                            reasoning.push_str(&thinking);
                            if let Some(tx) = chunk_tx {
                                let _ = tx.send((PhaseCode::Reasoning, thinking));
                            }
                        }
                    }
                    "text" => {
                        if let Some(text) = block.text
                            && !text.is_empty()
                        {
                            output.push_str(&text);
                            chunks.push(text.clone());
                            if let Some(tx) = chunk_tx {
                                let _ = tx.send((PhaseCode::OutputDelta, text));
                            }
                        }
                    }
                    "tool_use" => {
                        let entry = tool_calls_acc.entry(event.index).or_default();
                        if let Some(id) = block.id
                            && !id.is_empty()
                        {
                            entry.call_id = id;
                        }
                        if let Some(name) = block.name
                            && !name.is_empty()
                        {
                            entry.tool_id = name;
                        }
                    }
                    _ => {}
                }
            }
        }
        "content_block_delta" => {
            if let Some(delta) = event.delta {
                if delta.delta_type == "thinking_delta" {
                    if let Some(thinking) = delta.thinking.or(delta.text)
                        && !thinking.is_empty()
                    {
                        reasoning.push_str(&thinking);
                        if let Some(tx) = chunk_tx {
                            let _ = tx.send((PhaseCode::Reasoning, thinking));
                        }
                    }
                } else if (delta.delta_type == "text_delta" || delta.delta_type.is_empty())
                    && let Some(text) = delta.text
                    && !text.is_empty()
                {
                    output.push_str(&text);
                    chunks.push(text.clone());
                    if let Some(tx) = chunk_tx {
                        let _ = tx.send((PhaseCode::OutputDelta, text));
                    }
                } else if delta.delta_type == "input_json_delta"
                    && let Some(partial) = delta.partial_json
                {
                    let entry = tool_calls_acc.entry(event.index).or_default();
                    entry.arguments.push_str(&partial);
                }
            }
        }
        "message_delta" => {
            if let Some(u) = event.usage {
                if u.output_tokens > 0 {
                    usage_acc.output_tokens = u.output_tokens;
                }
                if u.input_tokens > 0 {
                    usage_acc.input_tokens = u.input_tokens;
                }
                if u.cache_read_input_tokens > 0 {
                    usage_acc.cache_read_input_tokens = u.cache_read_input_tokens;
                }
                if u.cache_creation_input_tokens > 0 {
                    usage_acc.cache_creation_input_tokens = u.cache_creation_input_tokens;
                }
            }
        }
        "message_stop" => {
            return Ok(true);
        }
        "error" => {
            if let Some(err) = event.error {
                if is_anthropic_quota_error(&err.error_type, &err.message) {
                    return Err(ProviderError::QuotaExhausted);
                }
                return Err(ProviderError::InvalidResponse(err.error_type));
            }
            return Err(ProviderError::InvalidResponse(
                "anthropic_stream_error".to_string(),
            ));
        }
        _ => {}
    }

    Ok(false)
}

impl LlmProvider for AnthropicProvider {
    fn complete<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        turn_token_budget: u64,
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        self.complete_streaming_with_phases(messages, turn_token_budget, None)
    }

    fn complete_streaming<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        turn_token_budget: u64,
        chunk_tx: Option<mpsc::UnboundedSender<String>>,
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        let phase_tx = chunk_tx.map(|out_tx| {
            let (tx, mut rx) = mpsc::unbounded_channel::<(PhaseCode, String)>();
            tokio::spawn(async move {
                while let Some((phase, delta)) = rx.recv().await {
                    if phase == PhaseCode::OutputDelta {
                        let _ = out_tx.send(delta);
                    }
                }
            });
            tx
        });
        self.complete_streaming_with_phases(messages, turn_token_budget, phase_tx)
    }

    fn complete_streaming_with_phases<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        turn_token_budget: u64,
        chunk_tx: Option<mpsc::UnboundedSender<(PhaseCode, String)>>,
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        self.complete_streaming_with_control(messages, turn_token_budget, chunk_tx, None)
    }

    fn complete_streaming_with_control<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        turn_token_budget: u64,
        chunk_tx: Option<mpsc::UnboundedSender<(PhaseCode, String)>>,
        runtime_control: Option<RuntimeControl>,
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        self.complete_streaming_with_options(
            messages,
            turn_token_budget,
            chunk_tx,
            runtime_control,
            &[],
        )
    }

    fn complete_streaming_with_options<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        turn_token_budget: u64,
        chunk_tx: Option<mpsc::UnboundedSender<(PhaseCode, String)>>,
        runtime_control: Option<RuntimeControl>,
        tools: &'a [LlmToolDef],
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        Box::pin(async move {
            let start = Instant::now();
            let req_body = build_anthropic_messages_request(
                &self.model,
                self.stream,
                self.default_reasoning_effort,
                self.default_thinking_budget_tokens,
                messages,
                turn_token_budget,
                runtime_control.as_ref(),
                tools,
            );

            let mut req = self
                .client
                .post(&self.endpoint_url)
                .header("anthropic-version", &self.anthropic_version)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .json(&req_body);
            if !self.api_key.trim().is_empty() {
                req = req.header("x-api-key", &self.api_key);
            }

            let mut resp = req
                .send()
                .await
                .map_err(|err| ProviderError::Transport(err.to_string()))?;
            let status = resp.status();

            if status == StatusCode::PAYMENT_REQUIRED
                || status == StatusCode::TOO_MANY_REQUESTS
                || status.as_u16() == 529
            {
                return Err(ProviderError::QuotaExhausted);
            }
            if !status.is_success() {
                let err_body = resp.bytes().await.unwrap_or_default();
                if let Ok(parsed) = serde_json::from_slice::<AnthropicErrorEnvelope>(&err_body)
                    && let Some(err) = parsed.error
                    && is_anthropic_quota_error(&err.error_type, &err.message)
                {
                    return Err(ProviderError::QuotaExhausted);
                }
                return Err(ProviderError::HttpStatus(status.as_u16()));
            }

            let is_sse = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));

            if self.stream && is_sse {
                let mut output = String::new();
                let mut chunks = Vec::new();
                let mut reasoning = String::new();
                let mut tool_calls_acc: BTreeMap<usize, PartialToolCall> = BTreeMap::new();
                let mut usage_acc = AnthropicUsage::default();
                let mut line_buf: Vec<u8> = Vec::new();
                let mut done = false;

                while !done {
                    let Some(bytes) = resp
                        .chunk()
                        .await
                        .map_err(|err| ProviderError::Transport(err.to_string()))?
                    else {
                        break;
                    };
                    line_buf.extend_from_slice(&bytes);
                    while let Some(pos) = line_buf.iter().position(|&b| b == b'\n') {
                        let raw_line: Vec<u8> = line_buf.drain(..=pos).collect();
                        let line = String::from_utf8_lossy(&raw_line);
                        if process_anthropic_sse_line(
                            &line,
                            &mut output,
                            &mut chunks,
                            &mut reasoning,
                            &mut tool_calls_acc,
                            &mut usage_acc,
                            chunk_tx.as_ref(),
                        )? {
                            done = true;
                            break;
                        }
                    }
                }

                if !done && !line_buf.is_empty() {
                    let line = String::from_utf8_lossy(&line_buf);
                    let _ = process_anthropic_sse_line(
                        &line,
                        &mut output,
                        &mut chunks,
                        &mut reasoning,
                        &mut tool_calls_acc,
                        &mut usage_acc,
                        chunk_tx.as_ref(),
                    )?;
                }

                let latency_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
                let usage = build_anthropic_usage_stats(Some(&usage_acc), latency_ms);
                let tool_calls = finalize_streamed_tool_calls(tool_calls_acc);
                return Ok(LlmResponse {
                    output,
                    chunks,
                    reasoning: (!reasoning.is_empty()).then_some(reasoning),
                    usage,
                    tool_calls,
                });
            }

            // Graceful fallback for non-SSE JSON responses.
            let body = resp
                .bytes()
                .await
                .map_err(|err| ProviderError::Transport(err.to_string()))?;
            let latency_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
            parse_anthropic_non_stream_response(&body, latency_ms)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_eight_platform_presets_resolve_endpoints_and_wire_formats() -> Result<(), NodeError> {
        let cases = [
            (
                PlatformPreset::OpenAi,
                "https://api.openai.com/v1/chat/completions",
                WireFormat::OpenAiCompat,
                Some("OPENAI_API_KEY"),
            ),
            (
                PlatformPreset::DeepSeek,
                "https://api.deepseek.com/v1/chat/completions",
                WireFormat::OpenAiCompat,
                Some("DEEPSEEK_API_KEY"),
            ),
            (
                PlatformPreset::Gemini,
                "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions",
                WireFormat::OpenAiCompat,
                Some("GEMINI_API_KEY"),
            ),
            (
                PlatformPreset::Anthropic,
                "https://api.anthropic.com/v1/messages",
                WireFormat::AnthropicMessages,
                Some("ANTHROPIC_API_KEY"),
            ),
            (
                PlatformPreset::OpenRouter,
                "https://openrouter.ai/api/v1/chat/completions",
                WireFormat::OpenAiCompat,
                Some("OPENROUTER_API_KEY"),
            ),
            (
                PlatformPreset::SiliconFlow,
                "https://api.siliconflow.cn/v1/chat/completions",
                WireFormat::OpenAiCompat,
                Some("SILICONFLOW_API_KEY"),
            ),
            (
                PlatformPreset::Ollama,
                "http://127.0.0.1:11434/v1/chat/completions",
                WireFormat::OpenAiCompat,
                None,
            ),
        ];

        for (preset, expected_url, expected_wire, expected_env) in cases {
            let (url, wire) = preset.resolve_endpoint(None, None)?;
            assert_eq!(url, expected_url);
            assert_eq!(wire, expected_wire);
            assert_eq!(preset.api_key_env_var(), expected_env);
        }

        // Custom requires explicit base_url and defaults to OpenAiCompat, or honors wire_format=1.
        assert!(matches!(
            PlatformPreset::Custom.resolve_endpoint(None, None),
            Err(NodeError::Config("KHORA_API_BASE_URL"))
        ));
        let (custom_oai, wire_oai) =
            PlatformPreset::Custom.resolve_endpoint(Some("http://127.0.0.1:8000"), None)?;
        assert_eq!(custom_oai, "http://127.0.0.1:8000/v1/chat/completions");
        assert_eq!(wire_oai, WireFormat::OpenAiCompat);

        let (custom_ant, wire_ant) = PlatformPreset::Custom.resolve_endpoint(
            Some("https://proxy.example.com"),
            Some(WireFormat::AnthropicMessages),
        )?;
        assert_eq!(custom_ant, "https://proxy.example.com/v1/messages");
        assert_eq!(wire_ant, WireFormat::AnthropicMessages);
        Ok(())
    }

    #[test]
    fn normalize_completions_url_handles_gemini_v1beta_openai_without_inserting_v1() {
        assert_eq!(
            normalize_completions_url("https://generativelanguage.googleapis.com/v1beta/openai"),
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"
        );
        assert_eq!(
            normalize_completions_url("https://generativelanguage.googleapis.com/v1beta/openai/"),
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"
        );
        assert_eq!(
            normalize_completions_url(
                "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"
            ),
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"
        );
        assert_eq!(
            normalize_completions_url("https://openrouter.ai/api/v1"),
            "https://openrouter.ai/api/v1/chat/completions"
        );
        assert_eq!(
            normalize_completions_url("http://127.0.0.1:11434"),
            "http://127.0.0.1:11434/v1/chat/completions"
        );
        assert_eq!(
            normalize_completions_url("https://open.bigmodel.cn/api/paas/v4"),
            "https://open.bigmodel.cn/api/paas/v4/chat/completions"
        );
        assert_eq!(
            normalize_completions_url("https://open.bigmodel.cn/api/paas/v4/"),
            "https://open.bigmodel.cn/api/paas/v4/chat/completions"
        );
        assert_eq!(
            normalize_completions_url("https://dashscope.aliyuncs.com/compatible-mode/v1"),
            "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"
        );
        assert_eq!(
            normalize_completions_url("https://dashscope.aliyuncs.com/compatible-mode/v1/"),
            "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"
        );
    }

    #[test]
    fn expanded_mainstream_platform_presets_parse_and_resolve_cleanly() -> Result<(), NodeError> {
        let cases: &[(&[&str], PlatformPreset, &str, &str)] = &[
            (
                &["qwen", "dashscope", "tongyi", "QWEN"],
                PlatformPreset::Qwen,
                "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
                "DASHSCOPE_API_KEY",
            ),
            (
                &["zhipu", "glm", "bigmodel", "GLM"],
                PlatformPreset::Zhipu,
                "https://open.bigmodel.cn/api/paas/v4/chat/completions",
                "ZHIPU_API_KEY",
            ),
            (
                &["moonshot", "kimi", "Kimi"],
                PlatformPreset::Moonshot,
                "https://api.moonshot.cn/v1/chat/completions",
                "MOONSHOT_API_KEY",
            ),
            (
                &["minimax", "MiniMax"],
                PlatformPreset::MiniMax,
                "https://api.minimax.chat/v1/chat/completions",
                "MINIMAX_API_KEY",
            ),
            (
                &["xai", "grok", "Grok"],
                PlatformPreset::Xai,
                "https://api.x.ai/v1/chat/completions",
                "XAI_API_KEY",
            ),
        ];

        for &(aliases, expected_preset, expected_url, expected_env) in cases {
            for alias in aliases {
                let parsed = PlatformPreset::from_str(alias)?;
                assert_eq!(parsed, expected_preset);
            }
            let (url, wire) = expected_preset.resolve_endpoint(None, None)?;
            assert_eq!(url, expected_url);
            assert_eq!(wire, WireFormat::OpenAiCompat);
            assert_eq!(expected_preset.api_key_env_var(), Some(expected_env));
            assert!(expected_preset.requires_api_key());
        }

        // Verify base_url override normalization preserves /v4 and /compatible-mode/v1 without /v1/
        let (zhipu_override, _) = PlatformPreset::Zhipu
            .resolve_endpoint(Some("https://open.bigmodel.cn/api/paas/v4"), None)?;
        assert_eq!(
            zhipu_override,
            "https://open.bigmodel.cn/api/paas/v4/chat/completions"
        );
        let (qwen_override, _) = PlatformPreset::Qwen.resolve_endpoint(
            Some("https://dashscope.aliyuncs.com/compatible-mode/v1"),
            None,
        )?;
        assert_eq!(
            qwen_override,
            "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"
        );

        Ok(())
    }

    #[test]
    fn wire_format_serializes_strictly_as_integers() -> Result<(), serde_json::Error> {
        assert_eq!(serde_json::to_string(&WireFormat::OpenAiCompat)?, "0");
        assert_eq!(serde_json::to_string(&WireFormat::AnthropicMessages)?, "1");
        assert_eq!(
            serde_json::from_str::<WireFormat>("0")?,
            WireFormat::OpenAiCompat
        );
        assert_eq!(
            serde_json::from_str::<WireFormat>("1")?,
            WireFormat::AnthropicMessages
        );
        Ok(())
    }

    #[test]
    fn provider_spec_resolves_api_key_fallback_chain_and_keyless_ollama() -> Result<(), NodeError> {
        // Preset standard env fallback (e.g. DEEPSEEK_API_KEY)
        let ds = ProviderSpec::new(PlatformPreset::DeepSeek, "deepseek-chat");
        let resolved = ds.resolve_api_key_with(|k| match k {
            "DEEPSEEK_API_KEY" => Some("sk-ds-env".to_string()),
            _ => None,
        })?;
        assert_eq!(resolved, "sk-ds-env");

        // Explicit api_key takes priority over env
        let mut ds_explicit = ds.clone();
        ds_explicit.api_key = Some("sk-explicit".to_string());
        let resolved2 = ds_explicit.resolve_api_key_with(|_| Some("sk-env".to_string()))?;
        assert_eq!(resolved2, "sk-explicit");

        // Missing key for cloud preset errors cleanly
        let missing = ds.resolve_api_key_with(|_| None);
        assert!(matches!(
            missing,
            Err(NodeError::Config("DEEPSEEK_API_KEY"))
        ));

        // Ollama allows keyless local execution
        let ollama = ProviderSpec::new(PlatformPreset::Ollama, "qwen2.5:14b");
        assert_eq!(ollama.resolve_api_key_with(|_| None)?, "");
        let _built = build_provider_with_env(&ollama, |_| None)?;
        Ok(())
    }

    #[test]
    fn anthropic_request_marks_only_message_zero_system_prefix_with_ephemeral_cache_control()
    -> Result<(), serde_json::Error> {
        let messages = vec![
            ChatMessage {
                role: "system".to_string(),
                content: "IMMUTABLE_CORE_PREFIX".to_string(),
            },
            ChatMessage {
                role: "system".to_string(),
                content: "{\"stage_hint\":\"s1\"}".to_string(),
            },
            ChatMessage {
                role: "user".to_string(),
                content: "hi".to_string(),
            },
        ];

        let (system, dialog) = split_anthropic_messages(messages);
        let req = AnthropicMessagesRequest {
            model: "claude-sonnet-4-20250514",
            max_tokens: 1024,
            system,
            messages: dialog,
            stream: Some(true),
            thinking: None,
            tools: Vec::new(),
        };
        let val = serde_json::to_value(&req)?;
        assert_eq!(val["system"][0]["type"], "text");
        assert_eq!(val["system"][0]["text"], "IMMUTABLE_CORE_PREFIX");
        assert_eq!(val["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(val["system"][1]["text"], "{\"stage_hint\":\"s1\"}");
        assert!(val["system"][1].get("cache_control").is_none());
        assert_eq!(val["messages"][0]["role"], "user");
        assert_eq!(val["messages"][0]["content"], "hi");
        Ok(())
    }

    #[test]
    fn reasoning_extraction_emits_phase_code_reasoning_for_openai_and_anthropic()
    -> Result<(), ProviderError> {
        // 1. OpenAI non-stream reasoning_content and reasoning fallback
        let oai_body = br#"{"choices":[{"message":{"reasoning_content":"plan step 1","content":"final answer"}}]}"#;
        let oai_res = parse_non_stream_json_response(oai_body, 12)?;
        assert_eq!(oai_res.reasoning.as_deref(), Some("plan step 1"));
        assert_eq!(oai_res.output, "final answer");

        let oai_alt = br#"{"choices":[{"message":{"reasoning":"alt reasoning","content":"ok"}}]}"#;
        let oai_alt_res = parse_non_stream_json_response(oai_alt, 5)?;
        assert_eq!(oai_alt_res.reasoning.as_deref(), Some("alt reasoning"));

        // 2. OpenAI SSE stream emits Reasoning before OutputDelta
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut out = String::new();
        let mut chunks = Vec::new();
        let mut reasoning = String::new();
        let mut think_splitter = ThinkTagSplitter::new();
        let mut tool_calls = BTreeMap::new();
        let mut usage = None;
        process_sse_line(
            r#"data: {"choices":[{"delta":{"reasoning_content":"think_a"}}]}"#,
            &mut out,
            &mut chunks,
            &mut reasoning,
            &mut think_splitter,
            &mut tool_calls,
            &mut usage,
            Some(&tx),
        )?;
        process_sse_line(
            r#"data: {"choices":[{"delta":{"content":"ans_a"}}]}"#,
            &mut out,
            &mut chunks,
            &mut reasoning,
            &mut think_splitter,
            &mut tool_calls,
            &mut usage,
            Some(&tx),
        )?;
        if let Some((phase, seg)) = think_splitter.finish() {
            emit_split_segment(phase, seg, &mut out, &mut chunks, &mut reasoning, Some(&tx));
        }
        drop(tx);
        let mut emitted = Vec::new();
        while let Ok(item) = rx.try_recv() {
            emitted.push(item);
        }
        assert_eq!(
            emitted,
            vec![
                (PhaseCode::Reasoning, "think_a".to_string()),
                (PhaseCode::OutputDelta, "ans_a".to_string()),
            ]
        );
        assert_eq!(reasoning, "think_a");
        assert_eq!(out, "ans_a");

        // 3. Anthropic non-stream thinking block extraction
        let ant_body = br#"{"content":[{"type":"thinking","thinking":"deep thought"},{"type":"text","text":"claude answer"}]}"#;
        let ant_res = parse_anthropic_non_stream_response(ant_body, 15)?;
        assert_eq!(ant_res.reasoning.as_deref(), Some("deep thought"));
        assert_eq!(ant_res.output, "claude answer");

        // 4. Anthropic SSE thinking_delta emits Reasoning before OutputDelta
        let (ant_tx, mut ant_rx) = mpsc::unbounded_channel();
        let mut ant_out = String::new();
        let mut ant_chunks = Vec::new();
        let mut ant_reasoning = String::new();
        let mut ant_tools = BTreeMap::new();
        let mut ant_usage = AnthropicUsage::default();
        process_anthropic_sse_line(
            r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"ant_think"}}"#,
            &mut ant_out,
            &mut ant_chunks,
            &mut ant_reasoning,
            &mut ant_tools,
            &mut ant_usage,
            Some(&ant_tx),
        )?;
        process_anthropic_sse_line(
            r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"ant_ans"}}"#,
            &mut ant_out,
            &mut ant_chunks,
            &mut ant_reasoning,
            &mut ant_tools,
            &mut ant_usage,
            Some(&ant_tx),
        )?;
        drop(ant_tx);
        let mut ant_emitted = Vec::new();
        while let Ok(item) = ant_rx.try_recv() {
            ant_emitted.push(item);
        }
        assert_eq!(
            ant_emitted,
            vec![
                (PhaseCode::Reasoning, "ant_think".to_string()),
                (PhaseCode::OutputDelta, "ant_ans".to_string()),
            ]
        );
        assert_eq!(ant_reasoning, "ant_think");
        assert_eq!(ant_out, "ant_ans");
        Ok(())
    }

    #[test]
    fn think_tag_splitter_handles_split_sse_chunks_and_non_stream_json() -> Result<(), ProviderError>
    {
        let mut splitter = ThinkTagSplitter::new();
        let mut collected = Vec::new();
        for piece in ["<thi", "nk>thought</th", "ink>ans"] {
            collected.extend(splitter.push(piece));
        }
        if let Some(tail) = splitter.finish() {
            collected.push(tail);
        }
        assert_eq!(
            collected,
            vec![
                (PhaseCode::Reasoning, "thought".to_string()),
                (PhaseCode::OutputDelta, "ans".to_string()),
            ]
        );

        // Partial unclosed tag at EOF flushes safely without data loss.
        let mut partial = ThinkTagSplitter::new();
        let mut partial_out = partial.push("hello <thi");
        if let Some(tail) = partial.finish() {
            partial_out.push(tail);
        }
        assert_eq!(
            partial_out,
            vec![
                (PhaseCode::OutputDelta, "hello ".to_string()),
                (PhaseCode::OutputDelta, "<thi".to_string()),
            ]
        );

        // SSE streaming via process_sse_line across split <think> tag boundaries.
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut out = String::new();
        let mut chunks = Vec::new();
        let mut reasoning = String::new();
        let mut sse_splitter = ThinkTagSplitter::new();
        let mut tool_calls = BTreeMap::new();
        let mut usage = None;
        for line in [
            r#"data: {"choices":[{"delta":{"content":"<thi"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":"nk>thought</th"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":"ink>ans"}}]}"#,
        ] {
            process_sse_line(
                line,
                &mut out,
                &mut chunks,
                &mut reasoning,
                &mut sse_splitter,
                &mut tool_calls,
                &mut usage,
                Some(&tx),
            )?;
        }
        if let Some((phase, seg)) = sse_splitter.finish() {
            emit_split_segment(phase, seg, &mut out, &mut chunks, &mut reasoning, Some(&tx));
        }
        drop(tx);
        let mut emitted = Vec::new();
        while let Ok(item) = rx.try_recv() {
            emitted.push(item);
        }
        assert_eq!(
            emitted,
            vec![
                (PhaseCode::Reasoning, "thought".to_string()),
                (PhaseCode::OutputDelta, "ans".to_string()),
            ]
        );
        assert_eq!(reasoning, "thought");
        assert_eq!(out, "ans");

        // Non-streaming OpenAI JSON with inline <think>...</think> splits cleanly.
        let body = br#"{"choices":[{"message":{"content":"<think>chain of thought</think>final result"}}]}"#;
        let parsed = parse_non_stream_json_response(body, 7)?;
        assert_eq!(parsed.reasoning.as_deref(), Some("chain of thought"));
        assert_eq!(parsed.output, "final result");
        Ok(())
    }

    #[test]
    fn anthropic_request_json_respects_reasoning_effort_budget_and_off()
    -> Result<(), serde_json::Error> {
        let msgs = vec![ChatMessage {
            role: "user".to_string(),
            content: "solve this".to_string(),
        }];

        // High effort enables thinking with default 12_000 budget and raises max_tokens > budget_tokens.
        let high_rc = RuntimeControl {
            reasoning_effort: ReasoningEffort::High,
            model_override: Some("claude-opus-4-20250514".to_string()),
            ..RuntimeControl::default()
        };
        let high_req = build_anthropic_messages_request(
            "claude-sonnet-4-20250514",
            true,
            ReasoningEffort::Auto,
            0,
            msgs.clone(),
            2048,
            Some(&high_rc),
            &[],
        );
        let high_val = serde_json::to_value(&high_req)?;
        assert_eq!(high_val["model"], "claude-opus-4-20250514");
        assert_eq!(high_val["thinking"]["type"], "enabled");
        assert_eq!(high_val["thinking"]["budget_tokens"], 12_000);
        let max_tokens = high_val["max_tokens"].as_u64().unwrap_or(0);
        assert!(max_tokens > 12_000);
        assert_eq!(max_tokens, 14_048);

        // Off effort omits thinking even when provider default is High.
        let off_rc = RuntimeControl {
            reasoning_effort: ReasoningEffort::Off,
            thinking_budget_tokens: 16_000,
            ..RuntimeControl::default()
        };
        let off_req = build_anthropic_messages_request(
            "claude-sonnet-4-20250514",
            true,
            ReasoningEffort::High,
            12_000,
            msgs,
            2048,
            Some(&off_rc),
            &[],
        );
        let off_val = serde_json::to_value(&off_req)?;
        assert_eq!(off_val["model"], "claude-sonnet-4-20250514");
        assert!(off_val.get("thinking").is_none());
        assert_eq!(off_val["max_tokens"], 2048);
        Ok(())
    }

    #[test]
    fn openai_request_json_respects_reasoning_effort_and_model_override()
    -> Result<(), serde_json::Error> {
        let msgs = vec![ChatMessage {
            role: "user".to_string(),
            content: "reason deeply".to_string(),
        }];

        let high_rc = RuntimeControl {
            reasoning_effort: ReasoningEffort::High,
            model_override: Some("o3-mini".to_string()),
            service_tier: Some("fast".to_string()),
            ..RuntimeControl::default()
        };
        let req = build_openai_chat_request(
            "gpt-4o",
            true,
            ReasoningEffort::Auto,
            0,
            msgs.clone(),
            4096,
            Some(&high_rc),
            &[],
        );
        let val = serde_json::to_value(&req)?;
        assert_eq!(val["model"], "o3-mini");
        assert_eq!(val["reasoning_effort"], "high");
        assert_eq!(val["service_tier"], "fast");

        // Max also maps to "high" for broad API compatibility.
        let max_rc = RuntimeControl {
            reasoning_effort: ReasoningEffort::Max,
            ..RuntimeControl::default()
        };
        let max_req = build_openai_chat_request(
            "gpt-4o",
            false,
            ReasoningEffort::Auto,
            0,
            msgs.clone(),
            0,
            Some(&max_rc),
            &[],
        );
        let max_val = serde_json::to_value(&max_req)?;
        assert_eq!(max_val["reasoning_effort"], "high");

        // Off omits reasoning_effort even when default effort is High.
        let off_rc = RuntimeControl {
            reasoning_effort: ReasoningEffort::Off,
            ..RuntimeControl::default()
        };
        let off_req = build_openai_chat_request(
            "gpt-4o",
            false,
            ReasoningEffort::High,
            0,
            msgs,
            0,
            Some(&off_rc),
            &[],
        );
        let off_val = serde_json::to_value(&off_req)?;
        assert!(off_val.get("reasoning_effort").is_none());
        assert_eq!(off_val["model"], "gpt-4o");
        Ok(())
    }

    #[test]
    fn world_tool_def_covers_all_sixteen_world_tools_and_local_tools()
    -> Result<(), Box<dyn std::error::Error>> {
        for tool_id in [
            "khora.world_observe",
            "khora.move_space",
            "khora.convene_meeting",
            "khora.dismiss_meeting",
            "khora.handoff",
            "khora.speak",
            "khora.space_post",
            "khora.mem_search",
            "khora.mem_write",
            "khora.schedule_task",
            "khora.update_relation",
            "khora.goal_create",
            "khora.goal_add_subtask",
            "khora.goal_status",
            "khora.subtask_complete",
            "khora.subtask_verify",
            "khora.inner_thought",
            "khora.step_aside",
            "fs.read",
            "fs.write",
            "fs.patch",
            "fs.list",
            "fs.search",
            "cmd.exec",
            "http.get",
            "web.fetch",
        ] {
            let def = world_tool_def(tool_id)
                .ok_or_else(|| format!("missing built-in tool def for {tool_id}"))?;
            assert_eq!(def.tool_id, tool_id);
            assert!(!def.description.is_empty());
            assert_eq!(def.input_schema["type"], "object");
        }
        assert!(world_tool_def("unknown.nonexistent").is_none());
        Ok(())
    }

    #[test]
    fn openai_and_anthropic_serialize_world_tools_into_request_json()
    -> Result<(), Box<dyn std::error::Error>> {
        let tools: Vec<LlmToolDef> = ["khora.world_observe", "khora.convene_meeting"]
            .into_iter()
            .filter_map(world_tool_def)
            .collect();
        assert_eq!(tools.len(), 2);

        let msgs = vec![ChatMessage {
            role: "user".to_string(),
            content: "check who is idle and convene a meeting".to_string(),
        }];

        // OpenAI-compatible wire JSON
        let oai_req = build_openai_chat_request(
            "deepseek-chat",
            false,
            ReasoningEffort::Auto,
            0,
            msgs.clone(),
            2048,
            None,
            &tools,
        );
        let oai_val = serde_json::to_value(&oai_req)?;
        let oai_tools = oai_val["tools"]
            .as_array()
            .ok_or("missing_openai_tools_array")?;
        assert_eq!(oai_tools.len(), 2);
        assert_eq!(oai_tools[0]["type"], "function");
        assert_eq!(oai_tools[0]["function"]["name"], "khora.world_observe");
        assert_eq!(oai_tools[0]["function"]["parameters"]["type"], "object");
        assert_eq!(oai_tools[1]["type"], "function");
        assert_eq!(oai_tools[1]["function"]["name"], "khora.convene_meeting");
        assert_eq!(
            oai_tools[1]["function"]["parameters"]["required"],
            json!(["topic", "participant_ids"])
        );

        // Anthropic Messages wire JSON
        let ant_req = build_anthropic_messages_request(
            "claude-sonnet-4-20250514",
            false,
            ReasoningEffort::Auto,
            0,
            msgs,
            2048,
            None,
            &tools,
        );
        let ant_val = serde_json::to_value(&ant_req)?;
        let ant_tools = ant_val["tools"]
            .as_array()
            .ok_or("missing_anthropic_tools_array")?;
        assert_eq!(ant_tools.len(), 2);
        assert_eq!(ant_tools[0]["name"], "khora.world_observe");
        assert_eq!(ant_tools[0]["input_schema"]["type"], "object");
        assert_eq!(ant_tools[1]["name"], "khora.convene_meeting");
        assert_eq!(
            ant_tools[1]["input_schema"]["required"],
            json!(["topic", "participant_ids"])
        );

        // Empty tools slice omits "tools" completely for zero overhead.
        let oai_empty = build_openai_chat_request(
            "deepseek-chat",
            false,
            ReasoningEffort::Auto,
            0,
            Vec::new(),
            0,
            None,
            &[],
        );
        assert!(serde_json::to_value(&oai_empty)?.get("tools").is_none());
        let ant_empty = build_anthropic_messages_request(
            "claude-sonnet-4-20250514",
            false,
            ReasoningEffort::Auto,
            0,
            Vec::new(),
            0,
            None,
            &[],
        );
        assert!(serde_json::to_value(&ant_empty)?.get("tools").is_none());
        Ok(())
    }

    #[tokio::test]
    async fn openai_and_anthropic_http_providers_transmit_tools_over_real_http()
    -> Result<(), Box<dyn std::error::Error>> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        async fn spawn_capture_server(
            resp_json: &'static str,
        ) -> Result<
            (std::net::SocketAddr, tokio::sync::oneshot::Receiver<Value>),
            Box<dyn std::error::Error>,
        > {
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let addr = listener.local_addr()?;
            let (tx, rx) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                if let Ok((mut stream, _)) = listener.accept().await {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let mut expected_total: Option<usize> = None;
                    loop {
                        match stream.read(&mut tmp).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                buf.extend_from_slice(&tmp[..n]);
                                if expected_total.is_none()
                                    && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                                {
                                    let head = String::from_utf8_lossy(&buf[..pos]);
                                    let content_len = head
                                        .lines()
                                        .find_map(|l| {
                                            let (k, v) = l.split_once(':')?;
                                            if k.trim().eq_ignore_ascii_case("content-length") {
                                                v.trim().parse::<usize>().ok()
                                            } else {
                                                None
                                            }
                                        })
                                        .unwrap_or(0);
                                    expected_total = Some(pos + 4 + content_len);
                                }
                                if let Some(total) = expected_total
                                    && buf.len() >= total
                                {
                                    break;
                                }
                            }
                        }
                    }
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        && let Ok(parsed) = serde_json::from_slice::<Value>(&buf[pos + 4..])
                    {
                        let _ = tx.send(parsed);
                    }
                    let http_resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_json.len(),
                        resp_json
                    );
                    let _ = stream.write_all(http_resp.as_bytes()).await;
                    let _ = stream.flush().await;
                }
            });
            Ok((addr, rx))
        }

        let tools: Vec<LlmToolDef> = ["khora.world_observe", "khora.convene_meeting"]
            .into_iter()
            .filter_map(world_tool_def)
            .collect();
        let msgs = vec![ChatMessage {
            role: "user".to_string(),
            content: "observe peers".to_string(),
        }];

        // 1. OpenAiCompatProvider real HTTP request capture
        let (oai_addr, oai_rx) =
            spawn_capture_server(r#"{"choices":[{"message":{"content":"ok"}}]}"#).await?;
        let oai =
            OpenAiCompatProvider::new(format!("http://{oai_addr}"), "sk-test", "deepseek-chat")
                .with_streaming(false);
        let oai_res = oai
            .complete_streaming_with_options(msgs.clone(), 1024, None, None, &tools)
            .await?;
        assert_eq!(oai_res.output, "ok");
        let captured_oai = oai_rx.await?;
        assert_eq!(
            captured_oai["tools"][0]["function"]["name"],
            "khora.world_observe"
        );
        assert_eq!(
            captured_oai["tools"][1]["function"]["name"],
            "khora.convene_meeting"
        );

        // 2. AnthropicProvider real HTTP request capture
        let (ant_addr, ant_rx) =
            spawn_capture_server(r#"{"content":[{"type":"text","text":"ok"}]}"#).await?;
        let ant = AnthropicProvider::new(
            format!("http://{ant_addr}"),
            "sk-ant-test",
            "claude-sonnet-4-20250514",
        )
        .with_streaming(false);
        let ant_res = ant
            .complete_streaming_with_options(msgs, 1024, None, None, &tools)
            .await?;
        assert_eq!(ant_res.output, "ok");
        let captured_ant = ant_rx.await?;
        assert_eq!(captured_ant["tools"][0]["name"], "khora.world_observe");
        assert_eq!(captured_ant["tools"][1]["name"], "khora.convene_meeting");

        Ok(())
    }
}
