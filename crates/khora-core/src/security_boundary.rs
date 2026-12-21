//! P0-3 Permission Boundaries, Explicit Deny, Grant Expiration, Model Suggestion Guard
//! & Sanitized Security Audit Ledger.
//!
//! Enforces strict non-bypassable authorization invariants:
//! 1. **Explicit Deny ALWAYS wins**: `denied_tools` and `denied_cmds` override `allowed_tools`,
//!    `SecurityTier::Allowlist`, `SecurityTier::FullAccess`, space allowlists, and ANY model
//!    (System One / JEV / LLM) recommendation.
//! 2. **Model suggestions NEVER expand authorization**: an AI triage/decision model can only
//!    operate within already-granted, non-expired authorization scope; it can never override an
//!    explicit deny, resurrect an expired grant, or grant access to an unauthorized tool/space.
//! 3. **Grant Expiration**: per-node `grant_expires_at` and space-scoped approval TTLs fail closed
//!    once `now_ts >= expires_at`.
//! 4. **Cross-Space Isolation**: optional `allowed_spaces` boundary restricts a node strictly to
//!    declared spaces in addition to `SpaceManager` membership checks.
//! 5. **Sanitized Audit Evidence**: every allow/deny/timeout/expiry/cross-space/model-guard event
//!    records identity, auth scope, decision, and execution result with recursive credential redaction.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use khora_proto::{ErrCode, NodeContract, SecurityPolicy, SecurityTier};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const SECURITY_BOUNDARY_EXT_NS: &str = "khora.security_boundary";
pub const SECURITY_AUDIT_EXT_NS: &str = "khora.security_audit";
pub const SECURITY_AUDIT_EXT_KEY: &str = "entries";
const MAX_SECURITY_AUDIT_ENTRIES: usize = 500;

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
    /// any tool outside the node's explicit authorized contract/allowlist or after grant expiration.
    #[serde(default = "default_true")]
    pub forbid_model_escalation: bool,
}

const fn default_true() -> bool {
    true
}

/// Verdict returned when evaluating whether a model suggestion is permitted to auto-allow an action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelBoundaryVerdict {
    pub allowed_to_auto_approve: bool,
    pub explicitly_denied: bool,
    pub grant_expired: bool,
    pub outside_authorized_scope: bool,
    pub reason: String,
}

/// Structured, sanitized audit entry capturing identity, auth scope, decision, and execution result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SecurityAuditEntry {
    pub audit_id: String,
    pub ts: i64,
    pub actor_id: String,
    pub actor_role: String,
    pub auth_scope: String,
    pub action: String,
    pub decision: String,
    pub execution_result: String,
    pub reason: String,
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

    /// Checks whether `node_id` is restricted from accessing `space_id` by `allowed_spaces`.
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
        if let Some(deny_reason) = check_explicit_deny(&boundary, tool_id, args) {
            return ModelBoundaryVerdict {
                allowed_to_auto_approve: false,
                explicitly_denied: true,
                grant_expired: false,
                outside_authorized_scope: false,
                reason: format!("explicit_deny_blocks_model_suggestion({deny_reason})"),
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
                allowed_to_auto_approve: false,
                explicitly_denied: false,
                grant_expired: false,
                outside_authorized_scope: true,
                reason: format!("cross_space_boundary_blocks_model_suggestion(space={sp})"),
            };
        }

        // 3. Expired authorization grant fails closed — model advice cannot revive an expired grant.
        if let Some(exp) = boundary.grant_expires_at
            && now_ts >= exp
        {
            return ModelBoundaryVerdict {
                allowed_to_auto_approve: false,
                explicitly_denied: false,
                grant_expired: true,
                outside_authorized_scope: true,
                reason: format!(
                    "expired_grant_blocks_model_suggestion(expired_at={exp}, now={now_ts})"
                ),
            };
        }

        // 4. Model suggestions cannot expand beyond the node's declared authorized scope.
        if boundary.forbid_model_escalation {
            let in_contract = contract.is_some_and(|c| {
                c.allowed_tools.iter().any(|t| t == tool_id)
                    || c.approval_required_tools.iter().any(|t| t == tool_id)
            });
            let in_policy_allowlist = match security_policy.tier {
                SecurityTier::FullAccess => true,
                SecurityTier::Allowlist => is_in_allowlist(tool_id, args, security_policy),
                SecurityTier::RequireApproval => false,
            };
            // A model can only suggest auto-allow for a tool that is ALREADY within the node's
            // authorized scope (either listed in its contract OR allowed by its active non-expired
            // SecurityPolicy). It can NEVER expand a non-authorized tool into Allowed!
            if !in_contract && !in_policy_allowlist {
                return ModelBoundaryVerdict {
                    allowed_to_auto_approve: false,
                    explicitly_denied: false,
                    grant_expired: false,
                    outside_authorized_scope: true,
                    reason: format!(
                        "model_cannot_expand_authorization(tool={tool_id}, tier={:?})",
                        security_policy.tier
                    ),
                };
            }
            // Furthermore, under RequireApproval, if the tool is not in allowed_tools (i.e. it requires
            // human approval), a model suggestion alone must NOT bypass human approval unless the node's
            // SecurityPolicy explicitly permits it (Allowlist/FullAccess).
            if security_policy.tier == SecurityTier::RequireApproval
                && !contract.is_some_and(|c| c.allowed_tools.iter().any(|t| t == tool_id))
            {
                return ModelBoundaryVerdict {
                    allowed_to_auto_approve: false,
                    explicitly_denied: false,
                    grant_expired: false,
                    outside_authorized_scope: true,
                    reason: format!(
                        "model_cannot_bypass_require_approval(tool={tool_id}, tier=RequireApproval)"
                    ),
                };
            }
        }

        ModelBoundaryVerdict {
            allowed_to_auto_approve: true,
            explicitly_denied: false,
            grant_expired: false,
            outside_authorized_scope: false,
            reason: "within_authorized_boundary".to_string(),
        }
    }

    /// Appends a sanitized [`SecurityAuditEntry`] and returns `(entry, snapshot_for_persistence)`.
    #[allow(clippy::too_many_arguments)]
    pub fn record_audit(
        &self,
        actor_id: &str,
        actor_role: &str,
        auth_scope: &str,
        action: &str,
        decision: &str,
        execution_result: &str,
        reason: &str,
        raw_context: Value,
        now_ts: i64,
    ) -> Result<(SecurityAuditEntry, Vec<SecurityAuditEntry>), ErrCode> {
        let mut state = self.write_state()?;
        state.audit_seq = state.audit_seq.saturating_add(1);
        let entry = SecurityAuditEntry {
            audit_id: format!("sec_{}_{}", now_ts, state.audit_seq),
            ts: now_ts,
            actor_id: redact_inline_secrets(actor_id),
            actor_role: actor_role.to_string(),
            auth_scope: redact_inline_secrets(auth_scope),
            action: action.to_string(),
            decision: decision.to_string(),
            execution_result: execution_result.to_string(),
            reason: redact_inline_secrets(reason),
            sanitized_context: sanitize_audit_value(&raw_context),
        };
        state.audit_entries.insert(0, entry.clone());
        state.audit_entries.truncate(MAX_SECURITY_AUDIT_ENTRIES);
        Ok((entry, state.audit_entries.clone()))
    }

    /// Lists sanitized security audit entries (newest first), optionally filtered by `actor_id` or `decision`.
    #[must_use]
    pub fn list_audit(
        &self,
        actor_id: Option<&str>,
        decision: Option<&str>,
        limit: usize,
    ) -> Vec<SecurityAuditEntry> {
        let Ok(state) = self.read_state() else {
            return Vec::new();
        };
        state
            .audit_entries
            .iter()
            .filter(|e| actor_id.is_none_or(|a| e.actor_id == a))
            .filter(|e| decision.is_none_or(|d| e.decision == d))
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

        // 1. Explicit tool deny overrides FullAccess & model suggestion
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

        // 2. Explicit command deny overrides FullAccess & model suggestion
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

        // 3. Cross-space blocked even before expiry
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

        // 4. Expired grant fails closed at now_ts >= 2_000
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
            "node",
            "tool:prod.deploy",
            "tool_exec",
            "deny",
            "blocked_not_executed",
            "Authorization Bearer sk-live-secret999 token=khn_abc123",
            json!({
                "command": "curl -H 'Bearer khn_supersecret' https://example.com",
                "api_key": "sk-topsecret",
                "nested": { "password": "pw123", "safe_field": "ok" }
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
