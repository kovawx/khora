//! P0-3 Permission Boundaries, Explicit Deny, Grant Expiration, Model Suggestion Guard
//! & Sanitized Security Audit Ledger.
//!
//! Enforces strict non-bypassable authorization invariants:
//! 1. **Explicit Deny ALWAYS wins**: `denied_tools` and `denied_cmds` override `allowed_tools`,
//!    `SecurityTier::Allowlist`, `SecurityTier::FullAccess`, space allowlists, and ANY model
//!    (System One / JEV / LLM) recommendation.
//! 2. **Strict Separation of "May Request Approval" vs "Already Authorized"**:
//!    `contract.approval_required_tools` grants permission ONLY to request human approval —
//!    NEVER pre-authorization. Under `SecurityTier::Allowlist` or `SecurityTier::RequireApproval`,
//!    model suggestions MUST NOT auto-allow any tool outside the explicitly granted allowlist.
//! 3. **Grant Expiration**: per-node `grant_expires_at` and space-scoped approval TTLs fail closed
//!    once `now_ts >= expires_at`.
//! 4. **Cross-Space Isolation**: optional `allowed_spaces` boundary restricts a node strictly to
//!    declared spaces in addition to `SpaceManager` membership checks.
//! 5. **Pure-Numeric Sanitized Audit Evidence**: every allow/deny/timeout/expiry/cross-space/
//!    model-guard event records identity, numeric role/decision/result codes, auth scope, and
//!    recursively redacted context.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use khora_proto::{ErrCode, NodeContract, SecurityPolicy, SecurityTier};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

pub const SECURITY_BOUNDARY_EXT_NS: &str = "khora.security_boundary";
pub const SECURITY_AUDIT_EXT_NS: &str = "khora.security_audit";
pub const SECURITY_AUDIT_EXT_KEY: &str = "entries";
const MAX_SECURITY_AUDIT_ENTRIES: usize = 500;

macro_rules! impl_numeric_enum_u8 {
    ($ty:ident { $($variant:ident = $val:expr),+ $(,)? }) => {
        impl TryFrom<u8> for $ty {
            type Error = ErrCode;
            fn try_from(v: u8) -> Result<Self, Self::Error> {
                match v {
                    $($val => Ok(Self::$variant),)+
                    _ => Err(ErrCode::InvalidPayload),
                }
            }
        }

        impl Serialize for $ty {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: Serializer,
            {
                serializer.serialize_u8(*self as u8)
            }
        }

        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                let raw = u8::deserialize(deserializer)?;
                Self::try_from(raw)
                    .map_err(|_| serde::de::Error::custom(format!("invalid numeric code {raw}")))
            }
        }
    };
}

/// Pure-numeric authorization classification separating "may request approval" from "already authorized".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ToolAuthorizationLevel {
    ExplicitlyDenied = 0,
    OutOfScopeOrExpired = 1,
    Unauthorized = 2,
    ApprovalRequired = 3,
    Authorized = 4,
}

impl_numeric_enum_u8!(ToolAuthorizationLevel {
    ExplicitlyDenied = 0,
    OutOfScopeOrExpired = 1,
    Unauthorized = 2,
    ApprovalRequired = 3,
    Authorized = 4,
});

/// Pure-numeric security audit decision code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SecurityDecisionCode {
    Allow = 1,
    Deny = 2,
    CrossSpaceDeny = 3,
    TimeoutReject = 4,
    ExpiredReject = 5,
    ModelAdvisoryBlocked = 6,
    IdempotentIgnore = 7,
}

impl_numeric_enum_u8!(SecurityDecisionCode {
    Allow = 1,
    Deny = 2,
    CrossSpaceDeny = 3,
    TimeoutReject = 4,
    ExpiredReject = 5,
    ModelAdvisoryBlocked = 6,
    IdempotentIgnore = 7,
});

/// Pure-numeric security audit execution outcome code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SecurityExecResultCode {
    Executed = 1,
    BlockedNotExecuted = 2,
    NoDuplicateEffect = 3,
    PendingApproval = 4,
}

impl_numeric_enum_u8!(SecurityExecResultCode {
    Executed = 1,
    BlockedNotExecuted = 2,
    NoDuplicateEffect = 3,
    PendingApproval = 4,
});

/// Pure-numeric actor role code for security audit entries (`0..=2` align with `TokenRole`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AuditActorRoleCode {
    Admin = 0,
    Node = 1,
    Client = 2,
    ModelAdvisor = 3,
    System = 4,
}

impl_numeric_enum_u8!(AuditActorRoleCode {
    Admin = 0,
    Node = 1,
    Client = 2,
    ModelAdvisor = 3,
    System = 4,
});

/// Per-node additive security boundary policy stored alongside [`SecurityPolicy`] without
/// altering wire struct layouts in `khora-proto`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityBoundaryPolicy {
    /// Explicitly forbidden tool IDs (highest precedence — overrides Allowlist, FullAccess, and model advice).
    #[serde(default)]
    pub denied_tools: Vec<String>,
    /// Explicitly forbidden command basenames for `cmd.exec` / `cli.command_exec` (highest precedence).
    #[serde(default)]
    pub denied_cmds: Vec<String>,
    /// Optional Unix timestamp (sec) when elevated authorization grants (`Allowlist` / `FullAccess`)
    /// expire. Once `now_ts >= exp`, elevated grants fail closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_expires_at: Option<i64>,
    /// Optional explicit space allowlist. When non-empty, the node is denied access to any space
    /// outside this list (even `GlobalPublic`).
    #[serde(default)]
    pub allowed_spaces: Vec<String>,
    /// When `true` (default), model suggestions (e.g., System One / JEV) may NEVER auto-approve
    /// any tool outside the node's explicitly pre-authorized scope or after grant expiration.
    #[serde(default = "default_true")]
    pub forbid_model_escalation: bool,
}

const fn default_true() -> bool {
    true
}

/// Verdict returned when evaluating whether a model suggestion is permitted to auto-allow an action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelBoundaryVerdict {
    pub authorization_level: ToolAuthorizationLevel,
    pub allowed_to_auto_approve: bool,
    pub explicitly_denied: bool,
    pub grant_expired: bool,
    pub outside_authorized_scope: bool,
}

/// Structured, pure-numeric & recursively sanitized audit entry capturing identity, auth scope,
/// decision code, and execution result code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SecurityAuditEntry {
    pub audit_id: String,
    pub ts: i64,
    pub actor_id: String,
    pub actor_role_code: AuditActorRoleCode,
    pub auth_scope: String,
    pub action: String,
    pub decision_code: SecurityDecisionCode,
    pub execution_result_code: SecurityExecResultCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub err_code: Option<u16>,
    #[serde(default)]
    pub sanitized_context: Value,
}

#[derive(Debug, Default)]
struct SecurityBoundaryState {
    policies: HashMap<String, SecurityBoundaryPolicy>,
    audit_entries: Vec<SecurityAuditEntry>,
    audit_seq: u64,
}

/// Thread-safe store for per-node [`SecurityBoundaryPolicy`] and sanitized [`SecurityAuditEntry`] log.
#[derive(Debug, Default)]
pub struct SecurityBoundaryManager {
    inner: RwLock<SecurityBoundaryState>,
}

impl SecurityBoundaryManager {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn read_state(&self) -> Result<RwLockReadGuard<'_, SecurityBoundaryState>, ErrCode> {
        self.inner.read().map_err(|_| ErrCode::InternalError)
    }

    fn write_state(&self) -> Result<RwLockWriteGuard<'_, SecurityBoundaryState>, ErrCode> {
        self.inner.write().map_err(|_| ErrCode::InternalError)
    }

    /// Hydrates persisted boundary policies and sanitized audit entries on startup.
    pub fn hydrate(
        &self,
        policies: HashMap<String, SecurityBoundaryPolicy>,
        audit_entries: Vec<SecurityAuditEntry>,
    ) {
        if let Ok(mut state) = self.write_state() {
            state.policies = policies;
            state.audit_seq = audit_entries.len() as u64;
            state.audit_entries = audit_entries;
            state.audit_entries.truncate(MAX_SECURITY_AUDIT_ENTRIES);
        }
    }

    /// Returns `true` when an explicit [`SecurityBoundaryPolicy`] has been configured for `node_id`.
    #[must_use]
    pub fn has_explicit_policy(&self, node_id: &str) -> bool {
        self.inner
            .read()
            .ok()
            .is_some_and(|g| g.policies.contains_key(node_id))
    }

    /// Returns the effective [`SecurityBoundaryPolicy`] for `node_id` (defaults to safe `forbid_model_escalation: true`).
    #[must_use]
    pub fn get_policy(&self, node_id: &str) -> SecurityBoundaryPolicy {
        self.inner
            .read()
            .ok()
            .and_then(|g| g.policies.get(node_id).cloned())
            .unwrap_or(SecurityBoundaryPolicy {
                forbid_model_escalation: true,
                ..Default::default()
            })
    }

    /// Replaces the [`SecurityBoundaryPolicy`] for `node_id` after sanitizing lists.
    pub fn set_policy(
        &self,
        node_id: &str,
        mut policy: SecurityBoundaryPolicy,
    ) -> Result<SecurityBoundaryPolicy, ErrCode> {
        policy.denied_tools = sanitize_string_list(policy.denied_tools);
        policy.denied_cmds = sanitize_string_list(policy.denied_cmds);
        policy.allowed_spaces = sanitize_string_list(policy.allowed_spaces);
        let mut state = self.write_state()?;
        state.policies.insert(node_id.to_string(), policy.clone());
        Ok(policy)
    }

    /// Checks whether `(tool_id, args)` hits an explicit deny rule on `node_id`.
    #[must_use]
    pub fn is_explicitly_denied(
        &self,
        node_id: &str,
        tool_id: &str,
        args: &Value,
    ) -> Option<String> {
        let policy = self.get_policy(node_id);
        check_explicit_deny(&policy, tool_id, args)
    }

    /// Checks whether `node_id`'s elevated grant has expired at `now_ts`.
    #[must_use]
    pub fn is_grant_expired(&self, node_id: &str, now_ts: i64) -> bool {
        let policy = self.get_policy(node_id);
        policy.grant_expires_at.is_some_and(|exp| now_ts >= exp)
    }

    /// Checks whether `node_id` is allowed to access `space_id` under `allowed_spaces`.
    #[must_use]
    pub fn is_space_allowed(&self, node_id: &str, space_id: &str) -> bool {
        let policy = self.get_policy(node_id);
        policy.allowed_spaces.is_empty()
            || policy
                .allowed_spaces
                .iter()
                .any(|sp| sp.eq_ignore_ascii_case(space_id))
    }

    /// Evaluates whether a model suggestion (e.g. System One / JEV) is permitted to auto-approve
    /// `(node_id, space_id, tool_id, args)` without violating explicit deny or expanding authority.
    ///
    /// Strictly separates:
    /// - `ExplicitlyDenied` / `OutOfScopeOrExpired` / `Unauthorized`: blocked.
    /// - `ApprovalRequired`: tool may request human approval (e.g. in `approval_required_tools`
    ///   or outside `SecurityTier::Allowlist`), but is NOT pre-authorized, so model advice MUST
    ///   NEVER set `auto_allow = true`.
    /// - `Authorized`: explicitly pre-authorized by active non-expired allowlist/contract/FullAccess.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate_model_suggestion_boundary(
        &self,
        node_id: &str,
        space_id: Option<&str>,
        tool_id: &str,
        args: &Value,
        contract: Option<&NodeContract>,
        security_policy: &SecurityPolicy,
        now_ts: i64,
    ) -> ModelBoundaryVerdict {
        let boundary = self.get_policy(node_id);

        // 1. Explicit deny ALWAYS wins — model advice can NEVER override it.
        if check_explicit_deny(&boundary, tool_id, args).is_some() {
            return ModelBoundaryVerdict {
                authorization_level: ToolAuthorizationLevel::ExplicitlyDenied,
                allowed_to_auto_approve: false,
                explicitly_denied: true,
                grant_expired: false,
                outside_authorized_scope: false,
            };
        }

        // 2. Cross-space boundary check.
        if let Some(sp) = space_id
            && !boundary.allowed_spaces.is_empty()
            && !boundary
                .allowed_spaces
                .iter()
                .any(|a| a.eq_ignore_ascii_case(sp))
        {
            return ModelBoundaryVerdict {
                authorization_level: ToolAuthorizationLevel::OutOfScopeOrExpired,
                allowed_to_auto_approve: false,
                explicitly_denied: false,
                grant_expired: false,
                outside_authorized_scope: true,
            };
        }

        // 3. Expired authorization grant fails closed — model advice cannot revive an expired grant.
        if let Some(exp) = boundary.grant_expires_at
            && now_ts >= exp
        {
            return ModelBoundaryVerdict {
                authorization_level: ToolAuthorizationLevel::OutOfScopeOrExpired,
                allowed_to_auto_approve: false,
                explicitly_denied: false,
                grant_expired: true,
                outside_authorized_scope: true,
            };
        }

        // 4. Separate "already pre-authorized" from "may request human approval".
        if boundary.forbid_model_escalation {
            let in_allowed_tools =
                contract.is_some_and(|c| c.allowed_tools.iter().any(|t| t == tool_id));
            let in_approval_required =
                contract.is_some_and(|c| c.approval_required_tools.iter().any(|t| t == tool_id));

            let pre_authorized = match security_policy.tier {
                SecurityTier::FullAccess => true,
                SecurityTier::Allowlist => {
                    is_in_allowlist(tool_id, args, security_policy)
                        || (in_allowed_tools && !in_approval_required)
                }
                SecurityTier::RequireApproval => in_allowed_tools && !in_approval_required,
            };

            if !pre_authorized {
                let level = if in_approval_required {
                    ToolAuthorizationLevel::ApprovalRequired
                } else {
                    ToolAuthorizationLevel::Unauthorized
                };
                return ModelBoundaryVerdict {
                    authorization_level: level,
                    allowed_to_auto_approve: false,
                    explicitly_denied: false,
                    grant_expired: false,
                    outside_authorized_scope: true,
                };
            }
        }

        ModelBoundaryVerdict {
            authorization_level: ToolAuthorizationLevel::Authorized,
            allowed_to_auto_approve: true,
            explicitly_denied: false,
            grant_expired: false,
            outside_authorized_scope: false,
        }
    }

    /// Appends a sanitized [`SecurityAuditEntry`] and returns `(entry, snapshot_for_persistence)`.
    #[allow(clippy::too_many_arguments)]
    pub fn record_audit(
        &self,
        actor_id: &str,
        actor_role_code: AuditActorRoleCode,
        auth_scope: &str,
        action: &str,
        decision_code: SecurityDecisionCode,
        execution_result_code: SecurityExecResultCode,
        err_code: Option<ErrCode>,
        raw_context: Value,
        now_ts: i64,
    ) -> Result<(SecurityAuditEntry, Vec<SecurityAuditEntry>), ErrCode> {
        let mut state = self.write_state()?;
        state.audit_seq = state.audit_seq.saturating_add(1);
        let entry = SecurityAuditEntry {
            audit_id: format!("sec_{}_{}", now_ts, state.audit_seq),
            ts: now_ts,
            actor_id: redact_inline_secrets(actor_id),
            actor_role_code,
            auth_scope: redact_inline_secrets(auth_scope),
            action: action.to_string(),
            decision_code,
            execution_result_code,
            err_code: err_code.map(|e| e as u16),
            sanitized_context: sanitize_audit_value(&raw_context),
        };
        state.audit_entries.insert(0, entry.clone());
        state.audit_entries.truncate(MAX_SECURITY_AUDIT_ENTRIES);
        Ok((entry, state.audit_entries.clone()))
    }

    /// Lists sanitized security audit entries (newest first), optionally filtered by `actor_id` or `decision_code`.
    #[must_use]
    pub fn list_audit(
        &self,
        actor_id: Option<&str>,
        decision_code: Option<SecurityDecisionCode>,
        limit: usize,
    ) -> Vec<SecurityAuditEntry> {
        let Ok(state) = self.read_state() else {
            return Vec::new();
        };
        state
            .audit_entries
            .iter()
            .filter(|e| actor_id.is_none_or(|a| e.actor_id == a))
            .filter(|e| decision_code.is_none_or(|d| e.decision_code == d))
            .take(limit.clamp(1, MAX_SECURITY_AUDIT_ENTRIES))
            .cloned()
            .collect()
    }
}

/// Checks whether `(tool_id, args)` matches any explicit deny rule in `boundary`.
#[must_use]
pub fn check_explicit_deny(
    boundary: &SecurityBoundaryPolicy,
    tool_id: &str,
    args: &Value,
) -> Option<String> {
    let trimmed = tool_id.trim();
    if boundary
        .denied_tools
        .iter()
        .any(|d| d.eq_ignore_ascii_case(trimmed) || d == "*")
    {
        return Some(format!("denied_tool:{trimmed}"));
    }

    if !boundary.denied_cmds.is_empty()
        && (trimmed == "cmd.exec" || trimmed == "cli.command_exec" || args.get("command").is_some())
    {
        let raw_cmd = args
            .get("command")
            .and_then(Value::as_str)
            .or_else(|| args.get("program").and_then(Value::as_str))
            .unwrap_or("")
            .trim();
        let raw_lower = raw_cmd.to_ascii_lowercase();
        let first_prog = extract_command_basename(args);
        for denied in &boundary.denied_cmds {
            let d_lower = denied.trim().to_ascii_lowercase();
            if d_lower.is_empty() {
                continue;
            }
            if first_prog.as_deref().is_some_and(|p| p == d_lower)
                || (d_lower.contains(' ') && raw_lower.contains(&d_lower))
            {
                return Some(format!("denied_cmd:{d_lower}"));
            }
        }
    }
    None
}

fn extract_command_basename(args: &Value) -> Option<String> {
    let raw_prog = args.get("program").and_then(Value::as_str).or_else(|| {
        args.get("command")
            .and_then(Value::as_str)
            .and_then(|c| c.split_whitespace().next())
    })?;
    let base = Path::new(raw_prog.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let normalized = base.strip_suffix(".exe").unwrap_or(&base).to_string();
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

fn is_in_allowlist(tool_id: &str, args: &Value, policy: &SecurityPolicy) -> bool {
    if tool_id == "cmd.exec" || tool_id == "cli.command_exec" {
        let Some(prog) = extract_command_basename(args) else {
            return false;
        };
        return policy
            .cmd_allowlist
            .iter()
            .any(|p| p.trim().eq_ignore_ascii_case(&prog));
    }
    policy
        .tool_allowlist
        .iter()
        .any(|t| t.trim().eq_ignore_ascii_case(tool_id))
}

fn sanitize_string_list(items: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if !trimmed.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(trimmed)) {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Recursively redacts sensitive keys and inline secret patterns from any JSON value before
/// writing to audit logs or external artifacts.
#[must_use]
pub fn sanitize_audit_value(val: &Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut clean = Map::with_capacity(map.len());
            for (k, v) in map {
                if is_sensitive_key(k) {
                    clean.insert(k.clone(), Value::String("[REDACTED]".to_string()));
                } else {
                    clean.insert(k.clone(), sanitize_audit_value(v));
                }
            }
            Value::Object(clean)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(sanitize_audit_value).collect()),
        Value::String(s) => Value::String(redact_inline_secrets(s)),
        other => other.clone(),
    }
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    const SENSITIVE_SUBSTRS: &[&str] = &[
        "token",
        "secret",
        "password",
        "passwd",
        "api_key",
        "apikey",
        "authorization",
        "cookie",
        "credential",
        "private_key",
        "access_key",
        "bearer",
    ];
    SENSITIVE_SUBSTRS.iter().any(|s| lower.contains(s))
}

/// Scrubs inline bearer tokens and common API key prefixes from free-form strings.
#[must_use]
pub fn redact_inline_secrets(input: &str) -> String {
    let mut tokens: Vec<String> = Vec::new();
    let mut prev_was_bearer = false;
    for part in input.split_whitespace() {
        let lower = part.to_ascii_lowercase();
        if prev_was_bearer {
            tokens.push("[REDACTED]".to_string());
            prev_was_bearer = false;
            continue;
        }
        if lower == "bearer" {
            tokens.push(part.to_string());
            prev_was_bearer = true;
            continue;
        }
        let cleaned = part.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '('));
        if cleaned.starts_with("khn_")
            || cleaned.starts_with("sk-")
            || cleaned.starts_with("ghp_")
            || cleaned.starts_with("gho_")
            || cleaned.starts_with("xoxb-")
            || cleaned.starts_with("AKIA")
        {
            tokens.push("[REDACTED]".to_string());
        } else if let Some((k, _)) = part.split_once('=')
            && is_sensitive_key(k)
        {
            tokens.push(format!("{k}=[REDACTED]"));
        } else {
            tokens.push(part.to_string());
        }
    }
    tokens.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn security_enums_serialize_as_pure_integers() -> Result<(), ErrCode> {
        assert_eq!(
            serde_json::to_string(&ToolAuthorizationLevel::ApprovalRequired)
                .map_err(|_| ErrCode::InternalError)?,
            "3"
        );
        assert_eq!(
            serde_json::to_string(&SecurityDecisionCode::ModelAdvisoryBlocked)
                .map_err(|_| ErrCode::InternalError)?,
            "6"
        );
        assert_eq!(
            serde_json::to_string(&SecurityExecResultCode::BlockedNotExecuted)
                .map_err(|_| ErrCode::InternalError)?,
            "2"
        );
        assert_eq!(
            serde_json::to_string(&AuditActorRoleCode::ModelAdvisor)
                .map_err(|_| ErrCode::InternalError)?,
            "3"
        );
        Ok(())
    }

    #[test]
    fn allowlist_separates_approval_required_tools_from_pre_authorized_tools() {
        let mgr = SecurityBoundaryManager::new();
        let contract = NodeContract {
            cap_codes: Vec::new(),
            effective_ctx_tokens: 32_000,
            protocol_caps: 0,
            allowed_tools: vec!["fs.read".to_string()],
            approval_required_tools: vec!["net.send".to_string(), "prod.deploy".to_string()],
            idle_sleep_sec: 900,
            token_budget_daily: 100_000,
        };
        let allowlist = SecurityPolicy {
            tier: SecurityTier::Allowlist,
            tool_allowlist: vec!["fs.read".to_string()],
            cmd_allowlist: Vec::new(),
            approval_timeout_sec: 10,
            approval_timeout_action: khora_proto::ApprovalTimeoutAction::RejectAndContinue,
        };

        // Tool IN allowlist -> pre-authorized
        let v_read = mgr.evaluate_model_suggestion_boundary(
            "n_alpha",
            Some("sp_team_a"),
            "fs.read",
            &json!({}),
            Some(&contract),
            &allowlist,
            1_500,
        );
        assert!(v_read.allowed_to_auto_approve);
        assert_eq!(
            v_read.authorization_level,
            ToolAuthorizationLevel::Authorized
        );

        // Approval-required tool OUTSIDE allowlist -> MUST NOT auto-approve!
        let v_net = mgr.evaluate_model_suggestion_boundary(
            "n_alpha",
            Some("sp_team_a"),
            "net.send",
            &json!({ "dst": "example.invalid" }),
            Some(&contract),
            &allowlist,
            1_500,
        );
        assert!(!v_net.allowed_to_auto_approve);
        assert!(v_net.outside_authorized_scope);
        assert_eq!(
            v_net.authorization_level,
            ToolAuthorizationLevel::ApprovalRequired
        );
    }

    #[test]
    fn explicit_deny_and_expired_grant_block_model_suggestion() -> Result<(), ErrCode> {
        let mgr = SecurityBoundaryManager::new();
        mgr.set_policy(
            "n_agent",
            SecurityBoundaryPolicy {
                denied_tools: vec!["prod.deploy".to_string()],
                denied_cmds: vec!["rm".to_string(), "git push".to_string()],
                grant_expires_at: Some(2_000),
                allowed_spaces: vec!["sp_dev".to_string()],
                forbid_model_escalation: true,
            },
        )?;

        let full_access = SecurityPolicy {
            tier: SecurityTier::FullAccess,
            tool_allowlist: vec!["prod.deploy".to_string()],
            cmd_allowlist: vec!["rm".to_string()],
            approval_timeout_sec: 30,
            approval_timeout_action: khora_proto::ApprovalTimeoutAction::RejectAndContinue,
        };

        let v1 = mgr.evaluate_model_suggestion_boundary(
            "n_agent",
            Some("sp_dev"),
            "prod.deploy",
            &json!({}),
            None,
            &full_access,
            1_500,
        );
        assert!(!v1.allowed_to_auto_approve);
        assert!(v1.explicitly_denied);
        assert_eq!(
            v1.authorization_level,
            ToolAuthorizationLevel::ExplicitlyDenied
        );

        let v2 = mgr.evaluate_model_suggestion_boundary(
            "n_agent",
            Some("sp_dev"),
            "cli.command_exec",
            &json!({ "command": "git push origin main" }),
            None,
            &full_access,
            1_500,
        );
        assert!(!v2.allowed_to_auto_approve);
        assert!(v2.explicitly_denied);

        let v3 = mgr.evaluate_model_suggestion_boundary(
            "n_agent",
            Some("sp_prod"),
            "fs.read",
            &json!({}),
            None,
            &full_access,
            1_500,
        );
        assert!(!v3.allowed_to_auto_approve);
        assert!(v3.outside_authorized_scope);

        let v4 = mgr.evaluate_model_suggestion_boundary(
            "n_agent",
            Some("sp_dev"),
            "fs.read",
            &json!({}),
            None,
            &full_access,
            2_000,
        );
        assert!(!v4.allowed_to_auto_approve);
        assert!(v4.grant_expired);
        Ok(())
    }

    #[test]
    fn audit_sanitization_redacts_keys_and_inline_credentials() -> Result<(), ErrCode> {
        let mgr = SecurityBoundaryManager::new();
        let (entry, _) = mgr.record_audit(
            "n_agent",
            AuditActorRoleCode::Node,
            "tool:prod.deploy",
            "tool_exec",
            SecurityDecisionCode::Deny,
            SecurityExecResultCode::BlockedNotExecuted,
            Some(ErrCode::PermissionDenied),
            json!({
                "command": "curl -H 'Bearer khn_supersecret' https://example.com",
                "api_key": "sk-topsecret",
                "nested": { "password": "pw123", "safe_field": "ok" },
                "note": "Authorization Bearer sk-live-secret999 token=khn_abc123"
            }),
            1_000,
        )?;
        let serialized = serde_json::to_string(&entry).map_err(|_| ErrCode::InternalError)?;
        assert!(!serialized.contains("sk-live-secret999"));
        assert!(!serialized.contains("khn_abc123"));
        assert!(!serialized.contains("khn_supersecret"));
        assert!(!serialized.contains("sk-topsecret"));
        assert!(!serialized.contains("pw123"));
        assert!(serialized.contains("safe_field"));
        assert!(serialized.contains("[REDACTED]"));
        Ok(())
    }
}
