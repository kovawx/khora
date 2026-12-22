//! Local-first workspace bridge for external agents (e.g., Claude Code, Codex, Gemini CLI, OpenClaw).
//!
//! Synchronizes:
//! - Agent persona (`SOUL.md` / `CLAUDE.md` / `AGENTS.md`) via `POST /v1/nodes/{id}/sync/persona`
//!   under `SyncMode::HubManaged (0)`, `AgentLocal (1)`, or `Bidirectional (2)` (non-destructive conflict proposals).
//! - Local-first private memory (`MEMORY.md` / `.jsonl`) via cursor + content-hash deduplication.
//! - Read-only shared team context (`.khora/shared-context.md`) projected from Hub `SpaceShared`/`GlobalShared`.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use khora_proto::{
    AdapterPolicy, CorePayload, ErrorBody, LocalMemoryEntry, MemoryCard, MemorySyncReq,
    MemorySyncRes, PersonaSyncReq, PersonaSyncRes, SyncMode, SyncResolution,
    compute_core_payload_hash, compute_stable_hash_hex,
};
use serde::{Deserialize, Serialize};

use crate::AdapterError;

const SYNC_STATE_FILENAME: &str = "sync_state.json";
const PRIVATE_SYNC_MARKER: &str = "<!-- khora:private-sync -->";
const SHARED_READONLY_HEADER: &str = "<!-- khora:shared-readonly -->";
const DEFAULT_SYNC_INTERVAL_SECS: u64 = 300;
const MAX_LOCAL_MEMORY_FILE_BYTES: u64 = 1_048_576;

/// Configuration for [`LocalWorkspaceBridge`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalSyncConfig {
    pub hub_http_url: String,
    pub state_dir: PathBuf,
    pub persona_file: Option<PathBuf>,
    pub persona_sync_mode: SyncMode,
    pub private_memory_file: Option<PathBuf>,
    /// Additional local memory files or directories (`*.md` / `*.jsonl`) scanned periodically.
    pub extra_memory_paths: Vec<PathBuf>,
    pub shared_context_file: Option<PathBuf>,
    pub space_ids: Vec<String>,
    pub include_global: bool,
    /// Periodic background sync interval in seconds (`0` disables timer, keeps startup + post-turn sync).
    pub sync_interval_sec: u64,
    /// Source host label tagged onto synced entries (`host:<name>`).
    pub source_host: String,
}

impl LocalSyncConfig {
    /// Builds a [`LocalSyncConfig`] from environment variables if any local sync path is configured.
    ///
    /// Recognized env vars:
    /// - `KHORA_HUB_URL` (optional override; otherwise derived from `hub_ws_url`)
    /// - `KHORA_SYNC_STATE_DIR` (defaults to `.khora-sync`)
    /// - `KHORA_PERSONA_FILE` (e.g., `SOUL.md`, `CLAUDE.md`, `AGENTS.md`)
    /// - `KHORA_SYNC_MODE` (`0|hub`, `1|local`, `2|bidirectional`)
    /// - `KHORA_PRIVATE_MEMORY_FILE` (primary local file or directory; pulled cloud cards mirror here)
    /// - `KHORA_PRIVATE_MEMORY_PATHS` (optional comma/semicolon-separated extra files or directories)
    /// - `KHORA_SHARED_CONTEXT_FILE` (e.g., `.khora/shared-context.md`)
    /// - `KHORA_SYNC_SPACES` (comma-separated space IDs)
    /// - `KHORA_SYNC_GLOBAL` (`1|true` to include `GlobalShared` cards)
    /// - `KHORA_SYNC_INTERVAL_SEC` (periodic sync interval in seconds; default `300`, `0` = off)
    /// - `KHORA_SYNC_HOST` (optional machine label; defaults to `COMPUTERNAME`/`HOSTNAME`)
    pub fn from_env(hub_ws_url: &str) -> Result<Option<Self>, AdapterError> {
        let persona_file = non_empty_env_path("KHORA_PERSONA_FILE");
        let private_memory_file = non_empty_env_path("KHORA_PRIVATE_MEMORY_FILE");
        let extra_memory_paths = parse_env_path_list("KHORA_PRIVATE_MEMORY_PATHS");
        let shared_context_file = non_empty_env_path("KHORA_SHARED_CONTEXT_FILE");

        if persona_file.is_none()
            && private_memory_file.is_none()
            && extra_memory_paths.is_empty()
            && shared_context_file.is_none()
        {
            return Ok(None);
        }

        let hub_http_url = env::var("KHORA_HUB_URL")
            .ok()
            .or_else(|| env::var("KHORA_HUB_HTTP_URL").ok())
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| derive_hub_http_url(hub_ws_url));
        let state_dir = non_empty_env_path("KHORA_SYNC_STATE_DIR")
            .unwrap_or_else(|| PathBuf::from(".khora-sync"));
        let persona_sync_mode = parse_sync_mode_env(env::var("KHORA_SYNC_MODE").ok().as_deref())?;
        let space_ids = env::var("KHORA_SYNC_SPACES")
            .ok()
            .map(|raw| {
                raw.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let include_global = env::var("KHORA_SYNC_GLOBAL").ok().is_some_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
        });
        let sync_interval_sec = env::var("KHORA_SYNC_INTERVAL_SEC")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_SYNC_INTERVAL_SECS);
        let source_host = env::var("KHORA_SYNC_HOST")
            .ok()
            .or_else(|| env::var("COMPUTERNAME").ok())
            .or_else(|| env::var("HOSTNAME").ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "local".to_string());

        Ok(Some(Self {
            hub_http_url,
            state_dir,
            persona_file,
            persona_sync_mode,
            private_memory_file,
            extra_memory_paths,
            shared_context_file,
            space_ids,
            include_global,
            sync_interval_sec,
            source_host,
        }))
    }
    /// Applies cloud-authoritative [`AdapterPolicy`] overrides onto a base local sync config
    /// (zero restart). Automatically initializes a default `~/.khora-sync/<node_id>` layout if
    /// local env sync wasn't configured yet but the cloud policy enables memory sync.
    #[must_use]
    pub fn apply_cloud_policy(
        base: Option<&Self>,
        policy: &AdapterPolicy,
        hub_ws_url: &str,
        node_id: &str,
    ) -> Option<Self> {
        let cloud_wants_sync = policy.sync_mode.is_some()
            || policy.sync_interval_sec.is_some()
            || policy.include_global.is_some()
            || !policy.private_memory_paths.is_empty();

        let mut cfg = match base {
            Some(existing) => existing.clone(),
            None if cloud_wants_sync => {
                let home = user_home_dir().unwrap_or_else(|| PathBuf::from("."));
                let state_dir = home.join(".khora-sync").join(node_id);
                let source_host = env::var("KHORA_SYNC_HOST")
                    .ok()
                    .or_else(|| env::var("COMPUTERNAME").ok())
                    .or_else(|| env::var("HOSTNAME").ok())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "local".to_string());
                Self {
                    hub_http_url: derive_hub_http_url(hub_ws_url),
                    state_dir: state_dir.clone(),
                    persona_file: None,
                    persona_sync_mode: SyncMode::Bidirectional,
                    private_memory_file: Some(state_dir.join("MEMORY.md")),
                    extra_memory_paths: Vec::new(),
                    shared_context_file: Some(state_dir.join("shared-context.md")),
                    space_ids: Vec::new(),
                    include_global: true,
                    sync_interval_sec: DEFAULT_SYNC_INTERVAL_SECS,
                    source_host,
                }
            }
            None => return None,
        };

        if let Some(mode) = policy.sync_mode {
            cfg.persona_sync_mode = mode;
        }
        if let Some(interval) = policy.sync_interval_sec {
            cfg.sync_interval_sec = interval;
        }
        if let Some(inc_global) = policy.include_global {
            cfg.include_global = inc_global;
        }
        if !policy.private_memory_paths.is_empty() {
            cfg.extra_memory_paths = policy
                .private_memory_paths
                .iter()
                .map(|p| expand_tilde_path(p))
                .collect();
        }
        Some(cfg)
    }
}

fn user_home_dir() -> Option<PathBuf> {
    env::var("HOME")
        .ok()
        .or_else(|| env::var("USERPROFILE").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Expands leading `~/` or `~\` using `$HOME` / `$USERPROFILE`.
#[must_use]
pub fn expand_tilde_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
        && let Some(home) = user_home_dir()
    {
        return home.join(rest);
    }
    if trimmed == "~"
        && let Some(home) = user_home_dir()
    {
        return home;
    }
    PathBuf::from(trimmed)
}

fn parse_env_path_list(key: &str) -> Vec<PathBuf> {
    env::var(key)
        .ok()
        .map(|raw| {
            raw.split([',', ';'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

/// Converts `ws://host:port/v1/ws/node` (or `wss://...`) into `http://host:port` (or `https://...`).
#[must_use]
pub fn derive_hub_http_url(hub_ws_url: &str) -> String {
    let trimmed = hub_ws_url.trim();
    let switched = if let Some(rest) = trimmed.strip_prefix("wss://") {
        format!("https://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("ws://") {
        format!("http://{rest}")
    } else {
        trimmed.to_string()
    };
    if let Some((base, _)) = switched.split_once("/v1/ws/") {
        base.trim_end_matches('/').to_string()
    } else {
        switched.trim_end_matches('/').to_string()
    }
}

fn non_empty_env_path(key: &str) -> Option<PathBuf> {
    env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn parse_sync_mode_env(raw: Option<&str>) -> Result<SyncMode, AdapterError> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(SyncMode::Bidirectional),
        Some(v) => match v.to_ascii_lowercase().as_str() {
            "0" | "hub" | "hub_managed" => Ok(SyncMode::HubManaged),
            "1" | "local" | "agent_local" => Ok(SyncMode::AgentLocal),
            "2" | "bidirectional" | "bi" => Ok(SyncMode::Bidirectional),
            _ => Err(AdapterError::Config("KHORA_SYNC_MODE")),
        },
    }
}

/// Persisted local sync watermark & deduplication state (`.khora-sync/sync_state.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalSyncState {
    #[serde(default)]
    pub base_meta_version: u64,
    #[serde(default)]
    pub last_persona_hash: String,
    #[serde(default)]
    pub private_cursor_ts: i64,
    #[serde(default)]
    pub known_hashes: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_conflict_proposal_id: Option<String>,
}

/// Summary returned by a single [`LocalWorkspaceBridge::sync_once`] cycle.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncCycleReport {
    pub persona_resolution: Option<SyncResolution>,
    pub meta_version: u64,
    pub conflict_proposal_id: Option<String>,
    pub pushed_private: u32,
    pub deduped_private: u32,
    pub pulled_private: usize,
    pub projected_shared: usize,
}

/// Bridge syncing local workspace persona/memory files with `khorad` over REST.
#[derive(Debug, Clone)]
pub struct LocalWorkspaceBridge {
    config: LocalSyncConfig,
    http: reqwest::Client,
}

impl LocalWorkspaceBridge {
    #[must_use]
    pub fn new(config: LocalSyncConfig) -> Self {
        Self {
            config,
            http: reqwest::Client::new(),
        }
    }

    fn state_path(&self) -> PathBuf {
        self.config.state_dir.join(SYNC_STATE_FILENAME)
    }

    fn load_state(&self) -> Result<LocalSyncState, AdapterError> {
        let path = self.state_path();
        if !path.exists() {
            return Ok(LocalSyncState::default());
        }
        let raw = fs::read_to_string(&path)?;
        serde_json::from_str(&raw).map_err(|err| AdapterError::Serialization(err.to_string()))
    }

    fn save_state(&self, state: &LocalSyncState) -> Result<(), AdapterError> {
        fs::create_dir_all(&self.config.state_dir)?;
        let encoded = serde_json::to_string_pretty(state)
            .map_err(|err| AdapterError::Serialization(err.to_string()))?;
        fs::write(self.state_path(), encoded)?;
        Ok(())
    }

    /// Executes one full persona + memory synchronization cycle against `khorad`.
    pub async fn sync_once(
        &self,
        node_id: &str,
        token: &str,
    ) -> Result<SyncCycleReport, AdapterError> {
        let mut state = self.load_state()?;
        let mut report = SyncCycleReport::default();

        // 1. Persona synchronization
        if let Some(ref persona_path) = self.config.persona_file {
            let local_text = if persona_path.exists() {
                fs::read_to_string(persona_path)?
            } else {
                String::new()
            };
            let trimmed = local_text.trim();
            let local_cp = if trimmed.is_empty() {
                None
            } else {
                Some(CorePayload {
                    essence: trimmed.to_string(),
                    samples: Vec::new(),
                })
            };
            let local_hash = local_cp
                .as_ref()
                .map(compute_core_payload_hash)
                .unwrap_or_default();

            let send_payload = match self.config.persona_sync_mode {
                SyncMode::HubManaged => None,
                SyncMode::AgentLocal => local_cp,
                SyncMode::Bidirectional => {
                    let changed_locally = !local_hash.is_empty()
                        && (state.last_persona_hash.is_empty()
                            || local_hash != state.last_persona_hash);
                    if changed_locally { local_cp } else { None }
                }
            };

            let req = PersonaSyncReq {
                sync_mode: self.config.persona_sync_mode,
                base_meta_version: state.base_meta_version,
                local_hash,
                core_payload: send_payload,
            };
            let url = format!(
                "{}/v1/nodes/{node_id}/sync/persona",
                self.config.hub_http_url.trim_end_matches('/')
            );
            let res: PersonaSyncRes = self.post_json(&url, token, &req).await?;

            report.persona_resolution = Some(res.resolution);
            report.meta_version = res.meta_version;
            report
                .conflict_proposal_id
                .clone_from(&res.conflict_proposal_id);

            match res.resolution {
                SyncResolution::NoChange | SyncResolution::AppliedToHub => {
                    state.base_meta_version = res.meta_version;
                    state.last_persona_hash = res.hub_hash;
                    state.last_conflict_proposal_id = None;
                }
                SyncResolution::PullFromHub => {
                    if let Some(cp) = res.core_payload {
                        write_text_creating_parents(persona_path, &format_core_payload(&cp))?;
                    }
                    state.base_meta_version = res.meta_version;
                    state.last_persona_hash = res.hub_hash;
                    state.last_conflict_proposal_id = None;
                }
                SyncResolution::ConflictProposed => {
                    // Preserve local file untouched; record proposal ID for human review.
                    state.last_conflict_proposal_id = res.conflict_proposal_id;
                }
            }
        }

        // 2. Private memory bidirectional sync + read-only shared context projection
        if self.config.private_memory_file.is_some()
            || !self.config.extra_memory_paths.is_empty()
            || self.config.shared_context_file.is_some()
        {
            let now_ts = current_unix_ts();
            let mut push_private = Vec::new();
            let mut candidate_hashes = Vec::new();

            if self.config.persona_sync_mode != SyncMode::HubManaged {
                let mut scan_roots: Vec<PathBuf> = Vec::new();
                if let Some(ref p) = self.config.private_memory_file {
                    scan_roots.push(p.clone());
                }
                scan_roots.extend(self.config.extra_memory_paths.iter().cloned());
                let resolved_files = collect_local_memory_files(&scan_roots);
                for file_path in resolved_files {
                    if let Ok(entries) = read_local_private_entries(&file_path, now_ts) {
                        for entry in entries {
                            if !state.known_hashes.contains(&entry.content_hash) {
                                candidate_hashes.push(entry.content_hash.clone());
                                push_private.push(entry);
                            }
                        }
                    }
                }
            }

            let mem_req = MemorySyncReq {
                private_since_ts: state.private_cursor_ts,
                space_ids: self.config.space_ids.clone(),
                push_private,
                include_global: self.config.include_global,
                sync_mode: Some(self.config.persona_sync_mode),
                source_host: Some(self.config.source_host.clone()),
            };
            let url = format!(
                "{}/v1/nodes/{node_id}/sync/memory",
                self.config.hub_http_url.trim_end_matches('/')
            );
            let mem_res: MemorySyncRes = self.post_json(&url, token, &mem_req).await?;

            for h in candidate_hashes {
                state.known_hashes.insert(h);
            }
            for h in &mem_res.revoked_hashes {
                state.known_hashes.insert(h.clone());
            }
            report.pushed_private = mem_res.accepted_push_count;
            report.deduped_private = mem_res.deduped_push_count;

            if let Some(ref priv_target) = self.config.private_memory_file {
                let mirror_path = if priv_target.is_dir() {
                    priv_target.join("MEMORY.md")
                } else {
                    priv_target.clone()
                };
                if !mem_res.revoked_hashes.is_empty() && mirror_path.exists() {
                    let _ = prune_revoked_from_local_mirror(&mirror_path, &mem_res.revoked_hashes);
                }
                let mut new_cards = Vec::new();
                for card in mem_res.private_cards {
                    let hash = compute_stable_hash_hex(card.summary.trim());
                    if state.known_hashes.insert(hash) {
                        new_cards.push(card);
                    }
                }
                if !new_cards.is_empty() {
                    append_pulled_private_cards(&mirror_path, &new_cards)?;
                }
                report.pulled_private = new_cards.len();
            }

            if let Some(ref shared_path) = self.config.shared_context_file {
                let rendered = render_shared_projection(&mem_res.shared_cards);
                write_text_creating_parents(shared_path, &rendered)?;
                report.projected_shared = mem_res.shared_cards.len();
            }

            state.private_cursor_ts = mem_res.next_cursor_ts;
        }

        self.save_state(&state)?;
        Ok(report)
    }

    async fn post_json<Req: Serialize, Res: for<'de> Deserialize<'de>>(
        &self,
        url: &str,
        token: &str,
        body: &Req,
    ) -> Result<Res, AdapterError> {
        let resp = self
            .http
            .post(url)
            .bearer_auth(token)
            .json(body)
            .send()
            .await
            .map_err(|err| AdapterError::Backend(err.to_string()))?;
        let status = resp.status();
        let bytes = resp
            .bytes()
            .await
            .map_err(|err| AdapterError::Backend(err.to_string()))?;
        if !status.is_success() {
            if let Ok(err_body) = serde_json::from_slice::<ErrorBody>(&bytes) {
                return Err(AdapterError::Protocol(err_body.err_code));
            }
            return Err(AdapterError::Backend(format!("http_{}", status.as_u16())));
        }
        serde_json::from_slice(&bytes).map_err(|err| AdapterError::Serialization(err.to_string()))
    }
}

fn format_core_payload(cp: &CorePayload) -> String {
    let mut out = cp.essence.trim().to_string();
    for sample in &cp.samples {
        let s = sample.trim();
        if !s.is_empty() {
            out.push('\n');
            out.push_str(s);
        }
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

fn write_text_creating_parents(path: &Path, content: &str) -> Result<(), AdapterError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)?;
    Ok(())
}

fn is_jsonl_path(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
}

fn collect_local_memory_files(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut seen = BTreeSet::new();
    for root in roots {
        if !root.exists() {
            continue;
        }
        if root.is_file() {
            if fs::metadata(root).is_ok_and(|m| m.len() <= MAX_LOCAL_MEMORY_FILE_BYTES)
                && seen.insert(root.clone())
            {
                files.push(root.clone());
            }
        } else if root.is_dir()
            && let Ok(rd) = fs::read_dir(root)
        {
            let mut dir_entries: Vec<PathBuf> =
                rd.filter_map(|e| e.ok().map(|x| x.path())).collect();
            dir_entries.sort();
            for p in dir_entries {
                if !p.is_file() {
                    continue;
                }
                let ok_ext = p.extension().and_then(|s| s.to_str()).is_some_and(|e| {
                    e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("jsonl")
                });
                if ok_ext
                    && fs::metadata(&p).is_ok_and(|m| m.len() <= MAX_LOCAL_MEMORY_FILE_BYTES)
                    && seen.insert(p.clone())
                {
                    files.push(p);
                }
            }
        }
    }
    files
}

fn prune_revoked_from_local_mirror(
    path: &Path,
    revoked_hashes: &[String],
) -> Result<(), AdapterError> {
    if revoked_hashes.is_empty() || !path.exists() {
        return Ok(());
    }
    let revoked: BTreeSet<&str> = revoked_hashes.iter().map(String::as_str).collect();
    let raw = fs::read_to_string(path)?;
    if is_jsonl_path(path) {
        let mut kept = Vec::new();
        let mut changed = false;
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let drop_it = serde_json::from_str::<LocalMemoryEntry>(trimmed)
                .ok()
                .is_some_and(|e| {
                    let h = if e.content_hash.trim().is_empty() {
                        compute_stable_hash_hex(e.summary.trim())
                    } else {
                        e.content_hash
                    };
                    revoked.contains(h.as_str())
                });
            if drop_it {
                changed = true;
            } else {
                kept.push(line);
            }
        }
        if changed {
            let mut out = kept.join("\n");
            if !out.is_empty() {
                out.push('\n');
            }
            fs::write(path, out)?;
        }
        return Ok(());
    }

    let Some(marker_pos) = raw.find(PRIVATE_SYNC_MARKER) else {
        return Ok(());
    };
    let (prefix, suffix) = raw.split_at(marker_pos);
    let mut kept_lines = Vec::new();
    let mut changed = false;
    for (idx, line) in suffix.lines().enumerate() {
        if idx == 0 {
            kept_lines.push(line);
            continue;
        }
        let body = line
            .trim()
            .strip_prefix("- ")
            .or_else(|| line.trim().strip_prefix("* "))
            .unwrap_or(line.trim())
            .trim();
        if !body.is_empty() && revoked.contains(compute_stable_hash_hex(body).as_str()) {
            changed = true;
            continue;
        }
        kept_lines.push(line);
    }
    if changed {
        let mut next = String::from(prefix);
        next.push_str(&kept_lines.join("\n"));
        if !next.ends_with('\n') {
            next.push('\n');
        }
        fs::write(path, next)?;
    }
    Ok(())
}

fn read_local_private_entries(
    path: &Path,
    default_ts: i64,
) -> Result<Vec<LocalMemoryEntry>, AdapterError> {
    let raw = fs::read_to_string(path)?;
    let source_file_tag = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(|n| {
            let clean: String = n
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '.' | '_' | '-'))
                .take(48)
                .collect();
            format!("file:{clean}")
        })
        .filter(|t| t.len() > 5);
    let mut out = Vec::new();
    if is_jsonl_path(path) {
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(mut entry) = serde_json::from_str::<LocalMemoryEntry>(trimmed) {
                let s = entry.summary.trim();
                if !s.is_empty() {
                    if entry.content_hash.trim().is_empty() {
                        entry.content_hash = compute_stable_hash_hex(s);
                    }
                    if entry.created_at <= 0 {
                        entry.created_at = default_ts;
                    }
                    if let Some(ref ftag) = source_file_tag
                        && !entry.entity_ids.iter().any(|e| e == ftag)
                    {
                        entry.entity_ids.push(ftag.clone());
                    }
                    out.push(entry);
                }
            }
        }
        return Ok(out);
    }

    let mut in_code_fence = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence
            || trimmed.is_empty()
            || trimmed.starts_with("<!--")
            || trimmed.starts_with('#')
        {
            continue;
        }
        let body = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .unwrap_or(trimmed)
            .trim();
        if body.len() < 4 || body.len() > 1500 {
            continue;
        }
        let mut entity_ids = Vec::new();
        if let Some(ref ftag) = source_file_tag {
            entity_ids.push(ftag.clone());
        }
        out.push(LocalMemoryEntry {
            content_hash: compute_stable_hash_hex(body),
            summary: body.to_string(),
            entity_ids,
            importance: 0.7,
            pinned: false,
            created_at: default_ts,
        });
    }
    Ok(out)
}

fn append_pulled_private_cards(path: &Path, cards: &[MemoryCard]) -> Result<(), AdapterError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut existing = if path.exists() {
        fs::read_to_string(path)?
    } else {
        String::new()
    };
    if !existing.is_empty() && !existing.ends_with('\n') {
        existing.push('\n');
    }

    if is_jsonl_path(path) {
        for card in cards {
            let entry = LocalMemoryEntry {
                content_hash: compute_stable_hash_hex(card.summary.trim()),
                summary: card.summary.clone(),
                entity_ids: card.entity_ids.clone(),
                importance: card.importance,
                pinned: card.pinned,
                created_at: card.created_at,
            };
            let line = serde_json::to_string(&entry)
                .map_err(|err| AdapterError::Serialization(err.to_string()))?;
            existing.push_str(&line);
            existing.push('\n');
        }
    } else {
        if !existing.contains(PRIVATE_SYNC_MARKER) {
            if !existing.is_empty() {
                existing.push('\n');
            }
            existing.push_str(PRIVATE_SYNC_MARKER);
            existing.push('\n');
        }
        for card in cards {
            existing.push_str("- ");
            existing.push_str(card.summary.trim());
            existing.push('\n');
        }
    }
    fs::write(path, existing)?;
    Ok(())
}

fn render_shared_projection(cards: &[MemoryCard]) -> String {
    let mut out = String::from(SHARED_READONLY_HEADER);
    out.push('\n');
    for card in cards {
        out.push_str("- [scope=");
        out.push_str(&(card.mem_scope as u8).to_string());
        out.push_str(" owner=");
        out.push_str(&card.owner_id);
        out.push_str(" id=");
        out.push_str(&card.card_id);
        out.push_str("] ");
        out.push_str(card.summary.trim());
        out.push('\n');
    }
    out
}

fn current_unix_ts() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_hub_http_url_maps_ws_and_wss_cleanly() {
        assert_eq!(
            derive_hub_http_url("ws://127.0.0.1:7420/v1/ws/node"),
            "http://127.0.0.1:7420"
        );
        assert_eq!(
            derive_hub_http_url("wss://khora.example.com/v1/ws/node"),
            "https://khora.example.com"
        );
    }

    #[test]
    fn prune_revoked_removes_deleted_cloud_cards_from_local_mirror()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("khora_sync_prune_{}", current_unix_ts()));
        let _ = fs::create_dir_all(&dir);
        let md = dir.join("MEMORY.md");
        fs::write(
            &md,
            "# Notes\n- keep local manual note\n\n<!-- khora:private-sync -->\n- keep cloud card\n- revoke this card\n",
        )?;
        let revoked = vec![compute_stable_hash_hex("revoke this card")];
        prune_revoked_from_local_mirror(&md, &revoked)?;
        let after = fs::read_to_string(&md)?;
        assert!(after.contains("keep local manual note"));
        assert!(after.contains("keep cloud card"));
        assert!(!after.contains("revoke this card"));
        fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
