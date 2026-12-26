//! Persistent CLI daemon pools with scoped session reuse for external agent backends.
//!
//! Keeps external CLI processes (`codex app-server` and `agy acp`) and their MCP connections
//! warm across turns while cleanly scoping working memory:
//! - Interactive conversations (`chat:{space_id}`, excluding ambient `sp_global`) reuse their
//!   warm thread/session within an idle TTL (`KHORA_CHAT_IDLE_TTL_SEC`, default 30 min) and
//!   reset immediately on `/new` (`reset_sessions`), preserving full multi-turn context and high
//!   prompt cache hit without artificial mid-conversation turn/token cutoffs.
//! - Same subtask (`subtask:{id}`, e.g. resuming after `khora_subtask_yield`) reuses its warm
//!   thread/session up to `KHORA_SESSION_IDLE_TTL_SEC` (default 60 min) with no artificial cutoff.
//! - Background curation (`memory_consolidation_curator`), ambient `sp_global` stimuli, and
//!   reflex/system turns always open an isolated ephemeral thread/session with MCP disabled where
//!   supported, eliminating tool-schema overhead on sleep curation.
//! - Concurrent turns on the same daemon are demultiplexed by `threadId` / `sessionId` over a
//!   single warm stdio JSON-RPC connection; crashes trigger clean automatic respawn.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::env;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use khora_proto::{
    CorePayload, ErrCode, PhaseCode, ReasoningEffort, SecurityTier, TurnDispatchPayload,
    UsageStats,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::time::timeout;

use crate::{
    AdapterError, BackendChunk, BackendOutput, LocalAttachment, build_codex_turn_parts,
    codex_app_server_passthrough_args, codex_cli_extra_args_sets_key,
    extract_effective_service_tier, forward_cli_approval_to_hub, resolve_hub_http_base_url,
    spawn_report_active_model, spawn_turn_process_telemetry_reporter,
};

const DEFAULT_SESSION_IDLE_TTL_SEC: u64 = 3_600;
const DEFAULT_CHAT_IDLE_TTL_SEC: u64 = 1_800;
const DEFAULT_MAX_CACHED_SESSIONS: usize = 12;
const RPC_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
const RPC_SESSION_CREATE_TIMEOUT: Duration = Duration::from_secs(45);

/// Configurable lifecycle policy governing scoped thread/session reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionReusePolicy {
    /// Optional hard turn cap (`None` = rely on model's native window & compaction).
    pub max_turns_per_session: Option<u32>,
    /// Optional hard context-token cap (`None` = rely on model's native window & compaction).
    pub max_context_tokens: Option<u64>,
    /// Idle TTL for subtask/goal sessions (`KHORA_SESSION_IDLE_TTL_SEC`, default 3600s).
    pub idle_ttl: Duration,
    /// Idle TTL for interactive `chat:{space}` sessions (`KHORA_CHAT_IDLE_TTL_SEC`, default 1800s).
    pub chat_idle_ttl: Duration,
    pub max_cached_sessions: usize,
}

impl SessionReusePolicy {
    #[must_use]
    pub fn from_env() -> Self {
        let max_turns = env::var("KHORA_SESSION_MAX_TURNS")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|&v| v > 0);
        let max_ctx = env::var("KHORA_SESSION_MAX_CONTEXT_TOKENS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&v| v > 0);
        let idle_sec = env::var("KHORA_SESSION_IDLE_TTL_SEC")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_SESSION_IDLE_TTL_SEC)
            .clamp(60, 86_400);
        let chat_idle_sec = env::var("KHORA_CHAT_IDLE_TTL_SEC")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_CHAT_IDLE_TTL_SEC)
            .clamp(60, 86_400);
        Self {
            max_turns_per_session: max_turns,
            max_context_tokens: max_ctx,
            idle_ttl: Duration::from_secs(idle_sec),
            chat_idle_ttl: Duration::from_secs(chat_idle_sec),
            max_cached_sessions: DEFAULT_MAX_CACHED_SESSIONS,
        }
    }

    #[must_use]
    pub fn ttl_for_scope(&self, scope: &str) -> Duration {
        if scope.starts_with("chat:") {
            self.chat_idle_ttl
        } else {
            self.idle_ttl
        }
    }
}

/// Derives an optional reuse scope key from an incoming turn dispatch.
///
/// - Same-subtask continuations return `Some("subtask:{id}")` (or `Some("goal:{id}")`).
/// - Interactive conversations outside ambient `sp_global` return `Some("chat:{space_id}")` so
///   active troubleshooting keeps native working memory until idle TTL (30m) or `/new`.
/// - Background memory curation, ambient world stimuli, reflex turns, and `sys_*` probes return
///   `None` so they stay strictly ephemeral.
#[must_use]
pub fn derive_session_scope(dispatch: &TurnDispatchPayload) -> Option<String> {
    let stage = dispatch
        .stage_hint
        .as_deref()
        .map(str::trim)
        .unwrap_or_default();
    if stage == "memory_consolidation_curator"
        || stage.contains("world_stimulus")
        || stage.contains("reflex_")
        || dispatch.input.from_id == "world_stimulus"
        || dispatch.input.from_id == "world_pulse"
    {
        return None;
    }

    let trimmed = dispatch.input.content.trim();
    if trimmed.starts_with('{')
        && let Ok(v) = serde_json::from_str::<Value>(trimmed)
        && matches!(
            v.get("kind").and_then(Value::as_str),
            Some("goal_subtask" | "goal_subtask_verify")
        )
    {
        if let Some(st) = v
            .get("subtask_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(format!("subtask:{st}"));
        }
        if let Some(goal) = v
            .get("goal_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(format!("goal:{goal}"));
        }
    }

    if dispatch.input.from_id.starts_with("sys_") {
        return None;
    }

    let space = dispatch.space_id.trim();
    if !space.is_empty() && space != "sp_global" {
        return Some(format!("chat:{space}"));
    }

    None
}

/// Checks whether persistent daemon mode is enabled (defaults to `true`).
#[must_use]
pub fn persistent_daemon_enabled() -> bool {
    env::var("KHORA_PERSISTENT_DAEMON")
        .ok()
        .map(|v| {
            let low = v.trim().to_ascii_lowercase();
            !matches!(low.as_str(), "0" | "false" | "off" | "no")
        })
        .unwrap_or(true)
}

fn hash_config_fingerprint(parts: &[&str]) -> u64 {
    let mut h = DefaultHasher::new();
    for part in parts {
        part.hash(&mut h);
        0xffu8.hash(&mut h);
    }
    h.finish()
}

/// Builds a compact delta user prompt for a follow-up turn inside an already-warm session,
/// omitting redundant static memory/impression/history blocks that are already in session context.
#[must_use]
pub fn build_reused_turn_delta_prompt(dispatch: &TurnDispatchPayload) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.push(format!(
        "[Turn Context] space={} from={}",
        dispatch.space_id, dispatch.input.from_id
    ));
    if let Some(hint) = dispatch
        .stage_hint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(format!("Stage Hint: {hint}"));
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
            parts.push(format!("Ephemeral Hints: {}", joined.join(" | ")));
        }
    }
    parts.push(format!("Message / Task:\n{}", dispatch.input.content));
    parts.join("\n\n")
}

#[derive(Debug, Clone)]
struct CachedSessionEntry {
    session_id: String,
    config_hash: u64,
    turns_used: u32,
    last_context_tokens: u64,
    cumulative_in_tokens: u64,
    cumulative_cached_tokens: u64,
    cumulative_out_tokens: u64,
    last_used_at: Instant,
    in_use: bool,
}

impl CachedSessionEntry {
    fn is_reusable(
        &self,
        scope: &str,
        config_hash: u64,
        policy: SessionReusePolicy,
        now: Instant,
    ) -> bool {
        let under_turns = policy
            .max_turns_per_session
            .is_none_or(|cap| self.turns_used < cap);
        let under_ctx = policy
            .max_context_tokens
            .is_none_or(|cap| self.last_context_tokens < cap);
        !self.in_use
            && self.config_hash == config_hash
            && under_turns
            && under_ctx
            && now.saturating_duration_since(self.last_used_at) <= policy.ttl_for_scope(scope)
    }
}

#[derive(Debug, Default)]
struct ScopedSessionStore {
    by_scope: HashMap<String, CachedSessionEntry>,
}

type UsageTotals = (u64, u64, u64);

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClaimedSession {
    session_id: String,
    baseline_totals: UsageTotals,
}

struct SessionReleaseOutcome<'a> {
    scope: Option<&'a str>,
    session_id: &'a str,
    config_hash: u64,
    success: bool,
    last_context_tokens: u64,
    cumulative_totals: UsageTotals,
}

impl ScopedSessionStore {
    /// Claims a reusable session for `scope` if eligible; returns the claimed session or `None`
    /// if a fresh session should be started, along with any expired/replaced session IDs to close.
    fn try_claim(
        &mut self,
        scope: &str,
        config_hash: u64,
        policy: SessionReusePolicy,
        now: Instant,
    ) -> (Option<ClaimedSession>, Vec<String>) {
        let mut stale_ids = self.prune_expired(policy, now);
        if let Some(entry) = self.by_scope.get_mut(scope) {
            if entry.is_reusable(scope, config_hash, policy, now) {
                entry.in_use = true;
                entry.last_used_at = now;
                return (
                    Some(ClaimedSession {
                        session_id: entry.session_id.clone(),
                        baseline_totals: (
                            entry.cumulative_in_tokens,
                            entry.cumulative_cached_tokens,
                            entry.cumulative_out_tokens,
                        ),
                    }),
                    stale_ids,
                );
            }
            if !entry.in_use
                && let Some(old) = self.by_scope.remove(scope)
            {
                stale_ids.push(old.session_id);
            }
        }
        (None, stale_ids)
    }

    fn release_or_store(
        &mut self,
        outcome: SessionReleaseOutcome<'_>,
        policy: SessionReusePolicy,
        now: Instant,
    ) -> Vec<String> {
        let mut to_close = Vec::new();
        let Some(scope_key) = outcome.scope else {
            to_close.push(outcome.session_id.to_string());
            return to_close;
        };

        if !outcome.success {
            if let Some(existing) = self.by_scope.get(scope_key)
                && existing.session_id == outcome.session_id
            {
                self.by_scope.remove(scope_key);
            }
            to_close.push(outcome.session_id.to_string());
            return to_close;
        }

        let next_turns = match self.by_scope.get(scope_key) {
            Some(existing) if existing.session_id == outcome.session_id => existing.turns_used + 1,
            _ => 1,
        };

        let hit_turn_cap = policy
            .max_turns_per_session
            .is_some_and(|cap| next_turns >= cap);
        let hit_ctx_cap = policy
            .max_context_tokens
            .is_some_and(|cap| outcome.last_context_tokens >= cap);
        if hit_turn_cap || hit_ctx_cap {
            if let Some(existing) = self.by_scope.get(scope_key)
                && existing.session_id == outcome.session_id
            {
                self.by_scope.remove(scope_key);
            }
            to_close.push(outcome.session_id.to_string());
            return to_close;
        }

        if let Some(existing) = self.by_scope.get_mut(scope_key) {
            if existing.session_id == outcome.session_id {
                existing.in_use = false;
                existing.turns_used = next_turns;
                existing.last_context_tokens = outcome.last_context_tokens;
                existing.cumulative_in_tokens = outcome.cumulative_totals.0;
                existing.cumulative_cached_tokens = outcome.cumulative_totals.1;
                existing.cumulative_out_tokens = outcome.cumulative_totals.2;
                existing.last_used_at = now;
                return to_close;
            }
            if existing.in_use {
                // Another concurrent turn owns this scope's primary slot; retire our overflow session.
                to_close.push(outcome.session_id.to_string());
                return to_close;
            }
            to_close.push(existing.session_id.clone());
        }

        self.by_scope.insert(
            scope_key.to_string(),
            CachedSessionEntry {
                session_id: outcome.session_id.to_string(),
                config_hash: outcome.config_hash,
                turns_used: next_turns,
                last_context_tokens: outcome.last_context_tokens,
                cumulative_in_tokens: outcome.cumulative_totals.0,
                cumulative_cached_tokens: outcome.cumulative_totals.1,
                cumulative_out_tokens: outcome.cumulative_totals.2,
                last_used_at: now,
                in_use: false,
            },
        );

        while self.by_scope.len() > policy.max_cached_sessions {
            let oldest = self
                .by_scope
                .iter()
                .filter(|(_, e)| !e.in_use)
                .min_by_key(|(_, e)| e.last_used_at)
                .map(|(k, _)| k.clone());
            let Some(evict_key) = oldest else {
                break;
            };
            if let Some(evicted) = self.by_scope.remove(&evict_key) {
                to_close.push(evicted.session_id);
            }
        }
        to_close
    }

    fn prune_expired(&mut self, policy: SessionReusePolicy, now: Instant) -> Vec<String> {
        let expired_keys: Vec<String> = self
            .by_scope
            .iter()
            .filter(|(k, e)| {
                !e.in_use
                    && now.saturating_duration_since(e.last_used_at) > policy.ttl_for_scope(k)
            })
            .map(|(k, _)| k.clone())
            .collect();
        let mut ids = Vec::new();
        for key in expired_keys {
            if let Some(entry) = self.by_scope.remove(&key) {
                ids.push(entry.session_id);
            }
        }
        ids
    }

    fn drain_idle_session_ids(&mut self) -> Vec<String> {
        let idle_keys: Vec<String> = self
            .by_scope
            .iter()
            .filter(|(_, e)| !e.in_use)
            .map(|(k, _)| k.clone())
            .collect();
        let mut ids = Vec::new();
        for key in idle_keys {
            if let Some(entry) = self.by_scope.remove(&key) {
                ids.push(entry.session_id);
            }
        }
        ids
    }

    fn clear_all(&mut self) {
        self.by_scope.clear();
    }
}

// ============================================================================
// Persistent Codex App-Server Daemon (`codex app-server`)
// ============================================================================

struct RpcTransport {
    stdin: Arc<Mutex<ChildStdin>>,
    pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Value>>>>,
    streams: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<Value>>>>,
    next_id: AtomicI64,
    pid: Option<u32>,
    alive: Arc<std::sync::atomic::AtomicBool>,
    _child: Arc<Mutex<Child>>,
}

impl RpcTransport {
    async fn write_raw(&self, val: &Value) -> Result<(), AdapterError> {
        let mut guard = self.stdin.lock().await;
        let line = format!("{val}\n");
        guard.write_all(line.as_bytes()).await?;
        guard.flush().await?;
        Ok(())
    }

    async fn call(
        &self,
        method: &str,
        params: Value,
        call_timeout: Duration,
    ) -> Result<Value, AdapterError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().await;
            pending.insert(id, tx);
        }
        if let Err(err) = self
            .write_raw(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params,
            }))
            .await
        {
            let mut pending = self.pending.lock().await;
            pending.remove(&id);
            return Err(err);
        }
        match timeout(call_timeout, rx).await {
            Ok(Ok(resp)) => Ok(resp),
            Ok(Err(_)) => Err(AdapterError::Closed),
            Err(_) => {
                let mut pending = self.pending.lock().await;
                pending.remove(&id);
                Err(AdapterError::Backend(format!("rpc_timeout:{method}")))
            }
        }
    }

    async fn notify(&self, method: &str, params: Option<Value>) -> Result<(), AdapterError> {
        let body = match params {
            Some(p) => json!({ "jsonrpc": "2.0", "method": method, "params": p }),
            None => json!({ "jsonrpc": "2.0", "method": method }),
        };
        self.write_raw(&body).await
    }

    async fn register_stream(&self, key: String) -> mpsc::UnboundedReceiver<Value> {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut streams = self.streams.lock().await;
        streams.insert(key, tx);
        rx
    }

    async fn unregister_stream(&self, key: &str) {
        let mut streams = self.streams.lock().await;
        streams.remove(key);
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }
}

struct CodexDaemonState {
    transport: Option<Arc<RpcTransport>>,
    launch_fingerprint: u64,
    sessions: ScopedSessionStore,
}

/// Persistent `codex app-server` daemon manager shared across all turns of a `SubprocessBackend`.
#[derive(Clone)]
pub struct CodexAppServerPool {
    inner: Arc<Mutex<CodexDaemonState>>,
}

impl fmt::Debug for CodexAppServerPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CodexAppServerPool").finish()
    }
}

pub(crate) struct PersistentTurnContext<'a> {
    pub program: &'a str,
    pub extra_env: &'a [(String, String)],
    pub dispatch: TurnDispatchPayload,
    pub core_payload: Option<CorePayload>,
    pub local_attachments: Vec<LocalAttachment>,
    pub chunk_tx: mpsc::UnboundedSender<BackendChunk>,
    pub start: Instant,
}

impl Default for CodexAppServerPool {
    fn default() -> Self {
        Self::new()
    }
}

impl CodexAppServerPool {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(CodexDaemonState {
                transport: None,
                launch_fingerprint: 0,
                sessions: ScopedSessionStore::default(),
            })),
        }
    }

    /// Clears all cached idle Codex threads while keeping the warm `codex app-server` daemon alive.
    pub async fn reset_sessions(&self) {
        let mut guard = self.inner.lock().await;
        let _ = guard.sessions.drain_idle_session_ids();
    }

    async fn ensure_transport(
        &self,
        program: &str,
        passthrough_args: &[String],
        extra_env: &[(String, String)],
    ) -> Result<Arc<RpcTransport>, AdapterError> {
        let mut fp_parts: Vec<&str> = Vec::with_capacity(1 + passthrough_args.len());
        fp_parts.push(program);
        for a in passthrough_args {
            fp_parts.push(a.as_str());
        }
        let launch_fp = hash_config_fingerprint(&fp_parts);

        let mut guard = self.inner.lock().await;
        if let Some(ref existing) = guard.transport
            && existing.is_alive()
            && guard.launch_fingerprint == launch_fp
        {
            return Ok(Arc::clone(existing));
        }

        // Tear down dead or config-drifted daemon cleanly.
        if let Some(old) = guard.transport.take() {
            let mut child_guard = old._child.lock().await;
            let _ = child_guard.kill().await;
        }
        guard.sessions.clear_all();

        let mut cmd = Command::new(program);
        cmd.arg("app-server")
            .args(passthrough_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (k, v) in extra_env {
            cmd.env(k, v);
        }

        let mut child = cmd.spawn()?;
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or(AdapterError::Protocol(ErrCode::InternalError))?;
        let stdout = child
            .stdout
            .take()
            .ok_or(AdapterError::Protocol(ErrCode::InternalError))?;
        if let Some(mut stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
            });
        }

        let pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let streams: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));

        let reader_pending = Arc::clone(&pending);
        let reader_streams = Arc::clone(&streams);
        let reader_alive = Arc::clone(&alive);

        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(raw)) = lines.next_line().await {
                let line = raw.trim();
                if line.is_empty() {
                    continue;
                }
                let Ok(msg) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                // Server-initiated request has BOTH "method" and "id"; RPC response has "id" and no "method".
                let has_method = msg.get("method").and_then(Value::as_str).is_some();
                if !has_method && let Some(id) = msg.get("id").and_then(Value::as_i64) {
                    let tx = {
                        let mut map = reader_pending.lock().await;
                        map.remove(&id)
                    };
                    if let Some(tx) = tx {
                        let _ = tx.send(msg);
                    }
                    continue;
                }
                if let Some(thread_id) = msg
                    .get("params")
                    .and_then(|p| {
                        p.get("threadId")
                            .or_else(|| p.get("thread").and_then(|t| t.get("id")))
                    })
                    .and_then(Value::as_str)
                {
                    let tx = {
                        let map = reader_streams.lock().await;
                        map.get(thread_id).cloned()
                    };
                    if let Some(tx) = tx {
                        let _ = tx.send(msg);
                    }
                }
            }
            reader_alive.store(false, Ordering::Release);
            {
                let mut map = reader_pending.lock().await;
                map.clear();
            }
            {
                let mut map = reader_streams.lock().await;
                map.clear();
            }
        });

        let transport = Arc::new(RpcTransport {
            stdin: Arc::new(Mutex::new(stdin)),
            pending,
            streams,
            next_id: AtomicI64::new(1),
            pid,
            alive,
            _child: Arc::new(Mutex::new(child)),
        });

        let init_resp = transport
            .call(
                "initialize",
                json!({
                    "clientInfo": { "name": "khora-adapter", "version": "0.1.0" },
                    "capabilities": {}
                }),
                RPC_HANDSHAKE_TIMEOUT,
            )
            .await?;
        if init_resp.get("error").is_some() {
            return Err(AdapterError::Backend(format!(
                "codex_initialize_failed: {init_resp}"
            )));
        }
        transport.notify("notifications/initialized", None).await?;

        guard.transport = Some(Arc::clone(&transport));
        guard.launch_fingerprint = launch_fp;
        Ok(transport)
    }

    pub(crate) async fn execute_turn(
        &self,
        ctx: PersistentTurnContext<'_>,
    ) -> Result<BackendOutput, AdapterError> {
        let PersistentTurnContext {
            program,
            extra_env,
            dispatch,
            core_payload,
            local_attachments,
            chunk_tx,
            start,
        } = ctx;
        let hub_http = resolve_hub_http_base_url(None).unwrap_or_default();
        let node_token = env::var("KHORA_TOKEN").unwrap_or_default();
        let node_id = env::var("KHORA_NODE_ID").unwrap_or_default();
        let cwd = env::current_dir()
            .ok()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| ".".to_string());

        let service_tier_override =
            extract_effective_service_tier(dispatch.runtime_control.as_ref());
        let passthrough_args =
            codex_app_server_passthrough_args(dispatch.runtime_control.as_ref());

        let transport = self
            .ensure_transport(program, &passthrough_args, extra_env)
            .await?;

        let _telemetry_guard = spawn_turn_process_telemetry_reporter(
            transport.pid,
            if hub_http.is_empty() {
                None
            } else {
                Some(hub_http.clone())
            },
            node_id.clone(),
            node_token.clone(),
            dispatch.turn_id.clone(),
        );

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

        let security_tier = dispatch
            .security_policy
            .as_ref()
            .map_or(SecurityTier::RequireApproval, |p| p.tier);
        let (approval_policy, sandbox_mode) = match security_tier {
            SecurityTier::FullAccess => ("never", "danger-full-access"),
            SecurityTier::Allowlist | SecurityTier::RequireApproval => {
                ("on-request", "workspace-write")
            }
        };

        let is_curator = dispatch.stage_hint.as_deref().map(str::trim)
            == Some("memory_consolidation_curator");

        let config_hash = hash_config_fingerprint(&[
            model_override.as_deref().unwrap_or(""),
            service_tier_override.as_deref().unwrap_or(""),
            approval_policy,
            sandbox_mode,
            app_server_dev_instructions.as_deref().unwrap_or(""),
            if override_personality_none { "none" } else { "default" },
            &cwd,
        ]);

        let policy = SessionReusePolicy::from_env();
        let scope = derive_session_scope(&dispatch);
        let now = Instant::now();

        let claimed = if let Some(ref scope_key) = scope {
            let mut guard = self.inner.lock().await;
            let (hit, _stale) = guard
                .sessions
                .try_claim(scope_key, config_hash, policy, now);
            hit
        } else {
            None
        };

        let (thread_id, reused, baseline_totals) = if let Some(hit) = claimed {
            (hit.session_id, true, hit.baseline_totals)
        } else {
            let mut thread_params = json!({
                "cwd": cwd,
                "approvalPolicy": approval_policy,
                "sandbox": sandbox_mode,
                "ephemeral": scope.is_none(),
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
            if !is_curator
                && let Some(ref dev) = app_server_dev_instructions
                && let Some(obj) = thread_params.as_object_mut()
            {
                obj.insert("developerInstructions".to_string(), Value::String(dev.clone()));
            }
            if override_personality_none
                && let Some(obj) = thread_params.as_object_mut()
            {
                obj.insert("personality".to_string(), Value::String("none".to_string()));
            }
            if is_curator
                && let Some(obj) = thread_params.as_object_mut()
            {
                // Keep curator turns strictly isolated, read-only, and free of MCP tool schemas.
                obj.insert("ephemeral".to_string(), Value::Bool(true));
                obj.insert("sandbox".to_string(), Value::String("read-only".to_string()));
                obj.insert("config".to_string(), json!({ "mcp_servers": {} }));
            }

            let start_resp = transport
                .call("thread/start", thread_params, RPC_SESSION_CREATE_TIMEOUT)
                .await?;
            let tid = start_resp
                .get("result")
                .and_then(|r| {
                    r.get("thread")
                        .and_then(|t| t.get("id"))
                        .or_else(|| r.get("threadId"))
                })
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if tid.is_empty() {
                return Err(AdapterError::Backend(format!(
                    "codex_thread_start_failed: {start_resp}"
                )));
            }
            if let Some(m) = start_resp
                .get("result")
                .and_then(|r| r.get("model"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                spawn_report_active_model(
                    Some(hub_http.clone()),
                    node_id.clone(),
                    node_token.clone(),
                    m.to_string(),
                );
            }
            (tid, false, (0u64, 0u64, 0u64))
        };

        let mut rx = transport.register_stream(thread_id.clone()).await;

        let prompt_text = if reused {
            build_reused_turn_delta_prompt(&dispatch)
        } else {
            codex_prompt.user_prompt
        };

        let mut turn_inputs: Vec<Value> = vec![json!({
            "type": "text",
            "text": prompt_text,
        })];
        for att in &local_attachments {
            if att.kind == "image" || att.kind == "sticker" {
                turn_inputs.push(json!({
                    "type": "localImage",
                    "path": att.local_path,
                }));
            }
        }
        let mut turn_params = json!({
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

        let turn_start_resp = transport
            .call("turn/start", turn_params, RPC_SESSION_CREATE_TIMEOUT)
            .await;
        let active_codex_turn_id = match turn_start_resp {
            Ok(resp) if resp.get("error").is_none() => resp
                .get("result")
                .and_then(|r| r.get("turn").and_then(|t| t.get("id")).or_else(|| r.get("turnId")))
                .and_then(Value::as_str)
                .map(str::to_string),
            other => {
                transport.unregister_stream(&thread_id).await;
                let mut guard = self.inner.lock().await;
                let _ = guard.sessions.release_or_store(
                    SessionReleaseOutcome {
                        scope: scope.as_deref(),
                        session_id: &thread_id,
                        config_hash,
                        success: false,
                        last_context_tokens: 0,
                        cumulative_totals: baseline_totals,
                    },
                    policy,
                    Instant::now(),
                );
                return Err(AdapterError::Backend(format!(
                    "codex_turn_start_failed: {other:?}"
                )));
            }
        };

        // Ensure cancelling this future sends `turn/interrupt` rather than killing the shared daemon.
        struct CodexInterruptGuard {
            transport: Arc<RpcTransport>,
            thread_id: String,
            turn_id: Option<String>,
            armed: bool,
        }
        impl Drop for CodexInterruptGuard {
            fn drop(&mut self) {
                if self.armed
                    && let Some(tid) = self.turn_id.take()
                {
                    let transport = Arc::clone(&self.transport);
                    let thread_id = self.thread_id.clone();
                    tokio::spawn(async move {
                        let _ = transport
                            .call(
                                "turn/interrupt",
                                json!({ "threadId": thread_id, "turnId": tid }),
                                Duration::from_secs(5),
                            )
                            .await;
                        transport.unregister_stream(&thread_id).await;
                    });
                }
            }
        }
        let mut interrupt_guard = CodexInterruptGuard {
            transport: Arc::clone(&transport),
            thread_id: thread_id.clone(),
            turn_id: active_codex_turn_id,
            armed: true,
        };

        let mut output_buf = String::new();
        let mut status_code: u16 = 0;
        let mut turn_completed = false;
        let mut last_context_tokens: u64 = 0;
        let mut latest_totals = baseline_totals;
        let mut last_step_usage: Option<(u64, u64, u64)> = None;

        while let Some(msg) = rx.recv().await {
            let Some(method) = msg.get("method").and_then(Value::as_str) else {
                continue;
            };
            let params = msg.get("params");

            // Handle server-initiated approval requests when running in non-FullAccess tiers.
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
                let p = params.cloned().unwrap_or_else(|| json!({}));
                let _ = chunk_tx.send(BackendChunk {
                    phase_code: PhaseCode::ToolExec,
                    delta: format!("[approval_pending] {tool_id}: {p}"),
                    usage: None,
                });
                let decision = forward_cli_approval_to_hub(
                    &hub_http,
                    &node_token,
                    &dispatch.turn_id,
                    &dispatch.space_id,
                    tool_id,
                    &p,
                )
                .await;
                let _ = transport
                    .write_raw(&json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": { "decision": decision }
                    }))
                    .await;
                continue;
            }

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
                "item/commandExecution/outputDelta" | "item/fileChange/outputDelta" => {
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
                "thread/tokenUsage/updated" => {
                    if let Some(tu) = params.and_then(|p| p.get("tokenUsage")) {
                        if let Some(last) = tu.get("last") {
                            let l_in = last.get("inputTokens").and_then(Value::as_u64).unwrap_or(0);
                            let l_ca = last
                                .get("cachedInputTokens")
                                .and_then(Value::as_u64)
                                .unwrap_or(0);
                            let l_out = last
                                .get("outputTokens")
                                .and_then(Value::as_u64)
                                .unwrap_or(0);
                            last_context_tokens = l_in;
                            last_step_usage = Some((l_in, l_ca, l_out));
                        }
                        if let Some(total) = tu.get("total") {
                            let t_in = total.get("inputTokens").and_then(Value::as_u64).unwrap_or(0);
                            let t_ca = total
                                .get("cachedInputTokens")
                                .and_then(Value::as_u64)
                                .unwrap_or(0);
                            let t_out = total
                                .get("outputTokens")
                                .and_then(Value::as_u64)
                                .unwrap_or(0);
                            latest_totals = (t_in, t_ca, t_out);
                            let delta_usage = UsageStats {
                                in_tokens: t_in.saturating_sub(baseline_totals.0),
                                cached_in_tokens: t_ca.saturating_sub(baseline_totals.1),
                                out_tokens: t_out.saturating_sub(baseline_totals.2),
                                latency_ms: u64::try_from(start.elapsed().as_millis())
                                    .unwrap_or(u64::MAX),
                            };
                            let _ = chunk_tx.send(BackendChunk {
                                phase_code: PhaseCode::Reasoning,
                                delta: String::new(),
                                usage: Some(delta_usage),
                            });
                        }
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
                    if st.eq_ignore_ascii_case("failed") || st.eq_ignore_ascii_case("interrupted") {
                        status_code = 1;
                    }
                    break;
                }
                _ => {}
            }
        }

        interrupt_guard.armed = false;
        transport.unregister_stream(&thread_id).await;

        if !turn_completed && output_buf.is_empty() && status_code == 0 {
            status_code = 1;
        }

        {
            let mut guard = self.inner.lock().await;
            let _ = guard.sessions.release_or_store(
                SessionReleaseOutcome {
                    scope: scope.as_deref(),
                    session_id: &thread_id,
                    config_hash,
                    success: turn_completed && status_code == 0,
                    last_context_tokens,
                    cumulative_totals: latest_totals,
                },
                policy,
                Instant::now(),
            );
        }

        let (in_tokens, cached_in_tokens, out_tokens) = if latest_totals.0 > baseline_totals.0
            || latest_totals.2 > baseline_totals.2
        {
            (
                latest_totals.0.saturating_sub(baseline_totals.0),
                latest_totals.1.saturating_sub(baseline_totals.1),
                latest_totals.2.saturating_sub(baseline_totals.2),
            )
        } else if let Some((l_in, l_ca, l_out)) = last_step_usage {
            (l_in, l_ca, l_out)
        } else {
            (0, 0, 0)
        };

        Ok(BackendOutput {
            status_code,
            output: output_buf,
            usage: UsageStats {
                in_tokens,
                cached_in_tokens,
                out_tokens,
                latency_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
            },
        })
    }
}

// ============================================================================
// Persistent Antigravity ACP Daemon (`agy acp`)
// ============================================================================

/// Resolves effective Antigravity model ID from optional override, default model, and effort/reflex.
#[must_use]
pub fn resolve_agy_model(
    base_model: &str,
    effort: ReasoningEffort,
    has_explicit_override: bool,
    is_fast_reflex: bool,
) -> String {
    let model = base_model.trim();
    let effective = if model.is_empty() {
        "gemini-4-neon-high"
    } else {
        model
    };
    let lower = effective.to_ascii_lowercase();
    let Some((family, _suffix)) = [
        ("gemini-4-neon-", true),
        ("gemini-4-carbon-", false),
        ("gemini-4-hydrogen-", true),
        ("claude-opus-5-5-", false),
        ("claude-sonnet-5-5-", false),
    ]
    .iter()
    .find_map(|(prefix, supports_xhigh)| {
        lower
            .strip_prefix(prefix)
            .filter(|suf| matches!(*suf, "low" | "medium" | "high" | "xhigh"))
            .map(|_| (&prefix[..prefix.len() - 1], *supports_xhigh))
    }) else {
        return effective.to_string();
    };

    if is_fast_reflex || matches!(effort, ReasoningEffort::Off | ReasoningEffort::Low) {
        return format!("{family}-low");
    }
    if !has_explicit_override {
        return match effort {
            ReasoningEffort::Medium => format!("{family}-medium"),
            ReasoningEffort::High => format!("{family}-high"),
            ReasoningEffort::Max => {
                if family == "gemini-4-neon" || family == "gemini-4-hydrogen" {
                    format!("{family}-xhigh")
                } else {
                    format!("{family}-high")
                }
            }
            ReasoningEffort::Auto | ReasoningEffort::Off | ReasoningEffort::Low => {
                effective.to_string()
            }
        };
    }
    effective.to_string()
}

struct AgyDaemonState {
    transport: Option<Arc<RpcTransport>>,
    launch_fingerprint: u64,
    sessions: ScopedSessionStore,
}

/// Persistent `agy acp` stdio JSON-RPC daemon manager shared across turns of an Antigravity node.
#[derive(Clone)]
pub struct AgyAcpPool {
    inner: Arc<Mutex<AgyDaemonState>>,
}

impl fmt::Debug for AgyAcpPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgyAcpPool").finish()
    }
}

impl Default for AgyAcpPool {
    fn default() -> Self {
        Self::new()
    }
}

impl AgyAcpPool {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(AgyDaemonState {
                transport: None,
                launch_fingerprint: 0,
                sessions: ScopedSessionStore::default(),
            })),
        }
    }

    /// Closes and clears all cached idle AGY ACP sessions while keeping the warm `agy acp` daemon alive.
    pub async fn reset_sessions(&self) {
        let (transport, to_close) = {
            let mut guard = self.inner.lock().await;
            let ids = guard.sessions.drain_idle_session_ids();
            (guard.transport.clone(), ids)
        };
        if let Some(tx) = transport {
            Self::spawn_close_sessions(tx, to_close);
        }
    }

    async fn ensure_transport(
        &self,
        program: &str,
        full_access: bool,
        extra_env: &[(String, String)],
    ) -> Result<Arc<RpcTransport>, AdapterError> {
        let mode_flag = if full_access { "full" } else { "default" };
        let launch_fp = hash_config_fingerprint(&[program, mode_flag]);

        let mut guard = self.inner.lock().await;
        if let Some(ref existing) = guard.transport
            && existing.is_alive()
            && guard.launch_fingerprint == launch_fp
        {
            return Ok(Arc::clone(existing));
        }

        if let Some(old) = guard.transport.take() {
            let mut child_guard = old._child.lock().await;
            let _ = child_guard.kill().await;
        }
        guard.sessions.clear_all();

        let mut cmd = Command::new(program);
        cmd.arg("acp");
        if full_access {
            cmd.arg("--dangerously-skip-permissions");
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (k, v) in extra_env {
            cmd.env(k, v);
        }

        let mut child = cmd.spawn()?;
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or(AdapterError::Protocol(ErrCode::InternalError))?;
        let stdout = child
            .stdout
            .take()
            .ok_or(AdapterError::Protocol(ErrCode::InternalError))?;
        if let Some(mut stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
            });
        }

        let pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let streams: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));

        let reader_pending = Arc::clone(&pending);
        let reader_streams = Arc::clone(&streams);
        let reader_alive = Arc::clone(&alive);

        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(raw)) = lines.next_line().await {
                let line = raw.trim();
                if line.is_empty() {
                    continue;
                }
                let Ok(msg) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                let has_method = msg.get("method").and_then(Value::as_str).is_some();
                if !has_method && let Some(id) = msg.get("id").and_then(Value::as_i64) {
                    let tx = {
                        let mut map = reader_pending.lock().await;
                        map.remove(&id)
                    };
                    if let Some(tx) = tx {
                        let _ = tx.send(msg);
                    }
                    continue;
                }
                if let Some(session_id) = msg
                    .get("params")
                    .and_then(|p| p.get("sessionId"))
                    .and_then(Value::as_str)
                {
                    let tx = {
                        let map = reader_streams.lock().await;
                        map.get(session_id).cloned()
                    };
                    if let Some(tx) = tx {
                        let _ = tx.send(msg);
                    }
                }
            }
            reader_alive.store(false, Ordering::Release);
            {
                let mut map = reader_pending.lock().await;
                map.clear();
            }
            {
                let mut map = reader_streams.lock().await;
                map.clear();
            }
        });

        let transport = Arc::new(RpcTransport {
            stdin: Arc::new(Mutex::new(stdin)),
            pending,
            streams,
            next_id: AtomicI64::new(1),
            pid,
            alive,
            _child: Arc::new(Mutex::new(child)),
        });

        let init_resp = transport
            .call(
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientCapabilities": {}
                }),
                RPC_HANDSHAKE_TIMEOUT,
            )
            .await?;
        if init_resp.get("error").is_some() {
            return Err(AdapterError::Backend(format!(
                "agy_acp_initialize_failed: {init_resp}"
            )));
        }

        guard.transport = Some(Arc::clone(&transport));
        guard.launch_fingerprint = launch_fp;
        Ok(transport)
    }

    fn spawn_close_sessions(transport: Arc<RpcTransport>, session_ids: Vec<String>) {
        if session_ids.is_empty() {
            return;
        }
        tokio::spawn(async move {
            for sid in session_ids {
                let _ = transport
                    .call(
                        "session/close",
                        json!({ "sessionId": sid }),
                        Duration::from_secs(5),
                    )
                    .await;
            }
        });
    }

    pub(crate) async fn execute_turn(
        &self,
        ctx: PersistentTurnContext<'_>,
    ) -> Result<BackendOutput, AdapterError> {
        let PersistentTurnContext {
            program,
            extra_env,
            dispatch,
            core_payload,
            local_attachments: _,
            chunk_tx,
            start,
        } = ctx;
        let hub_http = resolve_hub_http_base_url(None).unwrap_or_default();
        let node_token = env::var("KHORA_TOKEN").unwrap_or_default();
        let node_id = env::var("KHORA_NODE_ID").unwrap_or_default();
        let mcp_url = env::var("KHORA_MCP_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let cwd = env::var("KHORA_WORKDIR")
            .ok()
            .or_else(|| env::var("AGY_WORKDIR").ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                env::current_dir()
                    .ok()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|| ".".to_string())
            });

        let full_access = dispatch
            .security_policy
            .as_ref()
            .is_none_or(|p| p.tier == SecurityTier::FullAccess);

        let transport = self
            .ensure_transport(program, full_access, extra_env)
            .await?;

        let _telemetry_guard = spawn_turn_process_telemetry_reporter(
            transport.pid,
            if hub_http.is_empty() {
                None
            } else {
                Some(hub_http.clone())
            },
            node_id.clone(),
            node_token.clone(),
            dispatch.turn_id.clone(),
        );

        let stage_hint = dispatch
            .stage_hint
            .as_deref()
            .map(str::trim)
            .unwrap_or_default();
        let is_curator = stage_hint == "memory_consolidation_curator";
        let effort = dispatch
            .runtime_control
            .as_ref()
            .map_or(ReasoningEffort::Auto, |rc| rc.reasoning_effort);
        let is_fast_reflex = matches!(effort, ReasoningEffort::Off | ReasoningEffort::Low)
            || stage_hint.contains("reflex_fast_mode")
            || stage_hint.contains("fast_chat_mode")
            || stage_hint.contains("reflex_light_mode");

        let default_model = env::var("AGY_MODEL")
            .ok()
            .or_else(|| env::var("KHORA_MODEL").ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "gemini-4-neon-high".to_string());
        let explicit_override = dispatch
            .runtime_control
            .as_ref()
            .and_then(|rc| rc.model_override.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                env::var("KHORA_MODEL_OVERRIDE")
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            });
        let resolved_model = resolve_agy_model(
            explicit_override.as_deref().unwrap_or(&default_model),
            effort,
            explicit_override.is_some(),
            is_fast_reflex,
        );

        spawn_report_active_model(
            Some(hub_http.clone()),
            node_id.clone(),
            node_token.clone(),
            resolved_model.clone(),
        );

        let prompt_parts =
            build_codex_turn_parts(&dispatch, core_payload.as_ref(), &node_id, &cwd);
        let system_append = prompt_parts.developer_instructions.clone();

        let config_hash = hash_config_fingerprint(&[
            &resolved_model,
            if full_access { "full" } else { "default" },
            system_append.as_deref().unwrap_or(""),
            &cwd,
            if is_curator { "curator" } else { "normal" },
        ]);

        let policy = SessionReusePolicy::from_env();
        let scope = derive_session_scope(&dispatch);
        let now = Instant::now();

        let (claimed, stale_ids) = if let Some(ref scope_key) = scope {
            let mut guard = self.inner.lock().await;
            guard
                .sessions
                .try_claim(scope_key, config_hash, policy, now)
        } else {
            (None, Vec::new())
        };
        Self::spawn_close_sessions(Arc::clone(&transport), stale_ids);

        let (session_id, reused) = if let Some(hit) = claimed {
            (hit.session_id, true)
        } else {
            let mcp_servers: Vec<Value> = if !is_curator
                && let Some(ref url) = mcp_url
                && !node_token.is_empty()
            {
                vec![json!({
                    "type": "http",
                    "name": "khora-world",
                    "url": url,
                    "headers": [{ "name": "Authorization", "value": format!("Bearer {node_token}") }],
                })]
            } else {
                Vec::new()
            };

            let mut params = json!({
                "cwd": cwd,
                "mcpServers": mcp_servers,
            });
            if !is_curator
                && let Some(ref append) = system_append
                && let Some(obj) = params.as_object_mut()
            {
                obj.insert(
                    "_meta".to_string(),
                    json!({
                        "antigravity": {
                            "systemPrompt": { "append": append }
                        }
                    }),
                );
            }

            let resp = transport
                .call("session/new", params, RPC_SESSION_CREATE_TIMEOUT)
                .await?;
            let sid = resp
                .get("result")
                .and_then(|r| r.get("sessionId"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if sid.is_empty() {
                return Err(AdapterError::Backend(format!(
                    "agy_session_new_failed: {resp}"
                )));
            }

            let _ = transport
                .call(
                    "session/set_model",
                    json!({ "sessionId": sid, "modelId": resolved_model }),
                    RPC_HANDSHAKE_TIMEOUT,
                )
                .await;
            (sid, false)
        };

        let mut rx = transport.register_stream(session_id.clone()).await;

        struct AgyCancelGuard {
            transport: Arc<RpcTransport>,
            session_id: String,
            armed: bool,
        }
        impl Drop for AgyCancelGuard {
            fn drop(&mut self) {
                if self.armed {
                    let transport = Arc::clone(&self.transport);
                    let sid = self.session_id.clone();
                    tokio::spawn(async move {
                        let _ = transport
                            .notify("session/cancel", Some(json!({ "sessionId": sid })))
                            .await;
                        transport.unregister_stream(&sid).await;
                    });
                }
            }
        }
        let mut cancel_guard = AgyCancelGuard {
            transport: Arc::clone(&transport),
            session_id: session_id.clone(),
            armed: true,
        };

        let prompt_text = if reused {
            build_reused_turn_delta_prompt(&dispatch)
        } else {
            prompt_parts.user_prompt
        };

        // Drain session/update notifications concurrently while awaiting the session/prompt RPC response.
        let chunk_tx_stream = chunk_tx.clone();
        let stream_task = tokio::spawn(async move {
            let mut out = String::new();
            let mut turn_usage = UsageStats::default();
            let mut last_used_ctx: u64 = 0;

            while let Some(msg) = rx.recv().await {
                if msg.get("method").and_then(Value::as_str) != Some("session/update") {
                    continue;
                }
                let Some(upd) = msg.get("params").and_then(|p| p.get("update")) else {
                    continue;
                };
                match upd.get("sessionUpdate").and_then(Value::as_str) {
                    Some("agent_message_chunk") => {
                        if let Some(text) = upd
                            .get("content")
                            .and_then(|c| c.get("text"))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            out.push_str(text);
                            let _ = chunk_tx_stream.send(BackendChunk {
                                phase_code: PhaseCode::OutputDelta,
                                delta: text.to_string(),
                                usage: None,
                            });
                        }
                    }
                    Some("agent_thought_chunk") => {
                        if let Some(text) = upd
                            .get("content")
                            .and_then(|c| c.get("text"))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            let _ = chunk_tx_stream.send(BackendChunk {
                                phase_code: PhaseCode::Reasoning,
                                delta: text.to_string(),
                                usage: None,
                            });
                        }
                    }
                    Some("tool_call" | "tool_call_update") => {
                        let label = upd
                            .get("title")
                            .or_else(|| upd.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("tool");
                        let _ = chunk_tx_stream.send(BackendChunk {
                            phase_code: PhaseCode::ToolExec,
                            delta: format!("[{label}]"),
                            usage: None,
                        });
                    }
                    Some("usage_update") => {
                        if let Some(used) = upd.get("used").and_then(Value::as_u64) {
                            last_used_ctx = last_used_ctx.max(used);
                        }
                        if let Some(tu) = upd
                            .get("_meta")
                            .and_then(|m| m.get("antigravity"))
                            .and_then(|a| a.get("turnUsage"))
                        {
                            let in_t = tu.get("inputTokens").and_then(Value::as_u64).unwrap_or(0);
                            let out_t = tu.get("outputTokens").and_then(Value::as_u64).unwrap_or(0);
                            let ca_t = tu
                                .get("cachedReadTokens")
                                .and_then(Value::as_u64)
                                .unwrap_or(0);
                            if in_t > 0 || out_t > 0 {
                                turn_usage.in_tokens = turn_usage.in_tokens.max(in_t);
                                turn_usage.cached_in_tokens = turn_usage.cached_in_tokens.max(ca_t);
                                turn_usage.out_tokens = turn_usage.out_tokens.max(out_t);
                                let mut live = turn_usage.clone();
                                live.latency_ms = u64::try_from(start.elapsed().as_millis())
                                    .unwrap_or(u64::MAX);
                                let _ = chunk_tx_stream.send(BackendChunk {
                                    phase_code: PhaseCode::Reasoning,
                                    delta: String::new(),
                                    usage: Some(live),
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
            (out, turn_usage, last_used_ctx)
        });

        // Prompt calls may run long builds/tests; use a generous 4-hour ceiling while relying on
        // Hub stall recovery & cancellation for stuck turns.
        let prompt_resp = transport
            .call(
                "session/prompt",
                json!({
                    "sessionId": session_id,
                    "prompt": [{ "type": "text", "text": prompt_text }],
                }),
                Duration::from_secs(14_400),
            )
            .await;

        cancel_guard.armed = false;
        transport.unregister_stream(&session_id).await;
        let (output_buf, mut usage, mut last_used_ctx) = stream_task
            .await
            .unwrap_or_else(|_| (String::new(), UsageStats::default(), 0));

        let status_code: u16 = match prompt_resp {
            Ok(ref resp) if resp.get("error").is_none() => {
                if let Some(u) = resp.get("result").and_then(|r| r.get("usage")) {
                    let in_t = u.get("inputTokens").and_then(Value::as_u64).unwrap_or(0);
                    let out_t = u.get("outputTokens").and_then(Value::as_u64).unwrap_or(0);
                    let ca_t = u
                        .get("cachedReadTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    if in_t > 0 || out_t > 0 {
                        usage.in_tokens = usage.in_tokens.max(in_t);
                        usage.cached_in_tokens = usage.cached_in_tokens.max(ca_t);
                        usage.out_tokens = usage.out_tokens.max(out_t);
                        last_used_ctx = last_used_ctx.max(in_t);
                    }
                }
                0
            }
            _ => 1,
        };

        let to_close = {
            let mut guard = self.inner.lock().await;
            guard.sessions.release_or_store(
                SessionReleaseOutcome {
                    scope: scope.as_deref(),
                    session_id: &session_id,
                    config_hash,
                    success: status_code == 0,
                    last_context_tokens: last_used_ctx,
                    cumulative_totals: (usage.in_tokens, usage.cached_in_tokens, usage.out_tokens),
                },
                policy,
                Instant::now(),
            )
        };
        Self::spawn_close_sessions(Arc::clone(&transport), to_close);

        usage.latency_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(BackendOutput {
            status_code,
            output: output_buf,
            usage,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use khora_proto::{GovPolicy, SecurityPolicy, TurnInputRef};

    fn sample_dispatch(space: &str, from: &str, stage: Option<&str>, content: &str) -> TurnDispatchPayload {
        TurnDispatchPayload {
            turn_id: "t_1".to_string(),
            event_id: "e_1".to_string(),
            space_id: space.to_string(),
            meta_version: 1,
            input: TurnInputRef {
                from_id: from.to_string(),
                content: content.to_string(),
            },
            recalled_cards: Vec::new(),
            ephemeral_hints: Vec::new(),
            stage_hint: stage.map(str::to_string),
            gov_policy: GovPolicy::Autonomous,
            turn_token_budget: 0,
            security_policy: Some(SecurityPolicy {
                tier: SecurityTier::FullAccess,
                tool_allowlist: Vec::new(),
                cmd_allowlist: Vec::new(),
                approval_timeout_sec: 0,
                approval_timeout_action: khora_proto::ApprovalTimeoutAction::RejectAndContinue,
            }),
            runtime_control: None,
            recent_history: Vec::new(),
            relation_hints: Vec::new(),
        }
    }

    #[test]
    fn derive_session_scope_reuses_chat_and_subtask_while_keeping_background_clean() {
        let curator = sample_dispatch("sp_global", "sys", Some("memory_consolidation_curator"), "{}");
        assert_eq!(derive_session_scope(&curator), None);

        let stimulus = sample_dispatch("sp_global", "world_stimulus", Some("reflex_light_mode"), "hi");
        assert_eq!(derive_session_scope(&stimulus), None);

        let sys_probe = sample_dispatch("sp_zero", "sys_watchdog", None, "ping");
        assert_eq!(derive_session_scope(&sys_probe), None);

        let chat = sample_dispatch("sp_zero", "admin_0", None, "hello");
        assert_eq!(derive_session_scope(&chat).as_deref(), Some("chat:sp_zero"));

        let subtask = sample_dispatch(
            "sp_zero",
            "sys_goal",
            None,
            r#"{"kind":"goal_subtask","goal_id":"g_1","subtask_id":"st_42"}"#,
        );
        assert_eq!(derive_session_scope(&subtask).as_deref(), Some("subtask:st_42"));
    }

    #[test]
    fn scoped_session_store_preserves_subtask_and_chat_ttl_without_artificial_cutoffs() {
        let policy = SessionReusePolicy {
            max_turns_per_session: None,
            max_context_tokens: None,
            idle_ttl: Duration::from_secs(3_600),
            chat_idle_ttl: Duration::from_secs(1_800),
            max_cached_sessions: 3,
        };
        let mut store = ScopedSessionStore::default();
        let t0 = Instant::now();

        // Store high-context subtask turn -> stays reusable (no artificial 120k mid-task wipe).
        let closed = store.release_or_store(
            SessionReleaseOutcome {
                scope: Some("subtask:st_42"),
                session_id: "s1",
                config_hash: 100,
                success: true,
                last_context_tokens: 180_000,
                cumulative_totals: (180_000, 150_000, 4_000),
            },
            policy,
            t0,
        );
        assert!(closed.is_empty());

        // Claim for yield resume with same config -> hit!
        let (claimed, _) = store.try_claim("subtask:st_42", 100, policy, t0 + Duration::from_secs(5));
        assert_eq!(
            claimed,
            Some(ClaimedSession {
                session_id: "s1".to_string(),
                baseline_totals: (180_000, 150_000, 4_000),
            })
        );

        // Concurrent claim while s1 is in_use -> miss (does not collide).
        let (concurrent, _) =
            store.try_claim("subtask:st_42", 100, policy, t0 + Duration::from_secs(6));
        assert!(concurrent.is_none());

        // Release and verify config change invalidates it cleanly.
        let _ = store.release_or_store(
            SessionReleaseOutcome {
                scope: Some("subtask:st_42"),
                session_id: "s1",
                config_hash: 100,
                success: true,
                last_context_tokens: 210_000,
                cumulative_totals: (390_000, 340_000, 8_000),
            },
            policy,
            t0 + Duration::from_secs(10),
        );
        let (after_cfg_change, stale) =
            store.try_claim("subtask:st_42", 999, policy, t0 + Duration::from_secs(11));
        assert!(after_cfg_change.is_none());
        assert_eq!(stale, vec!["s1".to_string()]);

        // Interactive chat scope reuses within 30m chat_idle_ttl and expires after 30m.
        let _ = store.release_or_store(
            SessionReleaseOutcome {
                scope: Some("chat:sp_zero"),
                session_id: "s_chat",
                config_hash: 300,
                success: true,
                last_context_tokens: 18_000,
                cumulative_totals: (18_000, 7_500, 30),
            },
            policy,
            t0,
        );
        let (chat_hit, _) =
            store.try_claim("chat:sp_zero", 300, policy, t0 + Duration::from_secs(600));
        assert!(chat_hit.is_some());
        let _ = store.release_or_store(
            SessionReleaseOutcome {
                scope: Some("chat:sp_zero"),
                session_id: "s_chat",
                config_hash: 300,
                success: true,
                last_context_tokens: 22_000,
                cumulative_totals: (40_000, 25_000, 90),
            },
            policy,
            t0 + Duration::from_secs(610),
        );
        let (chat_expired, expired_ids) =
            store.try_claim("chat:sp_zero", 300, policy, t0 + Duration::from_secs(2_500));
        assert!(chat_expired.is_none());
        assert_eq!(expired_ids, vec!["s_chat".to_string()]);

        // Ephemeral turn (scope = None) is immediately returned for close.
        let closed_ephemeral = store.release_or_store(
            SessionReleaseOutcome {
                scope: None,
                session_id: "s_curator",
                config_hash: 400,
                success: true,
                last_context_tokens: 8_000,
                cumulative_totals: (8_000, 0, 12),
            },
            policy,
            t0,
        );
        assert_eq!(closed_ephemeral, vec!["s_curator".to_string()]);
    }

    #[test]
    fn resolve_agy_model_honors_effort_and_fast_reflex() {
        assert_eq!(
            resolve_agy_model("gemini-4-neon-high", ReasoningEffort::Auto, false, true),
            "gemini-4-neon-low"
        );
        assert_eq!(
            resolve_agy_model("gemini-4-neon-high", ReasoningEffort::Max, false, false),
            "gemini-4-neon-xhigh"
        );
        assert_eq!(
            resolve_agy_model("gemini-4-neon-medium", ReasoningEffort::High, true, false),
            "gemini-4-neon-medium"
        );
    }
}
