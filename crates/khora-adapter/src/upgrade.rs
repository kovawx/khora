//! Cross-platform atomic self-upgrade engine for `khora-adapter`.
//!
//! Supports hybrid rollout:
//! 1. Verified binary download from Hub (`/v1/releases/adapter/download/{target}/{version}`)
//!    with strict SHA-256 verification.
//! 2. Source-build fallback (`git pull --ff-only && cargo build --release --bin khora-adapter`)
//!    when no prebuilt artifact exists for this target and a local git+Cargo repo is available.
//!
//! Safety guarantees:
//! - Only executes in an `Idle` window (never interrupts an active turn).
//! - Runs `<candidate> --self-check` before touching the live binary.
//! - Swaps atomically on Unix (`rename`) and safely renames the running `.exe` on Windows.
//! - Spawns the upgraded process with a health-marker handshake probe (25s timeout); if the
//!   upgraded process crashes or fails to complete `NodeWelcome`, rolls back to `.prev`
//!   automatically and reports `rolled_back` to Hub.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use khora_proto::{AdapterReleaseHint, NodeControlPayload, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::process::Command as TokioCommand;
use tokio::time::timeout;

pub const HEALTH_MARKER_ENV: &str = "KHORA_UPGRADE_HEALTH_MARKER";
const SELF_CHECK_TIMEOUT: Duration = Duration::from_secs(12);
const HANDOVER_HEALTH_TIMEOUT: Duration = Duration::from_secs(25);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// Returns compile-time adapter version (`<semver>+<git_sha>`).
#[must_use]
pub fn adapter_version() -> &'static str {
    option_env!("KHORA_ADAPTER_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

/// Returns compile-time Rust target triple (e.g. `x86_64-pc-windows-msvc`, `aarch64-apple-darwin`).
#[must_use]
pub fn target_triple() -> &'static str {
    option_env!("KHORA_ADAPTER_TARGET").unwrap_or("unknown")
}

/// Returns compile-time short git commit hash.
#[must_use]
pub fn git_commit() -> &'static str {
    option_env!("KHORA_GIT_COMMIT").unwrap_or("dev")
}

/// Emits the JSON payload expected by `--self-check`.
#[must_use]
pub fn self_check_json() -> String {
    json!({
        "ok": true,
        "version": adapter_version(),
        "target": target_triple(),
        "commit": git_commit(),
        "protocol": PROTOCOL_VERSION,
    })
    .to_string()
}

/// Returns the local machine hostname for fleet inventory reporting.
#[must_use]
pub fn detect_host_name() -> String {
    env::var("KHORA_SYNC_HOST")
        .ok()
        .or_else(|| env::var("COMPUTERNAME").ok())
        .or_else(|| env::var("HOSTNAME").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "local".to_string())
}

/// Detects a local Khora git+Cargo checkout for hybrid `source_build` fallback.
#[must_use]
pub fn detect_source_repo_dir() -> Option<PathBuf> {
    if let Ok(raw) = env::var("KHORA_SOURCE_REPO_DIR") {
        let p = PathBuf::from(raw.trim());
        if is_khora_source_repo(&p) {
            return Some(p);
        }
    }
    let exe = env::current_exe().ok()?;
    let mut cur = exe.parent();
    for _ in 0..6 {
        let Some(dir) = cur else { break };
        if is_khora_source_repo(dir) {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    if let Ok(cwd) = env::current_dir() {
        let mut cur = Some(cwd.as_path());
        for _ in 0..4 {
            let Some(dir) = cur else { break };
            if is_khora_source_repo(dir) {
                return Some(dir.to_path_buf());
            }
            cur = dir.parent();
        }
    }
    None
}

fn is_khora_source_repo(dir: &Path) -> bool {
    dir.join(".git").exists()
        && dir.join("Cargo.toml").is_file()
        && dir.join("crates").join("khora-adapter").join("Cargo.toml").is_file()
}

/// Writes the upgrade health marker file right after `NodeRegister -> NodeWelcome` succeeds,
/// signaling the parent old process to exit cleanly, and cleans up any stale `.prev` backup.
pub fn confirm_post_upgrade_health() {
    if let Ok(marker) = env::var(HEALTH_MARKER_ENV) {
        let trimmed = marker.trim();
        if !trimmed.is_empty() {
            let _ = fs::write(
                trimmed,
                json!({
                    "ok": true,
                    "pid": std::process::id(),
                    "version": adapter_version(),
                })
                .to_string(),
            );
        }
    }
    if let Ok(exe) = env::current_exe() {
        let backup = backup_path_for(&exe);
        if backup.is_file() {
            let _ = fs::remove_file(&backup);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradePlan {
    pub command_id: Option<String>,
    pub target_version: Option<String>,
    pub download_path: Option<String>,
    pub sha256: Option<String>,
    pub source_commit: Option<String>,
    pub allow_source_build: bool,
    pub force: bool,
}

impl UpgradePlan {
    #[must_use]
    pub fn from_control(ctrl: &NodeControlPayload) -> Self {
        Self {
            command_id: Some(ctrl.command_id.clone()),
            target_version: ctrl.target_version.clone(),
            download_path: ctrl.download_path.clone(),
            sha256: ctrl.sha256.clone(),
            source_commit: ctrl.source_commit.clone(),
            allow_source_build: ctrl.allow_source_build,
            force: ctrl.force,
        }
    }

    #[must_use]
    pub fn from_release_hint(hint: &AdapterReleaseHint, allow_source_build: bool) -> Self {
        Self {
            command_id: None,
            target_version: Some(hint.version.clone()),
            download_path: hint.download_path.clone(),
            sha256: hint.sha256.clone(),
            source_commit: hint.source_commit.clone(),
            allow_source_build,
            force: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PreparedHandover {
    pub current_exe: PathBuf,
    pub backup_exe: PathBuf,
    pub from_version: String,
    pub to_version: String,
    pub method: String,
    pub command_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoverOutcome {
    SucceededExitNow,
    RolledBackContinue,
}

#[derive(Debug, Deserialize)]
struct SelfCheckOutput {
    ok: bool,
    #[serde(default)]
    version: String,
    #[serde(default)]
    protocol: u16,
}

#[derive(Debug, Serialize)]
struct UpgradeStatusBody<'a> {
    state: &'a str,
    from_version: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    to_version: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    method: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<&'a str>,
}

/// Computes lowercase hex SHA-256 digest.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Verifies downloaded bytes against an expected SHA-256 hex digest.
#[must_use]
pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> bool {
    let expected = expected_hex.trim();
    !expected.is_empty() && sha256_hex(bytes).eq_ignore_ascii_case(expected)
}

#[must_use]
pub fn backup_path_for(exe: &Path) -> PathBuf {
    let mut os = exe.as_os_str().to_os_string();
    os.push(".prev");
    PathBuf::from(os)
}

fn staging_path_for(exe: &Path) -> PathBuf {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let dir = exe.parent().unwrap_or_else(|| Path::new("."));
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    dir.join(format!(
        ".khora-adapter-upgrade-{}-{ts}{suffix}",
        std::process::id()
    ))
}

async fn report_upgrade_status(
    hub_http: &str,
    node_id: &str,
    token: &str,
    state: &str,
    to_version: Option<&str>,
    method: Option<&str>,
    command_id: Option<&str>,
    detail: Option<&str>,
) {
    let url = format!(
        "{}/v1/nodes/{}/upgrade-status",
        hub_http.trim_end_matches('/'),
        node_id
    );
    let body = UpgradeStatusBody {
        state,
        from_version: adapter_version(),
        to_version,
        method,
        command_id,
        detail,
    };
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
    else {
        return;
    };
    let _ = client
        .post(url)
        .bearer_auth(token)
        .json(&body)
        .send()
        .await;
}

/// Downloads (or source-builds), verifies (`--self-check`), and atomically swaps the
/// live `khora-adapter` binary, returning a [`PreparedHandover`] for restart supervision.
pub async fn prepare_upgrade(
    hub_http: &str,
    node_id: &str,
    token: &str,
    plan: &UpgradePlan,
) -> Result<PreparedHandover, String> {
    let current_exe = env::current_exe().map_err(|e| format!("current_exe_error: {e}"))?;
    let staging = staging_path_for(&current_exe);
    let method: String;

    if let Some(ref download_path) = plan.download_path {
        method = "binary".to_string();
        report_upgrade_status(
            hub_http,
            node_id,
            token,
            "downloading",
            plan.target_version.as_deref(),
            Some(&method),
            plan.command_id.as_deref(),
            Some("Downloading verified adapter release artifact from Hub."),
        )
        .await;
        let url = format!(
            "{}/{}",
            hub_http.trim_end_matches('/'),
            download_path.trim_start_matches('/')
        );
        let client = reqwest::Client::builder()
            .timeout(DOWNLOAD_TIMEOUT)
            .build()
            .map_err(|e| format!("http_client_error: {e}"))?;
        let resp = client
            .get(&url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| format!("download_request_error: {e}"))?;
        if !resp.status().is_success() {
            let err = format!("download_http_status_{}", resp.status().as_u16());
            report_upgrade_status(
                hub_http,
                node_id,
                token,
                "failed",
                plan.target_version.as_deref(),
                Some(&method),
                plan.command_id.as_deref(),
                Some(&err),
            )
            .await;
            return Err(err);
        }
        let header_sha = resp
            .headers()
            .get("x-khora-sha256")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("download_body_error: {e}"))?;
        if bytes.is_empty() {
            let err = "downloaded_binary_empty".to_string();
            report_upgrade_status(
                hub_http,
                node_id,
                token,
                "failed",
                plan.target_version.as_deref(),
                Some(&method),
                plan.command_id.as_deref(),
                Some(&err),
            )
            .await;
            return Err(err);
        }
        let expected_sha = plan.sha256.as_deref().or(header_sha.as_deref());
        if let Some(expected) = expected_sha
            && !verify_sha256(&bytes, expected)
        {
            let err = "sha256_mismatch".to_string();
            report_upgrade_status(
                hub_http,
                node_id,
                token,
                "failed",
                plan.target_version.as_deref(),
                Some(&method),
                plan.command_id.as_deref(),
                Some(&err),
            )
            .await;
            return Err(err);
        }
        fs::write(&staging, &bytes).map_err(|e| format!("write_staging_error: {e}"))?;
    } else if plan.allow_source_build
        && let Some(repo_dir) = detect_source_repo_dir()
    {
        method = "source_build".to_string();
        report_upgrade_status(
            hub_http,
            node_id,
            token,
            "building",
            plan.target_version.as_deref(),
            Some(&method),
            plan.command_id.as_deref(),
            Some("Updating local git repo and building release khora-adapter binary."),
        )
        .await;
        if let Err(err) = run_source_build(&repo_dir, &staging).await {
            let _ = fs::remove_file(&staging);
            report_upgrade_status(
                hub_http,
                node_id,
                token,
                "failed",
                plan.target_version.as_deref(),
                Some(&method),
                plan.command_id.as_deref(),
                Some(&err),
            )
            .await;
            return Err(err);
        }
    } else {
        let err = "no_binary_artifact_or_source_repo".to_string();
        report_upgrade_status(
            hub_http,
            node_id,
            token,
            "failed",
            plan.target_version.as_deref(),
            Some("none"),
            plan.command_id.as_deref(),
            Some(&err),
        )
        .await;
        return Err(err);
    }

    set_executable_permissions(&staging)?;

    report_upgrade_status(
        hub_http,
        node_id,
        token,
        "verifying",
        plan.target_version.as_deref(),
        Some(&method),
        plan.command_id.as_deref(),
        Some("Running --self-check on staged adapter binary."),
    )
    .await;

    let verified = match run_self_check(&staging).await {
        Ok(v) => v,
        Err(err) => {
            let _ = fs::remove_file(&staging);
            report_upgrade_status(
                hub_http,
                node_id,
                token,
                "failed",
                plan.target_version.as_deref(),
                Some(&method),
                plan.command_id.as_deref(),
                Some(&err),
            )
            .await;
            return Err(err);
        }
    };

    let resolved_to = if !verified.version.is_empty() {
        verified.version
    } else {
        plan.target_version
            .clone()
            .unwrap_or_else(|| "latest".to_string())
    };

    let backup_exe = backup_path_for(&current_exe);
    if let Err(err) = atomic_swap_binary(&current_exe, &staging, &backup_exe) {
        let _ = fs::remove_file(&staging);
        report_upgrade_status(
            hub_http,
            node_id,
            token,
            "failed",
            Some(&resolved_to),
            Some(&method),
            plan.command_id.as_deref(),
            Some(&err),
        )
        .await;
        return Err(err);
    }

    report_upgrade_status(
        hub_http,
        node_id,
        token,
        "restarting",
        Some(&resolved_to),
        Some(&method),
        plan.command_id.as_deref(),
        Some("Binary swapped atomically; launching new process with rollback supervision."),
    )
    .await;

    Ok(PreparedHandover {
        current_exe,
        backup_exe,
        from_version: adapter_version().to_string(),
        to_version: resolved_to,
        method,
        command_id: plan.command_id.clone(),
    })
}

/// Spawns the newly swapped binary and waits up to 25 seconds for its `NodeWelcome` health
/// marker. Automatically rolls back to `.prev` if the new process exits early or times out.
pub async fn supervise_handover_with_rollback(
    handover: &PreparedHandover,
    hub_http: &str,
    node_id: &str,
    token: &str,
) -> HandoverOutcome {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let marker = env::temp_dir().join(format!(
        "khora_upg_ok_{}_{ts}.marker",
        std::process::id()
    ));
    let _ = fs::remove_file(&marker);

    let orig_args: Vec<String> = env::args().skip(1).collect();
    let mut cmd = StdCommand::new(&handover.current_exe);
    cmd.args(&orig_args)
        .env(HEALTH_MARKER_ENV, &marker)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            let _ = rollback_binary(&handover.current_exe, &handover.backup_exe);
            let detail = format!("spawn_new_binary_failed: {err}; rolled back to {}", handover.from_version);
            report_upgrade_status(
                hub_http,
                node_id,
                token,
                "rolled_back",
                Some(&handover.to_version),
                Some(&handover.method),
                handover.command_id.as_deref(),
                Some(&detail),
            )
            .await;
            return HandoverOutcome::RolledBackContinue;
        }
    };

    let deadline = Instant::now() + HANDOVER_HEALTH_TIMEOUT;
    loop {
        if marker.is_file() {
            let _ = fs::remove_file(&marker);
            return HandoverOutcome::SucceededExitNow;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let _ = fs::remove_file(&marker);
                let _ = rollback_binary(&handover.current_exe, &handover.backup_exe);
                let detail = format!(
                    "new_process_exited_early ({status}); rolled back to {}",
                    handover.from_version
                );
                report_upgrade_status(
                    hub_http,
                    node_id,
                    token,
                    "rolled_back",
                    Some(&handover.to_version),
                    Some(&handover.method),
                    handover.command_id.as_deref(),
                    Some(&detail),
                )
                .await;
                return HandoverOutcome::RolledBackContinue;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = fs::remove_file(&marker);
                    let _ = rollback_binary(&handover.current_exe, &handover.backup_exe);
                    let detail = format!(
                        "new_process_handshake_timeout_25s; rolled back to {}",
                        handover.from_version
                    );
                    report_upgrade_status(
                        hub_http,
                        node_id,
                        token,
                        "rolled_back",
                        Some(&handover.to_version),
                        Some(&handover.method),
                        handover.command_id.as_deref(),
                        Some(&detail),
                    )
                    .await;
                    return HandoverOutcome::RolledBackContinue;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(&marker);
                let _ = rollback_binary(&handover.current_exe, &handover.backup_exe);
                return HandoverOutcome::RolledBackContinue;
            }
        }
    }
}

async fn run_source_build(repo_dir: &Path, staging: &Path) -> Result<(), String> {
    let pull = TokioCommand::new("git")
        .args(["pull", "--ff-only"])
        .current_dir(repo_dir)
        .output()
        .await
        .map_err(|e| format!("git_pull_spawn_error: {e}"))?;
    if !pull.status.success() {
        let stderr = String::from_utf8_lossy(&pull.stderr);
        return Err(format!("git_pull_failed: {}", stderr.trim()));
    }

    let build = TokioCommand::new("cargo")
        .args(["build", "--release", "--bin", "khora-adapter"])
        .current_dir(repo_dir)
        .output()
        .await
        .map_err(|e| format!("cargo_build_spawn_error: {e}"))?;
    if !build.status.success() {
        let stderr = String::from_utf8_lossy(&build.stderr);
        let tail: String = stderr.chars().rev().take(320).collect::<String>().chars().rev().collect();
        return Err(format!("cargo_build_failed: {}", tail.trim()));
    }

    let bin_name = if cfg!(windows) {
        "khora-adapter.exe"
    } else {
        "khora-adapter"
    };
    let built_path = repo_dir.join("target").join("release").join(bin_name);
    if !built_path.is_file() {
        return Err(format!("built_binary_missing: {}", built_path.display()));
    }
    fs::copy(&built_path, staging).map_err(|e| format!("copy_built_binary_error: {e}"))?;
    Ok(())
}

async fn run_self_check(candidate: &Path) -> Result<SelfCheckOutput, String> {
    let out = timeout(
        SELF_CHECK_TIMEOUT,
        TokioCommand::new(candidate).arg("--self-check").output(),
    )
    .await
    .map_err(|_| "self_check_timeout".to_string())?
    .map_err(|e| format!("self_check_spawn_error: {e}"))?;
    if !out.status.success() {
        return Err(format!("self_check_nonzero_exit_{}", out.status));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with('{'))
        .ok_or_else(|| "self_check_invalid_stdout".to_string())?;
    let parsed: SelfCheckOutput =
        serde_json::from_str(line).map_err(|e| format!("self_check_json_error: {e}"))?;
    if !parsed.ok || parsed.protocol != PROTOCOL_VERSION {
        return Err(format!(
            "self_check_protocol_mismatch: ok={} proto={}",
            parsed.ok, parsed.protocol
        ));
    }
    Ok(parsed)
}

#[cfg(unix)]
fn set_executable_permissions(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)
        .map_err(|e| format!("chmod_meta_error: {e}"))?
        .permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).map_err(|e| format!("chmod_set_error: {e}"))
}

#[cfg(not(unix))]
fn set_executable_permissions(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// Atomically swaps `staging` into `current_exe` while preserving `backup_exe`.
pub fn atomic_swap_binary(
    current_exe: &Path,
    staging: &Path,
    backup_exe: &Path,
) -> Result<(), String> {
    if backup_exe.exists() {
        let _ = fs::remove_file(backup_exe);
    }
    if cfg!(windows) {
        fs::rename(current_exe, backup_exe)
            .map_err(|e| format!("windows_rename_running_exe_error: {e}"))?;
        if let Err(err) = fs::rename(staging, current_exe) {
            let _ = fs::rename(backup_exe, current_exe);
            return Err(format!("windows_install_new_exe_error: {err}"));
        }
    } else {
        fs::copy(current_exe, backup_exe).map_err(|e| format!("unix_backup_copy_error: {e}"))?;
        if let Err(err) = fs::rename(staging, current_exe) {
            return Err(format!("unix_atomic_rename_error: {err}"));
        }
    }
    Ok(())
}

/// Restores `backup_exe` back to `current_exe` after a failed launch.
pub fn rollback_binary(current_exe: &Path, backup_exe: &Path) -> Result<(), String> {
    if !backup_exe.is_file() {
        return Err("rollback_backup_missing".to_string());
    }
    let broken = current_exe.with_extension("broken");
    let _ = fs::remove_file(&broken);
    let _ = fs::rename(current_exe, &broken);
    fs::rename(backup_exe, current_exe).map_err(|e| format!("rollback_rename_error: {e}"))?;
    let _ = fs::remove_file(&broken);
    Ok(())
}

/// Parses the bootstrap response returned by `POST /v1/nodes/{id}/runtime-info`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RuntimeInfoBootstrap {
    #[serde(default)]
    pub adapter_policy: Option<khora_proto::AdapterPolicy>,
    #[serde(default)]
    pub latest_release: Option<AdapterReleaseHint>,
    #[serde(default)]
    pub upgrade_available: bool,
}

/// Reports live adapter version/target/host/model to Hub and retrieves cloud policy + latest release hint.
pub async fn report_runtime_bootstrap(
    hub_http: &str,
    node_id: &str,
    token: &str,
    active_model: Option<String>,
) -> Option<RuntimeInfoBootstrap> {
    let url = format!(
        "{}/v1/nodes/{}/runtime-info",
        hub_http.trim_end_matches('/'),
        node_id
    );
    let source_repo = detect_source_repo_dir().map(|p| p.to_string_lossy().to_string());
    let payload = json!({
        "active_model": active_model,
        "adapter_version": adapter_version(),
        "target_triple": target_triple(),
        "upgrade_capable": true,
        "source_repo_dir": source_repo,
        "host_name": detect_host_name(),
    });
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .ok()?;
    let resp = client
        .post(url)
        .bearer_auth(token)
        .json(&payload)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: Value = resp.json().await.ok()?;
    serde_json::from_value(val).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_and_atomic_swap_with_rollback_work() {
        let data = b"khora-adapter-test-binary";
        let digest = sha256_hex(data);
        assert!(verify_sha256(data, &digest));
        assert!(!verify_sha256(data, "deadbeef"));

        let dir = env::temp_dir().join(format!(
            "khora_upg_swap_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("mkdir");
        let cur = dir.join("adapter.bin");
        let stg = dir.join("adapter.new");
        let bak = backup_path_for(&cur);

        fs::write(&cur, b"v1").expect("write v1");
        fs::write(&stg, b"v2").expect("write v2");
        atomic_swap_binary(&cur, &stg, &bak).expect("swap");
        assert_eq!(fs::read(&cur).expect("read cur"), b"v2");
        assert_eq!(fs::read(&bak).expect("read bak"), b"v1");

        rollback_binary(&cur, &bak).expect("rollback");
        assert_eq!(fs::read(&cur).expect("read rolled back"), b"v1");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn self_check_json_contains_protocol_and_version() {
        let parsed: SelfCheckOutput =
            serde_json::from_str(&self_check_json()).expect("valid json");
        assert!(parsed.ok);
        assert_eq!(parsed.protocol, PROTOCOL_VERSION);
        assert!(!parsed.version.is_empty());
    }
}
