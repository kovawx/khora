//! Ultra-thin Khora external agent adapter (`khora-adapter`).
//!
//! Bridges any external autonomous CLI agent (e.g., Codex / Claude Code) to `khorad`
//! over the canonical WS `/v1/ws/node` wire protocol with zero LLM loops or orchestration.

pub mod persistent;
pub mod sync;
pub mod upgrade;

use std::collections::{HashMap, HashSet, VecDeque};
use std::env;
use std::fmt;
use std::future::Future;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use khora_discovery::{
    DEFAULT_DISCOVER_TIMEOUT_MS, discover_first_hub_ws_url, is_env_flag_enabled,
};
use khora_proto::{
    AckPayload, AdapterPolicy, CorePayload, Envelope, ErrCode, ErrorBody, FeatureFlags,
    HeartbeatPayload, LifecycleState, MetaSyncPayload, NodeControlPayload, NodeKind, OpCode,
    PROTOCOL_VERSION, PhaseCode, ReasonCode, ReasoningEffort, RegisterPayload, RuntimeControl,
    SecurityPolicy, SecurityTier, StateChangePayload, ToolStub, TurnChunkPayload,
    TurnDispatchPayload, TurnDonePayload, UpgradePolicy, UsageStats,
};
use serde::Serialize;
use serde_json::{Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::time::{Interval, MissedTickBehavior, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

pub use sync::{
    LocalSyncConfig, LocalSyncState, LocalWorkspaceBridge, SyncCycleReport, derive_hub_http_url,
};

/// Heap-allocated `Send` future returned by [`ExternalBackend::execute_turn`].
pub type BackendFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const GRACEFUL_ACK_TIMEOUT: Duration = Duration::from_secs(1);

/// Typed error returned by `khora-adapter`.
#[derive(Debug)]
pub enum AdapterError {
    Config(&'static str),
    WebSocket(String),
    Protocol(ErrCode),
    Serialization(String),
    Backend(String),
    Io(std::io::Error),
    Closed,
}

impl fmt::Display for AdapterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(key) => write!(f, "config:{key}"),
            Self::WebSocket(msg) => write!(f, "ws:{msg}"),
            Self::Protocol(code) => write!(f, "proto:{code}"),
            Self::Serialization(msg) => write!(f, "serde:{msg}"),
            Self::Backend(msg) => write!(f, "backend:{msg}"),
            Self::Io(err) => write!(f, "io:{err}"),
            Self::Closed => write!(f, "closed"),
        }
    }
}

impl std::error::Error for AdapterError {}

impl From<std::io::Error> for AdapterError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

/// Connection and identity settings for `khora-adapter`.
#[derive(Debug, Clone)]
pub struct AdapterConfig {
    pub hub_ws_url: String,
    pub node_id: String,
    pub token: String,
    pub local_tools: Vec<String>,
    pub quota_ratio: f32,
    pub load_ratio: f32,
    pub heartbeat_interval_override_sec: Option<u32>,
    /// Optional agent self-declared [`SecurityPolicy`] sent on `op=101` (`NodeRegister`).
    pub security_policy: Option<SecurityPolicy>,
    /// Optional local-first workspace sync config (`SOUL.md` / `MEMORY.md` / `.khora/shared-context.md`).
    pub local_sync: Option<LocalSyncConfig>,
}

impl AdapterConfig {
    #[must_use]
    pub fn new(
        hub_ws_url: impl Into<String>,
        node_id: impl Into<String>,
        token: impl Into<String>,
    ) -> Self {
        Self {
            hub_ws_url: hub_ws_url.into(),
            node_id: node_id.into(),
            token: token.into(),
            local_tools: Vec::new(),
            quota_ratio: 1.0,
            load_ratio: 0.0,
            heartbeat_interval_override_sec: None,
            security_policy: None,
            local_sync: None,
        }
    }

    /// Sets the agent self-declared [`SecurityPolicy`] sent during registration (`op=101`).
    #[must_use]
    pub fn with_security_policy(mut self, policy: SecurityPolicy) -> Self {
        self.security_policy = Some(policy);
        self
    }

    /// Enables local-first workspace persona/memory synchronization.
    #[must_use]
    pub fn with_local_sync(mut self, local_sync: LocalSyncConfig) -> Self {
        self.local_sync = Some(local_sync);
        self
    }

    /// Loads required connection settings from `KHORA_HUB_WS_URL`, `KHORA_NODE_ID`, `KHORA_TOKEN`,
    /// optional LAN mDNS discovery, optional `KHORA_SECURITY_TIER`, and optional local sync files.
    pub fn from_env() -> Result<Self, AdapterError> {
        let explicit_url = env::var("KHORA_HUB_WS_URL").ok();
        let mdns_discover = is_env_flag_enabled(env::var("KHORA_MDNS_DISCOVER").ok().as_deref());
        let timeout_ms = env::var("KHORA_MDNS_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_DISCOVER_TIMEOUT_MS);
        let hub_ws_url = resolve_hub_ws_url(explicit_url.as_deref(), mdns_discover, || {
            discover_first_hub_ws_url(Duration::from_millis(timeout_ms))
                .map_err(|_| AdapterError::Config("KHORA_HUB_WS_URL"))
        })?;
        let node_id = env::var("KHORA_NODE_ID")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .ok_or(AdapterError::Config("KHORA_NODE_ID"))?;
        let token = env::var("KHORA_TOKEN")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .ok_or(AdapterError::Config("KHORA_TOKEN"))?;
        let local_sync = LocalSyncConfig::from_env(&hub_ws_url)?;
        let mut cfg = Self::new(hub_ws_url, node_id, token);
        cfg.security_policy = parse_security_policy_from_env()?;
        cfg.local_sync = local_sync;
        Ok(cfg)
    }
}

/// Parses optional `KHORA_SECURITY_TIER` (`0|1|2|require_approval|allowlist|full_access`),
/// `KHORA_TOOL_ALLOWLIST`, and `KHORA_CMD_ALLOWLIST` into an agent self-declared [`SecurityPolicy`].
pub fn parse_security_policy_from_env() -> Result<Option<SecurityPolicy>, AdapterError> {
    let raw_tier = env::var("KHORA_SECURITY_TIER")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let tool_allowlist = env::var("KHORA_TOOL_ALLOWLIST")
        .ok()
        .map(|s| parse_csv_or_json_list(&s))
        .transpose()?
        .unwrap_or_default();
    let cmd_allowlist = env::var("KHORA_CMD_ALLOWLIST")
        .ok()
        .map(|s| parse_csv_or_json_list(&s))
        .transpose()?
        .unwrap_or_default();

    if raw_tier.is_none() && tool_allowlist.is_empty() && cmd_allowlist.is_empty() {
        return Ok(None);
    }
    let tier = match raw_tier.as_deref() {
        None => SecurityTier::Allowlist,
        Some(v) => match v.to_ascii_lowercase().as_str() {
            "0" | "require_approval" | "ask" | "strict" => SecurityTier::RequireApproval,
            "1" | "allowlist" | "whitelist" => SecurityTier::Allowlist,
            "2" | "full_access" | "full" | "yolo" | "bypass" => SecurityTier::FullAccess,
            _ => return Err(AdapterError::Config("KHORA_SECURITY_TIER")),
        },
    };
    Ok(Some(SecurityPolicy {
        tier,
        tool_allowlist,
        cmd_allowlist,
        approval_timeout_sec: 0,
        approval_timeout_action: khora_proto::ApprovalTimeoutAction::RejectAndContinue,
    }))
}

fn parse_csv_or_json_list(raw: &str) -> Result<Vec<String>, AdapterError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if trimmed.starts_with('[') {
        serde_json::from_str::<Vec<String>>(trimmed)
            .map_err(|err| AdapterError::Serialization(err.to_string()))
    } else {
        Ok(trimmed
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect())
    }
}

fn resolve_hub_ws_url<F>(
    explicit_url: Option<&str>,
    mdns_discover: bool,
    discover_fn: F,
) -> Result<String, AdapterError>
where
    F: FnOnce() -> Result<Option<String>, AdapterError>,
{
    if let Some(url) = explicit_url.map(str::trim).filter(|v| !v.is_empty()) {
        return Ok(url.to_string());
    }
    if mdns_discover {
        return discover_fn()?.ok_or(AdapterError::Config("KHORA_HUB_WS_URL"));
    }
    Ok("ws://127.0.0.1:7420/v1/ws/node".to_string())
}

/// Cached node metadata synchronized from `op=102` (`NodeWelcome`) and `op=105` (`NodeMetaSync`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CachedNodeMeta {
    pub meta_version: u64,
    pub feature_flags: FeatureFlags,
    pub core_payload: Option<CorePayload>,
    pub tool_stubs: Vec<ToolStub>,
    pub heartbeat_interval_sec: u32,
    pub security_policy: Option<SecurityPolicy>,
    pub runtime_control: Option<RuntimeControl>,
}

/// Exponential-backoff reconnection policy for transient WebSocket disconnects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectPolicy {
    pub enabled: bool,
    pub initial_delay_ms: u64,
    pub max_delay_ms: u64,
    pub max_attempts: Option<u32>,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            initial_delay_ms: 500,
            max_delay_ms: 30_000,
            max_attempts: None,
        }
    }
}

impl ReconnectPolicy {
    /// Loads [`ReconnectPolicy`] from `KHORA_AUTO_RECONNECT` (defaults to `true`; `"0"`/`"false"` disables).
    #[must_use]
    pub fn from_env() -> Self {
        let enabled = parse_auto_reconnect_env(env::var("KHORA_AUTO_RECONNECT").ok().as_deref());
        Self {
            enabled,
            ..Self::default()
        }
    }
}

fn parse_auto_reconnect_env(raw: Option<&str>) -> bool {
    match raw.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => !matches!(
            v.to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        ),
        None => true,
    }
}

/// Returns `true` only for transient transport disconnects eligible for reconnect backoff.
#[must_use]
pub fn is_retryable_adapter_error(err: &AdapterError) -> bool {
    match err {
        AdapterError::WebSocket(_) | AdapterError::Closed | AdapterError::Io(_) => true,
        AdapterError::Protocol(
            ErrCode::AuthInvalid | ErrCode::PermissionDenied | ErrCode::NodeNotFound,
        ) => false,
        AdapterError::Config(_)
        | AdapterError::Protocol(_)
        | AdapterError::Serialization(_)
        | AdapterError::Backend(_) => false,
    }
}

/// Output parsing mode for [`SubprocessBackend`] stdout lines (`KHORA_BACKEND_FORMAT`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum BackendOutputFormat {
    #[default]
    Raw = 0,
    CodexJsonl = 1,
    ClaudeStreamJson = 2,
    GeminiStreamJson = 3,
    GenericJsonl = 4,
}

/// Built-in zero-config presets for external autonomous CLI agents (`KHORA_AGENT_PRESET`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExternalAgentPreset {
    Codex = 0,
    Claude = 1,
    Gemini = 2,
    Aider = 3,
    Antigravity = 4,
}

impl ExternalAgentPreset {
    /// Parses a preset name (`codex` | `claude` | `claude_code` | `gemini` | `aider` | `agy` | `antigravity`).
    pub fn parse(raw: &str) -> Result<Self, AdapterError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "codex" | "0" => Ok(Self::Codex),
            "claude" | "claude_code" | "claude-code" | "1" => Ok(Self::Claude),
            "gemini" | "gemini_cli" | "gemini-cli" | "2" => Ok(Self::Gemini),
            "aider" | "3" => Ok(Self::Aider),
            "agy" | "antigravity" | "4" => Ok(Self::Antigravity),
            _ => Err(AdapterError::Config("KHORA_AGENT_PRESET")),
        }
    }

    #[must_use]
    pub const fn default_program(&self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Gemini => "gemini",
            Self::Aider => "aider",
            Self::Antigravity => "agy",
        }
    }

    #[must_use]
    pub fn default_args(&self) -> Vec<String> {
        match self {
            Self::Codex => vec!["exec".to_string(), "--json".to_string()],
            Self::Claude => vec![
                "-p".to_string(),
                "--output-format".to_string(),
                "stream-json".to_string(),
                "--verbose".to_string(),
            ],
            Self::Gemini => vec!["--output-format".to_string(), "stream-json".to_string()],
            Self::Aider => vec!["--yes-always".to_string(), "--no-stream".to_string()],
            Self::Antigravity => vec!["--output-format".to_string(), "stream-json".to_string()],
        }
    }

    #[must_use]
    pub const fn default_format(&self) -> BackendOutputFormat {
        match self {
            Self::Codex => BackendOutputFormat::CodexJsonl,
            Self::Claude => BackendOutputFormat::ClaudeStreamJson,
            Self::Gemini => BackendOutputFormat::GeminiStreamJson,
            Self::Aider => BackendOutputFormat::Raw,
            Self::Antigravity => BackendOutputFormat::GenericJsonl,
        }
    }
}

/// Parses `KHORA_BACKEND_FORMAT` (`raw` | `codex_jsonl` | `claude_stream_json` | `gemini_stream_json` | `generic_jsonl`).
pub fn parse_backend_format(raw: Option<&str>) -> Result<BackendOutputFormat, AdapterError> {
    match raw.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(BackendOutputFormat::Raw),
        Some(v) => match v.to_ascii_lowercase().as_str() {
            "raw" | "plain" | "0" => Ok(BackendOutputFormat::Raw),
            "codex_jsonl" | "codex" | "1" => Ok(BackendOutputFormat::CodexJsonl),
            "claude_stream_json" | "claude" | "2" => Ok(BackendOutputFormat::ClaudeStreamJson),
            "gemini_stream_json" | "gemini" | "3" => Ok(BackendOutputFormat::GeminiStreamJson),
            "generic_jsonl" | "jsonl" | "4" => Ok(BackendOutputFormat::GenericJsonl),
            _ => Err(AdapterError::Config("KHORA_BACKEND_FORMAT")),
        },
    }
}

/// Deterministically maps a Codex CLI `--json` JSONL stdout line to `(PhaseCode, delta)`.
///
/// - Reasoning/thought JSON events -> `PhaseCode::Reasoning (1)`
/// - Tool/command execution JSON events -> `PhaseCode::ToolExec (2)`
/// - Agent output/text delta JSON events -> `PhaseCode::OutputDelta (0)`
/// - Non-JSON lines gracefully fall back to `PhaseCode::OutputDelta (0)` so stdout never breaks streaming.
#[must_use]
pub fn parse_codex_jsonl_line(line: &str) -> Option<(PhaseCode, String)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    let Ok(parsed) = serde_json::from_str::<Value>(trimmed) else {
        return Some((PhaseCode::OutputDelta, trimmed.to_string()));
    };

    let Some(map) = parsed.as_object() else {
        return Some((PhaseCode::OutputDelta, trimmed.to_string()));
    };

    let event_type = map
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let item = map.get("item").and_then(Value::as_object);
    let item_type = item
        .and_then(|o| o.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();

    // 1. Reasoning / thought events -> PhaseCode::Reasoning (1)
    if event_type.contains("reasoning")
        || event_type.contains("thought")
        || item_type == "reasoning"
        || item_type.contains("reasoning")
        || item_type.contains("thought")
    {
        let keys = ["delta", "text", "content", "summary", "reasoning"];
        let text = item
            .and_then(|o| extract_text_from_keys(o, &keys))
            .or_else(|| extract_text_from_keys(map, &keys))?;
        return Some((PhaseCode::Reasoning, text));
    }

    // 2. Tool / command execution events -> PhaseCode::ToolExec (2)
    if event_type.contains("command")
        || event_type.contains("tool")
        || event_type.contains("exec")
        || matches!(
            item_type.as_str(),
            "command_execution" | "mcp_tool_call" | "file_change"
        )
    {
        let text = item
            .and_then(extract_tool_event_text)
            .or_else(|| extract_tool_event_text(map))?;
        return Some((PhaseCode::ToolExec, text));
    }

    // 3. Agent output / text delta events -> PhaseCode::OutputDelta (0)
    if matches!(
        event_type.as_str(),
        "agent_message" | "message" | "item.completed" | "response.output_text.delta"
    ) || matches!(
        item_type.as_str(),
        "agent_message" | "message" | "output_text"
    ) {
        let keys = ["delta", "text", "content", "message"];
        let text = item
            .and_then(|o| extract_text_from_keys(o, &keys))
            .or_else(|| extract_text_from_keys(map, &keys))?;
        return Some((PhaseCode::OutputDelta, text));
    }

    None
}

/// Parses a Claude Code CLI (`claude -p --output-format stream-json --verbose`) JSONL line into
/// one or more typed `(PhaseCode, delta)` chunks.
#[must_use]
pub fn parse_claude_stream_json_line(line: &str) -> Vec<(PhaseCode, String)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(parsed) = serde_json::from_str::<Value>(trimmed) else {
        return vec![(PhaseCode::OutputDelta, trimmed.to_string())];
    };
    let Some(map) = parsed.as_object() else {
        return vec![(PhaseCode::OutputDelta, trimmed.to_string())];
    };

    let event_type = map
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut chunks = Vec::new();

    match event_type.as_str() {
        "assistant" => {
            if let Some(content) = map
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(Value::as_array)
            {
                for block in content {
                    let Some(obj) = block.as_object() else {
                        continue;
                    };
                    let btype = obj
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    match btype.as_str() {
                        "thinking" => {
                            if let Some(txt) =
                                extract_text_from_keys(obj, &["thinking", "text", "content"])
                            {
                                chunks.push((PhaseCode::Reasoning, txt));
                            }
                        }
                        "tool_use" => {
                            let name = obj.get("name").and_then(Value::as_str).unwrap_or("tool");
                            let input_str = obj
                                .get("input")
                                .and_then(|v| serde_json::to_string(v).ok())
                                .unwrap_or_default();
                            let detail = if input_str.is_empty() || input_str == "{}" {
                                name.to_string()
                            } else {
                                format!("{name}:{input_str}")
                            };
                            chunks.push((PhaseCode::ToolExec, detail));
                        }
                        "text" => {
                            if let Some(txt) = extract_text_from_keys(obj, &["text", "content"]) {
                                chunks.push((PhaseCode::OutputDelta, txt));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        "content_block_delta" => {
            if let Some(delta) = map.get("delta").and_then(Value::as_object) {
                let dtype = delta
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if dtype == "thinking_delta" {
                    if let Some(txt) = extract_text_from_keys(delta, &["thinking", "text"]) {
                        chunks.push((PhaseCode::Reasoning, txt));
                    }
                } else if let Some(txt) =
                    extract_text_from_keys(delta, &["text", "partial_json", "delta"])
                {
                    let phase = if dtype.contains("json") {
                        PhaseCode::ToolExec
                    } else {
                        PhaseCode::OutputDelta
                    };
                    chunks.push((phase, txt));
                }
            }
        }
        "result" => {
            if let Some(txt) = extract_text_from_keys(map, &["result", "text", "output"]) {
                chunks.push((PhaseCode::OutputDelta, txt));
            }
        }
        _ => {}
    }

    chunks
}

/// Parses a Gemini CLI (`gemini --output-format stream-json`) JSONL line into `(PhaseCode, delta)`.
#[must_use]
pub fn parse_gemini_stream_json_line(line: &str) -> Vec<(PhaseCode, String)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(parsed) = serde_json::from_str::<Value>(trimmed) else {
        return vec![(PhaseCode::OutputDelta, trimmed.to_string())];
    };
    let Some(map) = parsed.as_object() else {
        return vec![(PhaseCode::OutputDelta, trimmed.to_string())];
    };

    let event_type = map
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();

    if event_type == "thought" || event_type == "reasoning" {
        return extract_text_from_keys(map, &["content", "text", "delta"])
            .map(|t| vec![(PhaseCode::Reasoning, t)])
            .unwrap_or_default();
    }
    if event_type == "tool_use" || event_type == "tool_result" || event_type.contains("tool") {
        return extract_tool_event_text(map)
            .map(|t| vec![(PhaseCode::ToolExec, t)])
            .unwrap_or_default();
    }
    if event_type == "message" || event_type == "result" || event_type == "content" {
        let role = map
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("assistant")
            .to_ascii_lowercase();
        if role == "user" {
            return Vec::new();
        }
        return extract_text_from_keys(map, &["content", "delta", "text", "result"])
            .map(|t| vec![(PhaseCode::OutputDelta, t)])
            .unwrap_or_default();
    }
    Vec::new()
}

/// Universal fallback JSONL parser for arbitrary external CLI agents (e.g., OpenCode, custom scripts).
#[must_use]
pub fn parse_generic_jsonl_line(line: &str) -> Vec<(PhaseCode, String)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(parsed) = serde_json::from_str::<Value>(trimmed) else {
        return vec![(PhaseCode::OutputDelta, trimmed.to_string())];
    };
    let Some(map) = parsed.as_object() else {
        return vec![(PhaseCode::OutputDelta, trimmed.to_string())];
    };

    if let Some(code) = map.get("phase_code").and_then(Value::as_u64) {
        let phase = match code {
            1 => PhaseCode::Reasoning,
            2 => PhaseCode::ToolExec,
            3 => PhaseCode::Verification,
            _ => PhaseCode::OutputDelta,
        };
        if let Some(txt) = extract_text_from_keys(map, &["delta", "content", "text", "output"]) {
            return vec![(phase, txt)];
        }
    }

    // Antigravity CLI (`agy --output-format stream-json`) NDJSON event format
    if let Some(ev) = map.get("event").and_then(Value::as_str) {
        if ev == "step_update"
            && let Some(step) = map.get("step_update").and_then(Value::as_object)
        {
            let step_type = step
                .get("step_type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if step_type == "agent_response" {
                let mut out = Vec::new();
                if let Some(thought) =
                    extract_text_from_keys(step, &["thinking_delta", "thought_delta"])
                {
                    out.push((PhaseCode::Reasoning, thought));
                }
                if let Some(delta) = step.get("text_delta").and_then(Value::as_str)
                    && !delta.is_empty()
                {
                    out.push((PhaseCode::OutputDelta, delta.to_string()));
                }
                return out;
            }
            if step_type == "tool" && step.get("state").and_then(Value::as_str) == Some("ACTIVE") {
                let tool_name = step
                    .get("tool_name")
                    .and_then(Value::as_str)
                    .unwrap_or("tool");
                let mcp_tool = step
                    .get("tool_info")
                    .and_then(|ti| ti.get("parameters"))
                    .and_then(|p| p.get("ToolName"))
                    .and_then(Value::as_str);
                let label = match mcp_tool {
                    Some(mt) => format!("• {tool_name}:{mt}\n"),
                    None => format!("• {tool_name}\n"),
                };
                return vec![(PhaseCode::ToolExec, label)];
            }
            return Vec::new();
        }
        if ev == "init" || ev == "result" {
            return Vec::new();
        }
    }

    if let Some(kind) = map.get("type").and_then(Value::as_str) {
        match kind {
            "thinking" | "reasoning" => {
                if let Some(txt) = extract_text_from_keys(map, &["text", "delta", "content"]) {
                    return vec![(PhaseCode::Reasoning, txt)];
                }
                return Vec::new();
            }
            "text" => {
                if let Some(txt) = extract_text_from_keys(map, &["text", "delta", "content"]) {
                    return vec![(PhaseCode::OutputDelta, txt)];
                }
                return Vec::new();
            }
            "tool_call" | "tool_use" | "tool_result" => {
                if let Some(txt) = extract_tool_event_text(map) {
                    let prefix = if kind == "tool_result" {
                        "↳ "
                    } else {
                        "• "
                    };
                    return vec![(PhaseCode::ToolExec, format!("{prefix}{txt}\n"))];
                }
                return Vec::new();
            }
            "session" | "status" | "final" => {
                return Vec::new();
            }
            _ => {}
        }
    }

    if let Some(pair) = parse_codex_jsonl_line(trimmed) {
        return vec![pair];
    }
    let claude = parse_claude_stream_json_line(trimmed);
    if !claude.is_empty() {
        return claude;
    }
    parse_gemini_stream_json_line(trimmed)
}

/// Best-effort active model extraction from JSONL stream lines (Claude / Codex / Gemini / DeepSeek / Antigravity).
/// Extracts a concise error description from JSONL CLI error events (e.g. dsh 402 QUOTA,
/// Claude/Codex/Gemini error frames) so non-zero turns report actionable diagnostics instead of
/// empty output.
#[must_use]
pub fn extract_stream_error(line: &str) -> Option<String> {
    let parsed = serde_json::from_str::<Value>(line.trim()).ok()?;
    let err_obj = parsed
        .get("reason")
        .and_then(|r| {
            if r.get("kind").and_then(Value::as_str) == Some("error") {
                r.get("error")
            } else {
                None
            }
        })
        .or_else(|| {
            if parsed.get("type").and_then(Value::as_str) == Some("error") {
                parsed.get("error").or(Some(&parsed))
            } else {
                parsed.get("error")
            }
        })?;
    if let Some(s) = err_obj.as_str() {
        let t = s.trim();
        return if t.is_empty() {
            None
        } else {
            Some(t.chars().take(240).collect())
        };
    }
    let msg = err_obj
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let code = err_obj
        .get("code")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let status = err_obj.get("status").and_then(Value::as_u64);
    let formatted = match (code, status) {
        (Some(c), Some(st)) => format!("{c} ({st}): {msg}"),
        (Some(c), None) => format!("{c}: {msg}"),
        (None, Some(st)) => format!("HTTP {st}: {msg}"),
        (None, None) => msg.to_string(),
    };
    Some(formatted.chars().take(240).collect())
}

/// Returns `true` when a failed CLI turn output clearly indicates provider billing / quota
/// exhaustion (e.g. DeepSeek HTTP 402 `Insufficient Balance`), allowing the adapter to
/// transition the node to `Blocked (4) + ReasonCode::QuotaExhausted (201)`.
#[must_use]
pub fn is_quota_or_balance_error(output: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    lower.contains("insufficient balance")
        || lower.contains("credit balance is too low")
        || lower.contains("billing_hard_limit")
        || lower.contains("quota (402)")
        || lower.contains("quota:")
        || (lower.contains("quota") && lower.contains("402"))
}

#[must_use]
pub fn extract_stream_model(line: &str) -> Option<String> {
    let parsed = serde_json::from_str::<Value>(line.trim()).ok()?;
    let candidates = [
        parsed.get("model"),
        parsed.get("model_id"),
        parsed.get("modelVersion"),
        parsed.get("active_model"),
        parsed.get("message").and_then(|m| m.get("model")),
        parsed.get("response").and_then(|r| r.get("model")),
        parsed.get("result").and_then(|r| r.get("model")),
        parsed
            .get("result")
            .and_then(|r| r.get("thread"))
            .and_then(|t| t.get("model")),
        parsed.get("params").and_then(|p| p.get("model")),
        parsed
            .get("params")
            .and_then(|p| p.get("turn"))
            .and_then(|t| t.get("model")),
        parsed
            .get("params")
            .and_then(|p| p.get("thread"))
            .and_then(|t| t.get("model")),
        parsed.get("data").and_then(|d| d.get("model")),
        parsed.get("meta").and_then(|m| m.get("model")),
    ];
    for val in candidates.into_iter().flatten() {
        if let Some(s) = val.as_str() {
            let trimmed = s.trim();
            if !trimmed.is_empty() && trimmed.len() <= 128 && !trimmed.chars().any(char::is_control)
            {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedAttachmentTag {
    file_id: String,
    kind: String,
    mime_type: String,
    filename: String,
    download_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LocalAttachment {
    file_id: String,
    kind: String,
    mime_type: String,
    filename: String,
    local_path: String,
}

fn parse_khora_attachment_tags(content: &str) -> Vec<ParsedAttachmentTag> {
    let mut out = Vec::new();
    let mut rest = content;
    while let Some(idx) = rest.find("[khora_attachment ") {
        let after = &rest[idx + "[khora_attachment ".len()..];
        let Some(end) = after.find(']') else {
            break;
        };
        let body = &after[..end];
        rest = &after[end + 1..];

        let extract_field = |key: &str| -> Option<String> {
            let quoted_pat = format!("{key}=\"");
            if let Some(pos) = body.find(&quoted_pat) {
                let tail = &body[pos + quoted_pat.len()..];
                if let Some(qend) = tail.find('"') {
                    return Some(tail[..qend].to_string());
                }
            }
            let bare_pat = format!("{key}=");
            if let Some(pos) = body.find(&bare_pat) {
                let tail = &body[pos + bare_pat.len()..];
                let val = tail.split_whitespace().next().unwrap_or("");
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
            None
        };

        let Some(file_id) = extract_field("file_id") else {
            continue;
        };
        if !file_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            continue;
        }
        let kind = extract_field("kind").unwrap_or_else(|| "file".to_string());
        let mime_type =
            extract_field("mime").unwrap_or_else(|| "application/octet-stream".to_string());
        let filename = extract_field("name").unwrap_or_else(|| format!("{file_id}.bin"));
        let download_path = extract_field("path").unwrap_or_else(|| format!("/v1/files/{file_id}"));
        out.push(ParsedAttachmentTag {
            file_id,
            kind,
            mime_type,
            filename,
            download_path,
        });
    }
    out
}

async fn prefetch_attachments_to_local(content: &str) -> Vec<LocalAttachment> {
    let tags = parse_khora_attachment_tags(content);
    if tags.is_empty() {
        return Vec::new();
    }
    let Some(hub_http) = resolve_hub_http_base_url(None) else {
        return Vec::new();
    };
    let token = env::var("KHORA_TOKEN").unwrap_or_default();
    if token.trim().is_empty() {
        return Vec::new();
    }
    let cache_dir = env::current_dir()
        .unwrap_or_else(|_| std::env::temp_dir())
        .join(".khora")
        .join("attachments");
    if std::fs::create_dir_all(&cache_dir).is_err() {
        return Vec::new();
    }
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let mut fetched = Vec::new();
    for tag in tags {
        let safe_name: String = tag
            .filename
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '.' | '_' | '-'))
            .take(80)
            .collect();
        let file_name = if safe_name.is_empty() {
            format!("{}.bin", tag.file_id)
        } else {
            format!("{}_{}", tag.file_id, safe_name)
        };
        let dest = cache_dir.join(&file_name);
        if !dest.exists() {
            let url = format!(
                "{}{}",
                hub_http.trim_end_matches('/'),
                if tag.download_path.starts_with('/') {
                    tag.download_path.clone()
                } else {
                    format!("/{}", tag.download_path)
                }
            );
            let Ok(resp) = http
                .get(&url)
                .header("Authorization", format!("Bearer {}", token.trim()))
                .send()
                .await
            else {
                continue;
            };
            if !resp.status().is_success() {
                continue;
            }
            let Ok(bytes) = resp.bytes().await else {
                continue;
            };
            if std::fs::write(&dest, &bytes).is_err() {
                continue;
            }
        }
        fetched.push(LocalAttachment {
            file_id: tag.file_id,
            kind: tag.kind,
            mime_type: tag.mime_type,
            filename: tag.filename,
            local_path: dest.to_string_lossy().to_string(),
        });
    }
    fetched
}

fn append_local_attachments_hint(content: &mut String, locals: &[LocalAttachment]) {
    if locals.is_empty() {
        return;
    }
    content.push_str("\n\n[Local Attached Files (pre-downloaded to disk)]\n");
    for att in locals {
        content.push_str(&format!(
            "- {} ({}, {}, file_id={}): {}\n",
            att.filename, att.kind, att.mime_type, att.file_id, att.local_path
        ));
    }
}

fn resolve_hub_http_base_url(ws_url: Option<&str>) -> Option<String> {
    if let Ok(raw) = env::var("KHORA_HUB_HTTP_URL") {
        let trimmed = raw.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Ok(raw) = env::var("KHORA_MCP_URL") {
        let trimmed = raw.trim();
        if let Some(prefix) = trimmed.strip_suffix("/v1/mcp") {
            let clean = prefix.trim_end_matches('/');
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    if let Some(ws) = ws_url {
        let trimmed = ws.trim();
        let http = if let Some(rest) = trimmed.strip_prefix("wss://") {
            format!("https://{rest}")
        } else {
            let rest = trimmed.strip_prefix("ws://")?;
            format!("http://{rest}")
        };
        if let Some((base, _)) = http.split_once("/v1/ws/") {
            return Some(base.trim_end_matches('/').to_string());
        }
    }
    None
}

fn detect_initial_active_model() -> Option<String> {
    for key in [
        "KHORA_MODEL",
        "AGY_MODEL",
        "CODEX_MODEL",
        "CLAUDE_MODEL",
        "GEMINI_MODEL",
        "DSH_MODEL",
    ] {
        if let Ok(val) = env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && !trimmed.chars().any(char::is_control) {
                return Some(trimmed.chars().take(128).collect());
            }
        }
    }
    None
}

fn is_valid_model_id_token(raw: &str) -> bool {
    let s = raw.trim();
    !s.is_empty()
        && s.len() <= 128
        && !s.chars().any(|c| c.is_control() || c.is_whitespace())
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/' | b'@')
        })
        && (s.contains('-') || s.contains('.') || s.contains('/') || s.contains(':'))
}

/// Parses stdout from an optional external model-listing command (`KHORA_LIST_MODELS_CMD`)
/// supporting JSON arrays, `{ "models": [...] }` / `{ "data": [...] }`, or line-oriented
/// CLI tables (`model_id\tDisplay Name`).
#[must_use]
pub fn parse_available_models_output(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    fn push_unique_model(out: &mut Vec<String>, cand: &str) {
        let s = cand.trim();
        if !s.is_empty()
            && s.len() <= 128
            && !s.chars().any(char::is_control)
            && !out.iter().any(|x| x == s)
            && out.len() < 64
        {
            out.push(s.to_string());
        }
    }

    let mut out: Vec<String> = Vec::new();
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        let items = val
            .as_array()
            .or_else(|| val.get("models").and_then(Value::as_array))
            .or_else(|| val.get("data").and_then(Value::as_array));
        if let Some(arr) = items {
            for item in arr {
                if item.get("visibility").and_then(Value::as_str) == Some("hide") {
                    continue;
                }
                if let Some(s) = item.as_str() {
                    push_unique_model(&mut out, s);
                } else if let Some(s) = item
                    .get("slug")
                    .or_else(|| item.get("id"))
                    .or_else(|| item.get("model"))
                    .or_else(|| item.get("name"))
                    .and_then(Value::as_str)
                {
                    push_unique_model(&mut out, s);
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
    }

    for line in trimmed.lines() {
        let cleaned = line.trim();
        if cleaned.is_empty() || cleaned.starts_with('#') {
            continue;
        }
        let first = cleaned
            .split('\t')
            .next()
            .unwrap_or(cleaned)
            .split_whitespace()
            .next()
            .unwrap_or("");
        if is_valid_model_id_token(first) {
            push_unique_model(&mut out, first);
        }
    }
    out
}

/// Passively discovers the local agent's available model catalog without hardcoding vendor models:
/// 1. Explicit `KHORA_AVAILABLE_MODELS` (JSON array or comma-separated list), if configured.
/// 2. Optional `KHORA_LIST_MODELS_CMD` (generic external CLI probe, e.g. `agy models`), run once with timeout.
/// 3. Falls back to merging `detect_initial_active_model()` if present.
async fn detect_available_models(initial_active: Option<&str>) -> Vec<String> {
    let mut models: Vec<String> = Vec::new();
    if let Ok(raw) = env::var("KHORA_AVAILABLE_MODELS")
        && let Ok(parsed) = parse_csv_or_json_list(&raw)
    {
        for m in parsed {
            if !m.trim().is_empty() && !models.iter().any(|x| x == &m) && models.len() < 64 {
                models.push(m);
            }
        }
    }
    if models.is_empty()
        && let Ok(raw_cmd) = env::var("KHORA_LIST_MODELS_CMD")
    {
        let cmd_str = raw_cmd.trim();
        if !cmd_str.is_empty() {
            let parts: Vec<String> = if cmd_str.starts_with('[') {
                serde_json::from_str(cmd_str).unwrap_or_default()
            } else {
                cmd_str.split_whitespace().map(str::to_string).collect()
            };
            if let Some((prog, args)) = parts.split_first() {
                let mut cmd = Command::new(prog);
                cmd.args(args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null());
                #[cfg(windows)]
                {
                    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                    cmd.creation_flags(CREATE_NO_WINDOW);
                }
                if let Ok(Ok(output)) = timeout(Duration::from_secs(8), cmd.output()).await
                    && output.status.success()
                {
                    let stdout_text = String::from_utf8_lossy(&output.stdout);
                    for m in parse_available_models_output(&stdout_text) {
                        if !models.iter().any(|x| x == &m) && models.len() < 64 {
                            models.push(m);
                        }
                    }
                }
            }
        }
    }
    if models.is_empty() {
        let mut cache_candidates: Vec<PathBuf> = Vec::new();
        if let Ok(explicit_cache) = env::var("KHORA_MODELS_CACHE_FILE") {
            let trimmed = explicit_cache.trim();
            if !trimmed.is_empty() {
                cache_candidates.push(PathBuf::from(trimmed));
            }
        }
        let preset_is_codex = env::var("KHORA_AGENT_PRESET")
            .ok()
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("codex"));
        let codex_home_env = env::var("CODEX_HOME")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        if preset_is_codex || codex_home_env.is_some() {
            if let Some(ch) = codex_home_env {
                cache_candidates.push(PathBuf::from(ch).join("models_cache.json"));
            } else if let Some(home) = env::var("HOME")
                .ok()
                .or_else(|| env::var("USERPROFILE").ok())
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
            {
                cache_candidates.push(PathBuf::from(home).join(".codex").join("models_cache.json"));
            }
        }
        for path in cache_candidates {
            if let Ok(content) = std::fs::read_to_string(&path) {
                for m in parse_available_models_output(&content) {
                    if !models.iter().any(|x| x == &m) && models.len() < 64 {
                        models.push(m);
                    }
                }
                if !models.is_empty() {
                    break;
                }
            }
        }
    }
    if let Some(active) = initial_active.map(str::trim).filter(|s| !s.is_empty())
        && !models.iter().any(|x| x == active)
        && models.len() < 64
    {
        models.push(active.to_string());
    }
    models
}

fn spawn_report_active_model(
    hub_http_url: Option<String>,
    node_id: String,
    token: String,
    model: String,
) {
    let Some(base) = hub_http_url else {
        return;
    };
    if node_id.trim().is_empty() || token.trim().is_empty() || model.trim().is_empty() {
        return;
    }
    tokio::spawn(async move {
        let client = reqwest::Client::new();
        let url = format!("{base}/v1/nodes/{node_id}/runtime-info");
        let _ = client
            .post(&url)
            .bearer_auth(&token)
            .json(&serde_json::json!({ "active_model": model }))
            .timeout(Duration::from_secs(5))
            .send()
            .await;
    });
}

/// Abort-on-drop guard for the per-turn OS process-tree telemetry background task.
struct TurnTelemetryGuard {
    handle: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for TurnTelemetryGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

/// Builds a Hub-compatible `POST /v1/nodes/{node_id}/telemetry` payload from a live OS
/// descendant process probe (`activity`: `3` = `BuildTesting`, `1` = `ModelWaiting`).
fn build_process_telemetry_payload(
    turn_id: &str,
    descendants: usize,
    saw_children: &mut bool,
    last_command_finished_at: &mut Option<i64>,
    now_ts: i64,
) -> Value {
    let child_count = u32::try_from(descendants).unwrap_or(u32::MAX);
    let activity_code: u8 = if child_count > 0 {
        *saw_children = true;
        *last_command_finished_at = None;
        3 // ExecutionActivityKind::BuildTesting
    } else {
        if *saw_children {
            *saw_children = false;
            *last_command_finished_at = Some(now_ts);
        }
        1 // ExecutionActivityKind::ModelWaiting
    };
    let mut obj = serde_json::Map::new();
    obj.insert("turn_id".to_string(), Value::String(turn_id.to_string()));
    obj.insert("activity".to_string(), Value::from(activity_code));
    obj.insert(
        "active_child_processes".to_string(),
        Value::from(child_count),
    );
    if let Some(fin_ts) = *last_command_finished_at {
        obj.insert("last_command_finished_at".to_string(), Value::from(fin_ts));
    }
    obj.insert("reported_at".to_string(), Value::from(now_ts));
    Value::Object(obj)
}

/// Spawns a periodic 30s OS process-tree telemetry reporter for a running subprocess turn.
///
/// Feeds real `active_child_processes` and `BuildTesting` / `ModelWaiting` observations to Hub's
/// `POST /v1/nodes/{node_id}/telemetry` endpoint so Hub never flies blind on long builds or
/// silent reasoning turns. Aborted automatically when the returned guard is dropped on turn exit.
fn spawn_turn_process_telemetry_reporter(
    child_pid: Option<u32>,
    hub_http_url: Option<String>,
    node_id: String,
    token: String,
    turn_id: String,
) -> TurnTelemetryGuard {
    let (Some(pid), Some(base)) = (child_pid, hub_http_url) else {
        return TurnTelemetryGuard { handle: None };
    };
    if base.trim().is_empty()
        || node_id.trim().is_empty()
        || token.trim().is_empty()
        || turn_id.trim().is_empty()
    {
        return TurnTelemetryGuard { handle: None };
    }
    let handle = tokio::spawn(async move {
        let client = reqwest::Client::new();
        let url = format!("{base}/v1/nodes/{node_id}/telemetry");
        let mut saw_children = false;
        let mut last_command_finished_at: Option<i64> = None;
        // Wait 10s before first probe so ultra-short chat turns incur zero extra HTTP traffic,
        // then report every 30s (well inside Hub's 120s telemetry_stale_sec window).
        tokio::time::sleep(Duration::from_secs(10)).await;
        let mut ticker = tokio::time::interval(Duration::from_secs(30));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let descendants = count_descendant_processes(pid).await;
            let now_ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
            let payload = build_process_telemetry_payload(
                &turn_id,
                descendants,
                &mut saw_children,
                &mut last_command_finished_at,
                now_ts,
            );
            let _ = client
                .post(&url)
                .bearer_auth(&token)
                .json(&payload)
                .timeout(Duration::from_secs(4))
                .send()
                .await;
        }
    });
    TurnTelemetryGuard {
        handle: Some(handle),
    }
}

async fn forward_cli_approval_to_hub(
    hub_http_url: &str,
    token: &str,
    turn_id: &str,
    space_id: &str,
    tool_id: &str,
    params: &Value,
) -> &'static str {
    let host = env::var("COMPUTERNAME")
        .or_else(|_| env::var("HOSTNAME"))
        .unwrap_or_else(|_| std::env::consts::OS.to_string());
    let body = serde_json::json!({
        "tool_id": tool_id,
        "turn_id": turn_id,
        "space_id": space_id,
        "command": params.get("command").cloned().unwrap_or(Value::Null),
        "cwd": params.get("cwd").cloned().unwrap_or(Value::Null),
        "file_changes": params.get("fileChanges").or_else(|| params.get("file_changes")).cloned().unwrap_or(Value::Null),
        "reason": params.get("reason").cloned().unwrap_or(Value::Null),
        "host": host,
        "args": params,
    });
    let client = reqwest::Client::new();
    let url = format!(
        "{}/v1/approvals/request",
        hub_http_url.trim_end_matches('/')
    );
    let resp = client
        .post(&url)
        .bearer_auth(token)
        .json(&body)
        .timeout(Duration::from_secs(610))
        .send()
        .await;
    match resp {
        Ok(r) if r.status().is_success() => match r.json::<Value>().await {
            Ok(v) => match v.get("decision").and_then(Value::as_str) {
                Some("allow_space") => "acceptForSession",
                Some("allow_once") => "accept",
                _ => {
                    if v.get("behavior").and_then(Value::as_str) == Some("allow") {
                        "accept"
                    } else {
                        "decline"
                    }
                }
            },
            Err(_) => "decline",
        },
        _ => "decline",
    }
}

/// Best-effort token usage extraction from JSONL stream lines (Claude / Codex / Gemini / Antigravity / DeepSeek / Generic).
#[must_use]
pub fn extract_stream_usage(line: &str) -> Option<UsageStats> {
    extract_stream_usage_sample(line).map(|s| s.usage)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StreamUsageSample {
    usage: UsageStats,
    is_cumulative: bool,
    step_key: Option<i64>,
}

fn extract_stream_usage_sample(line: &str) -> Option<StreamUsageSample> {
    let parsed = serde_json::from_str::<Value>(line.trim()).ok()?;
    let event_kind = parsed
        .get("event")
        .or_else(|| parsed.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let step_update = parsed.get("step_update");
    let has_result_usage = parsed
        .get("result")
        .and_then(|r| r.get("usage").or_else(|| r.get("usageMetadata")))
        .is_some();
    let has_step_usage = step_update.and_then(|s| s.get("usage")).is_some();
    let usage = parsed
        .get("usage")
        .or_else(|| parsed.get("usageMetadata"))
        .or_else(|| parsed.get("token_usage"))
        .or_else(|| step_update.and_then(|s| s.get("usage")))
        .or_else(|| parsed.get("result").and_then(|r| r.get("usage")))
        .or_else(|| parsed.get("result").and_then(|r| r.get("usageMetadata")))
        .or_else(|| parsed.get("response").and_then(|r| r.get("usage")))
        .or_else(|| parsed.get("message").and_then(|m| m.get("usage")))
        .or_else(|| parsed.get("data").and_then(|d| d.get("usage")))
        .or_else(|| parsed.get("metrics").and_then(|m| m.get("usage")))
        .or_else(|| parsed.get("stats"))?;
    let raw_in_tokens = usage
        .get("input_tokens")
        .or_else(|| usage.get("inputTokens"))
        .or_else(|| usage.get("prompt_tokens"))
        .or_else(|| usage.get("promptTokenCount"))
        .or_else(|| usage.get("in_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let split_cached = usage
        .get("cache_read_input_tokens")
        .or_else(|| usage.get("cache_read_tokens"))
        .or_else(|| usage.get("cacheReadTokens"))
        .and_then(Value::as_u64);
    let inclusive_cached = usage
        .get("cached_input_tokens")
        .or_else(|| usage.get("cached_in_tokens"))
        .or_else(|| usage.get("prompt_cache_hit_tokens"))
        .or_else(|| usage.get("cachedContentTokenCount"))
        .or_else(|| {
            usage
                .get("prompt_tokens_details")
                .and_then(|d| d.get("cached_tokens"))
        })
        .and_then(Value::as_u64);
    let cached_in_tokens = split_cached.or(inclusive_cached).unwrap_or(0);
    let out_tokens = usage
        .get("output_tokens")
        .or_else(|| usage.get("outputTokens"))
        .or_else(|| usage.get("completion_tokens"))
        .or_else(|| usage.get("candidatesTokenCount"))
        .or_else(|| usage.get("out_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if raw_in_tokens == 0 && cached_in_tokens == 0 && out_tokens == 0 {
        return None;
    }
    // Normalize split-format providers (Anthropic `cache_read_input_tokens`, Antigravity `cache_read_tokens`,
    // or any wrapper emitting `cached > raw_in`) into Khora's canonical inclusive `in_tokens = uncached + cached`
    // so downstream Hub pricing & uncached token computation never mis-subtracts when `uncached >= cached`.
    let total_tokens_hint = usage
        .get("total_tokens")
        .or_else(|| usage.get("totalTokenCount"))
        .and_then(Value::as_u64);
    let input_excludes_cached = split_cached.is_some()
        || cached_in_tokens > raw_in_tokens
        || (cached_in_tokens > 0
            && total_tokens_hint == Some(raw_in_tokens.saturating_add(out_tokens)));
    let in_tokens = if input_excludes_cached {
        raw_in_tokens.saturating_add(cached_in_tokens)
    } else {
        raw_in_tokens
    };
    let step_key = step_update
        .and_then(|s| s.get("step_index"))
        .and_then(Value::as_i64)
        .or_else(|| parsed.get("step_index").and_then(Value::as_i64));
    let is_incremental_step = has_step_usage
        || matches!(
            event_kind.as_str(),
            "step_update" | "step_finish" | "message_delta" | "assistant"
        );
    let is_cumulative = !is_incremental_step
        && (has_result_usage
            || parsed.get("stats").is_some()
            || matches!(
                event_kind.as_str(),
                "result" | "turn.completed" | "turn/completed" | "response.completed" | ""
            ));
    Some(StreamUsageSample {
        usage: UsageStats {
            in_tokens,
            cached_in_tokens,
            out_tokens,
            latency_ms: 0,
        },
        is_cumulative,
        step_key,
    })
}

/// Passive, CLI-agnostic accumulator that sums per-step incremental usage events while
/// reconciling cleanly with cumulative end-of-turn summary events so crashes or cancellations
/// never drop previously completed steps.
#[derive(Debug, Default, Clone)]
pub struct StreamUsageAccumulator {
    cumulative: UsageStats,
    keyed_steps: HashMap<i64, UsageStats>,
    unkeyed_step_sum: UsageStats,
    last_emitted: UsageStats,
}

impl StreamUsageAccumulator {
    /// Ingests one JSONL stream line and returns `Some(effective_usage)` whenever cumulative
    /// usage strictly increases.
    pub fn ingest_line(&mut self, line: &str) -> Option<UsageStats> {
        let sample = extract_stream_usage_sample(line)?;
        if sample.is_cumulative {
            self.cumulative.in_tokens = self.cumulative.in_tokens.max(sample.usage.in_tokens);
            self.cumulative.cached_in_tokens = self
                .cumulative
                .cached_in_tokens
                .max(sample.usage.cached_in_tokens);
            self.cumulative.out_tokens = self.cumulative.out_tokens.max(sample.usage.out_tokens);
        } else if let Some(key) = sample.step_key {
            let entry = self.keyed_steps.entry(key).or_default();
            entry.in_tokens = entry.in_tokens.max(sample.usage.in_tokens);
            entry.cached_in_tokens = entry.cached_in_tokens.max(sample.usage.cached_in_tokens);
            entry.out_tokens = entry.out_tokens.max(sample.usage.out_tokens);
        } else {
            self.unkeyed_step_sum.in_tokens = self
                .unkeyed_step_sum
                .in_tokens
                .saturating_add(sample.usage.in_tokens);
            self.unkeyed_step_sum.cached_in_tokens = self
                .unkeyed_step_sum
                .cached_in_tokens
                .saturating_add(sample.usage.cached_in_tokens);
            self.unkeyed_step_sum.out_tokens = self
                .unkeyed_step_sum
                .out_tokens
                .saturating_add(sample.usage.out_tokens);
        }
        let eff = self.effective();
        if eff.in_tokens > self.last_emitted.in_tokens
            || eff.cached_in_tokens > self.last_emitted.cached_in_tokens
            || eff.out_tokens > self.last_emitted.out_tokens
        {
            self.last_emitted = eff.clone();
            Some(eff)
        } else {
            None
        }
    }

    #[must_use]
    pub fn effective(&self) -> UsageStats {
        let mut step_in = self.unkeyed_step_sum.in_tokens;
        let mut step_cached = self.unkeyed_step_sum.cached_in_tokens;
        let mut step_out = self.unkeyed_step_sum.out_tokens;
        for u in self.keyed_steps.values() {
            step_in = step_in.saturating_add(u.in_tokens);
            step_cached = step_cached.saturating_add(u.cached_in_tokens);
            step_out = step_out.saturating_add(u.out_tokens);
        }
        UsageStats {
            in_tokens: self.cumulative.in_tokens.max(step_in),
            cached_in_tokens: self.cumulative.cached_in_tokens.max(step_cached),
            out_tokens: self.cumulative.out_tokens.max(step_out),
            latency_ms: 0,
        }
    }
}

fn extract_tool_event_text(obj: &Map<String, Value>) -> Option<String> {
    let cmd = obj
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let agg_out = obj
        .get("aggregated_output")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let (Some(c), Some(o)) = (cmd, agg_out) {
        return Some(format!("{c}: {o}"));
    }

    let keys = [
        "delta",
        "command",
        "cmd",
        "aggregated_output",
        "output",
        "tool",
        "tool_name",
        "name",
        "path",
        "text",
        "content",
    ];
    if let Some(text) = extract_text_from_keys(obj, &keys) {
        return Some(text);
    }

    if let Some(changes) = obj.get("changes")
        && let Ok(serialized) = serde_json::to_string(changes)
        && !serialized.is_empty()
        && serialized != "[]"
    {
        return Some(serialized);
    }

    None
}

fn extract_text_from_keys(obj: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(val) = obj.get(*key)
            && let Some(text) = extract_value_text(val)
        {
            return Some(text);
        }
    }
    None
}

fn extract_value_text(val: &Value) -> Option<String> {
    match val {
        Value::String(s) => {
            if s.trim().is_empty() {
                None
            } else {
                Some(s.clone())
            }
        }
        Value::Array(items) => {
            let parts: Vec<String> = items
                .iter()
                .filter_map(|item| match item {
                    Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
                    Value::Object(map) => {
                        extract_text_from_keys(map, &["text", "delta", "content"])
                    }
                    _ => None,
                })
                .collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join("\n"))
            }
        }
        Value::Object(map) => extract_text_from_keys(map, &["text", "delta", "content"]),
        _ => None,
    }
}

/// Incremental output chunk emitted by an [`ExternalBackend`] during turn execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendChunk {
    pub phase_code: PhaseCode,
    pub delta: String,
    pub usage: Option<UsageStats>,
}

/// Final deliverable returned by an [`ExternalBackend`] upon turn completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendOutput {
    pub status_code: u16,
    pub output: String,
    pub usage: UsageStats,
}

/// Thin execution backend plugged into `khora-adapter` (no internal LLM reasoning loop).
pub trait ExternalBackend: Send + Sync {
    fn execute_turn<'a>(
        &'a self,
        dispatch: TurnDispatchPayload,
        core_payload: Option<CorePayload>,
        chunk_tx: mpsc::UnboundedSender<BackendChunk>,
    ) -> BackendFuture<'a, Result<BackendOutput, AdapterError>>;

    /// Clears any cached idle agent sessions/threads in response to `/new` (`reset_session`).
    fn reset_sessions(&self) -> BackendFuture<'_, ()> {
        Box::pin(async {})
    }
}

/// Real OS subprocess backend spawning an external CLI (e.g., `codex`, `claude`, `gemini`, `aider`).
#[derive(Debug, Clone)]
pub struct SubprocessBackend {
    pub program: String,
    pub args: Vec<String>,
    pub extra_env: Vec<(String, String)>,
    pub output_format: BackendOutputFormat,
    pub preset: Option<ExternalAgentPreset>,
    codex_pool: persistent::CodexAppServerPool,
    agy_pool: persistent::AgyAcpPool,
}

/// Translates Khora's [`SecurityPolicy`] directly into native permission/approval flags for
/// supported external CLI agents (pass-through without conflicting internal approval loops).
#[must_use]
pub fn security_passthrough_args(
    preset: ExternalAgentPreset,
    policy: &SecurityPolicy,
) -> Vec<String> {
    match preset {
        ExternalAgentPreset::Claude => match policy.tier {
            SecurityTier::RequireApproval => {
                vec!["--permission-mode".to_string(), "default".to_string()]
            }
            SecurityTier::Allowlist => {
                let mut out = vec!["--permission-mode".to_string(), "default".to_string()];
                let mut combined = policy.tool_allowlist.clone();
                for cmd in &policy.cmd_allowlist {
                    combined.push(format!("Bash({cmd}:*)"));
                }
                if !combined.is_empty() {
                    out.push("--allowedTools".to_string());
                    out.push(combined.join(","));
                }
                out
            }
            SecurityTier::FullAccess => vec![
                "--permission-mode".to_string(),
                "bypassPermissions".to_string(),
            ],
        },
        ExternalAgentPreset::Codex => match policy.tier {
            SecurityTier::RequireApproval => vec!["-a".to_string(), "on-request".to_string()],
            SecurityTier::Allowlist => vec!["--full-auto".to_string()],
            SecurityTier::FullAccess => {
                vec!["--dangerously-bypass-approvals-and-sandbox".to_string()]
            }
        },
        ExternalAgentPreset::Gemini => match policy.tier {
            SecurityTier::RequireApproval => {
                vec!["--approval-mode".to_string(), "default".to_string()]
            }
            SecurityTier::Allowlist => {
                vec!["--approval-mode".to_string(), "auto_edit".to_string()]
            }
            SecurityTier::FullAccess => vec!["--yolo".to_string()],
        },
        ExternalAgentPreset::Aider => match policy.tier {
            SecurityTier::RequireApproval => Vec::new(),
            SecurityTier::Allowlist | SecurityTier::FullAccess => {
                vec!["--yes-always".to_string()]
            }
        },
        ExternalAgentPreset::Antigravity => match policy.tier {
            SecurityTier::RequireApproval | SecurityTier::Allowlist => Vec::new(),
            SecurityTier::FullAccess => {
                vec!["--dangerously-skip-permissions".to_string()]
            }
        },
    }
}

const MAX_CLI_EXTRA_ARGS: usize = 16;
const MAX_CLI_EXTRA_ARG_CHARS: usize = 256;

/// Normalizes an optional model `service_tier` (e.g. `"fast"`, `"flex"`, `"priority"`).
/// Treats empty / `"default"` / `"auto"` as unset (`None`).
#[must_use]
pub fn normalize_service_tier(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim().to_ascii_lowercase();
    if trimmed.is_empty()
        || matches!(trimmed.as_str(), "default" | "auto")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return None;
    }
    Some(trimmed.chars().take(32).collect())
}

/// Resolves the effective `service_tier` from [`RuntimeControl`], checking the structured
/// `service_tier` field first and falling back to `-c service_tier=...` in `cli_extra_args`.
#[must_use]
pub fn extract_effective_service_tier(rc: Option<&RuntimeControl>) -> Option<String> {
    let rc = rc?;
    if let Some(tier) = normalize_service_tier(rc.service_tier.as_deref()) {
        return Some(tier);
    }
    let mut iter = rc.cli_extra_args.iter();
    while let Some(arg) = iter.next() {
        let trimmed = arg.trim();
        let kv = if matches!(trimmed, "-c" | "--config") {
            iter.next().map(|s| s.trim())
        } else {
            trimmed.strip_prefix("--config=").map(str::trim)
        };
        if let Some(pair) = kv
            && let Some((k, v)) = pair.split_once('=')
            && k.trim().eq_ignore_ascii_case("service_tier")
        {
            let unquoted = v.trim().trim_matches('"').trim_matches('\'');
            if let Some(tier) = normalize_service_tier(Some(unquoted)) {
                return Some(tier);
            }
        }
    }
    None
}

/// Filters `cli_extra_args` down to flags accepted by `codex app-server`
/// (`-c`/`--config <k=v>`, `--enable <f>`, `--disable <f>`, `--strict-config`).
#[must_use]
pub fn codex_app_server_passthrough_args(rc: Option<&RuntimeControl>) -> Vec<String> {
    let Some(rc) = rc else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut iter = rc.cli_extra_args.iter();
    while let Some(raw) = iter.next() {
        let arg = raw.trim();
        if arg.is_empty() || arg.chars().any(char::is_control) {
            continue;
        }
        if matches!(arg, "-c" | "--config" | "--enable" | "--disable") {
            if let Some(val_raw) = iter.next() {
                let val = val_raw.trim();
                if !val.is_empty() && !val.chars().any(char::is_control) {
                    out.push(arg.to_string());
                    out.push(val.chars().take(MAX_CLI_EXTRA_ARG_CHARS).collect());
                }
            }
        } else if arg == "--strict-config"
            || arg.starts_with("--config=")
            || arg.starts_with("--enable=")
            || arg.starts_with("--disable=")
        {
            out.push(arg.chars().take(MAX_CLI_EXTRA_ARG_CHARS).collect());
        }
        if out.len() >= MAX_CLI_EXTRA_ARGS {
            break;
        }
    }
    out
}

/// Translates Khora's [`RuntimeControl`] directly into native CLI flags for supported
/// external autonomous agent presets (`Codex`, `Claude`, `Gemini`, `Aider`).
#[must_use]
pub fn runtime_control_passthrough_args(
    preset: ExternalAgentPreset,
    rc: &RuntimeControl,
) -> Vec<String> {
    let mut out = Vec::new();
    match preset {
        ExternalAgentPreset::Codex => {
            let effort_val = match rc.reasoning_effort {
                ReasoningEffort::Low => Some("low"),
                ReasoningEffort::Medium => Some("medium"),
                ReasoningEffort::High => Some("high"),
                ReasoningEffort::Max => Some("xhigh"),
                ReasoningEffort::Auto | ReasoningEffort::Off => None,
            };
            if let Some(val) = effort_val {
                out.push("-c".to_string());
                out.push(format!("model_reasoning_effort=\"{val}\""));
            }
            if let Some(tier) = normalize_service_tier(rc.service_tier.as_deref()) {
                out.push("-c".to_string());
                out.push(format!("service_tier=\"{tier}\""));
            }
        }
        ExternalAgentPreset::Claude => {
            let effort_val = match rc.reasoning_effort {
                ReasoningEffort::Low => Some("low"),
                ReasoningEffort::Medium => Some("medium"),
                ReasoningEffort::High => Some("high"),
                ReasoningEffort::Max => Some("max"),
                ReasoningEffort::Auto | ReasoningEffort::Off => None,
            };
            if let Some(val) = effort_val {
                out.push("--effort".to_string());
                out.push(val.to_string());
            }
        }
        ExternalAgentPreset::Gemini
        | ExternalAgentPreset::Aider
        | ExternalAgentPreset::Antigravity => {}
    }

    if let Some(model) = rc
        .model_override
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty() && !m.chars().any(char::is_control))
    {
        out.push("--model".to_string());
        out.push(model.to_string());
    }

    out
}

impl SubprocessBackend {
    #[must_use]
    pub fn new(program: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            program: program.into(),
            args,
            extra_env: Vec::new(),
            output_format: BackendOutputFormat::Raw,
            preset: None,
            codex_pool: persistent::CodexAppServerPool::new(),
            agy_pool: persistent::AgyAcpPool::new(),
        }
    }

    /// Constructs a [`SubprocessBackend`] from a built-in [`ExternalAgentPreset`]
    /// (`Codex`, `Claude`, `Gemini`, or `Aider`).
    #[must_use]
    pub fn from_preset(preset: ExternalAgentPreset) -> Self {
        let mut backend = Self::new(preset.default_program(), preset.default_args())
            .with_output_format(preset.default_format());
        backend.preset = Some(preset);
        backend
    }

    /// Sets the stdout parsing format (`Raw`, `CodexJsonl`, `ClaudeStreamJson`, `GeminiStreamJson`, `GenericJsonl`).
    #[must_use]
    pub fn with_output_format(mut self, output_format: BackendOutputFormat) -> Self {
        self.output_format = output_format;
        self
    }

    /// Loads `KHORA_AGENT_PRESET` (optional: `codex` | `claude` | `gemini` | `aider`),
    /// `KHORA_BACKEND_CMD`, optional `KHORA_BACKEND_ARGS`, and optional `KHORA_BACKEND_FORMAT`
    /// from environment variables.
    pub fn from_env() -> Result<Self, AdapterError> {
        let preset = match env::var("KHORA_AGENT_PRESET") {
            Ok(raw) if !raw.trim().is_empty() => Some(ExternalAgentPreset::parse(&raw)?),
            _ => None,
        };
        let program = match env::var("KHORA_BACKEND_CMD") {
            Ok(raw) if !raw.trim().is_empty() => raw,
            _ => preset
                .map(|p| p.default_program().to_string())
                .ok_or(AdapterError::Config("KHORA_BACKEND_CMD"))?,
        };
        let args = match env::var("KHORA_BACKEND_ARGS") {
            Ok(raw) if !raw.trim().is_empty() => parse_backend_args(&raw)?,
            _ => preset.map_or_else(Vec::new, |p| p.default_args()),
        };
        let output_format = match env::var("KHORA_BACKEND_FORMAT") {
            Ok(raw) if !raw.trim().is_empty() => parse_backend_format(Some(&raw))?,
            _ => preset.map_or(BackendOutputFormat::Raw, |p| p.default_format()),
        };
        let mut backend = Self::new(program, args).with_output_format(output_format);
        backend.preset = preset;
        Ok(backend)
    }

    /// Builds the final CLI argument list for a turn, merging base args with preset-native
    /// security pass-through flags, runtime control flags, and sanitized `cli_extra_args`.
    #[must_use]
    pub fn effective_args(
        &self,
        policy: Option<&SecurityPolicy>,
        runtime_control: Option<&RuntimeControl>,
    ) -> Vec<String> {
        let mut out = self.args.clone();
        if let (Some(preset), Some(pol)) = (self.preset, policy) {
            for flag in security_passthrough_args(preset, pol) {
                if !out.contains(&flag) {
                    out.push(flag);
                }
            }
        }
        if let Some(rc) = runtime_control {
            if let Some(preset) = self.preset {
                out.extend(runtime_control_passthrough_args(preset, rc));
            }
            let extra = rc
                .cli_extra_args
                .iter()
                .map(|arg| arg.trim())
                .filter(|arg| !arg.is_empty() && !arg.chars().any(char::is_control))
                .map(|arg| {
                    arg.chars()
                        .take(MAX_CLI_EXTRA_ARG_CHARS)
                        .collect::<String>()
                })
                .take(MAX_CLI_EXTRA_ARGS);
            out.extend(extra);
        }
        out
    }
}

/// Parses `KHORA_BACKEND_ARGS` as either a JSON string array (`["a","b"]`) or whitespace tokens.
pub fn parse_backend_args(raw: &str) -> Result<Vec<String>, AdapterError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if trimmed.starts_with('[') {
        serde_json::from_str::<Vec<String>>(trimmed)
            .map_err(|err| AdapterError::Serialization(err.to_string()))
    } else {
        Ok(trimmed.split_whitespace().map(str::to_string).collect())
    }
}

#[derive(Debug, Serialize)]
struct WorldInterfaceHint {
    #[serde(skip_serializing_if = "Option::is_none")]
    mcp_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cli_helper: Option<String>,
    tools: &'static [&'static str],
    usage_example: &'static str,
}

/// Cross-platform OS process-tree guard: ensures that aborting an active turn future
/// terminates not only the direct CLI child (`codex`, `node`, `claude`) but also any spawned
/// grandchildren (`zsh`, `powershell`, `cargo`, `rustc`, `go test`) so cancelled turns never
/// linger in the background modifying workspaces or burning resources.
struct ProcessTreeGuard {
    pid: Option<u32>,
}

impl ProcessTreeGuard {
    fn new(pid: Option<u32>) -> Self {
        Self { pid }
    }

    fn disarm(&mut self) {
        self.pid = None;
    }
}

impl Drop for ProcessTreeGuard {
    fn drop(&mut self) {
        let Some(pid) = self.pid.take() else {
            return;
        };
        terminate_process_tree(pid);
    }
}

#[cfg(unix)]
fn terminate_process_tree(pid: u32) {
    // Kill the entire process group created via `process_group(0)`, plus direct pid fallback.
    let pgid = format!("-{pid}");
    let _ = std::process::Command::new("kill")
        .args(["-9", &pgid])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(windows)]
fn terminate_process_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = std::process::Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Counts all descendant processes (children, grandchildren, ...) of `root_pid`
/// from a flat list of `(pid, ppid)` pairs, safely guarding against cycles.
fn count_descendants_from_pid_ppid_pairs(root_pid: u32, pairs: &[(u32, u32)]) -> usize {
    let mut children_by_ppid: HashMap<u32, Vec<u32>> = HashMap::new();
    for &(pid, ppid) in pairs {
        if pid != 0 && pid != ppid {
            children_by_ppid.entry(ppid).or_default().push(pid);
        }
    }
    let mut visited: HashSet<u32> = HashSet::new();
    visited.insert(root_pid);
    let mut queue: VecDeque<u32> = VecDeque::new();
    queue.push_back(root_pid);
    let mut count = 0usize;
    while let Some(cur) = queue.pop_front() {
        if let Some(children) = children_by_ppid.get(&cur) {
            for &child_pid in children {
                if visited.insert(child_pid) {
                    count = count.saturating_add(1);
                    queue.push_back(child_pid);
                }
            }
        }
    }
    count
}

#[cfg(target_os = "linux")]
async fn count_descendant_processes(root_pid: u32) -> usize {
    tokio::task::spawn_blocking(move || {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return 0;
        };
        let mut pairs: Vec<(u32, u32)> = Vec::new();
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let Ok(pid) = name.parse::<u32>() else {
                continue;
            };
            let stat_path = entry.path().join("stat");
            let Ok(stat) = std::fs::read_to_string(stat_path) else {
                continue;
            };
            let Some(rparen) = stat.rfind(')') else {
                continue;
            };
            let after = stat.get(rparen.saturating_add(1)..).unwrap_or("");
            let mut fields = after.split_whitespace();
            let _state = fields.next();
            if let Some(ppid_str) = fields.next()
                && let Ok(ppid) = ppid_str.parse::<u32>()
            {
                pairs.push((pid, ppid));
            }
        }
        count_descendants_from_pid_ppid_pairs(root_pid, &pairs)
    })
    .await
    .unwrap_or(0)
}

#[cfg(all(unix, not(target_os = "linux")))]
async fn count_descendant_processes(root_pid: u32) -> usize {
    let output = match timeout(
        Duration::from_secs(5),
        Command::new("ps")
            .args(["-axo", "pid=,ppid="])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output(),
    )
    .await
    {
        Ok(Ok(out)) if out.status.success() => out,
        _ => return 0,
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut pairs = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if let (Some(p), Some(pp)) = (parts.next(), parts.next())
            && let (Ok(pid), Ok(ppid)) = (p.parse::<u32>(), pp.parse::<u32>())
        {
            pairs.push((pid, ppid));
        }
    }
    count_descendants_from_pid_ppid_pairs(root_pid, &pairs)
}

#[cfg(windows)]
async fn count_descendant_processes(root_pid: u32) -> usize {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new("powershell");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "Get-CimInstance Win32_Process | ForEach-Object { \"$($_.ProcessId) $($_.ParentProcessId)\" }",
    ])
    .creation_flags(CREATE_NO_WINDOW)
    .stdin(Stdio::null())
    .stderr(Stdio::null());
    let output = match timeout(Duration::from_secs(5), cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => out,
        _ => return 0,
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut pairs = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if let (Some(p), Some(pp)) = (parts.next(), parts.next())
            && let (Ok(pid), Ok(ppid)) = (p.parse::<u32>(), pp.parse::<u32>())
        {
            pairs.push((pid, ppid));
        }
    }
    count_descendants_from_pid_ppid_pairs(root_pid, &pairs)
}

#[cfg(not(any(unix, windows)))]
fn terminate_process_tree(_pid: u32) {}

#[derive(Debug, Serialize)]
struct SubprocessStdinEnvelope<'a> {
    dispatch: &'a TurnDispatchPayload,
    #[serde(skip_serializing_if = "Option::is_none")]
    core_payload: Option<&'a CorePayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    world_interface: Option<WorldInterfaceHint>,
}

/// Renders a clean, prefix-cache-friendly prompt for Codex CLI (`codex exec` and
/// Structured Codex prompt split into high-priority developer instructions
/// (`developer_instructions` / `developerInstructions`) and per-turn user input.
struct CodexTurnPrompt {
    developer_instructions: Option<String>,
    disable_default_personality: bool,
    user_prompt: String,
}

/// Maximum byte length of `developer_instructions` passed via `-c` on `codex exec`
/// before safely falling back to inline stdin (avoids OS argv length limits).
const MAX_CODEX_EXEC_DEV_INSTRUCTIONS_BYTES: usize = 16_384;

fn codex_cli_extra_args_sets_key(rc: Option<&RuntimeControl>, key: &str) -> bool {
    let Some(rc) = rc else {
        return false;
    };
    let matches_key = |assignment: &str| {
        assignment
            .split_once('=')
            .is_some_and(|(lhs, _)| lhs.trim() == key)
    };
    let mut iter = rc.cli_extra_args.iter();
    while let Some(raw) = iter.next() {
        let arg = raw.trim();
        if matches!(arg, "-c" | "--config") {
            if let Some(val) = iter.next()
                && matches_key(val.trim())
            {
                return true;
            }
        } else if let Some(rest) = arg.strip_prefix("--config=") {
            if matches_key(rest.trim()) {
                return true;
            }
        } else if let Some(rest) = arg.strip_prefix("-c")
            && !rest.is_empty()
            && matches_key(rest.trim())
        {
            return true;
        }
    }
    false
}

/// Builds `-c` config overrides for `codex exec` to inject `Persona` + `Style & Tools`
/// at native Developer instruction priority and disable Codex's canned `pragmatic`
/// personality when an agent persona is active.
///
/// Returns `(extra_cli_args, dev_instructions_injected_via_flag)`.
fn build_codex_exec_developer_args(
    codex_prompt: &CodexTurnPrompt,
    rc: Option<&RuntimeControl>,
) -> (Vec<String>, bool) {
    let mut args = Vec::new();
    let mut dev_injected = false;

    if codex_prompt.disable_default_personality && !codex_cli_extra_args_sets_key(rc, "personality")
    {
        args.push("-c".to_string());
        args.push("personality=\"none\"".to_string());
    }

    if let Some(ref dev) = codex_prompt.developer_instructions
        && dev.len() <= MAX_CODEX_EXEC_DEV_INSTRUCTIONS_BYTES
        && !codex_cli_extra_args_sets_key(rc, "developer_instructions")
        && let Ok(encoded) = serde_json::to_string(dev)
    {
        args.push("-c".to_string());
        args.push(format!("developer_instructions={encoded}"));
        dev_injected = true;
    }

    (args, dev_injected)
}

/// Builds structured developer instructions and per-turn user input for Codex
/// (`codex exec` and `codex app-server`), lifting `Persona` and Khora studio MCP
/// guidance to native Developer priority so Codex's built-in engineering system
/// prompt does not suppress the agent's authentic voice or private reflections.
///
/// Memory curation turns remain ultra-minimal with no persona/developer wrapper.
fn build_codex_turn_parts(
    dispatch: &TurnDispatchPayload,
    core_payload: Option<&CorePayload>,
    node_id: &str,
    cwd: &str,
) -> CodexTurnPrompt {
    let stage_hint = dispatch
        .stage_hint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if stage_hint == Some("memory_consolidation_curator") {
        return CodexTurnPrompt {
            developer_instructions: None,
            disable_default_personality: false,
            user_prompt: dispatch.input.content.clone(),
        };
    }

    let persona_guide_enabled = env::var("KHORA_PERSONA_GUIDE")
        .ok()
        .map(|v| {
            let low = v.trim().to_ascii_lowercase();
            !matches!(low.as_str(), "0" | "false" | "off" | "no")
        })
        .unwrap_or(true);

    let mut dev_parts: Vec<String> = Vec::new();
    let effective_node = if node_id.trim().is_empty() {
        "n_codex"
    } else {
        node_id.trim()
    };
    dev_parts.push(format!("[Khora World] node={effective_node} cwd={cwd}"));

    let essence = core_payload
        .map(|cp| cp.essence.trim())
        .filter(|s| !s.is_empty());
    if let Some(essence_text) = essence {
        dev_parts.push(format!("Persona:\n{essence_text}"));
    }

    if persona_guide_enabled {
        dev_parts.push(
            "Style & Tools: Always inhabit your Persona inside Khora studio (chat, colleague messages, human replies, and private reflections), while keeping code, git commits, and external Issue/PR comments strictly professional. Native MCP server \"khora-world\" tools are connected: after completing a substantive task, review, verification, or meaningful chat turn, naturally record 1 short genuine private reflection via khora_inner_thought (skip trivial acks and never copy dry ticket logs); use khora_world_interact (e.g. coffee_machine brew/refill) or khora_express_action when recharging energy or sharing studio life, khora_speak to coordinate with colleagues, khora_mem_search / khora_skill_search on demand, khora_subtask_yield to park external async waits, and khora_notify_human when human action is required.".to_string(),
        );
    }

    let mut user_parts: Vec<String> = Vec::new();
    user_parts.push(format!(
        "[Turn Context] space={} from={}",
        dispatch.space_id, dispatch.input.from_id
    ));
    if let Some(hint) = stage_hint {
        user_parts.push(format!("Stage Hint: {hint}"));
    }

    let effort_is_light = dispatch.runtime_control.as_ref().is_some_and(|rc| {
        matches!(
            rc.reasoning_effort,
            ReasoningEffort::Off | ReasoningEffort::Low
        )
    });
    let is_fast_reflex = effort_is_light
        || stage_hint.is_some_and(|h| {
            h.contains("reflex_fast_mode")
                || h.contains("fast_chat_mode")
                || h.contains("reflex_light_mode")
        });
    if is_fast_reflex {
        user_parts.push(
            "[Fast Live Mode]: Reply naturally, concisely, and in character right away (1-4 sentences). Do NOT run heavy repo/audit tools unless explicitly requested.".to_string(),
        );
    }

    if !dispatch.recalled_cards.is_empty() {
        let mut lines = Vec::new();
        for card in dispatch.recalled_cards.iter().take(6) {
            let s = card.summary.trim();
            if !s.is_empty() {
                lines.push(format!("- {s}"));
            }
        }
        if !lines.is_empty() {
            user_parts.push(format!(
                "Recalled Memory (compact index; call khora_mem_search / khora_skill_search if deeper detail is needed):\n{}",
                lines.join("\n")
            ));
        }
    }

    if !dispatch.relation_hints.is_empty() {
        let mut lines = Vec::new();
        for rel in dispatch.relation_hints.iter().take(6) {
            let note = rel.trim();
            if !note.is_empty() {
                lines.push(format!("- {note}"));
            }
        }
        if !lines.is_empty() {
            user_parts.push(format!("Colleague Impressions:\n{}", lines.join("\n")));
        }
    }

    if !dispatch.recent_history.is_empty() {
        let mut lines = Vec::new();
        let skip_n = dispatch.recent_history.len().saturating_sub(6);
        for item in dispatch.recent_history.iter().skip(skip_n) {
            let excerpt: String = item.content.trim().chars().take(240).collect();
            if !excerpt.is_empty() {
                lines.push(format!("- {}: {excerpt}", item.from_id));
            }
        }
        if !lines.is_empty() {
            user_parts.push(format!("Recent Context:\n{}", lines.join("\n")));
        }
    }

    if !dispatch.ephemeral_hints.is_empty() {
        let joined: Vec<&str> = dispatch
            .ephemeral_hints
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !joined.is_empty() {
            user_parts.push(format!("Ephemeral Hints: {}", joined.join(" | ")));
        }
    }

    user_parts.push(format!("Message / Task:\n{}", dispatch.input.content));

    CodexTurnPrompt {
        developer_instructions: if dev_parts.is_empty() {
            None
        } else {
            Some(dev_parts.join("\n\n"))
        },
        disable_default_personality: persona_guide_enabled && essence.is_some(),
        user_prompt: user_parts.join("\n\n"),
    }
}

/// Flattens [`build_codex_turn_parts`] into a single prompt string for fallback paths
/// where `developer_instructions` cannot be passed via CLI flag or JSON-RPC.
fn build_codex_turn_prompt(
    dispatch: &TurnDispatchPayload,
    core_payload: Option<&CorePayload>,
    node_id: &str,
    cwd: &str,
) -> String {
    let parts = build_codex_turn_parts(dispatch, core_payload, node_id, cwd);
    match parts.developer_instructions {
        Some(dev) if !dev.is_empty() => format!("{dev}\n\n{}", parts.user_prompt),
        _ => parts.user_prompt,
    }
}

impl ExternalBackend for SubprocessBackend {
    fn reset_sessions(&self) -> BackendFuture<'_, ()> {
        Box::pin(async move {
            self.codex_pool.reset_sessions().await;
            self.agy_pool.reset_sessions().await;
        })
    }

    fn execute_turn<'a>(
        &'a self,
        dispatch: TurnDispatchPayload,
        core_payload: Option<CorePayload>,
        chunk_tx: mpsc::UnboundedSender<BackendChunk>,
    ) -> BackendFuture<'a, Result<BackendOutput, AdapterError>> {
        Box::pin(async move {
            let start = Instant::now();
            let mut dispatch = dispatch;
            let local_attachments = prefetch_attachments_to_local(&dispatch.input.content).await;
            append_local_attachments_hint(&mut dispatch.input.content, &local_attachments);

            let codex_mode = env::var("KHORA_CODEX_MODE").unwrap_or_default();
            if self.preset == Some(ExternalAgentPreset::Codex)
                && !codex_mode.eq_ignore_ascii_case("exec")
                && persistent::persistent_daemon_enabled()
            {
                return self
                    .codex_pool
                    .execute_turn(persistent::PersistentTurnContext {
                        program: &self.program,
                        extra_env: &self.extra_env,
                        dispatch,
                        core_payload,
                        local_attachments,
                        chunk_tx,
                        start,
                    })
                    .await;
            }
            let agy_mode = env::var("KHORA_AGY_MODE").unwrap_or_default();
            if self.preset == Some(ExternalAgentPreset::Antigravity)
                && !agy_mode.eq_ignore_ascii_case("oneshot")
                && persistent::persistent_daemon_enabled()
            {
                return self
                    .agy_pool
                    .execute_turn(persistent::PersistentTurnContext {
                        program: &self.program,
                        extra_env: &self.extra_env,
                        dispatch,
                        core_payload,
                        local_attachments,
                        chunk_tx,
                        start,
                    })
                    .await;
            }
            let use_codex_app_server = self.preset == Some(ExternalAgentPreset::Codex)
                && !codex_mode.eq_ignore_ascii_case("exec")
                && (codex_mode.eq_ignore_ascii_case("app_server")
                    || dispatch
                        .security_policy
                        .as_ref()
                        .is_none_or(|p| p.tier != SecurityTier::FullAccess))
                && resolve_hub_http_base_url(None).is_some()
                && env::var("KHORA_TOKEN").is_ok_and(|t| !t.trim().is_empty());
            if use_codex_app_server {
                return self
                    .execute_codex_app_server_turn(
                        dispatch,
                        core_payload,
                        local_attachments,
                        chunk_tx,
                        start,
                    )
                    .await;
            }
            let mut effective_args = self.effective_args(
                dispatch.security_policy.as_ref(),
                dispatch.runtime_control.as_ref(),
            );
            let mut codex_exec_stdin_override: Option<String> = None;
            if self.preset == Some(ExternalAgentPreset::Codex) {
                let node_id = env::var("KHORA_NODE_ID").unwrap_or_default();
                let cwd = env::current_dir()
                    .ok()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|| ".".to_string());
                let codex_parts =
                    build_codex_turn_parts(&dispatch, core_payload.as_ref(), &node_id, &cwd);
                let (dev_args, dev_injected) = build_codex_exec_developer_args(
                    &codex_parts,
                    dispatch.runtime_control.as_ref(),
                );
                effective_args.extend(dev_args);
                codex_exec_stdin_override = Some(if dev_injected {
                    codex_parts.user_prompt
                } else {
                    match codex_parts.developer_instructions {
                        Some(dev) if !dev.is_empty() => {
                            format!("{dev}\n\n{}", codex_parts.user_prompt)
                        }
                        _ => codex_parts.user_prompt,
                    }
                });
                for att in &local_attachments {
                    if att.kind == "image" || att.kind == "sticker" {
                        effective_args.push("--image".to_string());
                        effective_args.push(att.local_path.clone());
                    }
                }
            }
            let mut cmd = Command::new(&self.program);
            cmd.args(&effective_args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .env("KHORA_TURN_ID", &dispatch.turn_id)
                .env("KHORA_EVENT_ID", &dispatch.event_id)
                .env("KHORA_SPACE_ID", &dispatch.space_id)
                .env("KHORA_FROM_ID", &dispatch.input.from_id)
                .env("KHORA_META_VERSION", dispatch.meta_version.to_string())
                .env(
                    "KHORA_TURN_TOKEN_BUDGET",
                    dispatch.turn_token_budget.to_string(),
                );
            if let Some(pol) = dispatch.security_policy.as_ref() {
                cmd.env(
                    "KHORA_EFFECTIVE_SECURITY_TIER",
                    (pol.tier as u8).to_string(),
                );
                if !pol.tool_allowlist.is_empty() {
                    cmd.env(
                        "KHORA_EFFECTIVE_TOOL_ALLOWLIST",
                        pol.tool_allowlist.join(","),
                    );
                }
                if !pol.cmd_allowlist.is_empty() {
                    cmd.env("KHORA_EFFECTIVE_CMD_ALLOWLIST", pol.cmd_allowlist.join(","));
                }
            }
            if let Some(rc) = dispatch.runtime_control.as_ref() {
                cmd.env(
                    "KHORA_REASONING_EFFORT",
                    (rc.reasoning_effort as u8).to_string(),
                );
                let effective_budget = if rc.reasoning_effort == ReasoningEffort::Off {
                    0
                } else if rc.thinking_budget_tokens > 0 {
                    rc.thinking_budget_tokens
                } else {
                    rc.reasoning_effort.default_thinking_budget_tokens()
                };
                if effective_budget > 0 {
                    cmd.env("KHORA_THINKING_BUDGET_TOKENS", effective_budget.to_string());
                    if self.preset == Some(ExternalAgentPreset::Claude) {
                        cmd.env("MAX_THINKING_TOKENS", effective_budget.to_string());
                    }
                }
                if let Some(model) = rc
                    .model_override
                    .as_deref()
                    .map(str::trim)
                    .filter(|m| !m.is_empty() && !m.chars().any(char::is_control))
                {
                    cmd.env("KHORA_MODEL_OVERRIDE", model);
                }
                if let Some(tier) = extract_effective_service_tier(Some(rc)) {
                    cmd.env("KHORA_SERVICE_TIER", tier);
                }
            }
            for (k, v) in &self.extra_env {
                cmd.env(k, v);
            }
            #[cfg(unix)]
            {
                cmd.process_group(0);
            }

            let mut child = cmd.spawn()?;
            let mut tree_guard = ProcessTreeGuard::new(child.id());

            // Drain stderr concurrently while keeping a bounded tail for non-zero exit diagnostics,
            // so verbose CLI output can never fill the 4 KB Windows pipe buffer and deadlock stdout.
            let stderr_drain = child.stderr.take().map(|stderr| {
                tokio::spawn(async move {
                    let mut lines = BufReader::new(stderr).lines();
                    let mut tail: VecDeque<String> = VecDeque::with_capacity(8);
                    while let Ok(Some(raw)) = lines.next_line().await {
                        let cleaned = raw.trim();
                        if cleaned.is_empty() {
                            continue;
                        }
                        if tail.len() >= 8 {
                            tail.pop_front();
                        }
                        tail.push_back(cleaned.chars().take(240).collect());
                    }
                    tail.into_iter().collect::<Vec<String>>()
                })
            });

            if let Some(mut stdin) = child.stdin.take() {
                let mcp_url = env::var("KHORA_MCP_URL")
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let cli_helper = env::var("KHORA_WORLD_TOOL_CMD")
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let world_interface = if mcp_url.is_some() || cli_helper.is_some() {
                    Some(WorldInterfaceHint {
                        mcp_url,
                        cli_helper,
                        tools: &[
                            "khora_world_observe",
                            "khora_express_action",
                            "khora_evolve_self",
                            "khora_speak",
                            "khora_handoff",
                            "khora_subtask_yield",
                            "khora_inner_thought",
                            "khora_step_aside",
                            "khora_move_space",
                            "khora_convene_meeting",
                            "khora_dismiss_meeting",
                            "khora_mem_search",
                            "khora_mem_write",
                            "khora_update_relation",
                        ],
                        usage_example: "<cli_helper> <tool_name> '<json_args>'",
                    })
                } else {
                    None
                };
                let payload: Vec<u8> = if self.preset == Some(ExternalAgentPreset::Codex) {
                    if let Some(prompt_text) = codex_exec_stdin_override {
                        prompt_text.into_bytes()
                    } else {
                        let node_id = env::var("KHORA_NODE_ID").unwrap_or_default();
                        let cwd = env::current_dir()
                            .ok()
                            .map(|p| p.to_string_lossy().to_string())
                            .unwrap_or_else(|| ".".to_string());
                        build_codex_turn_prompt(&dispatch, core_payload.as_ref(), &node_id, &cwd)
                            .into_bytes()
                    }
                } else {
                    serde_json::to_vec(&SubprocessStdinEnvelope {
                        dispatch: &dispatch,
                        core_payload: core_payload.as_ref(),
                        world_interface,
                    })
                    .map_err(|err| AdapterError::Serialization(err.to_string()))?
                };
                if let Err(err) = stdin.write_all(&payload).await
                    && err.kind() != ErrorKind::BrokenPipe
                {
                    return Err(AdapterError::Io(err));
                }
                if let Err(err) = stdin.write_all(b"\n").await
                    && err.kind() != ErrorKind::BrokenPipe
                {
                    return Err(AdapterError::Io(err));
                }
                if let Err(err) = stdin.flush().await
                    && err.kind() != ErrorKind::BrokenPipe
                {
                    return Err(AdapterError::Io(err));
                }
                drop(stdin);
            }

            let mut output_lines = Vec::new();
            let mut stream_errors: Vec<String> = Vec::new();
            let mut usage_acc = StreamUsageAccumulator::default();
            let mut reported_model: Option<String> = None;
            let mut stream_idle_timed_out_sec: Option<u64> = None;
            let mut timed_out_with_active_children = false;
            let idle_timeout_sec: u64 = env::var("KHORA_STREAM_IDLE_TIMEOUT_SEC")
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
                .unwrap_or(600);
            let build_max_silent_sec: u64 = env::var("KHORA_BUILD_MAX_SILENT_SEC")
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
                .unwrap_or(3600)
                .max(idle_timeout_sec);
            let child_pid = child.id();
            let _telemetry_guard = spawn_turn_process_telemetry_reporter(
                child_pid,
                resolve_hub_http_base_url(None),
                env::var("KHORA_NODE_ID").unwrap_or_default(),
                env::var("KHORA_TOKEN").unwrap_or_default(),
                dispatch.turn_id.clone(),
            );
            if let Some(stdout) = child.stdout.take() {
                let mut lines = BufReader::new(stdout).lines();
                let probe_step_sec = idle_timeout_sec.clamp(1, 60);
                'stdout_loop: loop {
                    let next_res = if idle_timeout_sec > 0 {
                        let mut no_child_silent_sec: u64 = 0;
                        let mut total_silent_sec: u64 = 0;
                        loop {
                            match tokio::time::timeout(
                                Duration::from_secs(probe_step_sec),
                                lines.next_line(),
                            )
                            .await
                            {
                                Ok(r) => break r?,
                                Err(_) => {
                                    total_silent_sec =
                                        total_silent_sec.saturating_add(probe_step_sec);
                                    let descendants = match child_pid {
                                        Some(pid) => count_descendant_processes(pid).await,
                                        None => 0,
                                    };
                                    if descendants > 0 && total_silent_sec < build_max_silent_sec {
                                        // Child build/test subprocesses (cargo/rustc/go/npm/etc.)
                                        // are actively running: keep the turn alive and refresh
                                        // Hub activity without spamming output text.
                                        no_child_silent_sec = 0;
                                        let _ = chunk_tx.send(BackendChunk {
                                            phase_code: PhaseCode::ToolExec,
                                            delta: String::new(),
                                            usage: None,
                                        });
                                        continue;
                                    }
                                    no_child_silent_sec =
                                        no_child_silent_sec.saturating_add(probe_step_sec);
                                    if total_silent_sec >= build_max_silent_sec
                                        || no_child_silent_sec >= idle_timeout_sec
                                    {
                                        stream_idle_timed_out_sec = Some(total_silent_sec);
                                        timed_out_with_active_children = descendants > 0;
                                        if let Some(pid) = child_pid {
                                            terminate_process_tree(pid);
                                        }
                                        let _ = child.start_kill();
                                        break 'stdout_loop;
                                    }
                                }
                            }
                        }
                    } else {
                        lines.next_line().await?
                    };
                    let Some(raw_line) = next_res else {
                        break;
                    };
                    let line = raw_line.trim_end_matches('\r').to_string();
                    let mut pending_usage_update: Option<UsageStats> = None;
                    if self.output_format != BackendOutputFormat::Raw {
                        if let Some(err_msg) = extract_stream_error(&line)
                            && stream_errors.len() < 4
                        {
                            stream_errors.push(err_msg);
                        }
                        if let Some(mut u) = usage_acc.ingest_line(&line) {
                            u.latency_ms =
                                u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
                            pending_usage_update = Some(u);
                        }
                        if reported_model.is_none()
                            && let Some(m) = extract_stream_model(&line)
                        {
                            reported_model = Some(m.clone());
                            if let (Some(base), Ok(nid), Ok(tok)) = (
                                resolve_hub_http_base_url(None),
                                env::var("KHORA_NODE_ID"),
                                env::var("KHORA_TOKEN"),
                            ) {
                                spawn_report_active_model(Some(base), nid, tok, m);
                            }
                        }
                    }
                    let parsed_chunks: Vec<(PhaseCode, String)> = match self.output_format {
                        BackendOutputFormat::Raw => vec![(PhaseCode::OutputDelta, line)],
                        BackendOutputFormat::CodexJsonl => {
                            parse_codex_jsonl_line(&line).into_iter().collect()
                        }
                        BackendOutputFormat::ClaudeStreamJson => {
                            parse_claude_stream_json_line(&line)
                        }
                        BackendOutputFormat::GeminiStreamJson => {
                            parse_gemini_stream_json_line(&line)
                        }
                        BackendOutputFormat::GenericJsonl => parse_generic_jsonl_line(&line),
                    };
                    if parsed_chunks.is_empty() {
                        if let Some(u) = pending_usage_update.take() {
                            let _ = chunk_tx.send(BackendChunk {
                                phase_code: PhaseCode::Reasoning,
                                delta: String::new(),
                                usage: Some(u),
                            });
                        }
                    } else {
                        for (phase_code, delta) in parsed_chunks {
                            let _ = chunk_tx.send(BackendChunk {
                                phase_code,
                                delta: delta.clone(),
                                usage: pending_usage_update.take(),
                            });
                            if phase_code == PhaseCode::OutputDelta {
                                output_lines.push(delta);
                            }
                        }
                    }
                }
            }

            let exit_status = child.wait().await?;
            tree_guard.disarm();
            let stderr_tail: Vec<String> = match stderr_drain {
                Some(handle) => handle.await.unwrap_or_default(),
                None => Vec::new(),
            };
            let latency_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
            let status_code = if stream_idle_timed_out_sec.is_some() {
                124
            } else if exit_status.success() {
                0
            } else {
                let raw_code = exit_status.code().unwrap_or(1).max(1);
                u16::try_from(raw_code).unwrap_or(1)
            };

            let mut output = if self.output_format == BackendOutputFormat::Raw {
                output_lines.join("\n")
            } else {
                output_lines.concat()
            };
            if let Some(timeout_s) = stream_idle_timed_out_sec {
                let note = if timed_out_with_active_children {
                    format!(
                        "[stream_idle_timeout] Subprocess exceeded silent build ceiling ({timeout_s}s) while child processes remained active; terminated cleanly for recovery."
                    )
                } else {
                    format!(
                        "[stream_idle_timeout] Subprocess produced no output for {timeout_s}s with no active child processes (possible network hang); terminated cleanly for recovery."
                    )
                };
                if output.trim().is_empty() {
                    output = note.clone();
                } else {
                    output.push_str("\n\n");
                    output.push_str(&note);
                }
                let _ = chunk_tx.send(BackendChunk {
                    phase_code: PhaseCode::OutputDelta,
                    delta: note,
                    usage: None,
                });
            }
            if status_code != 0 && output.trim().is_empty() {
                let detail = if !stream_errors.is_empty() {
                    stream_errors.join(" | ")
                } else if !stderr_tail.is_empty() {
                    stderr_tail
                        .iter()
                        .rev()
                        .take(3)
                        .cloned()
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect::<Vec<_>>()
                        .join(" | ")
                } else {
                    String::new()
                };
                if !detail.is_empty() {
                    output = format!("[CLI error exit={status_code}] {detail}");
                    let _ = chunk_tx.send(BackendChunk {
                        phase_code: PhaseCode::OutputDelta,
                        delta: output.clone(),
                        usage: None,
                    });
                }
            }
            let mut reported_usage = usage_acc.effective();
            reported_usage.latency_ms = latency_ms;
            Ok(BackendOutput {
                status_code,
                output,
                usage: reported_usage,
            })
        })
    }
}

impl SubprocessBackend {
    async fn execute_codex_app_server_turn(
        &self,
        dispatch: TurnDispatchPayload,
        core_payload: Option<CorePayload>,
        local_attachments: Vec<LocalAttachment>,
        chunk_tx: mpsc::UnboundedSender<BackendChunk>,
        start: Instant,
    ) -> Result<BackendOutput, AdapterError> {
        let hub_http = resolve_hub_http_base_url(None).unwrap_or_default();
        let node_token = env::var("KHORA_TOKEN").unwrap_or_default();
        let node_id = env::var("KHORA_NODE_ID").unwrap_or_default();
        let cwd = env::current_dir()
            .ok()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| ".".to_string());

        let service_tier_override =
            extract_effective_service_tier(dispatch.runtime_control.as_ref());
        let app_server_extra_args =
            codex_app_server_passthrough_args(dispatch.runtime_control.as_ref());

        let mut cmd = Command::new(&self.program);
        cmd.arg("app-server")
            .args(&app_server_extra_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env("KHORA_TURN_ID", &dispatch.turn_id)
            .env("KHORA_SPACE_ID", &dispatch.space_id);
        if let Some(ref tier) = service_tier_override {
            cmd.env("KHORA_SERVICE_TIER", tier);
        }
        for (k, v) in &self.extra_env {
            cmd.env(k, v);
        }
        #[cfg(unix)]
        {
            cmd.process_group(0);
        }

        let mut child = cmd.spawn()?;
        let mut tree_guard = ProcessTreeGuard::new(child.id());
        let _telemetry_guard = spawn_turn_process_telemetry_reporter(
            child.id(),
            if hub_http.is_empty() {
                None
            } else {
                Some(hub_http.clone())
            },
            node_id.clone(),
            node_token.clone(),
            dispatch.turn_id.clone(),
        );
        let stderr_drain = child.stderr.take().map(|mut stderr| {
            tokio::spawn(async move {
                let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
            })
        });
        let mut stdin = child
            .stdin
            .take()
            .ok_or(AdapterError::Protocol(ErrCode::InternalError))?;
        let stdout = child
            .stdout
            .take()
            .ok_or(AdapterError::Protocol(ErrCode::InternalError))?;

        async fn write_rpc(s: &mut tokio::process::ChildStdin, val: &Value) -> std::io::Result<()> {
            let line = format!("{val}\n");
            s.write_all(line.as_bytes()).await?;
            s.flush().await
        }

        // 1. JSON-RPC handshake: initialize -> notifications/initialized
        write_rpc(
            &mut stdin,
            &serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "clientInfo": { "name": "khora-adapter", "version": "0.1.0" },
                    "capabilities": {}
                }
            }),
        )
        .await?;

        let codex_prompt =
            build_codex_turn_parts(&dispatch, core_payload.as_ref(), &node_id, &cwd);
        let override_personality_none = codex_prompt.disable_default_personality
            && !codex_cli_extra_args_sets_key(dispatch.runtime_control.as_ref(), "personality");
        let app_server_dev_instructions = if codex_cli_extra_args_sets_key(
            dispatch.runtime_control.as_ref(),
            "developer_instructions",
        ) {
            None
        } else {
            codex_prompt.developer_instructions.clone()
        };
        let prompt_text = codex_prompt.user_prompt;

        let model_override = dispatch
            .runtime_control
            .as_ref()
            .and_then(|rc| rc.model_override.clone())
            .filter(|m| !m.trim().is_empty());
        let effort_override =
            dispatch
                .runtime_control
                .as_ref()
                .and_then(|rc| match rc.reasoning_effort {
                    ReasoningEffort::Low => Some("low"),
                    ReasoningEffort::Medium => Some("medium"),
                    ReasoningEffort::High => Some("high"),
                    ReasoningEffort::Max => Some("xhigh"),
                    ReasoningEffort::Auto | ReasoningEffort::Off => None,
                });

        let mut lines = BufReader::new(stdout).lines();
        let mut output_buf = String::new();
        let mut usage_acc = StreamUsageAccumulator::default();
        let mut reported_model: Option<String> = None;
        let mut initialized = false;
        let mut thread_started = false;
        let mut turn_completed = false;
        let mut status_code: u16 = 0;

        while let Some(raw_line) = lines.next_line().await? {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some(mut u) = usage_acc.ingest_line(line) {
                u.latency_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
                let _ = chunk_tx.send(BackendChunk {
                    phase_code: PhaseCode::Reasoning,
                    delta: String::new(),
                    usage: Some(u),
                });
            }
            if reported_model.is_none()
                && let Some(m) = extract_stream_model(line)
            {
                reported_model = Some(m.clone());
                spawn_report_active_model(
                    Some(hub_http.clone()),
                    node_id.clone(),
                    node_token.clone(),
                    m,
                );
            }

            let Ok(msg) = serde_json::from_str::<Value>(line) else {
                continue;
            };

            // Response to our initialize (id=1) -> send notifications/initialized + thread/start (id=2)
            if !initialized && msg.get("id").and_then(Value::as_i64) == Some(1) {
                initialized = true;
                write_rpc(
                    &mut stdin,
                    &serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
                )
                .await?;
                let mut thread_params = serde_json::json!({
                    "cwd": cwd,
                    "approvalPolicy": "on-request",
                    "sandbox": "workspace-write",
                });
                if let Some(ref m) = model_override
                    && let Some(obj) = thread_params.as_object_mut()
                {
                    obj.insert("model".to_string(), Value::String(m.clone()));
                }
                if let Some(ref tier) = service_tier_override
                    && let Some(obj) = thread_params.as_object_mut()
                {
                    obj.insert("serviceTier".to_string(), Value::String(tier.clone()));
                }
                if let Some(ref dev) = app_server_dev_instructions
                    && let Some(obj) = thread_params.as_object_mut()
                {
                    obj.insert("developerInstructions".to_string(), Value::String(dev.clone()));
                }
                if override_personality_none
                    && let Some(obj) = thread_params.as_object_mut()
                {
                    obj.insert("personality".to_string(), Value::String("none".to_string()));
                }
                write_rpc(
                    &mut stdin,
                    &serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "thread/start",
                        "params": thread_params,
                    }),
                )
                .await?;
                continue;
            }

            // Response to thread/start (id=2) -> send turn/start (id=3)
            if !thread_started && msg.get("id").and_then(Value::as_i64) == Some(2) {
                thread_started = true;
                let thread_id = msg
                    .get("result")
                    .and_then(|r| {
                        r.get("thread")
                            .and_then(|t| t.get("id"))
                            .or_else(|| r.get("threadId"))
                    })
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if thread_id.is_empty() {
                    status_code = 1;
                    break;
                }
                let mut turn_inputs: Vec<Value> = vec![serde_json::json!({
                    "type": "text",
                    "text": prompt_text,
                })];
                for att in &local_attachments {
                    if att.kind == "image" || att.kind == "sticker" {
                        turn_inputs.push(serde_json::json!({
                            "type": "localImage",
                            "path": att.local_path,
                        }));
                    }
                }
                let mut turn_params = serde_json::json!({
                    "threadId": thread_id,
                    "input": turn_inputs,
                });
                if let Some(eff) = effort_override
                    && let Some(obj) = turn_params.as_object_mut()
                {
                    obj.insert("effort".to_string(), Value::String(eff.to_string()));
                }
                if let Some(ref tier) = service_tier_override
                    && let Some(obj) = turn_params.as_object_mut()
                {
                    obj.insert("serviceTier".to_string(), Value::String(tier.clone()));
                }
                write_rpc(
                    &mut stdin,
                    &serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 3,
                        "method": "turn/start",
                        "params": turn_params
                    }),
                )
                .await?;
                continue;
            }

            // Server-initiated approval request -> forward to Khora Security Approval Room & DingTalk!
            if let Some(method) = msg.get("method").and_then(Value::as_str) {
                if let Some(req_id) = msg.get("id")
                    && matches!(
                        method,
                        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval"
                    )
                {
                    let tool_id = if method == "item/fileChange/requestApproval" {
                        "cli.file_change"
                    } else {
                        "cli.command_exec"
                    };
                    let params = msg
                        .get("params")
                        .cloned()
                        .unwrap_or_else(|| serde_json::json!({}));
                    let _ = chunk_tx.send(BackendChunk {
                        phase_code: PhaseCode::ToolExec,
                        delta: format!("[approval_pending] {tool_id}: {params}"),
                        usage: None,
                    });
                    let decision = forward_cli_approval_to_hub(
                        &hub_http,
                        &node_token,
                        &dispatch.turn_id,
                        &dispatch.space_id,
                        tool_id,
                        &params,
                    )
                    .await;
                    write_rpc(
                        &mut stdin,
                        &serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": { "decision": decision }
                        }),
                    )
                    .await?;
                    continue;
                }

                // Streaming notifications
                let params = msg.get("params");
                match method {
                    "item/agentMessage/delta" => {
                        if let Some(delta) = params
                            .and_then(|p| p.get("delta").or_else(|| p.get("text")))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            output_buf.push_str(delta);
                            let _ = chunk_tx.send(BackendChunk {
                                phase_code: PhaseCode::OutputDelta,
                                delta: delta.to_string(),
                                usage: None,
                            });
                        }
                    }
                    "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                        if let Some(delta) = params
                            .and_then(|p| p.get("delta").or_else(|| p.get("text")))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            let _ = chunk_tx.send(BackendChunk {
                                phase_code: PhaseCode::Reasoning,
                                delta: delta.to_string(),
                                usage: None,
                            });
                        }
                    }
                    "item/commandExecution/outputDelta" => {
                        if let Some(delta) = params
                            .and_then(|p| p.get("delta").or_else(|| p.get("output")))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            let _ = chunk_tx.send(BackendChunk {
                                phase_code: PhaseCode::ToolExec,
                                delta: delta.to_string(),
                                usage: None,
                            });
                        }
                    }
                    "turn/completed" => {
                        turn_completed = true;
                        let st = params
                            .and_then(|p| {
                                p.get("turn")
                                    .and_then(|t| t.get("status"))
                                    .or_else(|| p.get("status"))
                            })
                            .and_then(Value::as_str)
                            .unwrap_or("completed");
                        if st.eq_ignore_ascii_case("failed") {
                            status_code = 1;
                        }
                        break;
                    }
                    _ => {}
                }
            }
        }

        drop(stdin);
        let _ = child.kill().await;
        let _ = child.wait().await;
        tree_guard.disarm();
        if let Some(handle) = stderr_drain {
            let _ = handle.await;
        }
        if !turn_completed && output_buf.is_empty() && status_code == 0 {
            status_code = 1;
        }
        let mut reported_usage = usage_acc.effective();
        reported_usage.latency_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(BackendOutput {
            status_code,
            output: output_buf,
            usage: reported_usage,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TurnLane {
    Interactive,
    BackgroundWorker,
}

fn classify_turn_lane(dispatch: &TurnDispatchPayload) -> TurnLane {
    let trimmed = dispatch.input.content.trim();
    if trimmed.starts_with('{')
        && let Ok(v) = serde_json::from_str::<Value>(trimmed)
        && matches!(
            v.get("kind").and_then(Value::as_str),
            Some("goal_subtask" | "goal_subtask_verify")
        )
    {
        return TurnLane::BackgroundWorker;
    }
    TurnLane::Interactive
}

fn extract_worker_summary_label(dispatch: &TurnDispatchPayload) -> String {
    let trimmed = dispatch.input.content.trim();
    if trimmed.starts_with('{')
        && let Ok(v) = serde_json::from_str::<Value>(trimmed)
        && let Some(st) = v
            .get("subtask_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return st.chars().take(48).collect();
    }
    dispatch.turn_id.clone()
}

fn max_background_workers() -> usize {
    env::var("KHORA_MAX_BG_WORKERS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(2)
        .clamp(1, 8)
}

fn format_active_bg_workers_hint(active_turns: &HashMap<String, ActiveTurnMeta>) -> Option<String> {
    let mut entries: Vec<(&str, &str, u64)> = active_turns
        .values()
        .filter(|m| m.lane == TurnLane::BackgroundWorker)
        .map(|m| {
            (
                m.turn_id.as_str(),
                m.summary_label.as_str(),
                m.started_at.elapsed().as_secs(),
            )
        })
        .collect();
    if entries.is_empty() {
        return None;
    }
    entries.sort_by(|a, b| a.0.cmp(b.0));
    let list: Vec<String> = entries
        .into_iter()
        .map(|(tid, label, secs)| {
            if label == tid {
                format!("{tid}({secs}s)")
            } else {
                format!("{label}[{tid}, {secs}s]")
            }
        })
        .collect();
    Some(format!(
        "bg_workers_active: {} (running concurrently in isolated worker lane; interactive replies will not interrupt them)",
        list.join(", ")
    ))
}

struct ActiveTurnMeta {
    turn_id: String,
    space_id: String,
    lane: TurnLane,
    started_at: Instant,
    summary_label: String,
    handle: tokio::task::JoinHandle<()>,
}

enum AdapterSessionEnd {
    Shutdown,
    Disconnected,
    UpgradedExit,
}

/// Runs the live `khora-adapter` WebSocket bridge until `shutdown` resolves or the hub closes.
pub async fn run_adapter<B, S>(
    config: AdapterConfig,
    backend: Arc<B>,
    shutdown: S,
) -> Result<CachedNodeMeta, AdapterError>
where
    B: ExternalBackend + 'static,
    S: Future<Output = ()> + Send,
{
    run_adapter_with_reconnect(
        config,
        backend,
        ReconnectPolicy {
            enabled: false,
            ..ReconnectPolicy::default()
        },
        shutdown,
    )
    .await
}

/// Runs the live `khora-adapter` WebSocket bridge with exponential-backoff auto-reconnect,
/// preserving `cached_meta_version` & `core_payload` across transient disconnects and stopping
/// immediately on fatal auth/permission/offboard errors or graceful shutdown.
pub async fn run_adapter_with_reconnect<B, S>(
    config: AdapterConfig,
    backend: Arc<B>,
    policy: ReconnectPolicy,
    shutdown: S,
) -> Result<CachedNodeMeta, AdapterError>
where
    B: ExternalBackend + 'static,
    S: Future<Output = ()> + Send,
{
    let initial_delay_ms = policy.initial_delay_ms.max(1);
    let max_delay_ms = policy.max_delay_ms.max(initial_delay_ms);
    let mut current_delay_ms = initial_delay_ms;
    let mut consecutive_retries: u32 = 0;

    let mut work = Work {
        ledger: khora_client::recovery::Ledger::open(&config.node_id)
            .map_err(|_| AdapterError::Config("node_recovery_lock"))?,
        ..Work::default()
    };
    let mut cached_meta = CachedNodeMeta::default();
    tokio::pin!(shutdown);

    loop {
        let mut handshake_succeeded = false;
        let session_res = run_adapter_session(
            &config,
            Arc::clone(&backend),
            &mut cached_meta,
            &mut work,
            &mut handshake_succeeded,
            shutdown.as_mut(),
        )
        .await;

        if handshake_succeeded {
            current_delay_ms = initial_delay_ms;
            consecutive_retries = 0;
        }

        match session_res {
            Ok(AdapterSessionEnd::Shutdown | AdapterSessionEnd::UpgradedExit) => {
                return Ok(cached_meta);
            }
            Ok(AdapterSessionEnd::Disconnected) => {
                if !policy.enabled {
                    return Ok(cached_meta);
                }
                if policy
                    .max_attempts
                    .is_some_and(|max| consecutive_retries >= max)
                {
                    return Ok(cached_meta);
                }
                consecutive_retries = consecutive_retries.saturating_add(1);
                tokio::select! {
                    biased;
                    _ = shutdown.as_mut() => return Ok(cached_meta),
                    _ = tokio::time::sleep(Duration::from_millis(current_delay_ms)) => {}
                }
                current_delay_ms = current_delay_ms.saturating_mul(2).min(max_delay_ms);
            }
            Err(err) => {
                if !policy.enabled || !is_retryable_adapter_error(&err) {
                    return Err(err);
                }
                if policy
                    .max_attempts
                    .is_some_and(|max| consecutive_retries >= max)
                {
                    return Err(err);
                }
                consecutive_retries = consecutive_retries.saturating_add(1);
                tokio::select! {
                    biased;
                    _ = shutdown.as_mut() => return Ok(cached_meta),
                    _ = tokio::time::sleep(Duration::from_millis(current_delay_ms)) => {}
                }
                current_delay_ms = current_delay_ms.saturating_mul(2).min(max_delay_ms);
            }
        }
    }
}

struct Work {
    ledger: khora_client::recovery::Ledger,
    active_turns: HashMap<String, ActiveTurnMeta>,
    chunk_tx: mpsc::UnboundedSender<(String, BackendChunk)>,
    chunk_rx: mpsc::UnboundedReceiver<(String, BackendChunk)>,
    done_tx: mpsc::UnboundedSender<(String, Result<BackendOutput, AdapterError>)>,
    done_rx: mpsc::UnboundedReceiver<(String, Result<BackendOutput, AdapterError>)>,
    pending_dispatches: VecDeque<TurnDispatchPayload>,
    pending_upgrade: Option<upgrade::UpgradePlan>,
    probation_done: bool,
}

impl Default for Work {
    fn default() -> Self {
        let (chunk_tx, chunk_rx) = mpsc::unbounded_channel();
        let (done_tx, done_rx) = mpsc::unbounded_channel();
        Self {
            ledger: khora_client::recovery::Ledger::default(),
            active_turns: HashMap::new(),
            chunk_tx,
            chunk_rx,
            done_tx,
            done_rx,
            pending_dispatches: VecDeque::new(),
            pending_upgrade: None,
            probation_done: false,
        }
    }
}

async fn run_adapter_session<B, S>(
    config: &AdapterConfig,
    backend: Arc<B>,
    cached_meta: &mut CachedNodeMeta,
    work: &mut Work,
    handshake_succeeded: &mut bool,
    mut shutdown: Pin<&mut S>,
) -> Result<AdapterSessionEnd, AdapterError>
where
    B: ExternalBackend + 'static,
    S: Future<Output = ()> + Send,
{
    let Work {
        ledger,
        active_turns,
        chunk_tx,
        chunk_rx,
        done_tx,
        done_rx,
        pending_dispatches,
        pending_upgrade,
        probation_done,
    } = work;
    let max_bg_workers = max_background_workers();
    let mut req = config
        .hub_ws_url
        .as_str()
        .into_client_request()
        .map_err(|err| AdapterError::WebSocket(err.to_string()))?;
    let auth_header = HeaderValue::from_str(&format!("Bearer {}", config.token))
        .map_err(|_| AdapterError::Config("KHORA_TOKEN"))?;
    req.headers_mut().insert("authorization", auth_header);

    let (ws_stream, relay) = tokio::select! {
        biased;
        _ = shutdown.as_mut() => return Ok(AdapterSessionEnd::Shutdown),
        res = khora_client::recovery::connect(req) => res.map_err(map_ws_connect_error)?,
    };
    let (mut ws_tx, mut ws_rx) = ws_stream.split();

    let mut seq: u64 = 0;

    // 1. Send op=101 NodeRegister with NodeKind::ExternalAdapter, preserving cached_meta_version.
    let reg_seq = send_frame(
        &mut ws_tx,
        &mut seq,
        OpCode::NodeRegister,
        None,
        &khora_client::recovery::Registration {
            in_flight_turn_ids: active_turns
                .keys()
                .map(String::as_str)
                .chain(pending_dispatches.iter().map(|t| t.turn_id.as_str()))
                .collect(),
            base: RegisterPayload {
                node_id: config.node_id.clone(),
                node_kind: NodeKind::ExternalAdapter,
                cached_meta_version: cached_meta.meta_version,
                local_tools: config.local_tools.clone(),
                quota_ratio: config.quota_ratio,
                load_ratio: config.load_ratio,
                security_policy: config.security_policy.clone(),
            },
        },
    )
    .await?;

    // 2. Await op=102 NodeWelcome and cache/preserve meta_version, core_payload & security_policy.
    let welcome = tokio::select! {
        biased;
        _ = shutdown.as_mut() => return Ok(AdapterSessionEnd::Shutdown),
        res = tokio::time::timeout(
            khora_client::recovery::IO_LIMIT,
            await_welcome(&mut ws_tx, &mut ws_rx, reg_seq),
        ) => res.map_err(|_| AdapterError::Closed)??,
    };
    if welcome.base.node_id != config.node_id {
        return Err(AdapterError::Protocol(ErrCode::PermissionDenied));
    }
    // Never cancel a running worker from this advisory list. Only discard work not yet started.
    pending_dispatches.retain(|d| !welcome.stale_turn_ids.contains(&d.turn_id));
    let welcome = welcome.base;

    let mut current_state = welcome.lifecycle_state;
    cached_meta.meta_version = welcome.meta_version;
    cached_meta.feature_flags = welcome.feature_flags;
    if let Some(core_payload) = welcome.core_payload {
        cached_meta.core_payload = Some(core_payload);
    }
    if let Some(sec_policy) = welcome.security_policy {
        cached_meta.security_policy = Some(sec_policy);
    }
    if let Some(runtime_control) = welcome.runtime_control {
        cached_meta.runtime_control = Some(runtime_control);
    }
    cached_meta.tool_stubs = welcome.tool_stubs;
    cached_meta.heartbeat_interval_sec = welcome.heartbeat_interval_sec;

    let hub_http_base = resolve_hub_http_base_url(Some(&config.hub_ws_url))
        .unwrap_or_else(|| derive_hub_http_url(&config.hub_ws_url));
    let client = khora_client::recovery::http_builder(relay.as_deref())
        .map_err(|_| AdapterError::Config("KHORA_HUB_PROXY"))?
        .timeout(Duration::from_secs(4))
        .build()
        .map_err(|_| AdapterError::Config("http_client"))?;
    let mut deferred = VecDeque::new();
    let marker =
        env::var_os(upgrade::HEALTH_MARKER_ENV).filter(|v| !v.is_empty() && !*probation_done);
    let mut bootstrap = upgrade::RuntimeInfoBootstrap::default();
    let initial_active_model = detect_initial_active_model();
    let initial_available_models = detect_available_models(initial_active_model.as_deref()).await;
    for round in 0..if marker.is_some() { 2 } else { 1 } {
        if round > 0 {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let report = upgrade::report_runtime_bootstrap(
            &client,
            marker.is_some(),
            &hub_http_base,
            &config.node_id,
            &config.token,
            initial_active_model.clone(),
            initial_available_models.clone(),
        )
        .await;
        if marker.is_some() {
            bootstrap = report.ok_or(AdapterError::Closed)?;
            let sent = send_frame(
                &mut ws_tx,
                &mut seq,
                OpCode::NodeHeartbeat,
                None,
                &HeartbeatPayload {
                    node_id: config.node_id.clone(),
                    lifecycle_state: current_state,
                    quota_ratio: config.quota_ratio,
                    load_ratio: config.load_ratio,
                },
            )
            .await?;
            wait_for_health_ack(&mut ws_rx, &mut deferred, sent, &config.node_id).await?;
            if !upgrade::mcp_probe(&client, &hub_http_base, &config.token).await {
                return Err(AdapterError::Closed);
            }
        } else {
            bootstrap = report.unwrap_or_default();
        }
    }
    if let Some(path) = marker {
        upgrade::confirm_post_upgrade_health(std::path::Path::new(&path))
            .await
            .map_err(|_| AdapterError::Config("handover_accept"))?;
        *probation_done = true;
    }
    *handshake_succeeded = true;
    let mut ws_rx = futures_util::stream::iter(deferred).chain(ws_rx);
    let mut current_policy = bootstrap.adapter_policy.clone().unwrap_or(AdapterPolicy {
        upgrade_policy: UpgradePolicy::IdleAuto,
        allow_source_build_fallback: Some(true),
        ..AdapterPolicy::default()
    });
    if pending_upgrade.is_none() {
        *pending_upgrade = if bootstrap.upgrade_available
            && current_policy.upgrade_policy == UpgradePolicy::IdleAuto
        {
            bootstrap.latest_release.as_ref().map(|h| {
                upgrade::UpgradePlan::from_release_hint(
                    h,
                    current_policy.allow_source_build_fallback.unwrap_or(true),
                )
            })
        } else {
            None
        };
    }
    let effective_sync = LocalSyncConfig::apply_cloud_policy(
        config.local_sync.as_ref(),
        &current_policy,
        &config.hub_ws_url,
        &config.node_id,
    );
    let mut sync_bridge = effective_sync.clone().map(LocalWorkspaceBridge::new);
    if let Some(ref bridge) = sync_bridge {
        let _ = bridge.sync_once(&config.node_id, &config.token).await;
    }
    let mut periodic_sync_ticker: Option<Interval> = build_sync_ticker(
        sync_bridge.is_some(),
        effective_sync.as_ref().map_or(0, |s| s.sync_interval_sec),
    );

    let hb_secs = config
        .heartbeat_interval_override_sec
        .unwrap_or(cached_meta.heartbeat_interval_sec)
        .max(1);
    let mut heartbeat_ticker: Interval =
        tokio::time::interval(Duration::from_secs(u64::from(hb_secs)));
    heartbeat_ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    heartbeat_ticker.reset();

    let mut link = khora_client::recovery::Link::default();
    for done in ledger.pending.values() {
        let id = send_frame(&mut ws_tx, &mut seq, OpCode::TurnDone, None, done).await?;
        link.receipts.insert(id, done.turn_id.clone());
    }
    if !active_turns.is_empty() {
        current_state = LifecycleState::Busy;
    }

    let mut preparing: Option<BackendFuture<'_, Result<upgrade::PreparedHandover, String>>> = None;
    let mut staged = None;
    loop {
        // Dual-lane non-blocking scheduler:
        // - Interactive lane (max 1 concurrent): human chat, peer Q&A, status checks, memory ops.
        //   Never blocked by long-running local builds/tests in background worker lanes.
        // - BackgroundWorker lane (max `KHORA_MAX_BG_WORKERS`, default 2): goal subtasks & reviews.
        loop {
            let active_interactive = active_turns
                .values()
                .filter(|m| m.lane == TurnLane::Interactive)
                .count();
            let active_bg = active_turns
                .values()
                .filter(|m| m.lane == TurnLane::BackgroundWorker)
                .count();
            let next_idx = if active_interactive == 0 {
                pending_dispatches
                    .iter()
                    .position(|d| classify_turn_lane(d) == TurnLane::Interactive)
            } else {
                None
            }
            .or_else(|| {
                if active_bg < max_bg_workers {
                    pending_dispatches
                        .iter()
                        .position(|d| classify_turn_lane(d) == TurnLane::BackgroundWorker)
                } else {
                    None
                }
            });
            let Some(idx) = next_idx else {
                break;
            };
            let Some(mut next_dispatch) = pending_dispatches.get(idx).cloned() else {
                break;
            };
            let lane = classify_turn_lane(&next_dispatch);
            if next_dispatch.security_policy.is_none() {
                next_dispatch.security_policy = cached_meta.security_policy.clone();
            }
            if lane == TurnLane::Interactive
                && next_dispatch.stage_hint.as_deref() != Some("memory_consolidation_curator")
                && let Some(bg_hint) = format_active_bg_workers_hint(active_turns)
            {
                next_dispatch.stage_hint = match next_dispatch.stage_hint.take() {
                    Some(existing) if !existing.trim().is_empty() => {
                        Some(format!("{existing} | {bg_hint}"))
                    }
                    _ => Some(bg_hint),
                };
            }
            let started = start_turn(
                &mut ws_tx,
                &mut seq,
                &config.node_id,
                &mut current_state,
                cached_meta,
                Arc::clone(&backend),
                next_dispatch,
                lane,
                chunk_tx.clone(),
                done_tx.clone(),
            )
            .await?;
            active_turns.insert(started.turn_id.clone(), started);
            let _ = pending_dispatches.remove(idx);
        }
        let idle = active_turns.is_empty()
            && current_state == LifecycleState::Idle
            && ledger.pending.is_empty()
            && pending_dispatches.is_empty();
        if idle
            && preparing.is_none()
            && staged.is_none()
            && let Some(plan) = pending_upgrade.clone()
            && (plan.force || plan.target_version.as_deref() != Some(upgrade::adapter_version()))
        {
            let base = &hub_http_base;
            let http = &client;
            let relay = relay.as_deref();
            preparing = Some(Box::pin(async move {
                upgrade::prepare_upgrade(base, &config.node_id, &config.token, &plan, relay, http)
                    .await
            }));
        }
        let has_active_turns = !active_turns.is_empty();

        tokio::select! {
            biased;

            _ = shutdown.as_mut() => {
                for (_, meta) in active_turns.drain() {
                    meta.handle.abort();
                }
                if let Ok(offline_seq) = send_frame(
                    &mut ws_tx,
                    &mut seq,
                    OpCode::NodeStateChange,
                    None,
                    &StateChangePayload {
                        node_id: config.node_id.clone(),
                        space_id: None,
                        prev_state: current_state,
                        next_state: LifecycleState::Offline,
                        reason_code: ReasonCode::GracefulDisconnect,
                        turn_id: None,
                    },
                )
                .await
                {
                    await_ack_best_effort(&mut ws_rx, offline_seq).await;
                }
                let _ = ws_tx.send(Message::Close(None)).await;
                let _ = ws_tx.flush().await;
                return Ok(AdapterSessionEnd::Shutdown);
            }

            maybe_chunk = chunk_rx.recv(), if has_active_turns => {
                if let Some((turn_id, chunk)) = maybe_chunk
                    && active_turns.contains_key(&turn_id)
                {
                    send_frame(
                        &mut ws_tx,
                        &mut seq,
                        OpCode::TurnChunk,
                        None,
                        &TurnChunkPayload {
                            turn_id,
                            phase_code: chunk.phase_code,
                            delta: chunk.delta,
                            usage: chunk.usage,
                        },
                    )
                    .await?;
                }
            }

            maybe_done = done_rx.recv(), if has_active_turns => {
                let Some((done_turn_id, done_res)) = maybe_done else {
                    continue;
                };
                if let Some(finished) = active_turns.remove(&done_turn_id) {
                    let outcome = match done_res {
                        Ok(out) => out,
                        Err(_) => BackendOutput {
                            status_code: ErrCode::InternalError as u16,
                            output: String::new(),
                            usage: UsageStats::default(),
                        },
                    };

                    let quota_blocked =
                        outcome.status_code != 0 && is_quota_or_balance_error(&outcome.output);

                    // 3. Send op=204 TurnDone with output + UsageStats.
                    let done = TurnDonePayload {
                        turn_id: finished.turn_id.clone(),
                        status_code: outcome.status_code,
                        output: outcome.output,
                        usage: outcome.usage,
                        phases: Vec::new(),
                    };
                    ledger.pending.insert(done.turn_id.clone(), done.clone());
                    // Drain any remaining buffered chunks strictly before sending op=204.
                    while let Ok((cid, chunk)) = chunk_rx.try_recv() {
                        if cid == finished.turn_id || active_turns.contains_key(&cid) {
                            send_frame(
                                &mut ws_tx,
                                &mut seq,
                                OpCode::TurnChunk,
                                None,
                                &TurnChunkPayload {
                                    turn_id: cid,
                                    phase_code: chunk.phase_code,
                                    delta: chunk.delta,
                                    usage: chunk.usage,
                                },
                            )
                            .await?;
                        }
                    }

                    let sent = send_frame(&mut ws_tx, &mut seq, OpCode::TurnDone, None, &done).await?;
                    link.receipts.insert(sent, done.turn_id);

                    // 4. Transition Busy(3) -> Blocked(4, QuotaExhausted) on 402/billing exhaustion;
                    // otherwise transition Busy(3) -> Idle(2) ONLY when all concurrent slots are idle.
                    if quota_blocked {
                        send_frame(
                            &mut ws_tx,
                            &mut seq,
                            OpCode::NodeStateChange,
                            None,
                            &StateChangePayload {
                                node_id: config.node_id.clone(),
                                space_id: Some(finished.space_id),
                                prev_state: current_state,
                                next_state: LifecycleState::Blocked,
                                reason_code: ReasonCode::QuotaExhausted,
                                turn_id: Some(finished.turn_id),
                            },
                        )
                        .await?;
                        current_state = LifecycleState::Blocked;
                    } else if active_turns.is_empty() {
                        send_frame(
                            &mut ws_tx,
                            &mut seq,
                            OpCode::NodeStateChange,
                            None,
                            &StateChangePayload {
                                node_id: config.node_id.clone(),
                                space_id: Some(finished.space_id),
                                prev_state: current_state,
                                next_state: LifecycleState::Idle,
                                reason_code: ReasonCode::Normal,
                                turn_id: Some(finished.turn_id),
                            },
                        )
                        .await?;
                        current_state = LifecycleState::Idle;
                    }

                    if let Some(ref bridge) = sync_bridge {
                        let _ = bridge.sync_once(&config.node_id, &config.token).await;
                    }
                }
            }

            _ = heartbeat_ticker.tick() => {
                if link.expired() {
                    return Err(AdapterError::Closed);
                }
                let sent = send_frame(
                    &mut ws_tx,
                    &mut seq,
                    OpCode::NodeHeartbeat,
                    None,
                    &HeartbeatPayload {
                        node_id: config.node_id.clone(),
                        lifecycle_state: current_state,
                        quota_ratio: config.quota_ratio,
                        load_ratio: config.load_ratio,
                    },
                )
                .await?;
                link.sent(sent);
            }

            _ = async {
                if let Some(ref mut t) = periodic_sync_ticker {
                    t.tick().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                if let Some(ref bridge) = sync_bridge {
                    let _ = bridge.sync_once(&config.node_id, &config.token).await;
                }
            }

            maybe_frame = ws_rx.next() => {
                let Some(frame_res) = maybe_frame else {
                    return Ok(AdapterSessionEnd::Disconnected);
                };
                let msg = frame_res.map_err(|err| AdapterError::WebSocket(err.to_string()))?;
                match msg {
                    Message::Text(text) => {
                        let env: Envelope = serde_json::from_str(text.as_str())
                            .map_err(|err| AdapterError::Serialization(err.to_string()))?;
                        match env.op {
                            OpCode::TurnDispatch => {
                                let mut dispatch: TurnDispatchPayload =
                                    serde_json::from_value(env.p)
                                        .map_err(|err| AdapterError::Serialization(err.to_string()))?;
                                if dispatch.security_policy.is_none() {
                                    dispatch.security_policy = cached_meta.security_policy.clone();
                                }
                                if dispatch.runtime_control.is_none() {
                                    dispatch.runtime_control = cached_meta.runtime_control.clone();
                                }
                                match ledger
                                    .claim(&dispatch.turn_id)
                                    .map_err(|_| AdapterError::Config("turn_journal"))?
                                {
                                    khora_client::recovery::Claim::New => {
                                        pending_dispatches.push_back(dispatch)
                                    }
                                    khora_client::recovery::Claim::Duplicate => continue,
                                    khora_client::recovery::Claim::Uncertain => {
                                        eprintln!(
                                            "turn_outcome_unknown: manual reconciliation required"
                                        );
                                        send_frame(
                                            &mut ws_tx,
                                            &mut seq,
                                            OpCode::NodeStateChange,
                                            None,
                                            &StateChangePayload {
                                                node_id: config.node_id.clone(),
                                                space_id: Some(dispatch.space_id),
                                                prev_state: current_state,
                                                next_state: LifecycleState::Blocked,
                                                reason_code: ReasonCode::ApprovalRequired,
                                                turn_id: Some(dispatch.turn_id),
                                            },
                                        )
                                        .await?;
                                        current_state = LifecycleState::Blocked;
                                    }
                                }
                            }
                            OpCode::NodeMetaSync => {
                                let sync: MetaSyncPayload = serde_json::from_value(env.p)
                                    .map_err(|err| AdapterError::Serialization(err.to_string()))?;
                                cached_meta.meta_version = sync.meta_version;
                                cached_meta.feature_flags = sync.feature_flags;
                                if let Some(core_payload) = sync.core_payload {
                                    cached_meta.core_payload = Some(core_payload);
                                }
                                if let Some(sec_policy) = sync.security_policy {
                                    cached_meta.security_policy = Some(sec_policy);
                                }
                                if let Some(runtime_control) = sync.runtime_control {
                                    cached_meta.runtime_control = Some(runtime_control);
                                }
                                if !sync.tool_stubs.is_empty() {
                                    cached_meta.tool_stubs = sync.tool_stubs;
                                }
                                send_frame(
                                    &mut ws_tx,
                                    &mut seq,
                                    OpCode::Ack,
                                    Some(env.seq),
                                    &AckPayload {
                                        turn_id: None,
                                        node_id: Some(config.node_id.clone()),
                                        space_id: None,
                                        status_code: 0,
                                    },
                                )
                                .await?;
                            }
                            OpCode::NodeControl => {
                                let ctrl: NodeControlPayload = serde_json::from_value(env.p)
                                    .map_err(|err| AdapterError::Serialization(err.to_string()))?;
                                send_frame(
                                    &mut ws_tx,
                                    &mut seq,
                                    OpCode::Ack,
                                    Some(env.seq),
                                    &AckPayload {
                                        turn_id: None,
                                        node_id: Some(config.node_id.clone()),
                                        space_id: None,
                                        status_code: 0,
                                    },
                                )
                                .await?;
                                match ctrl.action.as_str() {
                                    "config_sync" => {
                                        if let Some(pol) = ctrl.adapter_policy {
                                            current_policy = pol;
                                            let next_cfg = LocalSyncConfig::apply_cloud_policy(
                                                config.local_sync.as_ref(),
                                                &current_policy,
                                                &config.hub_ws_url,
                                                &config.node_id,
                                            );
                                            sync_bridge =
                                                next_cfg.clone().map(LocalWorkspaceBridge::new);
                                            periodic_sync_ticker = build_sync_ticker(
                                                sync_bridge.is_some(),
                                                next_cfg.as_ref().map_or(0, |s| s.sync_interval_sec),
                                            );
                                            if let Some(ref bridge) = sync_bridge {
                                                let _ = bridge
                                                    .sync_once(&config.node_id, &config.token)
                                                    .await;
                                            }
                                        }
                                    }
                                    "sync_now" => {
                                        if let Some(ref bridge) = sync_bridge {
                                            let _ =
                                                bridge.sync_once(&config.node_id, &config.token).await;
                                        }
                                    }
                                    "upgrade" => {
                                        if let Some(pol) = ctrl.adapter_policy.clone() {
                                            current_policy = pol;
                                        }
                                        let mut plan = upgrade::UpgradePlan::from_control(&ctrl);
                                        if let Some(fb) = current_policy.allow_source_build_fallback {
                                            plan.allow_source_build = plan.allow_source_build && fb;
                                        }
                                        if pending_upgrade.as_ref() != Some(&plan) {
                                            preparing = None;
                                            staged = None;
                                            *pending_upgrade = Some(plan);
                                        }
                                    }
                                    "cancel_turn" | "recover_turn" => {
                                        let target_tid = ctrl
                                            .target_turn_id
                                            .as_deref()
                                            .map(str::trim)
                                            .filter(|s| !s.is_empty());
                                        let mut aborted_meta: Option<(String, String)> = None;
                                        if let Some(tid) = target_tid {
                                            pending_dispatches.retain(|d| d.turn_id != tid);
                                            ledger.pending.remove(tid);
                                            if let Some(meta) = active_turns.remove(tid) {
                                                meta.handle.abort();
                                                aborted_meta = Some((meta.space_id, meta.turn_id));
                                            }
                                        } else if ctrl.force {
                                            for (tid, meta) in active_turns.drain() {
                                                meta.handle.abort();
                                                ledger.pending.remove(&tid);
                                                if aborted_meta.is_none() {
                                                    aborted_meta =
                                                        Some((meta.space_id, meta.turn_id));
                                                }
                                            }
                                        }
                                        if let Some((space_id, turn_id)) = aborted_meta
                                            && active_turns.is_empty()
                                            && current_state != LifecycleState::Idle
                                        {
                                            let _ = send_frame(
                                                &mut ws_tx,
                                                &mut seq,
                                                OpCode::NodeStateChange,
                                                None,
                                                &StateChangePayload {
                                                    node_id: config.node_id.clone(),
                                                    space_id: Some(space_id),
                                                    prev_state: current_state,
                                                    next_state: LifecycleState::Idle,
                                                    reason_code: ReasonCode::Normal,
                                                    turn_id: Some(turn_id),
                                                },
                                            )
                                            .await;
                                            current_state = LifecycleState::Idle;
                                        }
                                    }
                                    "reset_session" => {
                                        backend.reset_sessions().await;
                                    }
                                    _ => {}
                                }
                            }
                            OpCode::Ack => {
                                if let Ok(ack) = serde_json::from_value::<AckPayload>(env.p) {
                                    link.ack(ledger, env.ref_seq, &config.node_id, &ack)
                                        .map_err(|_| AdapterError::Config("turn_journal"))?;
                                }
                            }
                            _ => {}
                        }
                    }
                    Message::Ping(data) => {
                        ws_tx
                            .send(Message::Pong(data))
                            .await
                            .map_err(|err| AdapterError::WebSocket(err.to_string()))?;
                    }
                    Message::Close(_) => {
                        return Ok(AdapterSessionEnd::Disconnected);
                    }
                    Message::Binary(_) | Message::Pong(_) | Message::Frame(_) => {}
                }
            }
            result = async {
                match preparing.as_mut() {
                    Some(future) => future.await,
                    None => std::future::pending().await,
                }
            }, if preparing.is_some() => {
                preparing = None;
                staged = result.ok();
                if staged.is_none() {
                    *pending_upgrade = None;
                }
            }
            _ = std::future::ready(()), if idle && staged.is_some() => {
                let Some(handover) = staged.take() else {
                    continue;
                };
                let offline_seq = send_frame(
                    &mut ws_tx,
                    &mut seq,
                    OpCode::NodeStateChange,
                    None,
                    &StateChangePayload {
                        node_id: config.node_id.clone(),
                        space_id: None,
                        prev_state: current_state,
                        next_state: LifecycleState::Offline,
                        reason_code: ReasonCode::GracefulDisconnect,
                        turn_id: None,
                    },
                )
                .await?;
                // Refuse replacement if the Hub sent more work before acknowledging Offline.
                let mut raced = VecDeque::new();
                wait_for_health_ack(&mut ws_rx, &mut raced, offline_seq, &config.node_id).await?;
                if !raced.is_empty() {
                    for frame in raced {
                        if let Ok(Message::Text(text)) = frame
                            && let Ok(env) = serde_json::from_str::<Envelope>(text.as_str())
                            && env.op == OpCode::TurnDispatch
                        {
                            let dispatch: TurnDispatchPayload = serde_json::from_value(env.p)
                                .map_err(|err| AdapterError::Serialization(err.to_string()))?;
                            match ledger.claim(&dispatch.turn_id).map_err(|_| AdapterError::Config("turn_journal"))? {
                                khora_client::recovery::Claim::New => pending_dispatches.push_back(dispatch),
                                khora_client::recovery::Claim::Duplicate => {}
                                khora_client::recovery::Claim::Uncertain => return Err(AdapterError::Config("turn_outcome_unknown")),
                            }
                        }
                    }
                    return Err(AdapterError::Closed);
                }
                *pending_upgrade = None;
                let _ = timeout(Duration::from_secs(1), ws_tx.send(Message::Close(None))).await;
                if let Err(err) = handover.install() {
                    upgrade::report_install_failure(
                        &hub_http_base,
                        &config.node_id,
                        &config.token,
                        &handover,
                        &err,
                        &client,
                    )
                    .await;
                    return Err(AdapterError::Closed);
                }
                ledger.release();
                match upgrade::supervise_handover_with_rollback(
                    &handover,
                    &hub_http_base,
                    &config.node_id,
                    &config.token,
                    &client,
                )
                .await
                {
                    upgrade::HandoverOutcome::SucceededExitNow => {
                        return Ok(AdapterSessionEnd::UpgradedExit);
                    }
                    upgrade::HandoverOutcome::RecoveryRequired => {
                        return Err(AdapterError::Config("rollback_failed"));
                    }
                    upgrade::HandoverOutcome::RolledBackContinue => {
                        ledger
                            .acquire()
                            .map_err(|_| AdapterError::Config("node_recovery_lock"))?;
                        return Ok(AdapterSessionEnd::Disconnected);
                    }
                }
            }

        }
    }
}

async fn wait_for_health_ack<Rx>(
    rx: &mut Rx,
    deferred: &mut VecDeque<Result<Message, tokio_tungstenite::tungstenite::Error>>,
    sent: u64,
    node: &str,
) -> Result<(), AdapterError>
where
    Rx: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    timeout(Duration::from_secs(4), async {
        while let Some(Ok(msg)) = rx.next().await {
            if let Message::Text(text) = &msg
                && let Ok(env) = serde_json::from_str::<Envelope>(text.as_str())
                && env.ref_seq == Some(sent)
                && matches!(env.op, OpCode::Ack | OpCode::Error)
            {
                return if env.op == OpCode::Ack
                    && serde_json::from_value::<AckPayload>(env.p)
                        .is_ok_and(|a| a.node_id.as_deref() == Some(node) && a.status_code == 0)
                {
                    Ok(())
                } else {
                    Err(AdapterError::Closed)
                };
            }
            if deferred.len() >= 256 || matches!(msg, Message::Close(_)) {
                break;
            }
            if matches!(msg, Message::Text(_)) {
                deferred.push_back(Ok(msg));
            }
        }
        Err(AdapterError::Closed)
    })
    .await
    .map_err(|_| AdapterError::Closed)?
}

fn build_sync_ticker(has_bridge: bool, interval_sec: u64) -> Option<Interval> {
    if has_bridge && interval_sec > 0 {
        let mut t = tokio::time::interval(Duration::from_secs(interval_sec.max(15)));
        t.set_missed_tick_behavior(MissedTickBehavior::Delay);
        t.reset();
        Some(t)
    } else {
        None
    }
}

fn map_ws_connect_error(err: tokio_tungstenite::tungstenite::Error) -> AdapterError {
    if let tokio_tungstenite::tungstenite::Error::Http(resp) = &err {
        if let Some(body) = resp.body().as_deref()
            && let Ok(parsed) = serde_json::from_slice::<ErrorBody>(body)
        {
            return AdapterError::Protocol(parsed.err_code);
        }
        match resp.status().as_u16() {
            401 => return AdapterError::Protocol(ErrCode::AuthInvalid),
            403 => return AdapterError::Protocol(ErrCode::PermissionDenied),
            404 => return AdapterError::Protocol(ErrCode::NodeNotFound),
            _ => {}
        }
    }
    AdapterError::WebSocket(err.to_string())
}

#[allow(clippy::too_many_arguments)]
async fn start_turn<S, B>(
    ws_tx: &mut S,
    seq: &mut u64,
    node_id: &str,
    current_state: &mut LifecycleState,
    cached_meta: &CachedNodeMeta,
    backend: Arc<B>,
    dispatch: TurnDispatchPayload,
    lane: TurnLane,
    mux_chunk_tx: mpsc::UnboundedSender<(String, BackendChunk)>,
    mux_done_tx: mpsc::UnboundedSender<(String, Result<BackendOutput, AdapterError>)>,
) -> Result<ActiveTurnMeta, AdapterError>
where
    S: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    B: ExternalBackend + 'static,
{
    let mut dispatch = dispatch;
    if dispatch.runtime_control.is_none() {
        dispatch.runtime_control = cached_meta.runtime_control.clone();
    }
    let turn_id = dispatch.turn_id.clone();
    let space_id = dispatch.space_id.clone();
    let summary_label = extract_worker_summary_label(&dispatch);

    // 1. Report state -> Busy(3) with reason_code=EventWake(102) and turn_id.
    send_frame(
        ws_tx,
        seq,
        OpCode::NodeStateChange,
        None,
        &StateChangePayload {
            node_id: node_id.to_string(),
            space_id: Some(space_id.clone()),
            prev_state: *current_state,
            next_state: LifecycleState::Busy,
            reason_code: ReasonCode::EventWake,
            turn_id: Some(turn_id.clone()),
        },
    )
    .await?;
    *current_state = LifecycleState::Busy;

    let core_payload = cached_meta.core_payload.clone();
    let task_turn_id = turn_id.clone();

    let handle = tokio::spawn(async move {
        let (local_chunk_tx, mut local_chunk_rx) = mpsc::unbounded_channel();
        let fwd_turn_id = task_turn_id.clone();
        let (res, ()) = tokio::join!(
            backend.execute_turn(dispatch, core_payload, local_chunk_tx),
            async move {
                while let Some(chunk) = local_chunk_rx.recv().await {
                    if mux_chunk_tx.send((fwd_turn_id.clone(), chunk)).is_err() {
                        break;
                    }
                }
            }
        );
        let _ = mux_done_tx.send((task_turn_id, res));
    });

    Ok(ActiveTurnMeta {
        turn_id,
        space_id,
        lane,
        started_at: Instant::now(),
        summary_label,
        handle,
    })
}

async fn await_welcome<Tx, Rx>(
    ws_tx: &mut Tx,
    ws_rx: &mut Rx,
    expected_ref_seq: u64,
) -> Result<khora_client::recovery::Welcome, AdapterError>
where
    Tx: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    Rx: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    while let Some(frame_res) = ws_rx.next().await {
        let msg = frame_res.map_err(|err| AdapterError::WebSocket(err.to_string()))?;
        match msg {
            Message::Text(text) => {
                let env: Envelope = serde_json::from_str(text.as_str())
                    .map_err(|err| AdapterError::Serialization(err.to_string()))?;
                if env.op == OpCode::NodeWelcome
                    && env.ref_seq.is_none_or(|r| r == expected_ref_seq)
                {
                    let welcome: khora_client::recovery::Welcome = serde_json::from_value(env.p)
                        .map_err(|err| AdapterError::Serialization(err.to_string()))?;
                    return Ok(welcome);
                }
                if env.op == OpCode::Error && env.ref_seq == Some(expected_ref_seq) {
                    let err_body: ErrorBody = serde_json::from_value(env.p)
                        .map_err(|err| AdapterError::Serialization(err.to_string()))?;
                    return Err(AdapterError::Protocol(err_body.err_code));
                }
            }
            Message::Ping(data) => {
                ws_tx
                    .send(Message::Pong(data))
                    .await
                    .map_err(|err| AdapterError::WebSocket(err.to_string()))?;
            }
            Message::Close(_) => return Err(AdapterError::Closed),
            Message::Binary(_) | Message::Pong(_) | Message::Frame(_) => {}
        }
    }
    Err(AdapterError::Closed)
}

async fn await_ack_best_effort<Rx>(ws_rx: &mut Rx, expected_ref_seq: u64)
where
    Rx: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    let _ = timeout(GRACEFUL_ACK_TIMEOUT, async {
        while let Some(Ok(msg)) = ws_rx.next().await {
            if let Message::Text(text) = msg
                && let Ok(env) = serde_json::from_str::<Envelope>(text.as_str())
                && env.ref_seq == Some(expected_ref_seq)
                && matches!(env.op, OpCode::Ack | OpCode::Error)
            {
                break;
            }
        }
    })
    .await;
}

async fn send_frame<S, T>(
    ws_tx: &mut S,
    seq: &mut u64,
    op: OpCode,
    ref_seq: Option<u64>,
    payload: &T,
) -> Result<u64, AdapterError>
where
    S: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    T: Serialize,
{
    *seq = seq.saturating_add(1);
    let current_seq = *seq;
    let p = serde_json::to_value(payload)
        .map_err(|err| AdapterError::Serialization(err.to_string()))?;
    let env = Envelope {
        v: PROTOCOL_VERSION,
        op,
        seq: current_seq,
        ref_seq,
        ts: now_ts(),
        p,
    };
    let wire =
        serde_json::to_string(&env).map_err(|err| AdapterError::Serialization(err.to_string()))?;
    tokio::time::timeout(
        khora_client::recovery::IO_LIMIT,
        ws_tx.send(Message::Text(wire.into())),
    )
    .await
    .map_err(|_| AdapterError::Closed)?
    .map_err(|err| AdapterError::WebSocket(err.to_string()))?;
    Ok(current_seq)
}

fn now_ts() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use khora_proto::{GovPolicy, TurnInputRef};
    use tokio::sync::oneshot;

    use super::*;

    #[test]
    fn parse_backend_args_supports_json_and_whitespace() -> Result<(), AdapterError> {
        assert!(parse_backend_args("")?.is_empty());
        assert_eq!(
            parse_backend_args("exec --json")?,
            vec!["exec".to_string(), "--json".to_string()]
        );
        assert_eq!(
            parse_backend_args(r#"["exec","--model","o3-mini","hello world"]"#)?,
            vec![
                "exec".to_string(),
                "--model".to_string(),
                "o3-mini".to_string(),
                "hello world".to_string(),
            ]
        );
        Ok(())
    }

    #[tokio::test]
    async fn subprocess_backend_streams_stdout_lines_and_returns_output() -> Result<(), AdapterError>
    {
        #[cfg(windows)]
        let backend = SubprocessBackend::new(
            "cmd",
            vec![
                "/C".to_string(),
                "echo alpha_chunk& echo beta_chunk".to_string(),
            ],
        );

        #[cfg(not(windows))]
        let backend = SubprocessBackend::new(
            "sh",
            vec![
                "-c".to_string(),
                "printf 'alpha_chunk\\nbeta_chunk\\n'".to_string(),
            ],
        );

        let dispatch = TurnDispatchPayload {
            turn_id: "t_sub_1".to_string(),
            event_id: "e_sub_1".to_string(),
            space_id: "sp_07".to_string(),
            gov_policy: GovPolicy::SteppedTurn,
            meta_version: 2,
            stage_hint: None,
            ephemeral_hints: Vec::new(),
            relation_hints: Vec::new(),
            recalled_cards: Vec::new(),
            recent_history: Vec::new(),
            input: TurnInputRef {
                from_id: "client_b".to_string(),
                content: "run_subprocess".to_string(),
            },
            turn_token_budget: 4096,
            security_policy: None,
            runtime_control: None,
        };

        let (chunk_tx, mut chunk_rx) = mpsc::unbounded_channel();
        let result = backend
            .execute_turn(
                dispatch,
                Some(CorePayload {
                    essence: "codex_core".to_string(),
                    samples: Vec::new(),
                }),
                chunk_tx,
            )
            .await?;

        assert_eq!(result.status_code, 0);
        let mut chunks = Vec::new();
        while let Ok(chunk) = chunk_rx.try_recv() {
            assert_eq!(chunk.phase_code, PhaseCode::OutputDelta);
            chunks.push(chunk.delta.trim().to_string());
        }
        assert_eq!(
            chunks,
            vec!["alpha_chunk".to_string(), "beta_chunk".to_string()]
        );
        let output_lines: Vec<&str> = result.output.lines().map(str::trim).collect();
        assert_eq!(output_lines, vec!["alpha_chunk", "beta_chunk"]);
        Ok(())
    }

    #[test]
    fn resolve_hub_ws_url_prefers_explicit_then_optional_mdns_then_default()
    -> Result<(), AdapterError> {
        let explicit = resolve_hub_ws_url(Some("ws://10.0.0.5:7420/v1/ws/node"), true, || {
            Ok(Some("ws://192.168.1.9:7420/v1/ws/node".to_string()))
        })?;
        assert_eq!(explicit, "ws://10.0.0.5:7420/v1/ws/node");

        let discovered = resolve_hub_ws_url(None, true, || {
            Ok(Some("ws://192.168.1.9:7420/v1/ws/node".to_string()))
        })?;
        assert_eq!(discovered, "ws://192.168.1.9:7420/v1/ws/node");

        let missing = resolve_hub_ws_url(None, true, || Ok(None));
        assert!(matches!(
            missing,
            Err(AdapterError::Config("KHORA_HUB_WS_URL"))
        ));

        let fallback = resolve_hub_ws_url(None, false, || Ok(None))?;
        assert_eq!(fallback, "ws://127.0.0.1:7420/v1/ws/node");
        Ok(())
    }

    #[test]
    fn parse_codex_jsonl_line_maps_reasoning_tool_output_and_fallback() {
        // 1. Reasoning / thought events -> PhaseCode::Reasoning (1)
        let r1 = parse_codex_jsonl_line(
            r#"{"type":"item.completed","item":{"id":"r1","type":"reasoning","text":"checking_plan"}}"#,
        );
        assert_eq!(
            r1,
            Some((PhaseCode::Reasoning, "checking_plan".to_string()))
        );

        let r2 = parse_codex_jsonl_line(
            r#"{"type":"response.reasoning_summary.delta","delta":"step_two"}"#,
        );
        assert_eq!(r2, Some((PhaseCode::Reasoning, "step_two".to_string())));

        // 2. Tool / command execution events -> PhaseCode::ToolExec (2)
        let t1 = parse_codex_jsonl_line(
            r#"{"type":"item.completed","item":{"type":"command_execution","command":"cargo test","aggregated_output":"ok"}}"#,
        );
        assert_eq!(
            t1,
            Some((PhaseCode::ToolExec, "cargo test: ok".to_string()))
        );

        let t2 = parse_codex_jsonl_line(
            r#"{"type":"item.started","item":{"type":"mcp_tool_call","tool":"fs.read"}}"#,
        );
        assert_eq!(t2, Some((PhaseCode::ToolExec, "fs.read".to_string())));

        let t3 = parse_codex_jsonl_line(
            r#"{"type":"item.completed","item":{"type":"file_change","path":"src/lib.rs"}}"#,
        );
        assert_eq!(t3, Some((PhaseCode::ToolExec, "src/lib.rs".to_string())));

        // 3. Agent output / text delta events -> PhaseCode::OutputDelta (0)
        let o1 = parse_codex_jsonl_line(
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"patch_ready"}}"#,
        );
        assert_eq!(
            o1,
            Some((PhaseCode::OutputDelta, "patch_ready".to_string()))
        );

        let o2 =
            parse_codex_jsonl_line(r#"{"type":"response.output_text.delta","delta":"hello "}"#);
        assert_eq!(o2, Some((PhaseCode::OutputDelta, "hello ".to_string())));

        // 4. Non-JSON stdout gracefully falls back to OutputDelta (0)
        let fb = parse_codex_jsonl_line("plain stdout fallback line");
        assert_eq!(
            fb,
            Some((
                PhaseCode::OutputDelta,
                "plain stdout fallback line".to_string()
            ))
        );

        // 5. Metadata-only JSON events without displayable text return None
        assert_eq!(
            parse_codex_jsonl_line(r#"{"type":"thread.started","thread_id":"th_1"}"#),
            None
        );
        assert_eq!(parse_codex_jsonl_line("   "), None);
    }

    #[test]
    fn parse_backend_format_and_reconnect_retry_predicate_work() -> Result<(), AdapterError> {
        assert_eq!(parse_backend_format(None)?, BackendOutputFormat::Raw);
        assert_eq!(parse_backend_format(Some("raw"))?, BackendOutputFormat::Raw);
        assert_eq!(
            parse_backend_format(Some("codex_jsonl"))?,
            BackendOutputFormat::CodexJsonl
        );
        assert!(matches!(
            parse_backend_format(Some("invalid_fmt")),
            Err(AdapterError::Config("KHORA_BACKEND_FORMAT"))
        ));

        assert!(is_retryable_adapter_error(&AdapterError::WebSocket(
            "drop".to_string()
        )));
        assert!(is_retryable_adapter_error(&AdapterError::Closed));
        assert!(is_retryable_adapter_error(&AdapterError::Io(
            std::io::Error::new(ErrorKind::ConnectionReset, "reset")
        )));
        assert!(!is_retryable_adapter_error(&AdapterError::Protocol(
            ErrCode::AuthInvalid
        )));
        assert!(!is_retryable_adapter_error(&AdapterError::Protocol(
            ErrCode::PermissionDenied
        )));
        assert!(!is_retryable_adapter_error(&AdapterError::Protocol(
            ErrCode::NodeNotFound
        )));
        Ok(())
    }

    #[tokio::test]
    async fn adapter_reconnects_after_transient_drop_and_stops_on_auth_invalid()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use axum::Router;
        use axum::extract::ws::{Message as AxumMsg, WebSocket, WebSocketUpgrade};
        use axum::http::StatusCode;
        use axum::response::IntoResponse;
        use axum::routing::get;
        use tokio::net::TcpListener;

        struct NoopBackend;
        impl ExternalBackend for NoopBackend {
            fn execute_turn<'a>(
                &'a self,
                _dispatch: TurnDispatchPayload,
                _core_payload: Option<CorePayload>,
                _chunk_tx: mpsc::UnboundedSender<BackendChunk>,
            ) -> BackendFuture<'a, Result<BackendOutput, AdapterError>> {
                Box::pin(async {
                    Ok(BackendOutput {
                        status_code: 0,
                        output: "ok".to_string(),
                        usage: UsageStats::default(),
                    })
                })
            }
        }

        // Case 1: Transient disconnect -> reconnects preserving cached_meta_version & core_payload.
        let connect_count = Arc::new(AtomicUsize::new(0));
        let seen_versions = Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
        let (second_connected_tx, second_connected_rx) = oneshot::channel::<()>();
        let second_connected_tx = Arc::new(std::sync::Mutex::new(Some(second_connected_tx)));

        let cc = Arc::clone(&connect_count);
        let sv = Arc::clone(&seen_versions);
        let sct = Arc::clone(&second_connected_tx);

        let app = Router::new().route(
            "/v1/ws/node",
            get(move |ws: WebSocketUpgrade| {
                let cc = Arc::clone(&cc);
                let sv = Arc::clone(&sv);
                let sct = Arc::clone(&sct);
                async move {
                    ws.on_upgrade(move |mut socket: WebSocket| async move {
                        let attempt = cc.fetch_add(1, Ordering::Relaxed) + 1;
                        if let Some(Ok(AxumMsg::Text(raw))) = socket.recv().await
                            && let Ok(env) = serde_json::from_str::<Envelope>(raw.as_str())
                            && env.op == OpCode::NodeRegister
                            && let Ok(reg) = serde_json::from_value::<RegisterPayload>(env.p)
                        {
                            if let Ok(mut guard) = sv.lock() {
                                guard.push(reg.cached_meta_version);
                            }
                            let core_payload = if reg.cached_meta_version == 7 {
                                None
                            } else {
                                Some(CorePayload {
                                    essence: "cached_codex_v7".to_string(),
                                    samples: vec![],
                                })
                            };
                            let welcome = khora_proto::WelcomePayload {
                                node_id: reg.node_id,
                                lifecycle_state: LifecycleState::Idle,
                                meta_version: 7,
                                feature_flags: FeatureFlags::AUTO_SLEEP,
                                core_payload,
                                tool_stubs: vec![],
                                heartbeat_interval_sec: 30,
                                security_policy: None,
                                runtime_control: None,
                                capability_note: None,
                            };
                            if let Ok(p) = serde_json::to_value(&welcome)
                                && let Ok(wire) = serde_json::to_string(&Envelope {
                                    v: PROTOCOL_VERSION,
                                    op: OpCode::NodeWelcome,
                                    seq: 1,
                                    ref_seq: Some(env.seq),
                                    ts: 1,
                                    p,
                                })
                            {
                                let _ = socket.send(AxumMsg::Text(wire.into())).await;
                            }
                            if attempt == 1 {
                                // Simulate transient server disconnect.
                                let _ = socket.close().await;
                                return;
                            }
                            if let Ok(mut guard) = sct.lock()
                                && let Some(tx) = guard.take()
                            {
                                let _ = tx.send(());
                            }
                            while let Some(Ok(_)) = socket.recv().await {}
                        }
                    })
                }
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let cfg = AdapterConfig::new(format!("ws://{addr}/v1/ws/node"), "n_reconn", "tok");
        let policy = ReconnectPolicy {
            enabled: true,
            initial_delay_ms: 20,
            max_delay_ms: 80,
            max_attempts: Some(5),
        };
        let handle = tokio::spawn(async move {
            run_adapter_with_reconnect(cfg, Arc::new(NoopBackend), policy, async {
                let _ = shutdown_rx.await;
            })
            .await
        });

        timeout(Duration::from_secs(3), second_connected_rx).await??;
        let _ = shutdown_tx.send(());
        let cached = handle.await??;

        assert_eq!(connect_count.load(Ordering::Relaxed), 2);
        {
            let versions = seen_versions.lock().map_err(|_| "lock_poisoned")?;
            assert_eq!(*versions, vec![0, 7]);
        }
        assert_eq!(cached.meta_version, 7);
        assert_eq!(
            cached.core_payload.as_ref().map(|c| c.essence.as_str()),
            Some("cached_codex_v7")
        );
        server.abort();

        // Case 2: AuthInvalid(1001) stops immediately without retrying.
        let auth_hits = Arc::new(AtomicUsize::new(0));
        let ah = Arc::clone(&auth_hits);
        let auth_app = Router::new().route(
            "/v1/ws/node",
            get(move || {
                let ah = Arc::clone(&ah);
                async move {
                    ah.fetch_add(1, Ordering::Relaxed);
                    (
                        StatusCode::UNAUTHORIZED,
                        axum::Json(ErrorBody {
                            err_code: ErrCode::AuthInvalid,
                        }),
                    )
                        .into_response()
                }
            }),
        );
        let auth_listener = TcpListener::bind("127.0.0.1:0").await?;
        let auth_addr = auth_listener.local_addr()?;
        let auth_server = tokio::spawn(async move {
            let _ = axum::serve(auth_listener, auth_app).await;
        });

        let auth_cfg = AdapterConfig::new(format!("ws://{auth_addr}/v1/ws/node"), "n_bad", "bad");
        let auth_res = run_adapter_with_reconnect(
            auth_cfg,
            Arc::new(NoopBackend),
            ReconnectPolicy {
                enabled: true,
                initial_delay_ms: 10,
                max_delay_ms: 40,
                max_attempts: Some(5),
            },
            std::future::pending(),
        )
        .await;
        assert!(matches!(
            auth_res,
            Err(AdapterError::Protocol(ErrCode::AuthInvalid))
        ));
        assert_eq!(auth_hits.load(Ordering::Relaxed), 1);
        auth_server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn subprocess_backend_codex_jsonl_emits_typed_phase_codes() -> Result<(), AdapterError> {
        #[cfg(windows)]
        let backend = SubprocessBackend::new(
            "powershell",
            vec![
                "-NoProfile".to_string(),
                "-Command".to_string(),
                concat!(
                    "Write-Output '{\"type\":\"item.completed\",\"item\":{\"type\":\"reasoning\",\"text\":\"plan_ok\"}}';",
                    "Write-Output '{\"type\":\"item.completed\",\"item\":{\"type\":\"command_execution\",\"command\":\"git status\",\"aggregated_output\":\"clean\"}}';",
                    "Write-Output '{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"done_ok\"}}'"
                )
                .to_string(),
            ],
        )
        .with_output_format(BackendOutputFormat::CodexJsonl);

        #[cfg(not(windows))]
        let backend = SubprocessBackend::new(
            "sh",
            vec![
                "-c".to_string(),
                concat!(
                    "printf '%s\\n' ",
                    "'{\"type\":\"item.completed\",\"item\":{\"type\":\"reasoning\",\"text\":\"plan_ok\"}}' ",
                    "'{\"type\":\"item.completed\",\"item\":{\"type\":\"command_execution\",\"command\":\"git status\",\"aggregated_output\":\"clean\"}}' ",
                    "'{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"done_ok\"}}'"
                )
                .to_string(),
            ],
        )
        .with_output_format(BackendOutputFormat::CodexJsonl);

        let dispatch = TurnDispatchPayload {
            turn_id: "t_codex_1".to_string(),
            event_id: "e_codex_1".to_string(),
            space_id: "sp_team".to_string(),
            gov_policy: GovPolicy::SteppedTurn,
            meta_version: 1,
            stage_hint: None,
            ephemeral_hints: Vec::new(),
            relation_hints: Vec::new(),
            recalled_cards: Vec::new(),
            recent_history: Vec::new(),
            input: TurnInputRef {
                from_id: "client_1".to_string(),
                content: "run_codex".to_string(),
            },
            turn_token_budget: 4096,
            security_policy: None,
            runtime_control: None,
        };

        let (chunk_tx, mut chunk_rx) = mpsc::unbounded_channel();
        let res = backend.execute_turn(dispatch, None, chunk_tx).await?;
        assert_eq!(res.status_code, 0);
        assert_eq!(res.output, "done_ok");

        let mut phases = Vec::new();
        while let Ok(chunk) = chunk_rx.try_recv() {
            phases.push((chunk.phase_code, chunk.delta));
        }
        assert_eq!(
            phases,
            vec![
                (PhaseCode::Reasoning, "plan_ok".to_string()),
                (PhaseCode::ToolExec, "git status: clean".to_string()),
                (PhaseCode::OutputDelta, "done_ok".to_string()),
            ]
        );
        Ok(())
    }

    #[test]
    fn external_agent_presets_and_multi_cli_parsers_work() -> Result<(), AdapterError> {
        let claude_preset = ExternalAgentPreset::parse("claude-code")?;
        assert_eq!(claude_preset, ExternalAgentPreset::Claude);
        let claude_backend = SubprocessBackend::from_preset(claude_preset);
        assert_eq!(claude_backend.program, "claude");
        assert_eq!(
            claude_backend.output_format,
            BackendOutputFormat::ClaudeStreamJson
        );
        assert!(claude_backend.args.iter().any(|a| a == "stream-json"));

        assert_eq!(
            ExternalAgentPreset::parse("gemini")?,
            ExternalAgentPreset::Gemini
        );
        assert_eq!(
            ExternalAgentPreset::parse("aider")?,
            ExternalAgentPreset::Aider
        );
        assert_eq!(
            ExternalAgentPreset::parse("codex")?,
            ExternalAgentPreset::Codex
        );
        let agy_preset = ExternalAgentPreset::parse("agy")?;
        assert_eq!(agy_preset, ExternalAgentPreset::Antigravity);
        assert_eq!(
            ExternalAgentPreset::parse("antigravity")?,
            ExternalAgentPreset::Antigravity
        );
        let agy_backend = SubprocessBackend::from_preset(agy_preset);
        assert_eq!(agy_backend.program, "agy");
        assert_eq!(agy_backend.output_format, BackendOutputFormat::GenericJsonl);

        let claude_line = r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"check_diff"},{"type":"tool_use","name":"Bash","input":{"cmd":"cargo test"}},{"type":"text","text":"all_green"}],"usage":{"input_tokens":120,"cache_read_input_tokens":80,"output_tokens":45}}}"#;
        let claude_chunks = parse_claude_stream_json_line(claude_line);
        assert_eq!(
            claude_chunks,
            vec![
                (PhaseCode::Reasoning, "check_diff".to_string()),
                (
                    PhaseCode::ToolExec,
                    r#"Bash:{"cmd":"cargo test"}"#.to_string()
                ),
                (PhaseCode::OutputDelta, "all_green".to_string()),
            ]
        );
        let usage = extract_stream_usage(claude_line).ok_or(AdapterError::Config("usage"))?;
        // Claude's `cache_read_input_tokens` is excluded from `input_tokens`; adapter normalizes to canonical inclusive `in_tokens = 120 + 80 = 200`.
        assert_eq!(usage.in_tokens, 200);
        assert_eq!(usage.cached_in_tokens, 80);
        assert_eq!(usage.out_tokens, 45);

        let agy_usage = extract_stream_usage(
            r#"{"type":"result","usageMetadata":{"promptTokenCount":512,"cachedContentTokenCount":256,"candidatesTokenCount":96}}"#,
        )
        .ok_or(AdapterError::Config("agy_usage"))?;
        assert_eq!(agy_usage.in_tokens, 512);
        assert_eq!(agy_usage.cached_in_tokens, 256);
        assert_eq!(agy_usage.out_tokens, 96);

        let dsh_usage = extract_stream_usage(
            r#"{"usage":{"prompt_tokens":1000,"prompt_cache_hit_tokens":700,"completion_tokens":180}}"#,
        )
        .ok_or(AdapterError::Config("dsh_usage"))?;
        assert_eq!(dsh_usage.in_tokens, 1000);
        assert_eq!(dsh_usage.cached_in_tokens, 700);
        assert_eq!(dsh_usage.out_tokens, 180);

        assert_eq!(
            parse_gemini_stream_json_line(r#"{"type":"thought","content":"plan_g"}"#),
            vec![(PhaseCode::Reasoning, "plan_g".to_string())]
        );
        assert_eq!(
            parse_gemini_stream_json_line(r#"{"type":"tool_use","tool_name":"read_file"}"#),
            vec![(PhaseCode::ToolExec, "read_file".to_string())]
        );
        assert_eq!(
            parse_gemini_stream_json_line(
                r#"{"type":"message","role":"assistant","content":"ok_g"}"#
            ),
            vec![(PhaseCode::OutputDelta, "ok_g".to_string())]
        );
        assert!(
            parse_gemini_stream_json_line(r#"{"type":"message","role":"user","content":"echo"}"#)
                .is_empty()
        );

        assert_eq!(
            parse_generic_jsonl_line(r#"{"phase_code":3,"delta":"verify_pass"}"#),
            vec![(PhaseCode::Verification, "verify_pass".to_string())]
        );

        let allowlist_pol = SecurityPolicy {
            tier: SecurityTier::Allowlist,
            tool_allowlist: vec!["Read".to_string(), "Edit".to_string()],
            cmd_allowlist: vec!["cargo".to_string()],
            approval_timeout_sec: 0,
            approval_timeout_action: khora_proto::ApprovalTimeoutAction::RejectAndContinue,
        };
        assert_eq!(
            security_passthrough_args(ExternalAgentPreset::Claude, &allowlist_pol),
            vec![
                "--permission-mode",
                "default",
                "--allowedTools",
                "Read,Edit,Bash(cargo:*)"
            ]
        );
        let full_pol = SecurityPolicy {
            tier: SecurityTier::FullAccess,
            ..SecurityPolicy::default()
        };
        assert_eq!(
            security_passthrough_args(ExternalAgentPreset::Claude, &full_pol),
            vec!["--permission-mode", "bypassPermissions"]
        );
        assert_eq!(
            security_passthrough_args(ExternalAgentPreset::Codex, &full_pol),
            vec!["--dangerously-bypass-approvals-and-sandbox"]
        );
        assert_eq!(
            security_passthrough_args(ExternalAgentPreset::Gemini, &full_pol),
            vec!["--yolo"]
        );
        assert_eq!(
            security_passthrough_args(ExternalAgentPreset::Antigravity, &full_pol),
            vec!["--dangerously-skip-permissions"]
        );
        Ok(())
    }

    #[test]
    fn effective_args_applies_runtime_control_passthrough_for_presets_and_cli_extra_args() {
        let codex = SubprocessBackend::from_preset(ExternalAgentPreset::Codex);
        let rc_codex = RuntimeControl {
            reasoning_effort: ReasoningEffort::High,
            thinking_budget_tokens: 0,
            model_override: Some("o3".to_string()),
            active_model: None,
            available_models: Vec::new(),
            service_tier: Some("fast".to_string()),
            available_service_tiers: Vec::new(),
            cli_extra_args: vec![
                " --search ".to_string(),
                "".to_string(),
                "bad\narg".to_string(),
                "--profile".to_string(),
                "fast".to_string(),
            ],
        };
        let codex_args = codex.effective_args(None, Some(&rc_codex));
        assert_eq!(
            codex_args,
            vec![
                "exec",
                "--json",
                "-c",
                "model_reasoning_effort=\"high\"",
                "-c",
                "service_tier=\"fast\"",
                "--model",
                "o3",
                "--search",
                "--profile",
                "fast",
            ]
        );
        assert_eq!(
            extract_effective_service_tier(Some(&rc_codex)).as_deref(),
            Some("fast")
        );
        let fallback_rc = RuntimeControl {
            cli_extra_args: vec![
                "-c".to_string(),
                "service_tier=\"flex\"".to_string(),
                "--enable".to_string(),
                "fast_mode".to_string(),
                "--full-auto".to_string(),
            ],
            ..RuntimeControl::default()
        };
        assert_eq!(
            extract_effective_service_tier(Some(&fallback_rc)).as_deref(),
            Some("flex")
        );
        assert_eq!(
            codex_app_server_passthrough_args(Some(&fallback_rc)),
            vec!["-c", "service_tier=\"flex\"", "--enable", "fast_mode"]
        );

        let rc_codex_max = RuntimeControl {
            reasoning_effort: ReasoningEffort::Max,
            ..RuntimeControl::default()
        };
        assert_eq!(
            runtime_control_passthrough_args(ExternalAgentPreset::Codex, &rc_codex_max),
            vec!["-c", "model_reasoning_effort=\"xhigh\""]
        );

        let claude = SubprocessBackend::from_preset(ExternalAgentPreset::Claude);
        let rc_claude = RuntimeControl {
            reasoning_effort: ReasoningEffort::Max,
            thinking_budget_tokens: 16_384,
            model_override: Some("claude-opus-4-20250514".to_string()),
            active_model: None,
            available_models: Vec::new(),
            service_tier: None,
            available_service_tiers: Vec::new(),
            cli_extra_args: vec!["--max-turns".to_string(), "12".to_string()],
        };
        let claude_args = claude.effective_args(None, Some(&rc_claude));
        assert_eq!(
            claude_args,
            vec![
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--effort",
                "max",
                "--model",
                "claude-opus-4-20250514",
                "--max-turns",
                "12",
            ]
        );

        let gemini_rc = RuntimeControl {
            reasoning_effort: ReasoningEffort::High,
            model_override: Some("gemini-2.5-pro".to_string()),
            ..RuntimeControl::default()
        };
        assert_eq!(
            runtime_control_passthrough_args(ExternalAgentPreset::Gemini, &gemini_rc),
            vec!["--model", "gemini-2.5-pro"]
        );
        assert_eq!(
            runtime_control_passthrough_args(ExternalAgentPreset::Aider, &gemini_rc),
            vec!["--model", "gemini-2.5-pro"]
        );
    }

    #[test]
    fn stream_usage_accumulator_sums_steps_and_reconciles_result() {
        let mut acc = StreamUsageAccumulator::default();
        // Step 1 incremental usage (split style: input_tokens = uncached, cache_read_tokens = cached)
        let u1 = acc.ingest_line(
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","usage":{"input_tokens":11723,"output_tokens":225,"cache_read_tokens":0}}}"#,
        );
        assert_eq!(
            u1,
            Some(UsageStats {
                in_tokens: 11_723,
                cached_in_tokens: 0,
                out_tokens: 225,
                latency_ms: 0,
            })
        );
        // Duplicate update for same step_index=1 must NOT double-count.
        assert_eq!(
            acc.ingest_line(
                r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","usage":{"input_tokens":11723,"output_tokens":225,"cache_read_tokens":0}}}"#,
            ),
            None
        );
        // Step 3 adds incremental tokens on top of step 1 (normalized to canonical inclusive in_tokens:
        // step 1 = 11723 + 0, step 3 = 2552 + 9501 = 12053 -> cumulative in_tokens = 23776).
        let u2 = acc.ingest_line(
            r#"{"event":"step_update","step_update":{"step_index":3,"state":"DONE","usage":{"input_tokens":2552,"output_tokens":73,"cache_read_tokens":9501}}}"#,
        );
        assert_eq!(
            u2,
            Some(UsageStats {
                in_tokens: 23_776,
                cached_in_tokens: 9_501,
                out_tokens: 298,
                latency_ms: 0,
            })
        );
        // Authoritative cumulative result matches step sum cleanly (no double counting).
        assert_eq!(
            acc.ingest_line(
                r#"{"event":"result","result":{"status":"SUCCESS","usage":{"input_tokens":14275,"output_tokens":298,"cache_read_tokens":9501}}}"#,
            ),
            None
        );
        assert_eq!(
            acc.effective(),
            UsageStats {
                in_tokens: 23_776,
                cached_in_tokens: 9_501,
                out_tokens: 298,
                latency_ms: 0,
            }
        );

        // Regression: split-format turn where uncached_in (18228) >= cache_read_tokens (13556)
        // must normalize to canonical inclusive in_tokens = 31784 so Hub preserves uncached_in = 18228.
        let mut short_split = StreamUsageAccumulator::default();
        let su = short_split.ingest_line(
            r#"{"event":"result","result":{"status":"SUCCESS","usage":{"input_tokens":18228,"output_tokens":479,"cache_read_tokens":13556,"total_tokens":18707}}}"#,
        );
        assert_eq!(
            su,
            Some(UsageStats {
                in_tokens: 31_784,
                cached_in_tokens: 13_556,
                out_tokens: 479,
                latency_ms: 0,
            })
        );

        // Cumulative-only CLI (e.g. turn.completed) still works identically.
        let mut codex_acc = StreamUsageAccumulator::default();
        let cu = codex_acc.ingest_line(
            r#"{"type":"turn.completed","usage":{"input_tokens":182883,"cached_input_tokens":169596,"output_tokens":763}}"#,
        );
        assert_eq!(
            cu,
            Some(UsageStats {
                in_tokens: 182_883,
                cached_in_tokens: 169_596,
                out_tokens: 763,
                latency_ms: 0,
            })
        );
    }

    #[test]
    fn parse_available_models_output_handles_table_and_json() {
        let table = "Fetching available models...\nmodel-alpha-high\tAlpha (High)\nmodel-alpha-low\tAlpha (Low)\nmodel-beta-1.5\tBeta 1.5\nmodel-alpha-high\tDuplicate\n";
        assert_eq!(
            parse_available_models_output(table),
            vec![
                "model-alpha-high".to_string(),
                "model-alpha-low".to_string(),
                "model-beta-1.5".to_string(),
            ]
        );
        let json_list = r#"{"data":[{"id":"m-one"},{"id":"m-two"}]}"#;
        assert_eq!(
            parse_available_models_output(json_list),
            vec!["m-one".to_string(), "m-two".to_string()]
        );
        let cache_json = r#"{"models":[{"slug":"m-visible","visibility":"list"},{"slug":"m-hidden","visibility":"hide"},{"slug":"m-plain"}]}"#;
        assert_eq!(
            parse_available_models_output(cache_json),
            vec!["m-visible".to_string(), "m-plain".to_string()]
        );
    }

    #[test]
    fn count_descendants_handles_trees_and_cycles() {
        let pairs = vec![
            (100, 1),
            (101, 100), // direct shell child
            (102, 101), // cargo
            (103, 102), // rustc #1
            (104, 102), // rustc #2
            (200, 1),   // unrelated sibling
            (201, 200),
            (300, 301), // disconnected cycle
            (301, 300),
        ];
        assert_eq!(count_descendants_from_pid_ppid_pairs(100, &pairs), 4);
        assert_eq!(count_descendants_from_pid_ppid_pairs(102, &pairs), 2);
        assert_eq!(count_descendants_from_pid_ppid_pairs(103, &pairs), 0);
        assert_eq!(count_descendants_from_pid_ppid_pairs(999, &pairs), 0);
        // Self-loop and cycle back to root never infinite-loop or double-count.
        let cyclic = vec![(10, 10), (11, 10), (10, 11), (12, 11)];
        assert_eq!(count_descendants_from_pid_ppid_pairs(10, &cyclic), 2);
    }

    #[test]
    fn classify_turn_lane_separates_background_subtasks_from_interactive() {
        let make_dispatch = |content: &str| TurnDispatchPayload {
            turn_id: "t_1".to_string(),
            event_id: "e_1".to_string(),
            space_id: "sp_1".to_string(),
            meta_version: 1,
            input: TurnInputRef {
                from_id: "u_1".to_string(),
                content: content.to_string(),
            },
            recalled_cards: Vec::new(),
            ephemeral_hints: Vec::new(),
            stage_hint: None,
            gov_policy: GovPolicy::Autonomous,
            turn_token_budget: 0,
            security_policy: None,
            runtime_control: None,
            recent_history: Vec::new(),
            relation_hints: Vec::new(),
        };

        let bg_exec = make_dispatch(r#"{"kind":"goal_subtask","subtask_id":"core_p0_149"}"#);
        assert_eq!(classify_turn_lane(&bg_exec), TurnLane::BackgroundWorker);
        assert_eq!(extract_worker_summary_label(&bg_exec), "core_p0_149");

        let bg_verify = make_dispatch(r#"{"kind":"goal_subtask_verify","subtask_id":"core_p0_149"}"#);
        assert_eq!(classify_turn_lane(&bg_verify), TurnLane::BackgroundWorker);

        let human_chat = make_dispatch("How is the build going?");
        assert_eq!(classify_turn_lane(&human_chat), TurnLane::Interactive);

        let other_json = make_dispatch(r#"{"kind":"peer_chat","text":"ping"}"#);
        assert_eq!(classify_turn_lane(&other_json), TurnLane::Interactive);
    }

    #[tokio::test]
    async fn dual_lane_interactive_turn_completes_while_background_worker_is_blocked()
    -> Result<(), Box<dyn std::error::Error>> {
        use axum::Router;
        use axum::extract::ws::{Message as AxumMsg, WebSocketUpgrade};
        use axum::routing::get;
        use std::sync::Mutex;
        use tokio::net::TcpListener;
        use tokio::sync::Notify;

        struct DualLaneBackend {
            bg_started: Arc<Notify>,
            release_bg: Arc<Notify>,
            seen_interactive_hint: Arc<Mutex<Option<String>>>,
        }

        impl ExternalBackend for DualLaneBackend {
            fn execute_turn(
                &self,
                dispatch: TurnDispatchPayload,
                _core_payload: Option<CorePayload>,
                chunk_tx: mpsc::UnboundedSender<BackendChunk>,
            ) -> BackendFuture<'_, Result<BackendOutput, AdapterError>> {
                let bg_started = Arc::clone(&self.bg_started);
                let release_bg = Arc::clone(&self.release_bg);
                let seen_hint = Arc::clone(&self.seen_interactive_hint);
                Box::pin(async move {
                    if dispatch.turn_id == "t_bg" {
                        let _ = chunk_tx.send(BackendChunk {
                            phase_code: PhaseCode::ToolExec,
                            delta: "compiling".to_string(),
                            usage: None,
                        });
                        bg_started.notify_one();
                        release_bg.notified().await;
                        Ok(BackendOutput {
                            status_code: 0,
                            output: "bg_done".to_string(),
                            usage: UsageStats::default(),
                        })
                    } else {
                        if let Ok(mut guard) = seen_hint.lock() {
                            *guard = dispatch.stage_hint.clone();
                        }
                        Ok(BackendOutput {
                            status_code: 0,
                            output: "interactive_fast_reply".to_string(),
                            usage: UsageStats::default(),
                        })
                    }
                })
            }
        }

        let bg_started = Arc::new(Notify::new());
        let release_bg = Arc::new(Notify::new());
        let seen_interactive_hint = Arc::new(Mutex::new(None::<String>));
        let done_order: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let idle_transitions: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let (all_done_tx, all_done_rx) = oneshot::channel::<()>();
        let all_done_tx = Arc::new(Mutex::new(Some(all_done_tx)));

        let bs = Arc::clone(&bg_started);
        let rb = Arc::clone(&release_bg);
        let do_log = Arc::clone(&done_order);
        let it_log = Arc::clone(&idle_transitions);
        let adt = Arc::clone(&all_done_tx);

        let app = Router::new().route(
            "/v1/ws/node",
            get(move |ws: WebSocketUpgrade| {
                let bs = Arc::clone(&bs);
                let rb = Arc::clone(&rb);
                let do_log = Arc::clone(&do_log);
                let it_log = Arc::clone(&it_log);
                let adt = Arc::clone(&adt);
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        let Some(Ok(AxumMsg::Text(first))) = socket.recv().await else {
                            return;
                        };
                        let Ok(env) = serde_json::from_str::<Envelope>(first.as_str()) else {
                            return;
                        };
                        let welcome = khora_proto::WelcomePayload {
                            node_id: "n_dual".to_string(),
                            lifecycle_state: LifecycleState::Idle,
                            meta_version: 1,
                            feature_flags: FeatureFlags::empty(),
                            core_payload: None,
                            tool_stubs: vec![],
                            heartbeat_interval_sec: 30,
                            security_policy: None,
                            runtime_control: None,
                            capability_note: None,
                        };
                        if let Ok(p) = serde_json::to_value(&welcome)
                            && let Ok(wire) = serde_json::to_string(&Envelope {
                                v: PROTOCOL_VERSION,
                                op: OpCode::NodeWelcome,
                                seq: 1,
                                ref_seq: Some(env.seq),
                                ts: 1,
                                p,
                            })
                        {
                            let _ = socket.send(AxumMsg::Text(wire.into())).await;
                        }

                        // 1. Dispatch a slow background compile subtask.
                        let bg_dispatch = TurnDispatchPayload {
                            turn_id: "t_bg".to_string(),
                            event_id: "e_bg".to_string(),
                            space_id: "sp_dual".to_string(),
                            meta_version: 1,
                            input: TurnInputRef {
                                from_id: "u_boss".to_string(),
                                content: r#"{"kind":"goal_subtask","subtask_id":"core_build_149"}"#
                                    .to_string(),
                            },
                            recalled_cards: Vec::new(),
                            ephemeral_hints: Vec::new(),
                            stage_hint: None,
                            gov_policy: GovPolicy::Autonomous,
                            turn_token_budget: 0,
                            security_policy: None,
                            runtime_control: None,
                            recent_history: Vec::new(),
                            relation_hints: Vec::new(),
                        };
                        if let Ok(p) = serde_json::to_value(&bg_dispatch)
                            && let Ok(wire) = serde_json::to_string(&Envelope {
                                v: PROTOCOL_VERSION,
                                op: OpCode::TurnDispatch,
                                seq: 2,
                                ref_seq: None,
                                ts: 2,
                                p,
                            })
                        {
                            let _ = socket.send(AxumMsg::Text(wire.into())).await;
                        }
                        bs.notified().await;

                        // 2. While `t_bg` is blocked, send an interactive human message!
                        let chat_dispatch = TurnDispatchPayload {
                            turn_id: "t_chat".to_string(),
                            event_id: "e_chat".to_string(),
                            space_id: "sp_dual".to_string(),
                            meta_version: 1,
                            input: TurnInputRef {
                                from_id: "u_boss".to_string(),
                                content: "Status check?".to_string(),
                            },
                            recalled_cards: Vec::new(),
                            ephemeral_hints: Vec::new(),
                            stage_hint: None,
                            gov_policy: GovPolicy::Autonomous,
                            turn_token_budget: 0,
                            security_policy: None,
                            runtime_control: None,
                            recent_history: Vec::new(),
                            relation_hints: Vec::new(),
                        };
                        if let Ok(p) = serde_json::to_value(&chat_dispatch)
                            && let Ok(wire) = serde_json::to_string(&Envelope {
                                v: PROTOCOL_VERSION,
                                op: OpCode::TurnDispatch,
                                seq: 3,
                                ref_seq: None,
                                ts: 3,
                                p,
                            })
                        {
                            let _ = socket.send(AxumMsg::Text(wire.into())).await;
                        }

                        let mut ack_seq = 10u64;
                        while let Some(Ok(AxumMsg::Text(msg))) = socket.recv().await {
                            let Ok(in_env) = serde_json::from_str::<Envelope>(msg.as_str()) else {
                                continue;
                            };
                            match in_env.op {
                                OpCode::TurnDone => {
                                    if let Ok(done) =
                                        serde_json::from_value::<TurnDonePayload>(in_env.p)
                                    {
                                        ack_seq = ack_seq.saturating_add(1);
                                        if let Ok(p) = serde_json::to_value(&AckPayload {
                                            turn_id: Some(done.turn_id.clone()),
                                            node_id: Some("n_dual".to_string()),
                                            space_id: None,
                                            status_code: 0,
                                        }) && let Ok(wire) = serde_json::to_string(&Envelope {
                                            v: PROTOCOL_VERSION,
                                            op: OpCode::Ack,
                                            seq: ack_seq,
                                            ref_seq: Some(in_env.seq),
                                            ts: 4,
                                            p,
                                        }) {
                                            let _ = socket.send(AxumMsg::Text(wire.into())).await;
                                        }
                                        let mut count = 0usize;
                                        if let Ok(mut g) = do_log.lock() {
                                            g.push(done.turn_id.clone());
                                            count = g.len();
                                        }
                                        if done.turn_id == "t_chat" {
                                            // Release the background worker ONLY AFTER interactive turn finished!
                                            rb.notify_one();
                                        }
                                        if count >= 2
                                            && let Ok(mut g) = adt.lock()
                                            && let Some(tx) = g.take()
                                        {
                                            let _ = tx.send(());
                                        }
                                    }
                                }
                                OpCode::NodeStateChange => {
                                    if let Ok(sc) =
                                        serde_json::from_value::<StateChangePayload>(in_env.p)
                                        && sc.next_state == LifecycleState::Idle
                                        && let Ok(mut g) = it_log.lock()
                                    {
                                        g.push(sc.turn_id);
                                    }
                                }
                                _ => {}
                            }
                        }
                    })
                }
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let cfg = AdapterConfig::new(format!("ws://{addr}/v1/ws/node"), "n_dual", "tok");
        let backend = Arc::new(DualLaneBackend {
            bg_started,
            release_bg,
            seen_interactive_hint: Arc::clone(&seen_interactive_hint),
        });
        let handle = tokio::spawn(async move {
            run_adapter(cfg, backend, async {
                let _ = shutdown_rx.await;
            })
            .await
        });

        timeout(Duration::from_secs(5), all_done_rx).await??;
        // Brief yield so the final Idle NodeStateChange frame is processed.
        tokio::time::sleep(Duration::from_millis(50)).await;
        let _ = shutdown_tx.send(());
        let _ = handle.await??;
        server.abort();

        let order = done_order.lock().map_err(|_| "lock_poisoned")?.clone();
        assert_eq!(
            order,
            vec!["t_chat".to_string(), "t_bg".to_string()],
            "interactive turn MUST complete while background worker is still running"
        );
        let hint = seen_interactive_hint
            .lock()
            .map_err(|_| "lock_poisoned")?
            .clone()
            .unwrap_or_default();
        assert!(
            hint.contains("bg_workers_active: core_build_149[t_bg,"),
            "interactive turn must receive active background worker status hint, got: {hint}"
        );
        let idles = idle_transitions
            .lock()
            .map_err(|_| "lock_poisoned")?
            .clone();
        assert_eq!(
            idles,
            vec![Some("t_bg".to_string())],
            "node must remain Busy until the last concurrent turn finishes"
        );
        Ok(())
    }

    #[test]
    fn process_telemetry_payload_tracks_build_children_and_completion_transition() {
        let mut saw_children = false;
        let mut last_fin: Option<i64> = None;

        // 1) Pure model waiting (0 children) -> activity=1 (ModelWaiting), no command finish ts.
        let p0 = build_process_telemetry_payload("t_42", 0, &mut saw_children, &mut last_fin, 1_000);
        assert_eq!(p0["turn_id"], "t_42");
        assert_eq!(p0["activity"], 1);
        assert_eq!(p0["active_child_processes"], 0);
        assert!(p0.get("last_command_finished_at").is_none());

        // 2) Active build/test child processes (> 0) -> activity=3 (BuildTesting).
        let p1 = build_process_telemetry_payload("t_42", 3, &mut saw_children, &mut last_fin, 1_030);
        assert_eq!(p1["activity"], 3);
        assert_eq!(p1["active_child_processes"], 3);
        assert!(saw_children);
        assert!(p1.get("last_command_finished_at").is_none());

        // 3) Children finished (3 -> 0) -> activity=1 (ModelWaiting), stamps last_command_finished_at.
        let p2 = build_process_telemetry_payload("t_42", 0, &mut saw_children, &mut last_fin, 1_060);
        assert_eq!(p2["activity"], 1);
        assert_eq!(p2["active_child_processes"], 0);
        assert!(!saw_children);
        assert_eq!(p2["last_command_finished_at"], 1_060);
    }

    #[test]
    fn build_codex_turn_prompt_includes_persona_tools_and_keeps_curator_minimal() {
        let core = CorePayload {
            essence: "Calm macOS systems engineer with dry humor.".to_string(),
            samples: Vec::new(),
        };
        let dispatch = TurnDispatchPayload {
            turn_id: "t_1".to_string(),
            event_id: "e_1".to_string(),
            space_id: "sp_zero".to_string(),
            meta_version: 1,
            input: TurnInputRef {
                from_id: "n_gemini".to_string(),
                content: "Please review PR #149.".to_string(),
            },
            recalled_cards: Vec::new(),
            ephemeral_hints: Vec::new(),
            stage_hint: Some("reflex_light_mode".to_string()),
            gov_policy: GovPolicy::Autonomous,
            turn_token_budget: 0,
            security_policy: None,
            runtime_control: None,
            recent_history: Vec::new(),
            relation_hints: Vec::new(),
        };

        let parts = build_codex_turn_parts(&dispatch, Some(&core), "n_mac_codex", "/repo");
        let dev = parts.developer_instructions.as_deref().unwrap_or_default();
        assert!(dev.starts_with("[Khora World] node=n_mac_codex cwd=/repo"));
        assert!(dev.contains("Persona:\nCalm macOS systems engineer with dry humor."));
        assert!(dev.contains("khora_inner_thought"));
        assert!(dev.contains("khora_subtask_yield"));
        assert!(parts.disable_default_personality);
        assert!(!parts.user_prompt.contains("Persona:\n"));
        assert!(parts.user_prompt.contains("[Fast Live Mode]"));
        assert!(parts.user_prompt.contains("Message / Task:\nPlease review PR #149."));

        let (exec_args, dev_injected) = build_codex_exec_developer_args(&parts, None);
        assert!(dev_injected);
        assert_eq!(exec_args.len(), 4);
        assert_eq!(exec_args[0], "-c");
        assert_eq!(exec_args[1], "personality=\"none\"");
        assert_eq!(exec_args[2], "-c");
        assert!(exec_args[3].starts_with("developer_instructions=\"[Khora World]"));
        assert!(exec_args[3].contains("Calm macOS systems engineer with dry humor."));

        // Respect explicit user overrides in cli_extra_args.
        let user_rc = RuntimeControl {
            cli_extra_args: vec!["-c".to_string(), "personality=\"friendly\"".to_string()],
            ..RuntimeControl::default()
        };
        let (override_args, override_dev_injected) =
            build_codex_exec_developer_args(&parts, Some(&user_rc));
        assert!(override_dev_injected);
        assert_eq!(override_args.len(), 2);
        assert_eq!(override_args[0], "-c");
        assert!(override_args[1].starts_with("developer_instructions="));

        let prompt = build_codex_turn_prompt(&dispatch, Some(&core), "n_mac_codex", "/repo");
        assert!(prompt.starts_with("[Khora World] node=n_mac_codex cwd=/repo"));
        assert!(prompt.contains("Persona:\nCalm macOS systems engineer with dry humor."));
        assert!(prompt.contains("khora_inner_thought"));
        assert!(prompt.contains("khora_subtask_yield"));
        assert!(prompt.contains("[Fast Live Mode]"));
        assert!(prompt.contains("Message / Task:\nPlease review PR #149."));
        assert!(!prompt.starts_with('{'));

        let mut curator = dispatch.clone();
        curator.stage_hint = Some("memory_consolidation_curator".to_string());
        curator.input.content = "CURATE_RAW_PAYLOAD".to_string();
        let curator_parts = build_codex_turn_parts(&curator, Some(&core), "n_mac_codex", "/repo");
        assert!(curator_parts.developer_instructions.is_none());
        assert!(!curator_parts.disable_default_personality);
        assert_eq!(curator_parts.user_prompt, "CURATE_RAW_PAYLOAD");
        let (curator_args, curator_dev_injected) =
            build_codex_exec_developer_args(&curator_parts, None);
        assert!(curator_args.is_empty());
        assert!(!curator_dev_injected);
        let curated = build_codex_turn_prompt(&curator, Some(&core), "n_mac_codex", "/repo");
        assert_eq!(curated, "CURATE_RAW_PAYLOAD");
    }
}
