//! Sandboxed local tool executor for `khora-node` (`fs.list`, `fs.read`, `fs.write`, `http.get`).
//!
//! Security invariants:
//! - Filesystem tools are strictly confined to a canonicalized `work_dir` (`KHORA_WORK_DIR`).
//! - Path traversal (`..`), absolute paths, drive prefixes, and symlink escapes are rejected with `ErrCode::PermissionDenied (2001)`.
//! - `fs.write` executes ONLY after Hub `op=207/404/209/208 (status_code=0)` approval authorization.
//! - `http.get` enforces strict `http`/`https` schemes, request timeouts, and streaming byte limits.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use khora_proto::ErrCode;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::process::Command;
use tokio::time::timeout;

use crate::{LocalToolExecutor, ProviderFuture};

/// Canonical tool identifier for sandboxed directory listing.
pub const TOOL_FS_LIST: &str = "fs.list";
/// Canonical tool identifier for sandboxed file reading.
pub const TOOL_FS_READ: &str = "fs.read";
/// Canonical tool identifier for sandboxed recursive text search.
pub const TOOL_FS_SEARCH: &str = "fs.search";
/// Canonical tool identifier for approval-gated sandboxed file writing.
pub const TOOL_FS_WRITE: &str = "fs.write";
/// Canonical tool identifier for approval-gated exact-match file patching.
pub const TOOL_FS_PATCH: &str = "fs.patch";
/// Canonical tool identifier for bounded read-only HTTP GET requests.
pub const TOOL_HTTP_GET: &str = "http.get";
/// Canonical tool identifier for approval-gated sandboxed command execution.
pub const TOOL_CMD_EXEC: &str = "cmd.exec";

/// Default maximum bytes returned by `fs.read` (256 KiB).
pub const DEFAULT_MAX_READ_BYTES: usize = 256 * 1024;
/// Default maximum bytes accepted by `fs.write` / `fs.patch` (256 KiB).
pub const DEFAULT_MAX_WRITE_BYTES: usize = 256 * 1024;
/// Default maximum directory entries returned by `fs.list`.
pub const DEFAULT_MAX_LIST_ENTRIES: usize = 500;
/// Default maximum matches returned by `fs.search`.
pub const DEFAULT_MAX_SEARCH_RESULTS: usize = 50;
/// Default maximum response bytes read by `http.get` (256 KiB).
pub const DEFAULT_HTTP_MAX_BYTES: usize = 256 * 1024;
/// Default request timeout for `http.get` (10 seconds).
pub const DEFAULT_HTTP_TIMEOUT_MS: u64 = 10_000;
/// Default maximum stdout/stderr bytes returned by `cmd.exec` (64 KiB).
pub const DEFAULT_CMD_MAX_BYTES: usize = 64 * 1024;
/// Default command timeout for `cmd.exec` (15 seconds).
pub const DEFAULT_CMD_TIMEOUT_MS: u64 = 15_000;

const MAX_SEARCH_FILES: usize = 2_000;
const MAX_SEARCH_LINE_CHARS: usize = 180;
const SKIP_SEARCH_DIRS: &[&str] = &[".git", "target", "node_modules", ".khora-runtime"];

/// Configuration bounds for [`SandboxToolExecutor`].
#[derive(Debug, Clone)]
pub struct SandboxConfig {
    pub work_dir: PathBuf,
    pub max_read_bytes: usize,
    pub max_write_bytes: usize,
    pub max_list_entries: usize,
    pub http_max_bytes: usize,
    pub http_timeout: Duration,
    pub cmd_max_bytes: usize,
    pub cmd_timeout: Duration,
}

impl SandboxConfig {
    #[must_use]
    pub fn new(work_dir: impl Into<PathBuf>) -> Self {
        Self {
            work_dir: work_dir.into(),
            max_read_bytes: DEFAULT_MAX_READ_BYTES,
            max_write_bytes: DEFAULT_MAX_WRITE_BYTES,
            max_list_entries: DEFAULT_MAX_LIST_ENTRIES,
            http_max_bytes: DEFAULT_HTTP_MAX_BYTES,
            http_timeout: Duration::from_millis(DEFAULT_HTTP_TIMEOUT_MS),
            cmd_max_bytes: DEFAULT_CMD_MAX_BYTES,
            cmd_timeout: Duration::from_millis(DEFAULT_CMD_TIMEOUT_MS),
        }
    }

    /// Resolves `work_dir` from `KHORA_WORK_DIR`, falling back to the current working directory.
    pub fn from_env() -> Result<Self, ErrCode> {
        let dir = match env::var("KHORA_WORK_DIR") {
            Ok(raw) if !raw.trim().is_empty() => PathBuf::from(raw.trim()),
            _ => env::current_dir().map_err(|_| ErrCode::InternalError)?,
        };
        Ok(Self::new(dir))
    }
}

/// Real sandboxed local tool executor replacing the placeholder `NoopToolExecutor`.
#[derive(Debug, Clone)]
pub struct SandboxToolExecutor {
    canonical_root: PathBuf,
    max_read_bytes: usize,
    max_write_bytes: usize,
    max_list_entries: usize,
    http_max_bytes: usize,
    http_timeout: Duration,
    cmd_max_bytes: usize,
    cmd_timeout: Duration,
    http_client: reqwest::Client,
}

impl SandboxToolExecutor {
    /// Creates a new sandboxed executor rooted at `config.work_dir`.
    pub fn new(config: SandboxConfig) -> Result<Self, ErrCode> {
        if !config.work_dir.exists() {
            fs::create_dir_all(&config.work_dir).map_err(|_| ErrCode::InvalidPayload)?;
        }
        let canonical_root =
            fs::canonicalize(&config.work_dir).map_err(|_| ErrCode::InvalidPayload)?;
        if !canonical_root.is_dir() {
            return Err(ErrCode::InvalidPayload);
        }

        let http_client = reqwest::Client::builder()
            .timeout(config.http_timeout)
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()
            .map_err(|_| ErrCode::InternalError)?;

        Ok(Self {
            canonical_root,
            max_read_bytes: config.max_read_bytes.max(1),
            max_write_bytes: config.max_write_bytes.max(1),
            max_list_entries: config.max_list_entries.max(1),
            http_max_bytes: config.http_max_bytes.max(1),
            http_timeout: config.http_timeout,
            cmd_max_bytes: config.cmd_max_bytes.max(1),
            cmd_timeout: config.cmd_timeout,
            http_client,
        })
    }

    /// Constructs a [`SandboxToolExecutor`] rooted at `work_dir` with default safety bounds.
    pub fn for_work_dir(work_dir: impl Into<PathBuf>) -> Result<Self, ErrCode> {
        Self::new(SandboxConfig::new(work_dir))
    }

    /// Constructs a [`SandboxToolExecutor`] from `KHORA_WORK_DIR` (or current working directory).
    pub fn from_env() -> Result<Self, ErrCode> {
        Self::new(SandboxConfig::from_env()?)
    }

    /// Returns the canonicalized sandbox root directory.
    #[must_use]
    pub fn work_dir(&self) -> &Path {
        &self.canonical_root
    }

    /// Returns the canonical list of supported local sandbox tool IDs.
    #[must_use]
    pub fn supported_tools() -> Vec<String> {
        vec![
            TOOL_FS_LIST.to_string(),
            TOOL_FS_READ.to_string(),
            TOOL_FS_SEARCH.to_string(),
            TOOL_FS_WRITE.to_string(),
            TOOL_FS_PATCH.to_string(),
            TOOL_HTTP_GET.to_string(),
            TOOL_CMD_EXEC.to_string(),
        ]
    }

    /// Returns minimal pure-schema JSON definitions for registering the built-in tools in `ToolCatalog`.
    #[must_use]
    pub fn builtin_tool_schemas() -> Vec<(&'static str, Value)> {
        vec![
            (
                TOOL_FS_LIST,
                json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" }
                    },
                    "additionalProperties": false
                }),
            ),
            (
                TOOL_FS_READ,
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
            (
                TOOL_FS_SEARCH,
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
            (
                TOOL_FS_WRITE,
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
            (
                TOOL_FS_PATCH,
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
            (
                TOOL_HTTP_GET,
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
            (
                TOOL_CMD_EXEC,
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
        ]
    }

    fn resolve_relative_clean(raw: &str) -> Result<PathBuf, ErrCode> {
        if raw.contains('\0') {
            return Err(ErrCode::PermissionDenied);
        }
        let path = Path::new(raw.trim());
        let mut clean = PathBuf::new();
        for comp in path.components() {
            match comp {
                Component::CurDir => {}
                Component::Normal(part) => clean.push(part),
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(ErrCode::PermissionDenied);
                }
            }
        }
        Ok(clean)
    }

    fn resolve_existing(&self, raw: &str) -> Result<(PathBuf, String), ErrCode> {
        let clean = Self::resolve_relative_clean(raw)?;
        let candidate = self.canonical_root.join(&clean);
        let canonical = fs::canonicalize(&candidate).map_err(|_| ErrCode::InvalidPayload)?;
        if !canonical.starts_with(&self.canonical_root) {
            return Err(ErrCode::PermissionDenied);
        }
        Ok((canonical, normalize_rel_display(&clean)))
    }

    fn resolve_writable(&self, raw: &str) -> Result<(PathBuf, String), ErrCode> {
        let clean = Self::resolve_relative_clean(raw)?;
        if clean.as_os_str().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let candidate = self.canonical_root.join(&clean);

        // If target already exists, verify it is a file inside canonical_root (blocks symlink escape).
        if candidate.exists() {
            let canonical = fs::canonicalize(&candidate).map_err(|_| ErrCode::InvalidPayload)?;
            if !canonical.starts_with(&self.canonical_root) {
                return Err(ErrCode::PermissionDenied);
            }
            if canonical.is_dir() {
                return Err(ErrCode::InvalidPayload);
            }
            return Ok((canonical, normalize_rel_display(&clean)));
        }

        // Verify nearest existing ancestor stays inside canonical_root before creating subdirs.
        let mut ancestor = candidate.parent().ok_or(ErrCode::PermissionDenied);
        while let Ok(dir) = ancestor {
            if dir.exists() {
                let canon_ancestor = fs::canonicalize(dir).map_err(|_| ErrCode::InvalidPayload)?;
                if !canon_ancestor.starts_with(&self.canonical_root) {
                    return Err(ErrCode::PermissionDenied);
                }
                break;
            }
            ancestor = dir.parent().ok_or(ErrCode::PermissionDenied);
        }
        ancestor?;

        Ok((candidate, normalize_rel_display(&clean)))
    }

    fn exec_fs_list(&self, args: Value) -> Result<Value, ErrCode> {
        #[derive(Deserialize)]
        struct Args {
            #[serde(default)]
            path: Option<String>,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|_| ErrCode::InvalidPayload)?;
        let raw_path = parsed.path.as_deref().unwrap_or(".");
        let (target_dir, rel) = self.resolve_existing(raw_path)?;
        if !target_dir.is_dir() {
            return Err(ErrCode::InvalidPayload);
        }

        let mut rows: Vec<(String, bool, u64)> = Vec::new();
        let read_dir = fs::read_dir(&target_dir).map_err(|_| ErrCode::InternalError)?;
        for entry_res in read_dir {
            let Ok(entry) = entry_res else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let meta = entry.metadata().ok();
            let is_dir = meta.as_ref().is_some_and(fs::Metadata::is_dir);
            let bytes = meta.as_ref().map_or(0, fs::Metadata::len);
            rows.push((name, is_dir, bytes));
        }

        rows.sort_by(|a, b| a.0.cmp(&b.0));
        let truncated = rows.len() > self.max_list_entries;
        rows.truncate(self.max_list_entries);

        let entries: Vec<Value> = rows
            .into_iter()
            .map(|(name, is_dir, bytes)| {
                json!({
                    "name": name,
                    "is_dir": is_dir,
                    "bytes": bytes,
                })
            })
            .collect();

        Ok(json!({
            "path": rel,
            "entries": entries,
            "truncated": truncated,
        }))
    }

    fn exec_fs_read(&self, args: Value) -> Result<Value, ErrCode> {
        #[derive(Deserialize)]
        struct Args {
            path: String,
            #[serde(default)]
            max_bytes: Option<usize>,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|_| ErrCode::InvalidPayload)?;
        if parsed.path.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let (target_file, rel) = self.resolve_existing(&parsed.path)?;
        if !target_file.is_file() {
            return Err(ErrCode::InvalidPayload);
        }

        let limit = parsed
            .max_bytes
            .filter(|&n| n > 0)
            .map_or(self.max_read_bytes, |n| n.min(self.max_read_bytes));

        let file = fs::File::open(&target_file).map_err(|_| ErrCode::InternalError)?;
        let mut buf = Vec::new();
        let probe_limit = u64::try_from(limit.saturating_add(1)).unwrap_or(u64::MAX);
        file.take(probe_limit)
            .read_to_end(&mut buf)
            .map_err(|_| ErrCode::InternalError)?;

        let truncated = buf.len() > limit;
        if truncated {
            buf.truncate(limit);
        }
        let bytes = buf.len();
        let content = String::from_utf8_lossy(&buf).into_owned();

        Ok(json!({
            "path": rel,
            "content": content,
            "bytes": bytes,
            "truncated": truncated,
        }))
    }

    fn exec_fs_write(&self, args: Value) -> Result<Value, ErrCode> {
        #[derive(Deserialize)]
        struct Args {
            path: String,
            content: String,
            #[serde(default)]
            append: bool,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|_| ErrCode::InvalidPayload)?;
        if parsed.content.len() > self.max_write_bytes {
            return Err(ErrCode::InvalidPayload);
        }

        let (target_file, rel) = self.resolve_writable(&parsed.path)?;
        if let Some(parent) = target_file.parent() {
            fs::create_dir_all(parent).map_err(|_| ErrCode::InternalError)?;
            let canon_parent = fs::canonicalize(parent).map_err(|_| ErrCode::InvalidPayload)?;
            if !canon_parent.starts_with(&self.canonical_root) {
                return Err(ErrCode::PermissionDenied);
            }
        }

        let mut opts = OpenOptions::new();
        opts.create(true).write(true);
        if parsed.append {
            opts.append(true);
        } else {
            opts.truncate(true);
        }
        let mut file = opts
            .open(&target_file)
            .map_err(|_| ErrCode::InternalError)?;
        file.write_all(parsed.content.as_bytes())
            .map_err(|_| ErrCode::InternalError)?;
        file.flush().map_err(|_| ErrCode::InternalError)?;

        Ok(json!({
            "path": rel,
            "bytes_written": parsed.content.len(),
            "append": parsed.append,
        }))
    }

    fn exec_fs_search(&self, args: Value) -> Result<Value, ErrCode> {
        #[derive(Deserialize)]
        struct Args {
            query: String,
            #[serde(default)]
            path: Option<String>,
            #[serde(default)]
            max_results: Option<usize>,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|_| ErrCode::InvalidPayload)?;
        let query = parsed.query.trim();
        if query.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let query_lower = query.to_lowercase();
        let raw_path = parsed.path.as_deref().unwrap_or(".");
        let (root_target, _) = self.resolve_existing(raw_path)?;
        let max_results = parsed
            .max_results
            .filter(|&n| n > 0)
            .unwrap_or(DEFAULT_MAX_SEARCH_RESULTS)
            .min(200);

        let mut stack = vec![root_target];
        let mut files_scanned: usize = 0;
        let mut matches: Vec<Value> = Vec::new();
        let mut truncated = false;

        while let Some(current) = stack.pop() {
            if matches.len() >= max_results || files_scanned >= MAX_SEARCH_FILES {
                truncated = true;
                break;
            }
            if current.is_dir() {
                let Ok(read_dir) = fs::read_dir(&current) else {
                    continue;
                };
                let mut children: Vec<PathBuf> =
                    read_dir.filter_map(Result::ok).map(|e| e.path()).collect();
                children.sort();
                for child in children.into_iter().rev() {
                    if child.is_dir()
                        && let Some(name) = child.file_name().and_then(|n| n.to_str())
                        && SKIP_SEARCH_DIRS.contains(&name)
                    {
                        continue;
                    }
                    if let Ok(canon) = fs::canonicalize(&child)
                        && canon.starts_with(&self.canonical_root)
                    {
                        stack.push(canon);
                    }
                }
            } else if current.is_file() {
                files_scanned = files_scanned.saturating_add(1);
                let Ok(meta) = fs::metadata(&current) else {
                    continue;
                };
                if meta.len() > u64::try_from(self.max_read_bytes).unwrap_or(u64::MAX) {
                    continue;
                }
                let Ok(bytes) = fs::read(&current) else {
                    continue;
                };
                if bytes.contains(&0) {
                    continue;
                }
                let text = String::from_utf8_lossy(&bytes);
                let rel_path = current
                    .strip_prefix(&self.canonical_root)
                    .map(normalize_rel_display)
                    .unwrap_or_else(|_| ".".to_string());

                for (idx, line) in text.lines().enumerate() {
                    if line.to_lowercase().contains(&query_lower) {
                        let snippet: String = line.chars().take(MAX_SEARCH_LINE_CHARS).collect();
                        matches.push(json!({
                            "path": rel_path,
                            "line": idx.saturating_add(1),
                            "snippet": snippet,
                        }));
                        if matches.len() >= max_results {
                            truncated = true;
                            break;
                        }
                    }
                }
            }
        }

        Ok(json!({
            "query": query,
            "matches": matches,
            "truncated": truncated,
        }))
    }

    fn exec_fs_patch(&self, args: Value) -> Result<Value, ErrCode> {
        #[derive(Deserialize)]
        struct Args {
            path: String,
            find: String,
            replace: String,
            #[serde(default)]
            replace_all: bool,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|_| ErrCode::InvalidPayload)?;
        if parsed.path.trim().is_empty() || parsed.find.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let (target_file, rel) = self.resolve_existing(&parsed.path)?;
        if !target_file.is_file() {
            return Err(ErrCode::InvalidPayload);
        }

        let raw = fs::read_to_string(&target_file).map_err(|_| ErrCode::InternalError)?;
        if raw.len() > self.max_write_bytes {
            return Err(ErrCode::InvalidPayload);
        }

        let occurrences = raw.matches(&parsed.find).count();
        if occurrences == 0 {
            return Err(ErrCode::InvalidPayload);
        }
        let (updated, replacements) = if parsed.replace_all {
            (raw.replace(&parsed.find, &parsed.replace), occurrences)
        } else {
            (raw.replacen(&parsed.find, &parsed.replace, 1), 1)
        };
        if updated.len() > self.max_write_bytes {
            return Err(ErrCode::InvalidPayload);
        }

        fs::write(&target_file, updated.as_bytes()).map_err(|_| ErrCode::InternalError)?;
        Ok(json!({
            "path": rel,
            "replacements": replacements,
            "bytes": updated.len(),
        }))
    }

    async fn exec_cmd_exec(&self, args: Value) -> Result<Value, ErrCode> {
        #[derive(Deserialize)]
        struct Args {
            program: String,
            #[serde(default)]
            args: Vec<String>,
            #[serde(default)]
            cwd: Option<String>,
            #[serde(default)]
            timeout_ms: Option<u64>,
            #[serde(default)]
            max_bytes: Option<usize>,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|_| ErrCode::InvalidPayload)?;
        let program = parsed.program.trim();
        if program.is_empty() || program.contains('\0') {
            return Err(ErrCode::InvalidPayload);
        }

        let work_cwd = match parsed
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(rel_dir) => {
                let (dir, _) = self.resolve_existing(rel_dir)?;
                if !dir.is_dir() {
                    return Err(ErrCode::InvalidPayload);
                }
                dir
            }
            None => self.canonical_root.clone(),
        };

        let effective_timeout = parsed
            .timeout_ms
            .filter(|&ms| ms > 0)
            .map(Duration::from_millis)
            .map_or(self.cmd_timeout, |d| d.min(self.cmd_timeout));
        let max_bytes = parsed
            .max_bytes
            .filter(|&n| n > 0)
            .map_or(self.cmd_max_bytes, |n| n.min(self.cmd_max_bytes));

        let mut cmd = Command::new(program);
        cmd.args(&parsed.args)
            .current_dir(&work_cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let child = cmd.spawn().map_err(|_| ErrCode::InvalidPayload)?;
        let output = timeout(effective_timeout, child.wait_with_output())
            .await
            .map_err(|_| ErrCode::NodeUnavailable)?
            .map_err(|_| ErrCode::InternalError)?;

        let mut truncated = false;
        let stdout_bytes = if output.stdout.len() > max_bytes {
            truncated = true;
            &output.stdout[..max_bytes]
        } else {
            &output.stdout
        };
        let stderr_bytes = if output.stderr.len() > max_bytes {
            truncated = true;
            &output.stderr[..max_bytes]
        } else {
            &output.stderr
        };

        Ok(json!({
            "program": program,
            "exit_code": output.status.code().unwrap_or(-1),
            "stdout": String::from_utf8_lossy(stdout_bytes),
            "stderr": String::from_utf8_lossy(stderr_bytes),
            "truncated": truncated,
        }))
    }

    async fn exec_http_get(&self, args: Value) -> Result<Value, ErrCode> {
        #[derive(Deserialize)]
        struct Args {
            url: String,
            #[serde(default)]
            max_bytes: Option<usize>,
            #[serde(default)]
            timeout_ms: Option<u64>,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|_| ErrCode::InvalidPayload)?;
        let url = parsed.url.trim();
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            return Err(ErrCode::PermissionDenied);
        }

        let limit = parsed
            .max_bytes
            .filter(|&n| n > 0)
            .map_or(self.http_max_bytes, |n| n.min(self.http_max_bytes));
        let req_timeout = parsed
            .timeout_ms
            .filter(|&ms| ms > 0)
            .map(Duration::from_millis)
            .map_or(self.http_timeout, |d| d.min(self.http_timeout));

        let mut resp = self
            .http_client
            .get(url)
            .timeout(req_timeout)
            .send()
            .await
            .map_err(|_| ErrCode::NodeUnavailable)?;

        let status = resp.status().as_u16();
        let mut buf = Vec::new();
        let mut truncated = false;
        while let Some(chunk) = resp.chunk().await.map_err(|_| ErrCode::NodeUnavailable)? {
            let remaining = limit.saturating_sub(buf.len());
            if chunk.len() > remaining {
                buf.extend_from_slice(&chunk[..remaining]);
                truncated = true;
                break;
            }
            buf.extend_from_slice(&chunk);
        }

        let bytes = buf.len();
        let body = String::from_utf8_lossy(&buf).into_owned();
        Ok(json!({
            "url": url,
            "status": status,
            "body": body,
            "bytes": bytes,
            "truncated": truncated,
        }))
    }
}

impl LocalToolExecutor for SandboxToolExecutor {
    fn execute<'a>(
        &'a self,
        tool_id: &'a str,
        args: Value,
    ) -> ProviderFuture<'a, Result<Value, ErrCode>> {
        Box::pin(async move {
            match tool_id {
                TOOL_FS_LIST => self.exec_fs_list(args),
                TOOL_FS_READ => self.exec_fs_read(args),
                TOOL_FS_SEARCH => self.exec_fs_search(args),
                TOOL_FS_WRITE => self.exec_fs_write(args),
                TOOL_FS_PATCH => self.exec_fs_patch(args),
                TOOL_HTTP_GET => self.exec_http_get(args).await,
                TOOL_CMD_EXEC => self.exec_cmd_exec(args).await,
                _ => Err(ErrCode::PermissionDenied),
            }
        })
    }
}

fn normalize_rel_display(path: &Path) -> String {
    let joined = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use axum::Router;
    use axum::routing::get;
    use tokio::net::TcpListener;

    use super::*;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(tag: &str) -> Result<Self, Box<dyn std::error::Error>> {
            let n = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir =
                env::temp_dir().join(format!("khora_sandbox_{tag}_{}_{}", std::process::id(), n));
            fs::create_dir_all(&dir)?;
            Ok(Self(dir))
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn sandbox_fs_tools_work_and_block_path_traversal()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDirGuard::new("fs")?;
        let exec = SandboxToolExecutor::for_work_dir(&tmp.0)?;

        // Write a nested file inside sandbox.
        let write_res = exec
            .execute(
                TOOL_FS_WRITE,
                json!({ "path": "notes/hello.txt", "content": "khora_v1" }),
            )
            .await?;
        assert_eq!(write_res["path"], json!("notes/hello.txt"));
        assert_eq!(write_res["bytes_written"], json!(8));

        // Append to the same file.
        let append_res = exec
            .execute(
                TOOL_FS_WRITE,
                json!({ "path": "notes/hello.txt", "content": "_ok", "append": true }),
            )
            .await?;
        assert_eq!(append_res["append"], json!(true));

        // Read back with byte cap truncation check.
        let read_res = exec
            .execute(TOOL_FS_READ, json!({ "path": "notes/hello.txt" }))
            .await?;
        assert_eq!(read_res["content"], json!("khora_v1_ok"));
        assert_eq!(read_res["truncated"], json!(false));

        let trunc_res = exec
            .execute(
                TOOL_FS_READ,
                json!({ "path": "notes/hello.txt", "max_bytes": 5 }),
            )
            .await?;
        assert_eq!(trunc_res["content"], json!("khora"));
        assert_eq!(trunc_res["truncated"], json!(true));

        // List directory entries.
        let list_res = exec
            .execute(TOOL_FS_LIST, json!({ "path": "notes" }))
            .await?;
        assert_eq!(list_res["entries"][0]["name"], json!("hello.txt"));
        assert_eq!(list_res["entries"][0]["is_dir"], json!(false));

        // Block path traversal (".."), absolute paths, and unknown tools.
        assert_eq!(
            exec.execute(TOOL_FS_READ, json!({ "path": "../secret.txt" }))
                .await,
            Err(ErrCode::PermissionDenied)
        );
        assert_eq!(
            exec.execute(TOOL_FS_LIST, json!({ "path": "../../" }))
                .await,
            Err(ErrCode::PermissionDenied)
        );
        assert_eq!(
            exec.execute(
                TOOL_FS_WRITE,
                json!({ "path": "../escape.txt", "content": "nope" })
            )
            .await,
            Err(ErrCode::PermissionDenied)
        );
        assert_eq!(
            exec.execute("shell.exec", json!({})).await,
            Err(ErrCode::PermissionDenied)
        );
        Ok(())
    }

    #[tokio::test]
    async fn sandbox_http_get_enforces_scheme_byte_cap_and_timeout()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDirGuard::new("http")?;
        let app = Router::new()
            .route("/small", get(|| async { "hello_http_tool" }))
            .route("/large", get(|| async { "A".repeat(1024) }))
            .route(
                "/slow",
                get(|| async {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    "late"
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let exec = SandboxToolExecutor::for_work_dir(&tmp.0)?;

        // Valid GET.
        let ok = exec
            .execute(
                TOOL_HTTP_GET,
                json!({ "url": format!("http://{addr}/small") }),
            )
            .await?;
        assert_eq!(ok["status"], json!(200));
        assert_eq!(ok["body"], json!("hello_http_tool"));
        assert_eq!(ok["truncated"], json!(false));

        // Byte cap truncation.
        let capped = exec
            .execute(
                TOOL_HTTP_GET,
                json!({ "url": format!("http://{addr}/large"), "max_bytes": 32 }),
            )
            .await?;
        assert_eq!(capped["bytes"], json!(32));
        assert_eq!(capped["truncated"], json!(true));

        // Timeout protection.
        let timed_out = exec
            .execute(
                TOOL_HTTP_GET,
                json!({ "url": format!("http://{addr}/slow"), "timeout_ms": 40 }),
            )
            .await;
        assert_eq!(timed_out, Err(ErrCode::NodeUnavailable));

        // Non-HTTP scheme blocked.
        let bad_scheme = exec
            .execute(TOOL_HTTP_GET, json!({ "url": "file:///etc/passwd" }))
            .await;
        assert_eq!(bad_scheme, Err(ErrCode::PermissionDenied));

        srv.abort();
        Ok(())
    }

    #[tokio::test]
    async fn sandbox_search_patch_and_cmd_exec_enforce_bounds()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDirGuard::new("pro")?;
        let exec = SandboxToolExecutor::for_work_dir(&tmp.0)?;

        exec.execute(
            TOOL_FS_WRITE,
            json!({
                "path": "src/app.rs",
                "content": "fn main() {\n    let mode = \"alpha\";\n    let next = \"alpha\";\n}\n"
            }),
        )
        .await?;

        // 1. fs.search locates matching lines across sandbox tree.
        let search = exec
            .execute(TOOL_FS_SEARCH, json!({ "query": "alpha" }))
            .await?;
        assert_eq!(search["matches"].as_array().map(Vec::len), Some(2));
        assert_eq!(search["matches"][0]["path"], json!("src/app.rs"));
        assert_eq!(search["matches"][0]["line"], json!(2));

        // 2. fs.patch replaces first occurrence precisely.
        let patch = exec
            .execute(
                TOOL_FS_PATCH,
                json!({
                    "path": "src/app.rs",
                    "find": "\"alpha\"",
                    "replace": "\"beta\""
                }),
            )
            .await?;
        assert_eq!(patch["replacements"], json!(1));
        let updated = exec
            .execute(TOOL_FS_READ, json!({ "path": "src/app.rs" }))
            .await?;
        assert!(
            updated["content"]
                .as_str()
                .is_some_and(|s| s.contains("mode = \"beta\"") && s.contains("next = \"alpha\""))
        );

        // 3. cmd.exec runs inside work_dir and blocks cwd traversal.
        let (prog, args) = if cfg!(windows) {
            ("cmd", json!(["/C", "echo khora_cmd_ok"]))
        } else {
            ("sh", json!(["-c", "echo khora_cmd_ok"]))
        };
        let cmd_res = exec
            .execute(TOOL_CMD_EXEC, json!({ "program": prog, "args": args }))
            .await?;
        assert_eq!(cmd_res["exit_code"], json!(0));
        assert!(
            cmd_res["stdout"]
                .as_str()
                .is_some_and(|s| s.contains("khora_cmd_ok"))
        );

        let escape_cwd = exec
            .execute(TOOL_CMD_EXEC, json!({ "program": prog, "cwd": "../" }))
            .await;
        assert_eq!(escape_cwd, Err(ErrCode::PermissionDenied));
        Ok(())
    }
}
