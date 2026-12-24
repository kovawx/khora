//! Engine-level adapter release registry, hot node policy store, and hybrid
//! binary / source-build self-upgrade coordinator.
//!
//! Keeps Khora's orchestration core pure and 100% channel-agnostic: all lifecycle
//! alerts (`node_upgrade_available`, `node_upgrade_completed`, `node_upgrade_failed`)
//! flow through `HubState::emit_webhook_event` and generic signed action links.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use khora_proto::{
    AdapterPolicy, AdapterReleaseHint, ErrCode, NodeControlPayload, UpgradePolicy,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::state::HubState;

pub const RELEASES_EXT_NS: &str = "khora.releases";
pub const SOURCE_RELEASE_EXT_KEY: &str = "_source";
pub const NODE_RUNTIME_EXT_NS: &str = "khora.node_runtime";
pub const NODE_POLICY_EXT_NS: &str = "khora.node_policy";
pub const NODE_UPGRADE_EXT_NS: &str = "khora.node_upgrade";

/// Maximum uploaded adapter release binary size (64 MiB).
pub const MAX_RELEASE_UPLOAD_BYTES: usize = 64 * 1_048_576;

const MAX_RETAINED_VERSIONS_PER_TARGET: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterReleaseRecord {
    pub version: String,
    pub target_triple: String,
    pub filename: String,
    pub sha256: String,
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub uploaded_by: String,
    pub uploaded_at: i64,
    pub download_path: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetReleaseCatalog {
    pub target_triple: String,
    pub latest_version: String,
    #[serde(default)]
    pub releases: Vec<AdapterReleaseRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceReleaseAnnouncement {
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub announced_by: String,
    pub announced_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeRuntimeRecord {
    pub node_id: String,
    #[serde(default)]
    pub adapter_version: String,
    #[serde(default)]
    pub target_triple: String,
    #[serde(default)]
    pub upgrade_capable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_repo_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_name: Option<String>,
    #[serde(default)]
    pub last_seen_ts: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeUpgradeRecord {
    pub node_id: String,
    /// `"idle"` | `"dispatched"` | `"downloading"` | `"building"` | `"verifying"` | `"restarting"` | `"completed"` | `"rolled_back"` | `"failed"`
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notified_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeUpgradeStatusReport {
    pub state: String,
    #[serde(default)]
    pub from_version: Option<String>,
    #[serde(default)]
    pub to_version: Option<String>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub command_id: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeFleetReleaseView {
    pub node_id: String,
    pub connected: bool,
    pub lifecycle_state: u8,
    pub adapter_version: String,
    pub target_triple: String,
    pub upgrade_capable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_repo_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_name: Option<String>,
    pub last_seen_ts: i64,
    pub policy: AdapterPolicy,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_release: Option<AdapterReleaseHint>,
    pub upgrade_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upgrade_status: Option<NodeUpgradeRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdapterManifestView {
    pub targets: Vec<TargetReleaseCatalog>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_release: Option<SourceReleaseAnnouncement>,
    pub nodes: Vec<NodeFleetReleaseView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpgradeDispatchOutcome {
    pub node_id: String,
    pub dispatched: bool,
    pub command_id: Option<String>,
    pub target_version: Option<String>,
    pub method: String,
    pub reason: String,
}

/// Resolves the on-disk directory for uploaded adapter release binaries.
#[must_use]
pub fn resolve_default_releases_dir() -> PathBuf {
    if let Ok(raw) = std::env::var("KHORA_RELEASES_DIR")
        && !raw.trim().is_empty()
    {
        return PathBuf::from(raw.trim());
    }
    if let Ok(db_raw) = std::env::var("KHORA_DB_PATH")
        && !db_raw.trim().is_empty()
        && let Some(parent) = Path::new(db_raw.trim()).parent()
        && !parent.as_os_str().is_empty()
    {
        return parent.join("releases");
    }
    let container_data = Path::new("/data");
    if container_data.is_dir() {
        return container_data.join("releases");
    }
    std::env::temp_dir().join("khora_releases")
}

/// Strict path-safe validator for Rust target triples (e.g. `x86_64-pc-windows-msvc`).
#[must_use]
pub fn is_valid_target_triple(raw: &str) -> bool {
    let s = raw.trim();
    !s.is_empty()
        && s.len() <= 64
        && s != SOURCE_RELEASE_EXT_KEY
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Strict path-safe validator for release version strings (e.g. `0.2.0+da703c7`).
#[must_use]
pub fn is_valid_version_tag(raw: &str) -> bool {
    let s = raw.trim();
    !s.is_empty()
        && s.len() <= 64
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
}

#[must_use]
pub fn default_adapter_policy() -> AdapterPolicy {
    AdapterPolicy {
        upgrade_policy: UpgradePolicy::IdleAuto,
        sync_mode: None,
        sync_interval_sec: None,
        include_global: None,
        private_memory_paths: Vec::new(),
        allow_source_build_fallback: Some(true),
    }
}

#[must_use]
pub fn compute_sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn release_blob_path(base_dir: &Path, target: &str, version: &str, filename: &str) -> PathBuf {
    base_dir
        .join("adapter")
        .join(target)
        .join(version)
        .join(filename)
}

#[must_use]
pub fn default_binary_filename(target: &str) -> String {
    if target.to_ascii_lowercase().contains("windows") {
        "khora-adapter.exe".to_string()
    } else {
        "khora-adapter".to_string()
    }
}

/// Persists a verified binary adapter release for `target_triple` and prunes older revisions.
#[allow(clippy::too_many_arguments)]
pub fn save_binary_release(
    state: &HubState,
    target_triple: &str,
    version: &str,
    filename_hint: Option<&str>,
    bytes: &[u8],
    source_commit: Option<String>,
    notes: Option<String>,
    uploaded_by: &str,
    now_ts: i64,
) -> Result<AdapterReleaseRecord, ErrCode> {
    let target = target_triple.trim();
    let ver = version.trim();
    if !is_valid_target_triple(target) || !is_valid_version_tag(ver) || bytes.is_empty() {
        return Err(ErrCode::InvalidPayload);
    }
    if bytes.len() > MAX_RELEASE_UPLOAD_BYTES {
        return Err(ErrCode::InvalidPayload);
    }

    let filename = filename_hint
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 80
                && !s.contains('/')
                && !s.contains('\\')
                && !s.contains("..")
        })
        .map(str::to_string)
        .unwrap_or_else(|| default_binary_filename(target));

    let blob_path = release_blob_path(state.releases_dir(), target, ver, &filename);
    if let Some(parent) = blob_path.parent() {
        fs::create_dir_all(parent).map_err(|_| ErrCode::InternalError)?;
    }
    let tmp_path = blob_path.with_extension("upload.tmp");
    fs::write(&tmp_path, bytes).map_err(|_| ErrCode::InternalError)?;
    fs::rename(&tmp_path, &blob_path).map_err(|_| {
        let _ = fs::remove_file(&tmp_path);
        ErrCode::InternalError
    })?;

    let sha256 = compute_sha256_hex(bytes);
    let record = AdapterReleaseRecord {
        version: ver.to_string(),
        target_triple: target.to_string(),
        filename,
        sha256,
        size_bytes: bytes.len() as u64,
        source_commit: source_commit
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        notes: notes
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        uploaded_by: uploaded_by.to_string(),
        uploaded_at: now_ts,
        download_path: format!("/v1/releases/adapter/download/{target}/{ver}"),
    };

    let mut catalog = get_target_catalog(state, target).unwrap_or(TargetReleaseCatalog {
        target_triple: target.to_string(),
        latest_version: ver.to_string(),
        releases: Vec::new(),
    });
    catalog.releases.retain(|r| r.version != ver);
    catalog.releases.insert(0, record.clone());
    catalog.latest_version = ver.to_string();

    while catalog.releases.len() > MAX_RETAINED_VERSIONS_PER_TARGET {
        if let Some(evicted) = catalog.releases.pop() {
            let old_dir = state
                .releases_dir()
                .join("adapter")
                .join(target)
                .join(&evicted.version);
            let _ = fs::remove_dir_all(old_dir);
        }
    }

    let val = serde_json::to_value(&catalog).map_err(|_| ErrCode::InternalError)?;
    let _ = state
        .engine()
        .put_ext_doc(RELEASES_EXT_NS, target, val, now_ts)?;
    Ok(record)
}

/// Announces a source-buildable adapter version (used as hybrid fallback when no binary matches).
pub fn announce_source_release(
    state: &HubState,
    version: &str,
    source_commit: Option<String>,
    notes: Option<String>,
    announced_by: &str,
    now_ts: i64,
) -> Result<SourceReleaseAnnouncement, ErrCode> {
    let ver = version.trim();
    if !is_valid_version_tag(ver) {
        return Err(ErrCode::InvalidPayload);
    }
    let rec = SourceReleaseAnnouncement {
        version: ver.to_string(),
        source_commit: source_commit
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        notes: notes
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        announced_by: announced_by.to_string(),
        announced_at: now_ts,
    };
    let val = serde_json::to_value(&rec).map_err(|_| ErrCode::InternalError)?;
    let _ = state
        .engine()
        .put_ext_doc(RELEASES_EXT_NS, SOURCE_RELEASE_EXT_KEY, val, now_ts)?;
    Ok(rec)
}

#[must_use]
pub fn get_target_catalog(state: &HubState, target_triple: &str) -> Option<TargetReleaseCatalog> {
    if !is_valid_target_triple(target_triple) {
        return None;
    }
    state
        .engine()
        .get_ext_doc(RELEASES_EXT_NS, target_triple)
        .ok()
        .and_then(|d| serde_json::from_value(d.data).ok())
}

#[must_use]
pub fn get_source_release(state: &HubState) -> Option<SourceReleaseAnnouncement> {
    state
        .engine()
        .get_ext_doc(RELEASES_EXT_NS, SOURCE_RELEASE_EXT_KEY)
        .ok()
        .and_then(|d| serde_json::from_value(d.data).ok())
}

/// Reads an uploaded adapter release binary and its metadata record from disk.
pub fn read_release_binary(
    state: &HubState,
    target_triple: &str,
    version: &str,
) -> Result<(AdapterReleaseRecord, Vec<u8>), ErrCode> {
    if !is_valid_target_triple(target_triple) || !is_valid_version_tag(version) {
        return Err(ErrCode::InvalidPayload);
    }
    let catalog = get_target_catalog(state, target_triple).ok_or(ErrCode::ExtDocNotFound)?;
    let record = catalog
        .releases
        .into_iter()
        .find(|r| r.version == version)
        .ok_or(ErrCode::ExtDocNotFound)?;
    let path = release_blob_path(
        state.releases_dir(),
        target_triple,
        version,
        &record.filename,
    );
    let bytes = fs::read(&path).map_err(|_| ErrCode::ExtDocNotFound)?;
    Ok((record, bytes))
}

#[must_use]
pub fn get_node_policy(state: &HubState, node_id: &str) -> AdapterPolicy {
    state
        .engine()
        .get_ext_doc(NODE_POLICY_EXT_NS, node_id)
        .ok()
        .and_then(|d| serde_json::from_value::<AdapterPolicy>(d.data).ok())
        .unwrap_or_else(default_adapter_policy)
}

pub fn put_node_policy(
    state: &HubState,
    node_id: &str,
    mut policy: AdapterPolicy,
    now_ts: i64,
) -> Result<AdapterPolicy, ErrCode> {
    if let Some(sec) = policy.sync_interval_sec
        && sec > 0
        && sec < 15
    {
        policy.sync_interval_sec = Some(15);
    }
    policy.private_memory_paths = policy
        .private_memory_paths
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if policy.allow_source_build_fallback.is_none() {
        policy.allow_source_build_fallback = Some(true);
    }
    let val = serde_json::to_value(&policy).map_err(|_| ErrCode::InternalError)?;
    let _ = state
        .engine()
        .put_ext_doc(NODE_POLICY_EXT_NS, node_id, val, now_ts)?;
    Ok(policy)
}

#[must_use]
pub fn get_node_runtime(state: &HubState, node_id: &str) -> Option<NodeRuntimeRecord> {
    state
        .engine()
        .get_ext_doc(NODE_RUNTIME_EXT_NS, node_id)
        .ok()
        .and_then(|d| serde_json::from_value(d.data).ok())
}

pub fn record_node_runtime(
    state: &HubState,
    node_id: &str,
    adapter_version: Option<&str>,
    target_triple: Option<&str>,
    upgrade_capable: Option<bool>,
    source_repo_dir: Option<&str>,
    host_name: Option<&str>,
    now_ts: i64,
) -> Result<NodeRuntimeRecord, ErrCode> {
    let mut rec = get_node_runtime(state, node_id).unwrap_or(NodeRuntimeRecord {
        node_id: node_id.to_string(),
        ..NodeRuntimeRecord::default()
    });
    if let Some(v) = adapter_version.map(str::trim).filter(|s| !s.is_empty()) {
        rec.adapter_version = v.to_string();
    }
    if let Some(t) = target_triple.map(str::trim).filter(|s| !s.is_empty()) {
        rec.target_triple = t.to_string();
    }
    if let Some(c) = upgrade_capable {
        rec.upgrade_capable = c;
    }
    if let Some(dir) = source_repo_dir.map(str::trim) {
        rec.source_repo_dir = if dir.is_empty() {
            None
        } else {
            Some(dir.to_string())
        };
    }
    if let Some(host) = host_name.map(str::trim).filter(|s| !s.is_empty()) {
        rec.host_name = Some(host.to_string());
    }
    rec.last_seen_ts = now_ts;
    let val = serde_json::to_value(&rec).map_err(|_| ErrCode::InternalError)?;
    let _ = state
        .engine()
        .put_ext_doc(NODE_RUNTIME_EXT_NS, node_id, val, now_ts)?;

    // Auto-complete any in-flight upgrade when the node reconnects with the target version,
    // or quarantine a failed handover when the node reconnects still on the old version after
    // reaching `verifying` / `restarting` (preventing infinite `idle_auto` reconnect loops).
    if let Some(reported_ver) = adapter_version.map(str::trim).filter(|s| !s.is_empty())
        && let Some(mut upg) = get_node_upgrade(state, node_id)
    {
        if matches!(
            upg.state.as_str(),
            "dispatched" | "downloading" | "building" | "verifying" | "restarting"
        ) && upg.to_version.as_deref() == Some(reported_ver)
        {
            upg.state = "completed".to_string();
            upg.detail = Some(format!(
                "Node reconnected on adapter version {reported_ver}"
            ));
            upg.updated_at = now_ts;
            let _ = save_node_upgrade(state, &upg, now_ts);
            emit_upgrade_completed_event(state, &upg);
        } else if matches!(upg.state.as_str(), "verifying" | "restarting")
            && upg
                .to_version
                .as_deref()
                .is_some_and(|tv| tv != reported_ver)
        {
            let prev_state = upg.state.clone();
            let target_ver = upg.to_version.clone().unwrap_or_default();
            upg.state = "failed".to_string();
            upg.detail = Some(format!(
                "Node reconnected on {reported_ver} after {prev_state} toward {target_ver}; auto-retry quarantined."
            ));
            upg.updated_at = now_ts;
            let _ = save_node_upgrade(state, &upg, now_ts);
            emit_upgrade_failed_event(state, &upg);
        }
    }

    Ok(rec)
}

#[must_use]
pub fn get_node_upgrade(state: &HubState, node_id: &str) -> Option<NodeUpgradeRecord> {
    state
        .engine()
        .get_ext_doc(NODE_UPGRADE_EXT_NS, node_id)
        .ok()
        .and_then(|d| serde_json::from_value(d.data).ok())
}

fn save_node_upgrade(
    state: &HubState,
    rec: &NodeUpgradeRecord,
    now_ts: i64,
) -> Result<(), ErrCode> {
    let val = serde_json::to_value(rec).map_err(|_| ErrCode::InternalError)?;
    let _ = state
        .engine()
        .put_ext_doc(NODE_UPGRADE_EXT_NS, &rec.node_id, val, now_ts)?;
    Ok(())
}

fn parse_semver_core(ver: &str) -> Option<(u64, u64, u64)> {
    let core = ver
        .trim()
        .trim_start_matches('v')
        .split(['+', '-'])
        .next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

fn should_offer_auto_release(
    current_version: &str,
    candidate_version: &str,
    candidate_uploaded_at: i64,
    last_upgrade: Option<&NodeUpgradeRecord>,
) -> bool {
    let cur = current_version.trim();
    let cand = candidate_version.trim();
    if cur.is_empty() || cand.is_empty() || cur == cand {
        return false;
    }
    // Never auto-downgrade a strictly higher semantic version.
    if let (Some(cur_sv), Some(cand_sv)) = (parse_semver_core(cur), parse_semver_core(cand))
        && cur_sv > cand_sv
    {
        return false;
    }
    // Do not auto-offer the exact same version that already failed, rolled back, or got stuck
    // repeatedly trying on this node unless a newer artifact was uploaded after that event.
    if let Some(upg) = last_upgrade
        && upg.to_version.as_deref() == Some(cand)
        && candidate_uploaded_at <= upg.updated_at
        && matches!(upg.state.as_str(), "failed" | "rolled_back")
    {
        return false;
    }
    true
}

/// Resolves the best available release for a node under hybrid mode:
/// 1. Exact binary release matching `runtime.target_triple`.
/// 2. Source-build release announcement when `allow_source_build_fallback` is true
///    and the node reported a local `source_repo_dir`.
#[must_use]
pub fn resolve_release_hint_for_node(
    state: &HubState,
    runtime: &NodeRuntimeRecord,
    policy: &AdapterPolicy,
) -> (Option<AdapterReleaseHint>, bool) {
    let last_upgrade = get_node_upgrade(state, &runtime.node_id);
    if !runtime.target_triple.is_empty()
        && let Some(cat) = get_target_catalog(state, &runtime.target_triple)
        && let Some(latest) = cat.releases.first()
    {
        let hint = AdapterReleaseHint {
            version: latest.version.clone(),
            target_triple: latest.target_triple.clone(),
            download_path: Some(latest.download_path.clone()),
            sha256: Some(latest.sha256.clone()),
            source_commit: latest.source_commit.clone(),
        };
        let available = should_offer_auto_release(
            &runtime.adapter_version,
            &hint.version,
            latest.uploaded_at,
            last_upgrade.as_ref(),
        );
        return (Some(hint), available);
    }

    if policy.allow_source_build_fallback.unwrap_or(true)
        && runtime
            .source_repo_dir
            .as_deref()
            .is_some_and(|s| !s.is_empty())
        && let Some(src) = get_source_release(state)
    {
        let hint = AdapterReleaseHint {
            version: src.version.clone(),
            target_triple: if runtime.target_triple.is_empty() {
                "source".to_string()
            } else {
                runtime.target_triple.clone()
            },
            download_path: None,
            sha256: None,
            source_commit: src.source_commit,
        };
        let available = should_offer_auto_release(
            &runtime.adapter_version,
            &hint.version,
            src.announced_at,
            last_upgrade.as_ref(),
        );
        return (Some(hint), available);
    }

    (None, false)
}

/// Records an adapter-reported upgrade lifecycle transition and emits channel-agnostic events.
pub fn record_node_upgrade_status(
    state: &HubState,
    node_id: &str,
    report: NodeUpgradeStatusReport,
    now_ts: i64,
) -> Result<NodeUpgradeRecord, ErrCode> {
    let normalized = report.state.trim().to_ascii_lowercase();
    if normalized.is_empty() || normalized.len() > 32 {
        return Err(ErrCode::InvalidPayload);
    }
    let prev = get_node_upgrade(state, node_id);
    let rec = NodeUpgradeRecord {
        node_id: node_id.to_string(),
        state: normalized.clone(),
        from_version: report
            .from_version
            .or_else(|| prev.as_ref().and_then(|p| p.from_version.clone())),
        to_version: report
            .to_version
            .or_else(|| prev.as_ref().and_then(|p| p.to_version.clone())),
        method: report
            .method
            .or_else(|| prev.as_ref().and_then(|p| p.method.clone())),
        command_id: report
            .command_id
            .or_else(|| prev.as_ref().and_then(|p| p.command_id.clone())),
        detail: report.detail,
        updated_at: now_ts,
        notified_version: prev.and_then(|p| p.notified_version),
    };
    save_node_upgrade(state, &rec, now_ts)?;

    if normalized == "completed" {
        emit_upgrade_completed_event(state, &rec);
    } else if matches!(normalized.as_str(), "failed" | "rolled_back") {
        emit_upgrade_failed_event(state, &rec);
    }
    Ok(rec)
}

/// Emits a deduplicated channel-agnostic `node_upgrade_available` alert for `Manual` nodes.
pub fn maybe_notify_upgrade_available(
    state: &HubState,
    runtime: &NodeRuntimeRecord,
    policy: &AdapterPolicy,
    hint: &AdapterReleaseHint,
    now_ts: i64,
) {
    if policy.upgrade_policy != UpgradePolicy::Manual {
        return;
    }
    let mut rec = get_node_upgrade(state, &runtime.node_id).unwrap_or(NodeUpgradeRecord {
        node_id: runtime.node_id.clone(),
        state: "idle".to_string(),
        ..NodeUpgradeRecord::default()
    });
    if rec.notified_version.as_deref() == Some(hint.version.as_str()) {
        return;
    }
    rec.notified_version = Some(hint.version.clone());
    rec.updated_at = now_ts;
    let _ = save_node_upgrade(state, &rec, now_ts);

    let method = if hint.download_path.is_some() {
        "binary"
    } else {
        "source_build"
    };
    state.emit_webhook_event(
        "node_upgrade_available",
        format!(
            "Adapter upgrade available for {}: {} -> {}",
            runtime.node_id, runtime.adapter_version, hint.version
        ),
        format!(
            "Node {} ({}) can upgrade from {} to {} via {}.",
            runtime.node_id,
            runtime.target_triple,
            runtime.adapter_version,
            hint.version,
            method
        ),
        json!({
            "node_id": runtime.node_id,
            "from_version": runtime.adapter_version,
            "to_version": hint.version,
            "target_triple": runtime.target_triple,
            "method": method,
            "host_name": runtime.host_name,
        }),
    );
}

fn emit_upgrade_completed_event(state: &HubState, rec: &NodeUpgradeRecord) {
    let from = rec.from_version.as_deref().unwrap_or("unknown");
    let to = rec.to_version.as_deref().unwrap_or("latest");
    let method = rec.method.as_deref().unwrap_or("hybrid");
    state.emit_webhook_event(
        "node_upgrade_completed",
        format!("Node {} upgraded: {} -> {}", rec.node_id, from, to),
        format!(
            "Node {} completed self-upgrade from {} to {} ({}).",
            rec.node_id, from, to, method
        ),
        json!({
            "node_id": rec.node_id,
            "from_version": from,
            "to_version": to,
            "method": method,
            "detail": rec.detail.as_deref().unwrap_or(""),
        }),
    );
}

fn emit_upgrade_failed_event(state: &HubState, rec: &NodeUpgradeRecord) {
    let from = rec.from_version.as_deref().unwrap_or("unknown");
    let to = rec.to_version.as_deref().unwrap_or("latest");
    let detail = rec.detail.as_deref().unwrap_or("upgrade_failed");
    state.emit_webhook_event(
        "node_upgrade_failed",
        format!("Node {} upgrade {}: {} -> {}", rec.node_id, rec.state, from, to),
        format!(
            "Node {} upgrade to {} ended with status '{}': {}",
            rec.node_id, to, rec.state, detail
        ),
        json!({
            "node_id": rec.node_id,
            "state": rec.state,
            "from_version": from,
            "to_version": to,
            "method": rec.method.as_deref().unwrap_or("hybrid"),
            "detail": detail,
        }),
    );
}

/// Dispatches an `OpCode::NodeControl` (`action="upgrade"`) command to a single connected node.
pub fn dispatch_node_upgrade(
    state: &HubState,
    node_id: &str,
    force: bool,
    now_ts: i64,
) -> Result<UpgradeDispatchOutcome, ErrCode> {
    if !state.is_node_connected(node_id) {
        return Ok(UpgradeDispatchOutcome {
            node_id: node_id.to_string(),
            dispatched: false,
            command_id: None,
            target_version: None,
            method: "none".to_string(),
            reason: "node_offline".to_string(),
        });
    }
    let policy = get_node_policy(state, node_id);
    if !force && policy.upgrade_policy == UpgradePolicy::Off {
        return Ok(UpgradeDispatchOutcome {
            node_id: node_id.to_string(),
            dispatched: false,
            command_id: None,
            target_version: None,
            method: "none".to_string(),
            reason: "policy_off".to_string(),
        });
    }
    let runtime = get_node_runtime(state, node_id).unwrap_or(NodeRuntimeRecord {
        node_id: node_id.to_string(),
        ..NodeRuntimeRecord::default()
    });
    let (maybe_hint, available) = resolve_release_hint_for_node(state, &runtime, &policy);
    let allow_source = policy.allow_source_build_fallback.unwrap_or(true);

    let (target_version, download_path, sha256, source_commit, method) = match maybe_hint {
        Some(hint) => {
            if !force && !available {
                return Ok(UpgradeDispatchOutcome {
                    node_id: node_id.to_string(),
                    dispatched: false,
                    command_id: None,
                    target_version: Some(hint.version),
                    method: "none".to_string(),
                    reason: "already_up_to_date".to_string(),
                });
            }
            let m = if hint.download_path.is_some() {
                "binary"
            } else {
                "source_build"
            };
            (
                Some(hint.version),
                hint.download_path,
                hint.sha256,
                hint.source_commit,
                m.to_string(),
            )
        }
        None => {
            if force && allow_source && runtime.source_repo_dir.is_some() {
                (None, None, None, None, "source_build".to_string())
            } else {
                return Ok(UpgradeDispatchOutcome {
                    node_id: node_id.to_string(),
                    dispatched: false,
                    command_id: None,
                    target_version: None,
                    method: "none".to_string(),
                    reason: "no_matching_release".to_string(),
                });
            }
        }
    };

    let command_id = format!("upg_{}_{}", now_ts, state.next_seq());
    let ctrl = NodeControlPayload {
        node_id: node_id.to_string(),
        command_id: command_id.clone(),
        action: "upgrade".to_string(),
        target_version: target_version.clone(),
        download_path,
        sha256,
        source_commit,
        allow_source_build: allow_source,
        force,
        adapter_policy: Some(policy),
        target_turn_id: None,
        recovery_request_id: None,
        expected_progress_seq: None,
    };
    state.send_node_control(&ctrl)?;

    let prev = get_node_upgrade(state, node_id);
    let rec = NodeUpgradeRecord {
        node_id: node_id.to_string(),
        state: "dispatched".to_string(),
        from_version: if runtime.adapter_version.is_empty() {
            None
        } else {
            Some(runtime.adapter_version)
        },
        to_version: target_version.clone(),
        method: Some(method.clone()),
        command_id: Some(command_id.clone()),
        detail: Some("Upgrade command dispatched to node (waits for Idle window).".to_string()),
        updated_at: now_ts,
        notified_version: prev.and_then(|p| p.notified_version),
    };
    let _ = save_node_upgrade(state, &rec, now_ts);

    Ok(UpgradeDispatchOutcome {
        node_id: node_id.to_string(),
        dispatched: true,
        command_id: Some(command_id),
        target_version,
        method,
        reason: "dispatched".to_string(),
    })
}

/// Fans out upgrade commands (for `IdleAuto` or forced rolling upgrades) and channel-agnostic
/// `node_upgrade_available` notifications (for `Manual` nodes) across all connected nodes.
pub fn dispatch_fleet_upgrade(
    state: &HubState,
    force: bool,
    now_ts: i64,
) -> Vec<UpgradeDispatchOutcome> {
    let mut outcomes = Vec::new();
    for node_id in state.connected_node_ids() {
        let policy = get_node_policy(state, &node_id);
        let runtime = get_node_runtime(state, &node_id).unwrap_or(NodeRuntimeRecord {
            node_id: node_id.clone(),
            ..NodeRuntimeRecord::default()
        });
        let (maybe_hint, available) = resolve_release_hint_for_node(state, &runtime, &policy);

        if !force {
            match policy.upgrade_policy {
                UpgradePolicy::Off => continue,
                UpgradePolicy::Manual => {
                    if available && let Some(ref hint) = maybe_hint {
                        maybe_notify_upgrade_available(state, &runtime, &policy, hint, now_ts);
                    }
                    continue;
                }
                UpgradePolicy::IdleAuto => {
                    if !available {
                        continue;
                    }
                }
            }
        }

        if let Ok(out) = dispatch_node_upgrade(state, &node_id, force, now_ts) {
            outcomes.push(out);
        }
    }
    outcomes
}

/// Pushes an immediate `OpCode::NodeControl` (`action="config_sync"`) hot-reload frame.
pub fn push_node_policy(state: &HubState, node_id: &str, policy: AdapterPolicy, now_ts: i64) -> bool {
    let ctrl = NodeControlPayload {
        node_id: node_id.to_string(),
        command_id: format!("cfg_{}_{}", now_ts, state.next_seq()),
        action: "config_sync".to_string(),
        target_version: None,
        download_path: None,
        sha256: None,
        source_commit: None,
        allow_source_build: policy.allow_source_build_fallback.unwrap_or(true),
        force: false,
        adapter_policy: Some(policy),
        target_turn_id: None,
        recovery_request_id: None,
        expected_progress_seq: None,
    };
    state.send_node_control(&ctrl).is_ok()
}

/// Pushes an immediate `OpCode::NodeControl` (`action="sync_now"`) command to trigger memory sync.
pub fn push_node_sync_now(state: &HubState, node_id: &str, now_ts: i64) -> Result<String, ErrCode> {
    let cmd_id = format!("sync_{}_{}", now_ts, state.next_seq());
    let ctrl = NodeControlPayload {
        node_id: node_id.to_string(),
        command_id: cmd_id.clone(),
        action: "sync_now".to_string(),
        target_version: None,
        download_path: None,
        sha256: None,
        source_commit: None,
        allow_source_build: false,
        force: false,
        adapter_policy: None,
        target_turn_id: None,
        recovery_request_id: None,
        expected_progress_seq: None,
    };
    state.send_node_control(&ctrl)?;
    Ok(cmd_id)
}

/// Builds the full fleet release + per-node runtime/policy/upgrade manifest for Console & CLI.
#[must_use]
pub fn build_manifest_view(state: &HubState) -> AdapterManifestView {
    let mut targets = Vec::new();
    let mut source_release = None;
    if let Ok(docs) = state.engine().list_ext_docs(RELEASES_EXT_NS) {
        for doc in docs {
            if doc.key == SOURCE_RELEASE_EXT_KEY {
                if let Ok(src) = serde_json::from_value::<SourceReleaseAnnouncement>(doc.data) {
                    source_release = Some(src);
                }
            } else if let Ok(cat) = serde_json::from_value::<TargetReleaseCatalog>(doc.data) {
                targets.push(cat);
            }
        }
    }
    targets.sort_by(|a, b| a.target_triple.cmp(&b.target_triple));

    let mut runtime_map: HashMap<String, NodeRuntimeRecord> = HashMap::new();
    if let Ok(docs) = state.engine().list_ext_docs(NODE_RUNTIME_EXT_NS) {
        for doc in docs {
            if let Ok(r) = serde_json::from_value::<NodeRuntimeRecord>(doc.data) {
                runtime_map.insert(r.node_id.clone(), r);
            }
        }
    }

    let mut nodes = Vec::new();
    if let Ok(metas) = state.engine().list_nodes() {
        for meta in metas {
            let nid = meta.node_id.clone();
            let runtime = runtime_map.remove(&nid).unwrap_or(NodeRuntimeRecord {
                node_id: nid.clone(),
                ..NodeRuntimeRecord::default()
            });
            let policy = get_node_policy(state, &nid);
            let (latest_release, upgrade_available) =
                resolve_release_hint_for_node(state, &runtime, &policy);
            let upgrade_status = get_node_upgrade(state, &nid);
            nodes.push(NodeFleetReleaseView {
                node_id: nid.clone(),
                connected: state.is_node_connected(&nid),
                lifecycle_state: meta.lifecycle_state as u8,
                adapter_version: runtime.adapter_version,
                target_triple: runtime.target_triple,
                upgrade_capable: runtime.upgrade_capable,
                source_repo_dir: runtime.source_repo_dir,
                host_name: runtime.host_name,
                last_seen_ts: runtime.last_seen_ts,
                policy,
                latest_release,
                upgrade_available,
                upgrade_status,
            });
        }
    }
    nodes.sort_by(|a, b| a.node_id.cmp(&b.node_id));

    AdapterManifestView {
        targets,
        source_release,
        nodes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::TokenStore;
    use khora_core::HubEngine;
    use khora_proto::TokenRole;

    fn test_state() -> HubState {
        let engine = std::sync::Arc::new(HubEngine::new().expect("engine"));
        let tokens = std::sync::Arc::new(TokenStore::new());
        let _ = tokens.insert_token("adm_tok", "admin_0", TokenRole::Admin);
        let mut st = HubState::new(engine, tokens);
        let unique = format!(
            "khora_rel_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        st.set_releases_dir_for_test(std::env::temp_dir().join(unique));
        st
    }

    #[test]
    fn validators_block_path_traversal() {
        assert!(is_valid_target_triple("x86_64-pc-windows-msvc"));
        assert!(is_valid_target_triple("aarch64-apple-darwin"));
        assert!(!is_valid_target_triple("../etc"));
        assert!(!is_valid_target_triple("_source"));
        assert!(is_valid_version_tag("0.2.0+da703c7"));
        assert!(!is_valid_version_tag("../../evil"));
    }

    #[test]
    fn hybrid_release_prefers_binary_then_falls_back_to_source() -> Result<(), ErrCode> {
        let state = test_state();
        let now = 1_797_830_000;

        let bin = b"MZ-fake-adapter-binary-v2";
        let saved = save_binary_release(
            &state,
            "x86_64-pc-windows-msvc",
            "0.2.0+abc1234",
            Some("khora-adapter.exe"),
            bin,
            Some("abc1234".to_string()),
            Some("test release".to_string()),
            "admin_0",
            now,
        )?;
        assert_eq!(saved.sha256, compute_sha256_hex(bin));
        let (rec, loaded) =
            read_release_binary(&state, "x86_64-pc-windows-msvc", "0.2.0+abc1234")?;
        assert_eq!(rec.version, "0.2.0+abc1234");
        assert_eq!(loaded, bin);

        let _ = announce_source_release(
            &state,
            "0.2.0+abc1234",
            Some("abc1234".to_string()),
            Some("source rollout".to_string()),
            "admin_0",
            now,
        )?;

        let win_rt = NodeRuntimeRecord {
            node_id: "n_win".to_string(),
            adapter_version: "0.1.0+old0000".to_string(),
            target_triple: "x86_64-pc-windows-msvc".to_string(),
            upgrade_capable: true,
            source_repo_dir: Some("/repo".to_string()),
            host_name: Some("WIN".to_string()),
            last_seen_ts: now,
        };
        let policy = default_adapter_policy();
        let (win_hint, win_avail) = resolve_release_hint_for_node(&state, &win_rt, &policy);
        assert!(win_avail);
        assert!(win_hint.as_ref().and_then(|h| h.download_path.as_ref()).is_some());

        let mac_rt = NodeRuntimeRecord {
            node_id: "n_mac".to_string(),
            adapter_version: "0.1.0+old0000".to_string(),
            target_triple: "aarch64-apple-darwin".to_string(),
            upgrade_capable: true,
            source_repo_dir: Some("/Users/dev/khora".to_string()),
            host_name: Some("MAC".to_string()),
            last_seen_ts: now,
        };
        let (mac_hint, mac_avail) = resolve_release_hint_for_node(&state, &mac_rt, &policy);
        assert!(mac_avail);
        let mh = mac_hint.expect("source fallback hint");
        assert!(mh.download_path.is_none());
        assert_eq!(mh.version, "0.2.0+abc1234");
        let _ = fs::remove_dir_all(state.releases_dir());
        Ok(())
    }
}
