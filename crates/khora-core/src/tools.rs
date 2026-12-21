//! JIT tool schema catalog (`op=205/206`) and hard approval gate (`op=207/208/209/404`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use khora_proto::{ApprovalDecision, ErrCode, LifecycleState};
use serde_json::Value;

/// Thread-safe registry mapping `tool_id` to its full JSON schema (mounted JIT via `op=205/206`).
#[derive(Debug, Default)]
pub struct ToolCatalog {
    schemas: RwLock<HashMap<String, Value>>,
}

impl ToolCatalog {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn read_schemas(&self) -> Result<RwLockReadGuard<'_, HashMap<String, Value>>, ErrCode> {
        self.schemas.read().map_err(|_| ErrCode::InternalError)
    }

    fn write_schemas(&self) -> Result<RwLockWriteGuard<'_, HashMap<String, Value>>, ErrCode> {
        self.schemas.write().map_err(|_| ErrCode::InternalError)
    }

    /// Registers or replaces the full JSON schema for a `tool_id`.
    pub fn register_tool(&self, tool_id: impl Into<String>, schema: Value) -> Result<(), ErrCode> {
        let tool_id = tool_id.into();
        if tool_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let mut map = self.write_schemas()?;
        map.insert(tool_id, schema);
        Ok(())
    }

    /// Removes a tool definition from the catalog.
    pub fn unregister_tool(&self, tool_id: &str) -> Result<bool, ErrCode> {
        let mut map = self.write_schemas()?;
        Ok(map.remove(tool_id).is_some())
    }

    /// Looks up the full JSON schema for `tool_id`.
    pub fn get_schema(&self, tool_id: &str) -> Result<Option<Value>, ErrCode> {
        let map = self.read_schemas()?;
        Ok(map.get(tool_id).cloned())
    }

    /// Lists registered tool IDs in deterministic sorted order.
    pub fn list_tool_ids(&self) -> Result<Vec<String>, ErrCode> {
        let map = self.read_schemas()?;
        let mut ids: Vec<String> = map.keys().cloned().collect();
        ids.sort();
        Ok(ids)
    }
}

/// Pending human approval record waiting on `op=209` or `POST /v1/approvals/{approval_id}`.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingApproval {
    pub approval_id: String,
    pub node_id: String,
    pub space_id: Option<String>,
    pub turn_id: String,
    pub tool_id: String,
    pub args: Value,
    pub prev_state: LifecycleState,
    pub created_at: i64,
}

#[derive(Debug, Default)]
struct ApprovalGateState {
    pending: HashMap<String, PendingApproval>,
    /// `(node_id, space_id, tool_id)` -> optional Unix expiry timestamp (`None` = non-expiring).
    space_allowlist: HashMap<(String, String, String), Option<i64>>,
}

/// Thread-safe hard approval gate tracking pending approvals and space-scoped allowlists.
#[derive(Debug)]
pub struct ApprovalGate {
    state: RwLock<ApprovalGateState>,
    seq: AtomicU64,
}

impl Default for ApprovalGate {
    fn default() -> Self {
        Self::new()
    }
}

impl ApprovalGate {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: RwLock::new(ApprovalGateState::default()),
            seq: AtomicU64::new(1),
        }
    }

    fn read_state(&self) -> Result<RwLockReadGuard<'_, ApprovalGateState>, ErrCode> {
        self.state.read().map_err(|_| ErrCode::InternalError)
    }

    fn write_state(&self) -> Result<RwLockWriteGuard<'_, ApprovalGateState>, ErrCode> {
        self.state.write().map_err(|_| ErrCode::InternalError)
    }

    /// Returns true if `(node_id, space_id, tool_id)` was previously approved via `AllowSpace(2)`
    /// and is not expired at the current wall-clock time.
    pub fn is_space_approved(
        &self,
        node_id: &str,
        space_id: Option<&str>,
        tool_id: &str,
    ) -> Result<bool, ErrCode> {
        let now_ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        self.is_space_approved_at(node_id, space_id, tool_id, now_ts)
    }

    /// Returns true if `(node_id, space_id, tool_id)` has an active (non-expired) space grant at `now_ts`.
    pub fn is_space_approved_at(
        &self,
        node_id: &str,
        space_id: Option<&str>,
        tool_id: &str,
        now_ts: i64,
    ) -> Result<bool, ErrCode> {
        let Some(sp) = space_id else {
            return Ok(false);
        };
        let state = self.read_state()?;
        let key = (node_id.to_string(), sp.to_string(), tool_id.to_string());
        Ok(match state.space_allowlist.get(&key) {
            Some(None) => true,
            Some(Some(exp)) => now_ts < *exp,
            None => false,
        })
    }

    /// Returns true if a space grant existed for `(node_id, space_id, tool_id)` but has expired at `now_ts`.
    pub fn is_space_grant_expired_at(
        &self,
        node_id: &str,
        space_id: Option<&str>,
        tool_id: &str,
        now_ts: i64,
    ) -> Result<bool, ErrCode> {
        let Some(sp) = space_id else {
            return Ok(false);
        };
        let state = self.read_state()?;
        let key = (node_id.to_string(), sp.to_string(), tool_id.to_string());
        Ok(matches!(state.space_allowlist.get(&key), Some(Some(exp)) if now_ts >= *exp))
    }

    /// Explicitly grants a space-scoped tool approval with an optional expiration timestamp.
    pub fn grant_space_with_expiry(
        &self,
        node_id: &str,
        space_id: &str,
        tool_id: &str,
        expires_at: Option<i64>,
    ) -> Result<(), ErrCode> {
        let mut state = self.write_state()?;
        state.space_allowlist.insert(
            (
                node_id.to_string(),
                space_id.to_string(),
                tool_id.to_string(),
            ),
            expires_at,
        );
        Ok(())
    }

    /// Registers a new pending approval and returns the created record with unique `approval_id`.
    pub fn register_pending(
        &self,
        node_id: String,
        space_id: Option<String>,
        turn_id: String,
        tool_id: String,
        args: Value,
        now_ts: i64,
    ) -> Result<PendingApproval, ErrCode> {
        self.register_pending_with_prev_state(
            node_id,
            space_id,
            turn_id,
            tool_id,
            args,
            LifecycleState::Busy,
            now_ts,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_pending_with_prev_state(
        &self,
        node_id: String,
        space_id: Option<String>,
        turn_id: String,
        tool_id: String,
        args: Value,
        prev_state: LifecycleState,
        now_ts: i64,
    ) -> Result<PendingApproval, ErrCode> {
        let approval_id = format!("apr_{}", self.seq.fetch_add(1, Ordering::Relaxed));
        let record = PendingApproval {
            approval_id: approval_id.clone(),
            node_id,
            space_id,
            turn_id,
            tool_id,
            args,
            prev_state,
            created_at: now_ts,
        };
        let mut state = self.write_state()?;
        state.pending.insert(approval_id, record.clone());
        Ok(record)
    }

    /// Resolves and removes a pending approval, updating space-scoped allowlist on `AllowSpace(2)`.
    pub fn resolve(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<PendingApproval, ErrCode> {
        let mut state = self.write_state()?;
        let pending = state
            .pending
            .remove(approval_id)
            .ok_or(ErrCode::InvalidPayload)?;
        if decision == ApprovalDecision::AllowSpace
            && let Some(ref space_id) = pending.space_id
        {
            state.space_allowlist.insert(
                (
                    pending.node_id.clone(),
                    space_id.clone(),
                    pending.tool_id.clone(),
                ),
                None,
            );
        }
        Ok(pending)
    }

    /// Looks up an active pending approval by ID.
    pub fn get_pending(&self, approval_id: &str) -> Result<Option<PendingApproval>, ErrCode> {
        let state = self.read_state()?;
        Ok(state.pending.get(approval_id).cloned())
    }

    /// Lists all active pending approvals in deterministic `approval_id` order.
    pub fn list_pending(&self) -> Result<Vec<PendingApproval>, ErrCode> {
        let state = self.read_state()?;
        let mut items: Vec<PendingApproval> = state.pending.values().cloned().collect();
        items.sort_by(|a, b| a.approval_id.cmp(&b.approval_id));
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_catalog_registers_and_fetches_schemas() -> Result<(), ErrCode> {
        let catalog = ToolCatalog::new();
        assert_eq!(catalog.get_schema("fs.read")?, None);

        let schema = serde_json::json!({
            "type": "object",
            "properties": { "path": { "type": "string" } }
        });
        catalog.register_tool("fs.read", schema.clone())?;
        assert_eq!(catalog.get_schema("fs.read")?, Some(schema));
        assert_eq!(catalog.list_tool_ids()?, vec!["fs.read".to_string()]);
        assert!(catalog.unregister_tool("fs.read")?);
        assert_eq!(catalog.get_schema("fs.read")?, None);
        Ok(())
    }

    #[test]
    fn approval_gate_tracks_pending_and_space_scoped_allowlist() -> Result<(), ErrCode> {
        let gate = ApprovalGate::new();
        assert!(!gate.is_space_approved("node_c", Some("sp_07"), "net.send")?);

        let p1 = gate.register_pending(
            "node_c".to_string(),
            Some("sp_07".to_string()),
            "t_1".to_string(),
            "net.send".to_string(),
            serde_json::json!({"dst": "10.0.0.1"}),
            100,
        )?;
        assert_eq!(gate.list_pending()?.len(), 1);

        // AllowOnce does NOT add to space allowlist
        let r1 = gate.resolve(&p1.approval_id, ApprovalDecision::AllowOnce)?;
        assert_eq!(r1.turn_id, "t_1");
        assert!(!gate.is_space_approved("node_c", Some("sp_07"), "net.send")?);
        assert_eq!(
            gate.resolve(&p1.approval_id, ApprovalDecision::Reject),
            Err(ErrCode::InvalidPayload)
        );

        let p2 = gate.register_pending(
            "node_c".to_string(),
            Some("sp_07".to_string()),
            "t_2".to_string(),
            "net.send".to_string(),
            serde_json::json!({"dst": "10.0.0.2"}),
            101,
        )?;
        gate.resolve(&p2.approval_id, ApprovalDecision::AllowSpace)?;
        assert!(gate.is_space_approved("node_c", Some("sp_07"), "net.send")?);
        assert!(!gate.is_space_approved("node_c", Some("sp_other"), "net.send")?);
        assert!(!gate.is_space_approved("node_other", Some("sp_07"), "net.send")?);
        Ok(())
    }
}
