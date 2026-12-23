//! Lightweight pure-API Khora execution node shell (`khora-node`, zero Python).
//!
//! Connects to `khorad` over `WS /v1/ws/node` with `NodeKind::ApiShell (0)`,
//! enforces prefix-cache-friendly immutable `CorePayload` assembly, supports
//! `op=105` hot refresh, and triggers automatic `reason_code=201` quota stop-loss.

pub mod providers;
pub mod tools;

use std::collections::{HashMap, VecDeque};
use std::env;
use std::fmt;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::join_all;
use futures_util::{SinkExt, StreamExt};
use khora_discovery::{
    DEFAULT_DISCOVER_TIMEOUT_MS, discover_first_hub_ws_url, is_env_flag_enabled,
};
use khora_proto::{
    AckPayload, ApprovalTimeoutAction, CorePayload, Envelope, ErrCode, ErrorBody, FeatureFlags,
    HeartbeatPayload, HistoryRole, LifecycleState, MetaSyncPayload, NodeKind, OpCode,
    PROTOCOL_VERSION, PhaseCode, ReasonCode, RegisterPayload, RuntimeControl, SecurityPolicy,
    SecurityTier, StateChangePayload, ToolExecReqPayload, ToolExecResPayload, ToolMountReqPayload,
    ToolMountResPayload, ToolStub, TurnChunkPayload, TurnDispatchPayload, TurnDonePayload,
    UsageStats,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Interval, MissedTickBehavior, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

pub use providers::{
    ANTHROPIC_API_VERSION, AnthropicProvider, ChatMessage, LlmProvider, LlmResponse, LlmToolCall,
    LlmToolDef, OpenAiCompatProvider, PlatformPreset, ProviderError, ProviderFuture, ProviderSpec,
    ThinkTagSplitter, WireFormat, build_provider, build_provider_with_env,
    normalize_anthropic_messages_url, normalize_completions_url, parse_reasoning_effort,
    world_tool_def,
};
pub use tools::{
    DEFAULT_CMD_MAX_BYTES, DEFAULT_CMD_TIMEOUT_MS, DEFAULT_HTTP_MAX_BYTES, DEFAULT_HTTP_TIMEOUT_MS,
    DEFAULT_MAX_LIST_ENTRIES, DEFAULT_MAX_READ_BYTES, DEFAULT_MAX_SEARCH_RESULTS,
    DEFAULT_MAX_WRITE_BYTES, SandboxConfig, SandboxToolExecutor, TOOL_CMD_EXEC, TOOL_FS_LIST,
    TOOL_FS_PATCH, TOOL_FS_READ, TOOL_FS_SEARCH, TOOL_FS_WRITE, TOOL_HTTP_GET,
};

/// Maximum bounded tool-call hops permitted within a single turn.
pub const MAX_TOOL_HOPS: usize = 4;

const STOP_LOSS_ACK_TIMEOUT: Duration = Duration::from_secs(1);

/// Typed error returned by `khora-node`.
#[derive(Debug)]
pub enum NodeError {
    Config(&'static str),
    WebSocket(String),
    Protocol(ErrCode),
    Serialization(String),
    Provider(ProviderError),
    Closed,
}

impl fmt::Display for NodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(key) => write!(f, "config:{key}"),
            Self::WebSocket(msg) => write!(f, "ws:{msg}"),
            Self::Protocol(code) => write!(f, "proto:{code}"),
            Self::Serialization(msg) => write!(f, "serde:{msg}"),
            Self::Provider(err) => write!(f, "provider:{err}"),
            Self::Closed => write!(f, "closed"),
        }
    }
}

impl std::error::Error for NodeError {}

impl From<ProviderError> for NodeError {
    fn from(err: ProviderError) -> Self {
        Self::Provider(err)
    }
}

/// Connection, identity, and local quota settings for `khora-node`.
#[derive(Debug, Clone)]
pub struct NodeConfig {
    pub hub_ws_url: String,
    pub node_id: String,
    pub token: String,
    pub local_tools: Vec<String>,
    pub work_dir: Option<PathBuf>,
    pub daily_token_quota: Option<u64>,
    pub heartbeat_interval_override_sec: Option<u32>,
    /// Optional agent self-declared [`SecurityPolicy`] sent on `op=101` (`NodeRegister`).
    pub security_policy: Option<SecurityPolicy>,
}

impl NodeConfig {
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
            local_tools: SandboxToolExecutor::supported_tools(),
            work_dir: None,
            daily_token_quota: None,
            heartbeat_interval_override_sec: None,
            security_policy: None,
        }
    }

    /// Sets the agent self-declared [`SecurityPolicy`] sent during registration (`op=101`).
    #[must_use]
    pub fn with_security_policy(mut self, policy: SecurityPolicy) -> Self {
        self.security_policy = Some(policy);
        self
    }

    /// Loads settings from `KHORA_HUB_WS_URL`, `KHORA_NODE_ID`, `KHORA_TOKEN`, optional
    /// `KHORA_WORK_DIR`, `KHORA_DAILY_TOKEN_QUOTA`, `KHORA_SECURITY_TIER`, and optional LAN mDNS discovery.
    pub fn from_env() -> Result<Self, NodeError> {
        let explicit_url = env::var("KHORA_HUB_WS_URL").ok();
        let mdns_discover = is_env_flag_enabled(env::var("KHORA_MDNS_DISCOVER").ok().as_deref());
        let timeout_ms = env::var("KHORA_MDNS_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_DISCOVER_TIMEOUT_MS);
        let hub_ws_url = resolve_hub_ws_url(explicit_url.as_deref(), mdns_discover, || {
            discover_first_hub_ws_url(Duration::from_millis(timeout_ms))
                .map_err(|_| NodeError::Config("KHORA_HUB_WS_URL"))
        })?;
        let node_id = env::var("KHORA_NODE_ID")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .ok_or(NodeError::Config("KHORA_NODE_ID"))?;
        let token = env::var("KHORA_TOKEN")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .ok_or(NodeError::Config("KHORA_TOKEN"))?;
        let daily_token_quota = match env::var("KHORA_DAILY_TOKEN_QUOTA") {
            Ok(raw) if !raw.trim().is_empty() => {
                let parsed = raw
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| NodeError::Config("KHORA_DAILY_TOKEN_QUOTA"))?;
                if parsed > 0 { Some(parsed) } else { None }
            }
            _ => None,
        };
        let work_dir = env::var("KHORA_WORK_DIR")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let security_policy = parse_node_security_from_env()?;

        let mut cfg = Self::new(hub_ws_url, node_id, token);
        cfg.work_dir = work_dir;
        cfg.daily_token_quota = daily_token_quota;
        cfg.security_policy = security_policy;
        Ok(cfg)
    }
}

fn parse_node_security_from_env() -> Result<Option<SecurityPolicy>, NodeError> {
    let raw_tier = env::var("KHORA_SECURITY_TIER")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let tool_allowlist = env::var("KHORA_TOOL_ALLOWLIST")
        .ok()
        .map(|s| parse_env_list(&s))
        .unwrap_or_default();
    let cmd_allowlist = env::var("KHORA_CMD_ALLOWLIST")
        .ok()
        .map(|s| parse_env_list(&s))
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
            _ => return Err(NodeError::Config("KHORA_SECURITY_TIER")),
        },
    };
    Ok(Some(SecurityPolicy {
        tier,
        tool_allowlist,
        cmd_allowlist,
        approval_timeout_sec: 0,
        approval_timeout_action: ApprovalTimeoutAction::RejectAndContinue,
    }))
}

fn parse_env_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[')
        && let Ok(parsed) = serde_json::from_str::<Vec<String>>(trimmed)
    {
        return parsed;
    }
    trimmed
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Resolves the Hub WebSocket URL: explicit override -> optional LAN mDNS discovery -> local default.
pub fn resolve_hub_ws_url_with_mdns(
    explicit_url: Option<&str>,
    mdns_discover: bool,
) -> Result<String, NodeError> {
    let timeout_ms = env::var("KHORA_MDNS_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_DISCOVER_TIMEOUT_MS);
    resolve_hub_ws_url(explicit_url, mdns_discover, || {
        discover_first_hub_ws_url(Duration::from_millis(timeout_ms))
            .map_err(|_| NodeError::Config("KHORA_HUB_WS_URL"))
    })
}

fn resolve_hub_ws_url<F>(
    explicit_url: Option<&str>,
    mdns_discover: bool,
    discover_fn: F,
) -> Result<String, NodeError>
where
    F: FnOnce() -> Result<Option<String>, NodeError>,
{
    if let Some(url) = explicit_url.map(str::trim).filter(|v| !v.is_empty()) {
        return Ok(url.to_string());
    }
    if mdns_discover {
        return discover_fn()?.ok_or(NodeError::Config("KHORA_HUB_WS_URL"));
    }
    Ok("ws://127.0.0.1:7420/v1/ws/node".to_string())
}

/// Multi-node local launch bundle configuration (`khora-node --config <path>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodesBundleConfig {
    #[serde(default)]
    pub hub_ws_url: Option<String>,
    #[serde(default)]
    pub mdns_discover: Option<bool>,
    pub nodes: Vec<LocalNodeEntry>,
}

/// Independent local node registration entry inside [`NodesBundleConfig`].
/// Upstream LLM platform API keys stay strictly local and are never sent to `khorad`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalNodeEntry {
    pub node_id: String,
    pub token: String,
    pub provider: PlatformPreset,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    pub model: String,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub wire_format: Option<WireFormat>,
    #[serde(default)]
    pub daily_token_quota: Option<u64>,
    #[serde(default)]
    pub work_dir: Option<PathBuf>,
}

impl LocalNodeEntry {
    /// Converts this entry into a transport-only [`ProviderSpec`].
    #[must_use]
    pub fn to_provider_spec(&self, stream: bool) -> ProviderSpec {
        ProviderSpec {
            preset: self.provider,
            base_url: self.base_url.clone(),
            wire_format: self.wire_format,
            api_key: self.api_key.clone(),
            api_key_env: self.api_key_env.clone(),
            model: self.model.clone(),
            stream,
            reasoning_effort: None,
            thinking_budget_tokens: None,
        }
    }
}

impl NodesBundleConfig {
    /// Parses a [`NodesBundleConfig`] from a JSON string.
    pub fn from_json_str(raw: &str) -> Result<Self, NodeError> {
        let parsed: Self =
            serde_json::from_str(raw).map_err(|err| NodeError::Serialization(err.to_string()))?;
        if parsed.nodes.is_empty() {
            return Err(NodeError::Config("nodes"));
        }
        Ok(parsed)
    }

    /// Loads a [`NodesBundleConfig`] from a JSON file path.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, NodeError> {
        let raw = fs::read_to_string(path).map_err(|_| NodeError::Config("KHORA_NODES_CONFIG"))?;
        Self::from_json_str(&raw)
    }
}

/// Per-node execution outcome returned by [`run_nodes_bundle`].
#[derive(Debug)]
pub struct BundleNodeOutcome {
    pub node_id: String,
    pub result: Result<NodeRunSummary, NodeError>,
}

/// Spawns all nodes in [`NodesBundleConfig`] concurrently in a single lightweight process.
/// Each node maintains its own independent WebSocket connection, identity card, prefix cache,
/// and independent quota stop-loss. Exits cleanly once all nodes finish or `shutdown` resolves.
pub async fn run_nodes_bundle<S>(
    bundle: NodesBundleConfig,
    policy: ReconnectPolicy,
    shutdown: S,
) -> Result<Vec<BundleNodeOutcome>, NodeError>
where
    S: Future<Output = ()> + Send,
{
    if bundle.nodes.is_empty() {
        return Err(NodeError::Config("nodes"));
    }

    let mdns_discover = bundle
        .mdns_discover
        .unwrap_or_else(|| is_env_flag_enabled(env::var("KHORA_MDNS_DISCOVER").ok().as_deref()));
    let hub_ws_url = resolve_hub_ws_url_with_mdns(bundle.hub_ws_url.as_deref(), mdns_discover)?;

    let mut prepared = Vec::with_capacity(bundle.nodes.len());
    for entry in bundle.nodes {
        let node_id = entry.node_id.trim().to_string();
        if node_id.is_empty() {
            return Err(NodeError::Config("KHORA_NODE_ID"));
        }
        let token = entry.token.trim().to_string();
        if token.is_empty() {
            return Err(NodeError::Config("KHORA_TOKEN"));
        }
        let provider = build_provider(&entry.to_provider_spec(true))?;
        let mut cfg = NodeConfig::new(hub_ws_url.clone(), node_id.clone(), token);
        cfg.daily_token_quota = entry.daily_token_quota.filter(|&q| q > 0);
        cfg.work_dir = entry.work_dir;
        prepared.push((node_id, cfg, provider));
    }

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let mut handles = Vec::with_capacity(prepared.len());

    for (node_id, cfg, provider) in prepared {
        let mut node_shutdown_rx = shutdown_rx.clone();
        let handle = tokio::spawn(async move {
            let outcome = run_node_with_reconnect(cfg, provider, policy, async move {
                let _ = node_shutdown_rx.wait_for(|&stopped| stopped).await;
            })
            .await;
            BundleNodeOutcome {
                node_id,
                result: outcome,
            }
        });
        handles.push(handle);
    }

    let all_nodes = join_all(handles);
    tokio::pin!(all_nodes);

    let joined = tokio::select! {
        res = &mut all_nodes => res,
        _ = shutdown => {
            let _ = shutdown_tx.send(true);
            all_nodes.await
        }
    };

    let mut outcomes = Vec::with_capacity(joined.len());
    for res in joined {
        match res {
            Ok(outcome) => outcomes.push(outcome),
            Err(_) => outcomes.push(BundleNodeOutcome {
                node_id: String::new(),
                result: Err(NodeError::Closed),
            }),
        }
    }
    Ok(outcomes)
}

/// Cached node metadata synchronized via `op=102` (`NodeWelcome`) and `op=105` (`NodeMetaSync`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CachedNodeMeta {
    pub meta_version: u64,
    pub feature_flags: FeatureFlags,
    pub core_payload: Option<CorePayload>,
    pub tool_stubs: Vec<ToolStub>,
    pub heartbeat_interval_sec: u32,
    pub runtime_control: Option<RuntimeControl>,
}

/// Summary returned when [`run_node`] exits cleanly (shutdown, hub close, or quota stop-loss).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeRunSummary {
    pub cached_meta: CachedNodeMeta,
    pub spent_tokens: u64,
    pub stop_reason: Option<ReasonCode>,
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
pub fn is_retryable_node_error(err: &NodeError) -> bool {
    match err {
        NodeError::WebSocket(_) | NodeError::Closed => true,
        NodeError::Provider(ProviderError::QuotaExhausted) => false,
        NodeError::Protocol(
            ErrCode::AuthInvalid | ErrCode::PermissionDenied | ErrCode::NodeNotFound,
        ) => false,
        NodeError::Config(_)
        | NodeError::Protocol(_)
        | NodeError::Serialization(_)
        | NodeError::Provider(_) => false,
    }
}

/// Builds a prefix-cache-friendly message array for a single turn:
/// 1. Immutable system prefix starting strictly with `core_payload.essence` + `core_payload.samples`.
/// 2. Ephemeral system tail appending `stage_hint`, `ephemeral_hints`, `relation_hints`,
///    bounded `recalled_cards`, and optional JIT-mounted single tool schema (evicted after turn).
/// 3. Bounded sliding `recent_history` messages in chronological order (`user`/`assistant`/`tool`).
/// 4. Current user/space input message.
#[must_use]
pub fn compile_messages(
    core_payload: Option<&CorePayload>,
    turn: &TurnDispatchPayload,
    mounted_tool_schema: Option<&Value>,
) -> Vec<ChatMessage> {
    let mut messages = Vec::with_capacity(3 + turn.recent_history.len());

    // 1. Strictly immutable prefix for maximum KV Prefix Cache hit rate.
    if let Some(core) = core_payload {
        let mut prefix_parts = Vec::with_capacity(1 + core.samples.len());
        if !core.essence.is_empty() {
            prefix_parts.push(core.essence.as_str());
        }
        for sample in &core.samples {
            if !sample.is_empty() {
                prefix_parts.push(sample.as_str());
            }
        }
        if !prefix_parts.is_empty() {
            messages.push(ChatMessage {
                role: "system".to_string(),
                content: prefix_parts.join("\n"),
            });
        }
    }

    // 2. Ephemeral tail (never mutates prefix; mounted_tool_schema is single-turn only).
    let mut ephemeral = Map::new();
    if let Some(ref stage_hint) = turn.stage_hint
        && !stage_hint.is_empty()
    {
        ephemeral.insert("stage_hint".to_string(), Value::String(stage_hint.clone()));
    }
    if !turn.ephemeral_hints.is_empty()
        && let Ok(val) = serde_json::to_value(&turn.ephemeral_hints)
    {
        ephemeral.insert("ephemeral_hints".to_string(), val);
    }
    if !turn.relation_hints.is_empty()
        && let Ok(val) = serde_json::to_value(&turn.relation_hints)
    {
        ephemeral.insert("relation_hints".to_string(), val);
    }
    if !turn.recalled_cards.is_empty()
        && let Ok(val) = serde_json::to_value(&turn.recalled_cards)
    {
        ephemeral.insert("recalled_cards".to_string(), val);
    }
    if let Some(schema) = mounted_tool_schema {
        ephemeral.insert("mounted_tool_schema".to_string(), schema.clone());
    }

    if !ephemeral.is_empty()
        && let Ok(serialized) = serde_json::to_string(&Value::Object(ephemeral))
    {
        messages.push(ChatMessage {
            role: "system".to_string(),
            content: serialized,
        });
    }

    // 3. Bounded multi-turn sliding history in chronological order.
    for item in &turn.recent_history {
        let role = match item.role {
            HistoryRole::User => "user",
            HistoryRole::Assistant => "assistant",
            HistoryRole::Tool => "tool",
        };
        messages.push(ChatMessage {
            role: role.to_string(),
            content: item.content.clone(),
        });
    }

    // 4. Current user/space input message.
    messages.push(ChatMessage {
        role: "user".to_string(),
        content: turn.input.content.clone(),
    });

    messages
}

/// Computes remaining local quota ratio in `[0.0, 1.0]`.
#[must_use]
pub fn compute_quota_ratio(spent_tokens: u64, daily_token_quota: Option<u64>) -> f32 {
    let Some(quota) = daily_token_quota.filter(|&q| q > 0) else {
        return 1.0;
    };
    if spent_tokens >= quota {
        return 0.0;
    }
    let remaining = quota.saturating_sub(spent_tokens);
    let ratio = (remaining as f64) / (quota as f64);
    (ratio as f32).clamp(0.0, 1.0)
}

/// Pluggable local tool executor invoked strictly after Hub `op=208 (status_code=0)` authorization.
pub trait LocalToolExecutor: Send + Sync {
    fn execute<'a>(
        &'a self,
        tool_id: &'a str,
        args: Value,
    ) -> ProviderFuture<'a, Result<Value, ErrCode>>;
}

/// Default local tool executor returning `{ "ok": true }`.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopToolExecutor;

impl LocalToolExecutor for NoopToolExecutor {
    fn execute<'a>(
        &'a self,
        _tool_id: &'a str,
        _args: Value,
    ) -> ProviderFuture<'a, Result<Value, ErrCode>> {
        Box::pin(async move { Ok(serde_json::json!({ "ok": true })) })
    }
}

type MountReplyTx = oneshot::Sender<Result<ToolMountResPayload, ErrCode>>;
type ExecReplyTx = oneshot::Sender<Result<ToolExecResPayload, ErrCode>>;
type PendingExecEntry = (String, String, ExecReplyTx);

enum TurnAction {
    PhaseDelta {
        turn_id: String,
        phase_code: PhaseCode,
        delta: String,
    },
    MountTool {
        req: ToolMountReqPayload,
        reply_tx: MountReplyTx,
    },
    ExecTool {
        req: ToolExecReqPayload,
        reply_tx: ExecReplyTx,
    },
}

struct TurnExecutionResult {
    output: String,
    usage: UsageStats,
}

struct ActiveTurn {
    turn_id: String,
    space_id: String,
    handle: tokio::task::JoinHandle<()>,
    action_rx: Option<mpsc::UnboundedReceiver<TurnAction>>,
}

enum NodeSessionEnd {
    Shutdown,
    QuotaExhausted,
    Disconnected,
}

fn build_default_sandbox_executor(
    work_dir: Option<&Path>,
) -> Result<Arc<SandboxToolExecutor>, NodeError> {
    let executor = match work_dir {
        Some(dir) => SandboxToolExecutor::for_work_dir(dir),
        None => SandboxToolExecutor::from_env(),
    }
    .map_err(|_| NodeError::Config("KHORA_WORK_DIR"))?;
    Ok(Arc::new(executor))
}

/// Runs the live `khora-node` WebSocket runtime with default [`SandboxToolExecutor`]
/// (confined to `config.work_dir` / `KHORA_WORK_DIR`) until `shutdown`, hub close, or quota stop-loss.
pub async fn run_node<P, S>(
    config: NodeConfig,
    provider: Arc<P>,
    shutdown: S,
) -> Result<NodeRunSummary, NodeError>
where
    P: LlmProvider + ?Sized + 'static,
    S: Future<Output = ()> + Send,
{
    let executor = build_default_sandbox_executor(config.work_dir.as_deref())?;
    run_node_with_tools(config, provider, executor, shutdown).await
}

/// Runs the live `khora-node` WebSocket runtime with default [`SandboxToolExecutor`]
/// and exponential-backoff auto-reconnect governed by [`ReconnectPolicy`].
pub async fn run_node_with_reconnect<P, S>(
    config: NodeConfig,
    provider: Arc<P>,
    policy: ReconnectPolicy,
    shutdown: S,
) -> Result<NodeRunSummary, NodeError>
where
    P: LlmProvider + ?Sized + 'static,
    S: Future<Output = ()> + Send,
{
    let executor = build_default_sandbox_executor(config.work_dir.as_deref())?;
    run_node_with_tools_and_reconnect(config, provider, executor, policy, shutdown).await
}

/// Runs the live `khora-node` WebSocket runtime with a pluggable [`LocalToolExecutor`]
/// supporting real-time streaming deltas (`op=203`), bounded tool-call loops (`MAX_TOOL_HOPS`),
/// JIT schema mount/evict (`op=205/206`), and transparent approval waiting (`op=207/2004/208`).
pub async fn run_node_with_tools<P, T, S>(
    config: NodeConfig,
    provider: Arc<P>,
    tool_executor: Arc<T>,
    shutdown: S,
) -> Result<NodeRunSummary, NodeError>
where
    P: LlmProvider + ?Sized + 'static,
    T: LocalToolExecutor + 'static,
    S: Future<Output = ()> + Send,
{
    run_node_with_tools_and_reconnect(
        config,
        provider,
        tool_executor,
        ReconnectPolicy {
            enabled: false,
            ..ReconnectPolicy::default()
        },
        shutdown,
    )
    .await
}

/// Runs the live `khora-node` WebSocket runtime with a pluggable [`LocalToolExecutor`]
/// and exponential-backoff reconnection, preserving `cached_meta_version` & `core_payload`
/// across transient disconnects and stopping immediately on fatal auth/permission/quota errors.
pub async fn run_node_with_tools_and_reconnect<P, T, S>(
    config: NodeConfig,
    provider: Arc<P>,
    tool_executor: Arc<T>,
    policy: ReconnectPolicy,
    shutdown: S,
) -> Result<NodeRunSummary, NodeError>
where
    P: LlmProvider + ?Sized + 'static,
    T: LocalToolExecutor + 'static,
    S: Future<Output = ()> + Send,
{
    let initial_delay_ms = policy.initial_delay_ms.max(1);
    let max_delay_ms = policy.max_delay_ms.max(initial_delay_ms);
    let mut current_delay_ms = initial_delay_ms;
    let mut consecutive_retries: u32 = 0;

    let mut work = Work {
        ledger: khora_client::recovery::Ledger::open(&config.node_id)
            .map_err(|_| NodeError::Config("node_recovery_lock"))?,
        ..Work::default()
    };
    let mut cached_meta = CachedNodeMeta::default();
    let mut spent_tokens: u64 = 0;

    tokio::pin!(shutdown);

    loop {
        let mut handshake_succeeded = false;
        let session_res = run_node_session(
            &config,
            Arc::clone(&provider),
            Arc::clone(&tool_executor),
            &mut cached_meta,
            &mut spent_tokens,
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
            Ok(NodeSessionEnd::Shutdown) => {
                return Ok(NodeRunSummary {
                    cached_meta,
                    spent_tokens,
                    stop_reason: Some(ReasonCode::GracefulDisconnect),
                });
            }
            Ok(NodeSessionEnd::QuotaExhausted) => {
                return Ok(NodeRunSummary {
                    cached_meta,
                    spent_tokens,
                    stop_reason: Some(ReasonCode::QuotaExhausted),
                });
            }
            Ok(NodeSessionEnd::Disconnected) => {
                if !policy.enabled {
                    return Ok(NodeRunSummary {
                        cached_meta,
                        spent_tokens,
                        stop_reason: None,
                    });
                }
                if policy
                    .max_attempts
                    .is_some_and(|max| consecutive_retries >= max)
                {
                    return Ok(NodeRunSummary {
                        cached_meta,
                        spent_tokens,
                        stop_reason: None,
                    });
                }
                consecutive_retries = consecutive_retries.saturating_add(1);
                tokio::select! {
                    biased;
                    _ = shutdown.as_mut() => {
                        return Ok(NodeRunSummary {
                            cached_meta,
                            spent_tokens,
                            stop_reason: Some(ReasonCode::GracefulDisconnect),
                        });
                    }
                    _ = tokio::time::sleep(Duration::from_millis(current_delay_ms)) => {}
                }
                current_delay_ms = current_delay_ms.saturating_mul(2).min(max_delay_ms);
            }
            Err(err) => {
                if !policy.enabled || !is_retryable_node_error(&err) {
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
                    _ = shutdown.as_mut() => {
                        return Ok(NodeRunSummary {
                            cached_meta,
                            spent_tokens,
                            stop_reason: Some(ReasonCode::GracefulDisconnect),
                        });
                    }
                    _ = tokio::time::sleep(Duration::from_millis(current_delay_ms)) => {}
                }
                current_delay_ms = current_delay_ms.saturating_mul(2).min(max_delay_ms);
            }
        }
    }
}

#[derive(Default)]
struct Work {
    ledger: khora_client::recovery::Ledger,
    active_turn: Option<ActiveTurn>,
    active_done_rx: Option<oneshot::Receiver<Result<TurnExecutionResult, ProviderError>>>,
    pending_dispatches: VecDeque<TurnDispatchPayload>,
}

#[allow(clippy::too_many_arguments)]
async fn run_node_session<P, T, S>(
    config: &NodeConfig,
    provider: Arc<P>,
    tool_executor: Arc<T>,
    cached_meta: &mut CachedNodeMeta,
    spent_tokens: &mut u64,
    work: &mut Work,
    handshake_succeeded: &mut bool,
    mut shutdown: Pin<&mut S>,
) -> Result<NodeSessionEnd, NodeError>
where
    P: LlmProvider + ?Sized + 'static,
    T: LocalToolExecutor + 'static,
    S: Future<Output = ()> + Send,
{
    let Work {
        ledger,
        active_turn,
        active_done_rx,
        pending_dispatches,
    } = work;
    let mut req = config
        .hub_ws_url
        .as_str()
        .into_client_request()
        .map_err(|err| NodeError::WebSocket(err.to_string()))?;
    let auth_header = HeaderValue::from_str(&format!("Bearer {}", config.token))
        .map_err(|_| NodeError::Config("KHORA_TOKEN"))?;
    req.headers_mut().insert("authorization", auth_header);

    let (ws_stream, _relay) = tokio::select! {
        biased;
        _ = shutdown.as_mut() => return Ok(NodeSessionEnd::Shutdown),
        res = khora_client::recovery::connect(req) => res.map_err(map_ws_connect_error)?,
    };
    let (mut ws_tx, mut ws_rx) = ws_stream.split();

    let mut seq: u64 = 0;

    let initial_quota_ratio = compute_quota_ratio(*spent_tokens, config.daily_token_quota);

    // 1. Send op=101 NodeRegister with NodeKind::ApiShell (0), preserving cached_meta_version.
    let reg_seq = send_frame(
        &mut ws_tx,
        &mut seq,
        OpCode::NodeRegister,
        None,
        &khora_client::recovery::Registration {
            in_flight_turn_ids: active_turn
                .iter()
                .map(|t| t.turn_id.as_str())
                .chain(pending_dispatches.iter().map(|t| t.turn_id.as_str()))
                .collect(),
            base: RegisterPayload {
                node_id: config.node_id.clone(),
                node_kind: NodeKind::ApiShell,
                cached_meta_version: cached_meta.meta_version,
                local_tools: config.local_tools.clone(),
                quota_ratio: initial_quota_ratio,
                load_ratio: 0.0,
                security_policy: config.security_policy.clone(),
            },
        },
    )
    .await?;

    // 2. Await op=102 NodeWelcome and cache/preserve core_payload + meta_version.
    let welcome = tokio::select! {
        biased;
        _ = shutdown.as_mut() => return Ok(NodeSessionEnd::Shutdown),
        res = tokio::time::timeout(
            khora_client::recovery::IO_LIMIT,
            await_welcome(&mut ws_tx, &mut ws_rx, reg_seq),
        ) => res.map_err(|_| NodeError::Closed)??,
    };
    if welcome.base.node_id != config.node_id {
        return Err(NodeError::Protocol(ErrCode::PermissionDenied));
    }
    // Never cancel a running worker from this advisory list. Only discard work not yet started.
    pending_dispatches.retain(|d| !welcome.stale_turn_ids.contains(&d.turn_id));
    let welcome = welcome.base;
    *handshake_succeeded = true;
    let mut current_state = welcome.lifecycle_state;
    cached_meta.meta_version = welcome.meta_version;
    cached_meta.feature_flags = welcome.feature_flags;
    if let Some(core_payload) = welcome.core_payload {
        cached_meta.core_payload = Some(core_payload);
    }
    if let Some(runtime_control) = welcome.runtime_control {
        cached_meta.runtime_control = Some(runtime_control);
    }
    cached_meta.tool_stubs = welcome.tool_stubs;
    cached_meta.heartbeat_interval_sec = welcome.heartbeat_interval_sec;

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
    if active_turn.is_some() {
        current_state = LifecycleState::Busy;
    }

    let mut pending_mounts: HashMap<u64, MountReplyTx> = HashMap::new();
    let mut pending_execs_by_seq: HashMap<u64, PendingExecEntry> = HashMap::new();
    let mut pending_approval_execs: HashMap<(String, String), ExecReplyTx> = HashMap::new();

    loop {
        if active_turn.is_none()
            && let Some(next_dispatch) = pending_dispatches.front().cloned()
        {
            let (turn, done_rx) = start_turn(
                &mut ws_tx,
                &mut seq,
                &config.node_id,
                &mut current_state,
                cached_meta,
                Arc::clone(&provider),
                Arc::clone(&tool_executor),
                next_dispatch,
            )
            .await?;
            *active_turn = Some(turn);
            *active_done_rx = Some(done_rx);
            pending_dispatches.pop_front();
        }
        let has_active_turn = active_done_rx.is_some();
        let has_action_rx = active_turn
            .as_ref()
            .is_some_and(|turn| turn.action_rx.is_some());

        tokio::select! {
            biased;

            _ = shutdown.as_mut() => {
                if let Some(turn) = active_turn.take() {
                    turn.handle.abort();
                }
                drop(active_done_rx.take());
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
                return Ok(NodeSessionEnd::Shutdown);
            }

            maybe_action = recv_opt_action(active_turn), if has_action_rx => {
                match maybe_action {
                    Some(action) => {
                        handle_turn_action(
                            action,
                            &mut ws_tx,
                            &mut seq,
                            &mut pending_mounts,
                            &mut pending_execs_by_seq,
                        )
                        .await?;
                    }
                    None => {
                        if let Some(turn) = active_turn.as_mut() {
                            turn.action_rx = None;
                        }
                    }
                }
            }

            done_res = recv_opt_done(active_done_rx), if has_active_turn => {
                *active_done_rx = None;
                if let Some(mut finished) = active_turn.take() {
                    pending_mounts.clear();
                    pending_execs_by_seq.clear();
                    pending_approval_execs.clear();

                    match done_res {
                        Ok(Ok(turn_res)) => {
                            let turn_tokens = turn_res
                                .usage
                                .in_tokens
                                .saturating_add(turn_res.usage.out_tokens);
                            *spent_tokens = spent_tokens.saturating_add(turn_tokens);

                            let done = TurnDonePayload {
                                turn_id: finished.turn_id.clone(),
                                status_code: 0,
                                output: turn_res.output,
                                usage: turn_res.usage,
                                phases: Vec::new(),
                            };
                            ledger.pending.insert(done.turn_id.clone(), done.clone());
                            // Drain any remaining streamed phase deltas before emitting op=204 TurnDone.
                            if let Some(ref mut rx) = finished.action_rx {
                                while let Ok(action) = rx.try_recv() {
                                    if let TurnAction::PhaseDelta {
                                        turn_id,
                                        phase_code,
                                        delta,
                                    } = action
                                        && !delta.is_empty()
                                    {
                                        send_frame(
                                            &mut ws_tx,
                                            &mut seq,
                                            OpCode::TurnChunk,
                                            None,
                                            &TurnChunkPayload {
                                                turn_id,
                                                phase_code,
                                                delta,
                                                usage: None,
                                            },
                                        )
                                        .await?;
                                    }
                                }
                            }

                            let sent =
                                send_frame(&mut ws_tx, &mut seq, OpCode::TurnDone, None, &done).await?;
                            link.receipts.insert(sent, done.turn_id);

                            // Local daily token quota stop-loss check.
                            if is_quota_exhausted(*spent_tokens, config.daily_token_quota) {
                                trigger_quota_stop_loss(
                                    &mut ws_tx,
                                    &mut ws_rx,
                                    &mut seq,
                                    &config.node_id,
                                    current_state,
                                    Some(finished.space_id),
                                    Some(finished.turn_id),
                                )
                                .await?;
                                return Ok(NodeSessionEnd::QuotaExhausted);
                            }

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
                        Ok(Err(ProviderError::QuotaExhausted)) => {
                            trigger_quota_stop_loss(
                                &mut ws_tx,
                                &mut ws_rx,
                                &mut seq,
                                &config.node_id,
                                current_state,
                                Some(finished.space_id),
                                Some(finished.turn_id),
                            )
                            .await?;
                            return Ok(NodeSessionEnd::QuotaExhausted);
                        }
                        Ok(Err(_)) | Err(_) => {
                            let done = TurnDonePayload {
                                turn_id: finished.turn_id.clone(),
                                status_code: ErrCode::InternalError as u16,
                                output: String::new(),
                                usage: UsageStats::default(),
                                phases: Vec::new(),
                            };
                            ledger.pending.insert(done.turn_id.clone(), done.clone());

                            let sent =
                                send_frame(&mut ws_tx, &mut seq, OpCode::TurnDone, None, &done).await?;
                            link.receipts.insert(sent, done.turn_id);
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
                    }
                }
            }

            _ = heartbeat_ticker.tick() => {
                let load_ratio = if active_turn.is_some() { 1.0 } else { 0.0 };
                let quota_ratio = compute_quota_ratio(*spent_tokens, config.daily_token_quota);
                if link.expired() {
                    return Err(NodeError::Closed);
                }
                let sent = send_frame(
                    &mut ws_tx,
                    &mut seq,
                    OpCode::NodeHeartbeat,
                    None,
                    &HeartbeatPayload {
                        node_id: config.node_id.clone(),
                        lifecycle_state: current_state,
                        quota_ratio,
                        load_ratio,
                    },
                )
                .await?;
                link.sent(sent);
            }

            maybe_frame = ws_rx.next() => {
                let Some(frame_res) = maybe_frame else {
                    return Ok(NodeSessionEnd::Disconnected);
                };
                let msg = frame_res.map_err(|err| NodeError::WebSocket(err.to_string()))?;
                match msg {
                    Message::Text(text) => {
                        let env: Envelope = serde_json::from_str(text.as_str())
                            .map_err(|err| NodeError::Serialization(err.to_string()))?;
                        match env.op {
                            OpCode::TurnDispatch => {
                                let dispatch: TurnDispatchPayload = serde_json::from_value(env.p)
                                    .map_err(|err| NodeError::Serialization(err.to_string()))?;

                                if is_quota_exhausted(*spent_tokens, config.daily_token_quota) {
                                    trigger_quota_stop_loss(
                                        &mut ws_tx,
                                        &mut ws_rx,
                                        &mut seq,
                                        &config.node_id,
                                        current_state,
                                        Some(dispatch.space_id),
                                        Some(dispatch.turn_id),
                                    )
                                    .await?;
                                    return Ok(NodeSessionEnd::QuotaExhausted);
                                }

                                match ledger
                                    .claim(&dispatch.turn_id)
                                    .map_err(|_| NodeError::Config("turn_journal"))?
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
                                    .map_err(|err| NodeError::Serialization(err.to_string()))?;
                                cached_meta.meta_version = sync.meta_version;
                                cached_meta.feature_flags = sync.feature_flags;
                                if let Some(core_payload) = sync.core_payload {
                                    cached_meta.core_payload = Some(core_payload);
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
                            OpCode::ToolMountRes => {
                                let res: ToolMountResPayload = serde_json::from_value(env.p)
                                    .map_err(|err| NodeError::Serialization(err.to_string()))?;
                                if let Some(ref_seq) = env.ref_seq
                                    && let Some(tx) = pending_mounts.remove(&ref_seq)
                                {
                                    let _ = tx.send(Ok(res));
                                }
                            }
                            OpCode::ToolExecRes => {
                                let res: ToolExecResPayload = serde_json::from_value(env.p)
                                    .map_err(|err| NodeError::Serialization(err.to_string()))?;
                                let waiter = env
                                    .ref_seq
                                    .and_then(|ref_seq| pending_execs_by_seq.remove(&ref_seq))
                                    .map(|(_, _, tx)| tx)
                                    .or_else(|| {
                                        pending_approval_execs
                                            .remove(&(res.turn_id.clone(), res.tool_id.clone()))
                                    });
                                if current_state == LifecycleState::Blocked {
                                    current_state = LifecycleState::Busy;
                                }
                                if let Some(tx) = waiter {
                                    let _ = tx.send(Ok(res));
                                }
                            }
                            OpCode::Error => {
                                if let Ok(err_body) = serde_json::from_value::<ErrorBody>(env.p)
                                    && let Some(ref_seq) = env.ref_seq
                                {
                                    if let Some(tx) = pending_mounts.remove(&ref_seq) {
                                        let _ = tx.send(Err(err_body.err_code));
                                    } else if let Some((turn_id, tool_id, tx)) =
                                        pending_execs_by_seq.remove(&ref_seq)
                                    {
                                        if err_body.err_code == ErrCode::ApprovalPending {
                                            current_state = LifecycleState::Blocked;
                                            pending_approval_execs.insert((turn_id, tool_id), tx);
                                        } else {
                                            let _ = tx.send(Err(err_body.err_code));
                                        }
                                    }
                                }
                            }
                            OpCode::Ack => {
                                if let Ok(ack) = serde_json::from_value::<AckPayload>(env.p) {
                                    link.ack(ledger, env.ref_seq, &config.node_id, &ack)
                                        .map_err(|_| NodeError::Config("turn_journal"))?;
                                }
                            }
                            _ => {}
                        }
                    }
                    Message::Ping(data) => {
                        ws_tx
                            .send(Message::Pong(data))
                            .await
                            .map_err(|err| NodeError::WebSocket(err.to_string()))?;
                    }
                    Message::Close(_) => {
                        return Ok(NodeSessionEnd::Disconnected);
                    }
                    Message::Binary(_) | Message::Pong(_) | Message::Frame(_) => {}
                }
            }
        }
    }
}

fn map_ws_connect_error(err: tokio_tungstenite::tungstenite::Error) -> NodeError {
    if let tokio_tungstenite::tungstenite::Error::Http(resp) = &err {
        if let Some(body) = resp.body().as_deref()
            && let Ok(parsed) = serde_json::from_slice::<ErrorBody>(body)
        {
            return NodeError::Protocol(parsed.err_code);
        }
        match resp.status().as_u16() {
            401 => return NodeError::Protocol(ErrCode::AuthInvalid),
            403 => return NodeError::Protocol(ErrCode::PermissionDenied),
            404 => return NodeError::Protocol(ErrCode::NodeNotFound),
            _ => {}
        }
    }
    NodeError::WebSocket(err.to_string())
}

async fn handle_turn_action<S>(
    action: TurnAction,
    ws_tx: &mut S,
    seq: &mut u64,
    pending_mounts: &mut HashMap<u64, MountReplyTx>,
    pending_execs_by_seq: &mut HashMap<u64, PendingExecEntry>,
) -> Result<(), NodeError>
where
    S: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    match action {
        TurnAction::PhaseDelta {
            turn_id,
            phase_code,
            delta,
        } => {
            if !delta.is_empty() {
                send_frame(
                    ws_tx,
                    seq,
                    OpCode::TurnChunk,
                    None,
                    &TurnChunkPayload {
                        turn_id,
                        phase_code,
                        delta,
                        usage: None,
                    },
                )
                .await?;
            }
        }
        TurnAction::MountTool { req, reply_tx } => {
            let req_seq = send_frame(ws_tx, seq, OpCode::ToolMountReq, None, &req).await?;
            pending_mounts.insert(req_seq, reply_tx);
        }
        TurnAction::ExecTool { req, reply_tx } => {
            let turn_id = req.turn_id.clone();
            let tool_id = req.tool_id.clone();
            let req_seq = send_frame(ws_tx, seq, OpCode::ToolExecReq, None, &req).await?;
            pending_execs_by_seq.insert(req_seq, (turn_id, tool_id, reply_tx));
        }
    }
    Ok(())
}

fn is_quota_exhausted(spent_tokens: u64, daily_token_quota: Option<u64>) -> bool {
    daily_token_quota.is_some_and(|quota| quota > 0 && spent_tokens >= quota)
}

async fn trigger_quota_stop_loss<Tx, Rx>(
    ws_tx: &mut Tx,
    ws_rx: &mut Rx,
    seq: &mut u64,
    node_id: &str,
    prev_state: LifecycleState,
    space_id: Option<String>,
    turn_id: Option<String>,
) -> Result<(), NodeError>
where
    Tx: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    Rx: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    let stop_seq = send_frame(
        ws_tx,
        seq,
        OpCode::NodeStateChange,
        None,
        &StateChangePayload {
            node_id: node_id.to_string(),
            space_id,
            prev_state,
            next_state: LifecycleState::Offline,
            reason_code: ReasonCode::QuotaExhausted,
            turn_id,
        },
    )
    .await?;
    await_ack_best_effort(ws_rx, stop_seq).await;
    let _ = ws_tx.send(Message::Close(None)).await;
    let _ = ws_tx.flush().await;
    Ok(())
}

/// Builds the active per-turn [`LlmToolDef`] list from synchronized Hub `tool_stubs`,
/// mapping each tool through [`world_tool_def`] with a generic JSON-object fallback for custom tools.
#[must_use]
pub fn build_active_tool_defs(tool_stubs: &[ToolStub]) -> Vec<LlmToolDef> {
    let mut defs = Vec::with_capacity(tool_stubs.len());
    let mut seen = std::collections::HashSet::with_capacity(tool_stubs.len());
    for stub in tool_stubs {
        let id = stub.id.trim();
        if id.is_empty() || !seen.insert(id.to_string()) {
            continue;
        }
        if let Some(def) = world_tool_def(id) {
            defs.push(def);
        } else {
            defs.push(LlmToolDef {
                tool_id: id.to_string(),
                description: format!("Invoke Khora tool `{id}`"),
                input_schema: serde_json::json!({
                    "type": "object",
                    "additionalProperties": true
                }),
            });
        }
    }
    defs
}

#[allow(clippy::too_many_arguments)]
async fn start_turn<S, P, T>(
    ws_tx: &mut S,
    seq: &mut u64,
    node_id: &str,
    current_state: &mut LifecycleState,
    cached_meta: &CachedNodeMeta,
    provider: Arc<P>,
    tool_executor: Arc<T>,
    dispatch: TurnDispatchPayload,
) -> Result<
    (
        ActiveTurn,
        oneshot::Receiver<Result<TurnExecutionResult, ProviderError>>,
    ),
    NodeError,
>
where
    S: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    P: LlmProvider + ?Sized + 'static,
    T: LocalToolExecutor + 'static,
{
    let turn_id = dispatch.turn_id.clone();
    let space_id = dispatch.space_id.clone();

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
    let runtime_control = dispatch
        .runtime_control
        .clone()
        .or_else(|| cached_meta.runtime_control.clone());
    let active_tools = build_active_tool_defs(&cached_meta.tool_stubs);
    let (action_tx, action_rx) = mpsc::unbounded_channel();
    let (done_tx, done_rx) = oneshot::channel();
    let handle = tokio::spawn(async move {
        let res = execute_turn(
            core_payload,
            runtime_control,
            active_tools,
            dispatch,
            provider,
            tool_executor,
            action_tx,
        )
        .await;
        let _ = done_tx.send(res);
    });

    Ok((
        ActiveTurn {
            turn_id,
            space_id,
            handle,
            action_rx: Some(action_rx),
        },
        done_rx,
    ))
}

async fn execute_turn<P, T>(
    core_payload: Option<CorePayload>,
    runtime_control: Option<RuntimeControl>,
    mut active_tools: Vec<LlmToolDef>,
    dispatch: TurnDispatchPayload,
    provider: Arc<P>,
    tool_executor: Arc<T>,
    action_tx: mpsc::UnboundedSender<TurnAction>,
) -> Result<TurnExecutionResult, ProviderError>
where
    P: LlmProvider + ?Sized + 'static,
    T: LocalToolExecutor + 'static,
{
    let budget = dispatch.turn_token_budget;
    let turn_id = dispatch.turn_id.clone();
    let mut total_usage = UsageStats::default();
    // Single-turn JIT mounted schema; strictly evicted when this function returns.
    let mut mounted_schema: Option<Value> = None;
    let mut tool_trace: Vec<ChatMessage> = Vec::new();

    for hop in 0..=MAX_TOOL_HOPS {
        let mut messages =
            compile_messages(core_payload.as_ref(), &dispatch, mounted_schema.as_ref());
        messages.extend(tool_trace.iter().cloned());

        let (chunk_tx, mut chunk_rx) = mpsc::unbounded_channel::<(PhaseCode, String)>();
        let fwd_action_tx = action_tx.clone();
        let fwd_turn_id = turn_id.clone();
        let forwarder = tokio::spawn(async move {
            let mut output_count: usize = 0;
            let mut reasoning_count: usize = 0;
            while let Some((phase_code, delta)) = chunk_rx.recv().await {
                if !delta.is_empty() {
                    if phase_code == PhaseCode::Reasoning {
                        reasoning_count = reasoning_count.saturating_add(1);
                    } else if phase_code == PhaseCode::OutputDelta {
                        output_count = output_count.saturating_add(1);
                    }
                    let _ = fwd_action_tx.send(TurnAction::PhaseDelta {
                        turn_id: fwd_turn_id.clone(),
                        phase_code,
                        delta,
                    });
                }
            }
            (output_count, reasoning_count)
        });

        let llm_res = provider
            .complete_streaming_with_options(
                messages,
                budget,
                Some(chunk_tx),
                runtime_control.clone(),
                &active_tools,
            )
            .await?;
        let (streamed_output_count, streamed_reasoning_count) = forwarder.await.unwrap_or((0, 0));

        if streamed_reasoning_count == 0
            && let Some(ref reasoning) = llm_res.reasoning
            && !reasoning.is_empty()
        {
            let _ = action_tx.send(TurnAction::PhaseDelta {
                turn_id: turn_id.clone(),
                phase_code: PhaseCode::Reasoning,
                delta: reasoning.clone(),
            });
        }

        total_usage.in_tokens = total_usage
            .in_tokens
            .saturating_add(llm_res.usage.in_tokens);
        total_usage.cached_in_tokens = total_usage
            .cached_in_tokens
            .saturating_add(llm_res.usage.cached_in_tokens);
        total_usage.out_tokens = total_usage
            .out_tokens
            .saturating_add(llm_res.usage.out_tokens);
        total_usage.latency_ms = total_usage
            .latency_ms
            .saturating_add(llm_res.usage.latency_ms);

        if llm_res.tool_calls.is_empty() || hop == MAX_TOOL_HOPS {
            if streamed_output_count == 0 {
                if llm_res.chunks.is_empty() {
                    if !llm_res.output.is_empty() {
                        let _ = action_tx.send(TurnAction::PhaseDelta {
                            turn_id: turn_id.clone(),
                            phase_code: PhaseCode::OutputDelta,
                            delta: llm_res.output.clone(),
                        });
                    }
                } else {
                    for chunk in llm_res.chunks {
                        if !chunk.is_empty() {
                            let _ = action_tx.send(TurnAction::PhaseDelta {
                                turn_id: turn_id.clone(),
                                phase_code: PhaseCode::OutputDelta,
                                delta: chunk,
                            });
                        }
                    }
                }
            }
            return Ok(TurnExecutionResult {
                output: llm_res.output,
                usage: total_usage,
            });
        }

        if !llm_res.output.is_empty() {
            tool_trace.push(ChatMessage {
                role: "assistant".to_string(),
                content: llm_res.output,
            });
        }

        for call in llm_res.tool_calls {
            let tool_trace_delta = serde_json::json!({
                "tool_id": call.tool_id,
                "args": call.args,
            })
            .to_string();
            let _ = action_tx.send(TurnAction::PhaseDelta {
                turn_id: turn_id.clone(),
                phase_code: PhaseCode::ToolExec,
                delta: tool_trace_delta,
            });

            // Step 1: JIT Mount op=205 -> op=206 (hold schema ONLY for this active turn).
            let (mount_tx, mount_rx) = oneshot::channel();
            if action_tx
                .send(TurnAction::MountTool {
                    req: ToolMountReqPayload {
                        turn_id: turn_id.clone(),
                        tool_id: call.tool_id.clone(),
                    },
                    reply_tx: mount_tx,
                })
                .is_err()
            {
                return Err(ProviderError::Transport("node_closed".to_string()));
            }

            let mount_res = mount_rx
                .await
                .map_err(|_| ProviderError::Transport("mount_channel_closed".to_string()))?;
            match mount_res {
                Ok(mounted) => {
                    if mounted.schema.is_object()
                        && let Some(existing) = active_tools
                            .iter_mut()
                            .find(|t| t.tool_id == mounted.tool_id)
                    {
                        existing.input_schema = mounted.schema.clone();
                    }
                    mounted_schema = Some(mounted.schema);
                }
                Err(err_code) => {
                    tool_trace.push(ChatMessage {
                        role: "tool".to_string(),
                        content: serde_json::json!({
                            "call_id": call.call_id,
                            "tool_id": call.tool_id,
                            "err_code": err_code as u16,
                        })
                        .to_string(),
                    });
                    continue;
                }
            }

            // Step 2: Tool Exec Gate op=207 -> op=208 (transparently waiting on 2004 ApprovalPending).
            let (exec_tx, exec_rx) = oneshot::channel();
            if action_tx
                .send(TurnAction::ExecTool {
                    req: ToolExecReqPayload {
                        turn_id: turn_id.clone(),
                        tool_id: call.tool_id.clone(),
                        args: call.args.clone(),
                    },
                    reply_tx: exec_tx,
                })
                .is_err()
            {
                return Err(ProviderError::Transport("node_closed".to_string()));
            }

            let exec_res = exec_rx
                .await
                .map_err(|_| ProviderError::Transport("exec_channel_closed".to_string()))?;
            match exec_res {
                Ok(hub_exec) if hub_exec.status_code == 0 => {
                    // Step 3: Hub-native world tools (`khora.*`) execute directly on the Hub;
                    // local tools execute via `LocalToolExecutor` after Hub authorization.
                    let local_payload = if hub_exec
                        .result
                        .get("executed_by_hub")
                        .and_then(Value::as_bool)
                        == Some(true)
                    {
                        serde_json::json!({
                            "call_id": call.call_id,
                            "tool_id": call.tool_id,
                            "status_code": 0,
                            "result": hub_exec.result,
                        })
                    } else {
                        match tool_executor
                            .execute(&call.tool_id, call.args.clone())
                            .await
                        {
                            Ok(result) => serde_json::json!({
                                "call_id": call.call_id,
                                "tool_id": call.tool_id,
                                "status_code": 0,
                                "result": result,
                            }),
                            Err(err_code) => serde_json::json!({
                                "call_id": call.call_id,
                                "tool_id": call.tool_id,
                                "err_code": err_code as u16,
                            }),
                        }
                    };
                    tool_trace.push(ChatMessage {
                        role: "tool".to_string(),
                        content: local_payload.to_string(),
                    });
                }
                Ok(hub_exec) => {
                    tool_trace.push(ChatMessage {
                        role: "tool".to_string(),
                        content: serde_json::json!({
                            "call_id": call.call_id,
                            "tool_id": call.tool_id,
                            "status_code": hub_exec.status_code,
                            "result": hub_exec.result,
                        })
                        .to_string(),
                    });
                }
                Err(err_code) => {
                    tool_trace.push(ChatMessage {
                        role: "tool".to_string(),
                        content: serde_json::json!({
                            "call_id": call.call_id,
                            "tool_id": call.tool_id,
                            "err_code": err_code as u16,
                        })
                        .to_string(),
                    });
                }
            }
        }
    }

    Ok(TurnExecutionResult {
        output: String::new(),
        usage: total_usage,
    })
}

async fn recv_opt_action(active_turn: &mut Option<ActiveTurn>) -> Option<TurnAction> {
    match active_turn
        .as_mut()
        .and_then(|turn| turn.action_rx.as_mut())
    {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

async fn recv_opt_done(
    done_rx: &mut Option<oneshot::Receiver<Result<TurnExecutionResult, ProviderError>>>,
) -> Result<Result<TurnExecutionResult, ProviderError>, oneshot::error::RecvError> {
    match done_rx.as_mut() {
        Some(rx) => rx.await,
        None => std::future::pending().await,
    }
}

async fn await_welcome<Tx, Rx>(
    ws_tx: &mut Tx,
    ws_rx: &mut Rx,
    expected_ref_seq: u64,
) -> Result<khora_client::recovery::Welcome, NodeError>
where
    Tx: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    Rx: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    while let Some(frame_res) = ws_rx.next().await {
        let msg = frame_res.map_err(|err| NodeError::WebSocket(err.to_string()))?;
        match msg {
            Message::Text(text) => {
                let env: Envelope = serde_json::from_str(text.as_str())
                    .map_err(|err| NodeError::Serialization(err.to_string()))?;
                if env.op == OpCode::NodeWelcome
                    && env.ref_seq.is_none_or(|r| r == expected_ref_seq)
                {
                    let welcome: khora_client::recovery::Welcome = serde_json::from_value(env.p)
                        .map_err(|err| NodeError::Serialization(err.to_string()))?;
                    return Ok(welcome);
                }
                if env.op == OpCode::Error && env.ref_seq == Some(expected_ref_seq) {
                    let err_body: ErrorBody = serde_json::from_value(env.p)
                        .map_err(|err| NodeError::Serialization(err.to_string()))?;
                    return Err(NodeError::Protocol(err_body.err_code));
                }
            }
            Message::Ping(data) => {
                ws_tx
                    .send(Message::Pong(data))
                    .await
                    .map_err(|err| NodeError::WebSocket(err.to_string()))?;
            }
            Message::Close(_) => return Err(NodeError::Closed),
            Message::Binary(_) | Message::Pong(_) | Message::Frame(_) => {}
        }
    }
    Err(NodeError::Closed)
}

async fn await_ack_best_effort<Rx>(ws_rx: &mut Rx, expected_ref_seq: u64)
where
    Rx: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    let _ = timeout(STOP_LOSS_ACK_TIMEOUT, async {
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
) -> Result<u64, NodeError>
where
    S: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    T: Serialize,
{
    *seq = seq.saturating_add(1);
    let current_seq = *seq;
    let p =
        serde_json::to_value(payload).map_err(|err| NodeError::Serialization(err.to_string()))?;
    let env = Envelope {
        v: PROTOCOL_VERSION,
        op,
        seq: current_seq,
        ref_seq,
        ts: now_ts(),
        p,
    };
    let wire =
        serde_json::to_string(&env).map_err(|err| NodeError::Serialization(err.to_string()))?;
    tokio::time::timeout(
        khora_client::recovery::IO_LIMIT,
        ws_tx.send(Message::Text(wire.into())),
    )
    .await
    .map_err(|_| NodeError::Closed)?
    .map_err(|err| NodeError::WebSocket(err.to_string()))?;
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
    use khora_proto::{GovPolicy, HistoryMessage, MemScope, RecalledCardSlice, TurnInputRef};

    use super::*;

    #[test]
    fn compile_messages_preserves_immutable_prefix_and_ephemeral_tail_order() {
        let core = CorePayload {
            essence: "IMMUTABLE_ESSENCE_V1".to_string(),
            samples: vec!["SAMPLE_A".to_string(), "SAMPLE_B".to_string()],
        };
        let turn = TurnDispatchPayload {
            turn_id: "t_1".to_string(),
            event_id: "e_1".to_string(),
            space_id: "sp_07".to_string(),
            gov_policy: GovPolicy::SteppedTurn,
            meta_version: 1,
            stage_hint: Some("stage_alpha".to_string()),
            ephemeral_hints: vec!["hint_1".to_string()],
            relation_hints: vec![],
            recalled_cards: vec![RecalledCardSlice {
                card_id: "mc_1".to_string(),
                mem_scope: MemScope::SpaceShared,
                summary: "card_sum".to_string(),
            }],
            recent_history: vec![],
            input: TurnInputRef {
                from_id: "client_b".to_string(),
                content: "user_prompt".to_string(),
            },
            turn_token_budget: 1024,
            security_policy: None,
            runtime_control: None,
        };
        let tool_schema = serde_json::json!({ "type": "object", "title": "fs.read" });

        let with_tool = compile_messages(Some(&core), &turn, Some(&tool_schema));
        let without_tool = compile_messages(Some(&core), &turn, None);

        assert_eq!(with_tool.len(), 3);
        assert_eq!(without_tool.len(), 3);
        // Immutable prefix is byte-for-byte identical regardless of JIT tool mount/evict.
        assert_eq!(with_tool[0], without_tool[0]);
        assert_eq!(with_tool[0].role, "system");
        assert_eq!(
            with_tool[0].content,
            "IMMUTABLE_ESSENCE_V1\nSAMPLE_A\nSAMPLE_B"
        );
        // Ephemeral tail carries mounted_tool_schema only on the mounted call, evicted on the next.
        assert_eq!(with_tool[1].role, "system");
        assert!(with_tool[1].content.contains("mounted_tool_schema"));
        assert!(!without_tool[1].content.contains("mounted_tool_schema"));
        // Final message is always user input.
        assert_eq!(with_tool[2].role, "user");
        assert_eq!(with_tool[2].content, "user_prompt");
    }

    #[test]
    fn compile_messages_places_relation_hints_strictly_in_ephemeral_tail_preserving_prefix() {
        let core = CorePayload {
            essence: "IMMUTABLE_ESSENCE_V2".to_string(),
            samples: vec!["SAMPLE_1".to_string()],
        };
        let base_turn = TurnDispatchPayload {
            turn_id: "t_2".to_string(),
            event_id: "e_2".to_string(),
            space_id: "sp_07".to_string(),
            gov_policy: GovPolicy::SteppedTurn,
            meta_version: 2,
            stage_hint: None,
            ephemeral_hints: vec![],
            relation_hints: vec![],
            recalled_cards: vec![],
            recent_history: vec![],
            input: TurnInputRef {
                from_id: "client_b".to_string(),
                content: "check_peer".to_string(),
            },
            turn_token_budget: 1024,
            security_policy: None,
            runtime_control: None,
        };

        let mut rel_turn = base_turn.clone();
        rel_turn.relation_hints = vec!["n_peer:0.80:fast_reviewer".to_string()];

        let without_rel = compile_messages(Some(&core), &base_turn, None);
        let with_rel = compile_messages(Some(&core), &rel_turn, None);

        // Without relation hints (and no other ephemeral items), 0 ephemeral message is added.
        assert_eq!(without_rel.len(), 2);
        // With relation hints, ephemeral tail is inserted at index 1 while prefix at index 0 is identical.
        assert_eq!(with_rel.len(), 3);
        assert_eq!(with_rel[0], without_rel[0]);
        assert_eq!(with_rel[0].content, "IMMUTABLE_ESSENCE_V2\nSAMPLE_1");
        assert_eq!(with_rel[1].role, "system");
        assert!(with_rel[1].content.contains("relation_hints"));
        assert!(with_rel[1].content.contains("n_peer:0.80:fast_reviewer"));
        assert!(!with_rel[0].content.contains("n_peer"));
        assert_eq!(with_rel[2].role, "user");
        assert_eq!(with_rel[2].content, "check_peer");
    }

    #[test]
    fn compile_messages_appends_recent_history_after_ephemeral_tail_preserving_prefix() {
        let core = CorePayload {
            essence: "PREFIX_CORE".to_string(),
            samples: vec!["PREFIX_SAMPLE".to_string()],
        };
        let base_turn = TurnDispatchPayload {
            turn_id: "t_hist".to_string(),
            event_id: "e_hist".to_string(),
            space_id: "sp_07".to_string(),
            gov_policy: GovPolicy::SteppedTurn,
            meta_version: 2,
            stage_hint: Some("stage_hist".to_string()),
            ephemeral_hints: vec![],
            relation_hints: vec![],
            recalled_cards: vec![],
            recent_history: vec![],
            input: TurnInputRef {
                from_id: "client_b".to_string(),
                content: "current_q".to_string(),
            },
            turn_token_budget: 1024,
            security_policy: None,
            runtime_control: None,
        };

        let mut hist_turn = base_turn.clone();
        hist_turn.recent_history = vec![
            HistoryMessage {
                role: HistoryRole::User,
                from_id: "client_b".to_string(),
                content: "prev_q".to_string(),
            },
            HistoryMessage {
                role: HistoryRole::Assistant,
                from_id: "node_api".to_string(),
                content: "prev_a".to_string(),
            },
            HistoryMessage {
                role: HistoryRole::Tool,
                from_id: "fs.read".to_string(),
                content: r#"{"ok":true}"#.to_string(),
            },
        ];

        let without_hist = compile_messages(Some(&core), &base_turn, None);
        let with_hist = compile_messages(Some(&core), &hist_turn, None);

        assert_eq!(with_hist.len(), 6);
        // Message 0 (immutable prefix) and Message 1 (ephemeral tail) are byte-for-byte invariant.
        assert_eq!(with_hist[0], without_hist[0]);
        assert_eq!(with_hist[1], without_hist[1]);
        assert_eq!(with_hist[0].role, "system");
        assert_eq!(with_hist[0].content, "PREFIX_CORE\nPREFIX_SAMPLE");
        assert_eq!(with_hist[1].role, "system");
        assert!(with_hist[1].content.contains("stage_hist"));

        // Exact chronological ordering of recent_history followed by current user input.
        assert_eq!(with_hist[2].role, "user");
        assert_eq!(with_hist[2].content, "prev_q");
        assert_eq!(with_hist[3].role, "assistant");
        assert_eq!(with_hist[3].content, "prev_a");
        assert_eq!(with_hist[4].role, "tool");
        assert_eq!(with_hist[4].content, r#"{"ok":true}"#);
        assert_eq!(with_hist[5].role, "user");
        assert_eq!(with_hist[5].content, "current_q");
    }

    #[test]
    fn quota_ratio_and_url_normalization_behave_deterministically() {
        assert_eq!(compute_quota_ratio(0, None), 1.0);
        assert_eq!(compute_quota_ratio(500, Some(1000)), 0.5);
        assert_eq!(compute_quota_ratio(1000, Some(1000)), 0.0);
        assert_eq!(compute_quota_ratio(1500, Some(1000)), 0.0);

        assert_eq!(
            normalize_completions_url("http://127.0.0.1:8080"),
            "http://127.0.0.1:8080/v1/chat/completions"
        );
        assert_eq!(
            normalize_completions_url("https://api.example.com/v1/"),
            "https://api.example.com/v1/chat/completions"
        );
        assert_eq!(
            normalize_completions_url("https://api.example.com/v1/chat/completions"),
            "https://api.example.com/v1/chat/completions"
        );
    }

    #[test]
    fn resolve_hub_ws_url_prefers_explicit_then_optional_mdns_then_default() -> Result<(), NodeError>
    {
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
            Err(NodeError::Config("KHORA_HUB_WS_URL"))
        ));

        let fallback = resolve_hub_ws_url(None, false, || Ok(None))?;
        assert_eq!(fallback, "ws://127.0.0.1:7420/v1/ws/node");
        Ok(())
    }

    #[test]
    fn blueprint_nodes_keys_example_parses_cleanly() -> Result<(), NodeError> {
        let raw = include_str!("../../../blueprints/nodes-keys.example.json");
        let bundle = NodesBundleConfig::from_json_str(raw)?;
        assert_eq!(
            bundle.hub_ws_url.as_deref(),
            Some("ws://127.0.0.1:18790/v1/ws/node")
        );
        assert_eq!(bundle.mdns_discover, Some(false));
        assert!(bundle.nodes.len() >= 4);

        for entry in &bundle.nodes {
            assert!(!entry.node_id.trim().is_empty());
            assert!(!entry.token.trim().is_empty());
            assert!(!entry.model.trim().is_empty());
            let spec = entry.to_provider_spec(true);
            let (url, _wire) = spec.resolve_endpoint()?;
            assert!(url.starts_with("http://") || url.starts_with("https://"));
        }
        Ok(())
    }
}
