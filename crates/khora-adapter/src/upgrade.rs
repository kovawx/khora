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
//!   upgraded process crashes or fails to complete runtime, heartbeat and MCP checks, rolls back to `.prev`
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
        "ok": true, "health_protocol": 2,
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
        && dir
            .join("crates")
            .join("khora-adapter")
            .join("Cargo.toml")
            .is_file()
}

/// Protocol 2 requires the parent to accept the child before any dispatch can execute.
/// A legacy parent only removes the ready file, so require acceptance only when negotiated.
pub(crate) async fn confirm_post_upgrade_health(marker: &Path) -> std::io::Result<()> {
    let tmp = marker.with_extension("tmp");
    fs::write(
        &tmp,
        json!({"ok":true,"pid":std::process::id(),"version":adapter_version(),"health_protocol":2})
            .to_string(),
    )?;
    fs::rename(tmp, marker)?;
    if env::var_os("KHORA_ACCEPT_REQUIRED").is_some() {
        let go = marker.with_extension("go");
        timeout(HANDOVER_HEALTH_TIMEOUT, async {
            while !go.is_file() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))?;
        fs::remove_file(go)?;
    }
    Ok(())
}

pub(crate) async fn mcp_probe(client: &reqwest::Client, base: &str, token: &str) -> bool {
    let url = format!("{}/v1/mcp", base.trim_end_matches('/'));
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"khora_world_observe","arguments":{}}});
    let Ok(resp) = client.post(url).bearer_auth(token).json(&body).send().await else {
        return false;
    };
    if !resp.status().is_success() {
        return false;
    }
    let Ok(v) = resp.json::<Value>().await else {
        return false;
    };
    v["id"] == 1
        && v["jsonrpc"] == "2.0"
        && v.get("error").is_none()
        && v["result"]["isError"] != true
        && v["result"]["content"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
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
    staging: PathBuf,
    quarantine: PathBuf,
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
    RecoveryRequired,
}

#[derive(Debug, Deserialize)]
struct SelfCheckOutput {
    target: String,
    health_protocol: u16,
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
    (hub_http, node_id, token, client): (&str, &str, &str, &reqwest::Client),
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

    let _ = client.post(url).bearer_auth(token).json(&body).send().await;
}

/// Stage and validate only. Installation requires a separate idle and Offline-ACK barrier.
pub async fn prepare_upgrade(
    hub_http: &str,
    node_id: &str,
    token: &str,
    plan: &UpgradePlan,
    relay: Option<&str>,
    report_client: &reqwest::Client,
) -> Result<PreparedHandover, String> {
    let current_exe = env::current_exe().map_err(|e| format!("current_exe_error: {e}"))?;
    if let Some(sha) = plan.sha256.as_deref().map(str::trim)
        && sha.len() == 64
        && sha.bytes().all(|b| b.is_ascii_hexdigit())
        && current_exe
            .with_extension(format!("rejected-{}", sha.to_ascii_lowercase()))
            .try_exists()
            .map_err(|_| "quarantine_read")?
    {
        report_upgrade_status(
            (hub_http, node_id, token, report_client),
            "failed",
            plan.target_version.as_deref(),
            Some("binary"),
            plan.command_id.as_deref(),
            Some("candidate_quarantined"),
        )
        .await;
        return Err("candidate_quarantined".into());
    }
    let staging = staging_path_for(&current_exe);
    let method: String;

    if let Some(ref download_path) = plan.download_path {
        method = "binary".to_string();
        report_upgrade_status(
            (hub_http, node_id, token, report_client),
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
        let client = khora_client::recovery::http_builder(relay)
            .map_err(|_| "invalid_proxy")?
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
                (hub_http, node_id, token, report_client),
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
                (hub_http, node_id, token, report_client),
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
        if !expected_sha.is_some_and(|expected| verify_sha256(&bytes, expected)) {
            let err = "sha256_mismatch".to_string();
            report_upgrade_status(
                (hub_http, node_id, token, report_client),
                "failed",
                plan.target_version.as_deref(),
                Some(&method),
                plan.command_id.as_deref(),
                Some(&err),
            )
            .await;
            return Err(err);
        }
        // Never overwrite a pre-existing entry. Stage next to the executable.
        let mut file = fs::File::create_new(&staging).map_err(|_| "stage_create")?;
        std::io::Write::write_all(&mut file, &bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| "stage_write")?;
    } else if plan.allow_source_build
        && let Some(repo_dir) = detect_source_repo_dir()
    {
        method = "source_build".to_string();
        report_upgrade_status(
            (hub_http, node_id, token, report_client),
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
                (hub_http, node_id, token, report_client),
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
            (hub_http, node_id, token, report_client),
            "failed",
            plan.target_version.as_deref(),
            Some("none"),
            plan.command_id.as_deref(),
            Some(&err),
        )
        .await;
        return Err(err);
    }

    let digest = sha256_hex(&fs::read(&staging).map_err(|_| "stage_read")?);
    let quarantine = current_exe.with_extension(format!("rejected-{digest}"));
    if quarantine.try_exists().map_err(|_| "quarantine_read")? {
        let _ = fs::remove_file(&staging);
        return Err("candidate_quarantined".into());
    }
    set_executable_permissions(&staging)?;

    report_upgrade_status(
        (hub_http, node_id, token, report_client),
        "verifying",
        plan.target_version.as_deref(),
        Some(&method),
        plan.command_id.as_deref(),
        Some("Running --self-check on staged adapter binary."),
    )
    .await;

    let verified = match run_self_check(&staging)
        .await
        .and_then(|v| validate_candidate(v, plan.target_version.as_deref()))
    {
        Ok(v) => v,
        Err(err) => {
            let _ = fs::write(&quarantine, b"1");
            let _ = fs::remove_file(&staging);
            report_upgrade_status(
                (hub_http, node_id, token, report_client),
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

    let resolved_to = verified.version;
    let backup_exe = backup_path_for(&current_exe);
    Ok(PreparedHandover {
        staging,
        quarantine,
        current_exe,
        backup_exe,
        from_version: adapter_version().to_string(),
        to_version: resolved_to,
        method,
        command_id: plan.command_id.clone(),
    })
}

impl Drop for PreparedHandover {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.staging);
    }
}

impl PreparedHandover {
    pub(crate) fn install(&self) -> Result<(), String> {
        let digest = sha256_hex(&fs::read(&self.staging).map_err(|_| "stage_read")?);
        if self
            .current_exe
            .with_extension(format!("rejected-{digest}"))
            != self.quarantine
        {
            return Err("handover_conflict".into());
        }
        // On Windows, the old parent process locks `<exe>.prev` while exiting after a successful
        // upgrade, leaving a stale `.prev` file behind once exited. Reclaim an unlocked stale
        // backup before reporting a live handover conflict.
        if self.backup_exe.exists() && fs::remove_file(&self.backup_exe).is_err() {
            return Err("handover_conflict".into());
        }
        atomic_swap_binary(&self.current_exe, &self.staging, &self.backup_exe)
    }
}

fn validate_candidate(v: SelfCheckOutput, target: Option<&str>) -> Result<SelfCheckOutput, String> {
    if !v.ok
        || v.protocol != PROTOCOL_VERSION
        || v.health_protocol != 2
        || v.target != target_triple()
        || v.version.trim().is_empty()
        || target.is_some_and(|t| t != v.version)
    {
        return Err("incompatible_candidate".into());
    }
    Ok(v)
}

fn ready(marker: &Path, pid: u32, version: &str) -> bool {
    fs::read(marker)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_some_and(|v| {
            v["pid"] == pid
                && v["version"] == version
                && v["ok"] == true
                && v["health_protocol"] == 2
        })
}

/// A failed digest is suppressed across restarts, including ambiguous network outages.
pub async fn supervise_handover_with_rollback(
    h: &PreparedHandover,
    hub_http: &str,
    node_id: &str,
    token: &str,
    report_client: &reqwest::Client,
) -> HandoverOutcome {
    let outcome = supervise(h, HANDOVER_HEALTH_TIMEOUT).await;
    if outcome != HandoverOutcome::SucceededExitNow {
        let state = if outcome == HandoverOutcome::RolledBackContinue {
            "rolled_back"
        } else {
            "failed"
        };
        report_upgrade_status(
            (hub_http, node_id, token, report_client),
            state,
            Some(&h.to_version),
            Some(&h.method),
            h.command_id.as_deref(),
            Some("handover_health_failed"),
        )
        .await;
    }
    outcome
}

async fn supervise(h: &PreparedHandover, limit: Duration) -> HandoverOutcome {
    let marker = staging_path_for(&h.current_exe).with_extension("marker");
    let go = marker.with_extension("go");
    let mut cmd = StdCommand::new(&h.current_exe);
    cmd.args(env::args_os().skip(1))
        .env(HEALTH_MARKER_ENV, &marker)
        .env("KHORA_ACCEPT_REQUIRED", "1")
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    if let Ok(mut child) = cmd.spawn() {
        let deadline = Instant::now() + limit;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    if ready(&marker, child.id(), &h.to_version) && fs::write(&go, b"1").is_ok() {
                        let _ = fs::remove_file(&marker);
                        let _ = fs::remove_file(&h.backup_exe);
                        return HandoverOutcome::SucceededExitNow;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                _ => {
                    if child.kill().is_err() && !matches!(child.try_wait(), Ok(Some(_))) {
                        return HandoverOutcome::RecoveryRequired;
                    }
                    if child.wait().is_err() {
                        return HandoverOutcome::RecoveryRequired;
                    }
                    break;
                }
            }
        }
    }
    let _ = fs::remove_file(marker);
    let suppressed = fs::write(&h.quarantine, b"1").is_ok();
    if rollback_binary(&h.current_exe, &h.backup_exe).is_ok() && suppressed {
        HandoverOutcome::RolledBackContinue
    } else {
        HandoverOutcome::RecoveryRequired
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
        return Err("git_pull_failed".into());
    }

    let build = TokioCommand::new("cargo")
        .args(["build", "--release", "--bin", "khora-adapter"])
        .current_dir(repo_dir)
        .output()
        .await
        .map_err(|e| format!("cargo_build_spawn_error: {e}"))?;
    if !build.status.success() {
        return Err("cargo_build_failed".into());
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
        TokioCommand::new(candidate)
            .kill_on_drop(true)
            .arg("--self-check")
            .output(),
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
pub(crate) async fn report_runtime_bootstrap(
    client: &reqwest::Client,
    strict: bool,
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
    if strict && (val["ok"] != true || val["node_id"] != node_id) {
        return None;
    }
    serde_json::from_value(val).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_and_atomic_swap_with_rollback_work() -> Result<(), Box<dyn std::error::Error>> {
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
        fs::create_dir_all(&dir)?;
        let cur = dir.join("adapter.bin");
        let stg = dir.join("adapter.new");
        let bak = backup_path_for(&cur);

        fs::write(&cur, b"v1")?;
        fs::write(&stg, b"v2")?;
        atomic_swap_binary(&cur, &stg, &bak)?;
        assert_eq!(fs::read(&cur)?, b"v2");
        assert_eq!(fs::read(&bak)?, b"v1");

        rollback_binary(&cur, &bak)?;
        assert_eq!(fs::read(&cur)?, b"v1");
        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn consecutive_install_reclaims_unlocked_prev_backup() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = env::temp_dir().join(format!(
            "khora_upg_consec_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir)?;
        let cur = dir.join("khora-adapter.exe");
        let stg = dir.join("khora-adapter.new");
        let bak = backup_path_for(&cur);

        // Simulate state after Upgrade #1 on Windows: v2 is current, stale unlocked v1 `.prev` remains.
        fs::write(&cur, b"v2-binary")?;
        fs::write(&bak, b"v1-stale-backup")?;
        fs::write(&stg, b"v3-binary")?;
        let digest = sha256_hex(b"v3-binary");
        let handover = PreparedHandover {
            staging: stg.clone(),
            quarantine: cur.with_extension(format!("rejected-{digest}")),
            current_exe: cur.clone(),
            backup_exe: bak.clone(),
            from_version: "0.2.0".to_string(),
            to_version: "0.3.0".to_string(),
            method: "github_release".to_string(),
            command_id: Some("cmd_2".to_string()),
        };

        // Upgrade #2 must reclaim the unlocked stale `.prev` and install v3 cleanly.
        handover.install()?;
        assert_eq!(fs::read(&cur)?, b"v3-binary");
        assert_eq!(fs::read(&bak)?, b"v2-binary");

        // Mismatched quarantine digest must still return handover_conflict.
        fs::write(&stg, b"v4-tampered")?;
        assert!(matches!(
            handover.install(),
            Err(ref msg) if msg == "handover_conflict"
        ));

        drop(handover);
        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn self_check_json_contains_protocol_and_version() -> Result<(), Box<dyn std::error::Error>> {
        let parsed: SelfCheckOutput = serde_json::from_str(&self_check_json())?;
        assert!(parsed.ok);
        assert_eq!(parsed.protocol, PROTOCOL_VERSION);
        assert!(!parsed.version.is_empty());
        assert!(validate_candidate(parsed, Some("other")).is_err());
        for (field, bad) in [
            ("target", json!("foreign")),
            ("protocol", json!(0)),
            ("health_protocol", json!(1)),
            ("ok", json!(false)),
            ("version", json!("")),
        ] {
            let mut v: Value = serde_json::from_str(&self_check_json())?;
            v[field] = bad;
            assert!(validate_candidate(serde_json::from_value(v)?, None).is_err());
        }
        Ok(())
    }
}
