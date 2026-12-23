//! Thread-safe in-memory space manager: `space_type (0/1/2)`, member join/leave,
//! and turn/token budget circuit-breaker validation.

use std::collections::HashMap;
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use khora_proto::{
    ErrCode, LifecycleState, Space, SpaceMemberAction, SpaceMemberPayload, SpaceType, UsageStats,
};

use crate::check_dispatch_guard;

/// Cumulative runtime execution counters for a space.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpaceUsage {
    pub turns_executed: u32,
    pub spent_tokens: u64,
}

/// Snapshot returned after passing space membership and circuit-breaker checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceDispatchContext {
    pub space: Space,
    pub usage: SpaceUsage,
    pub remaining_token_budget: u64,
}

#[derive(Debug, Clone)]
struct SpaceEntry {
    space: Space,
    usage: SpaceUsage,
}

/// Thread-safe in-memory manager for spaces (`0` Exclusive, `1` DynamicGroup, `2` GlobalPublic).
#[derive(Debug, Default)]
pub struct SpaceManager {
    spaces: RwLock<HashMap<String, SpaceEntry>>,
}

impl SpaceManager {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn read_spaces(&self) -> Result<RwLockReadGuard<'_, HashMap<String, SpaceEntry>>, ErrCode> {
        self.spaces.read().map_err(|_| ErrCode::InternalError)
    }

    fn write_spaces(&self) -> Result<RwLockWriteGuard<'_, HashMap<String, SpaceEntry>>, ErrCode> {
        self.spaces.write().map_err(|_| ErrCode::InternalError)
    }

    /// Creates or replaces a space definition while enforcing `space_type` cardinality invariants.
    pub fn create_space(&self, mut space: Space) -> Result<Space, ErrCode> {
        if space.space_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }

        let mut deduped = Vec::with_capacity(space.member_ids.len());
        for member in space.member_ids {
            if !deduped.contains(&member) {
                deduped.push(member);
            }
        }
        if space.space_type == SpaceType::Exclusive && deduped.len() > 1 {
            return Err(ErrCode::InvalidPayload);
        }
        space.member_ids = deduped;

        let mut map = self.write_spaces()?;
        map.insert(
            space.space_id.clone(),
            SpaceEntry {
                space: space.clone(),
                usage: SpaceUsage::default(),
            },
        );
        Ok(space)
    }

    /// Adds a node to a space, returning an `op=402` payload if membership changed.
    pub fn join_space(
        &self,
        space_id: &str,
        node_id: &str,
    ) -> Result<Option<SpaceMemberPayload>, ErrCode> {
        let mut map = self.write_spaces()?;
        let entry = map
            .get_mut(space_id)
            .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;

        if entry.space.member_ids.iter().any(|m| m == node_id) {
            return Ok(None);
        }

        if entry.space.space_type == SpaceType::Exclusive && !entry.space.member_ids.is_empty() {
            return Err(ErrCode::PermissionDenied);
        }

        entry.space.member_ids.push(node_id.to_string());
        let member_count = u32::try_from(entry.space.member_ids.len()).unwrap_or(u32::MAX);

        Ok(Some(SpaceMemberPayload {
            space_id: entry.space.space_id.clone(),
            space_type: entry.space.space_type,
            node_id: node_id.to_string(),
            action: SpaceMemberAction::Joined,
            member_count,
        }))
    }

    /// Removes a node from a space, returning an `op=402` payload if membership changed.
    pub fn leave_space(
        &self,
        space_id: &str,
        node_id: &str,
    ) -> Result<Option<SpaceMemberPayload>, ErrCode> {
        let mut map = self.write_spaces()?;
        let entry = map
            .get_mut(space_id)
            .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;

        let Some(pos) = entry.space.member_ids.iter().position(|m| m == node_id) else {
            return Ok(None);
        };
        entry.space.member_ids.remove(pos);
        let member_count = u32::try_from(entry.space.member_ids.len()).unwrap_or(u32::MAX);

        Ok(Some(SpaceMemberPayload {
            space_id: entry.space.space_id.clone(),
            space_type: entry.space.space_type,
            node_id: node_id.to_string(),
            action: SpaceMemberAction::Left,
            member_count,
        }))
    }

    /// Returns whether `node_id` is a member of `space_id` (or the space is `GlobalPublic`).
    pub fn is_member_or_public(&self, space_id: &str, node_id: &str) -> Result<bool, ErrCode> {
        let map = self.read_spaces()?;
        let entry = map.get(space_id).ok_or(ErrCode::SpaceNotFoundOrNotMember)?;
        Ok(entry.space.space_type == SpaceType::GlobalPublic
            || entry.space.member_ids.iter().any(|m| m == node_id))
    }

    /// Removes `node_id` from all spaces it belongs to, returning `op=402` payloads in deterministic order.
    pub fn remove_node_from_all_spaces(
        &self,
        node_id: &str,
    ) -> Result<Vec<SpaceMemberPayload>, ErrCode> {
        let mut map = self.write_spaces()?;
        let mut removed = Vec::new();
        for entry in map.values_mut() {
            if let Some(pos) = entry.space.member_ids.iter().position(|m| m == node_id) {
                entry.space.member_ids.remove(pos);
                let member_count = u32::try_from(entry.space.member_ids.len()).unwrap_or(u32::MAX);
                removed.push(SpaceMemberPayload {
                    space_id: entry.space.space_id.clone(),
                    space_type: entry.space.space_type,
                    node_id: node_id.to_string(),
                    action: SpaceMemberAction::Left,
                    member_count,
                });
            }
        }
        removed.sort_by(|a, b| a.space_id.cmp(&b.space_id));
        Ok(removed)
    }

    /// Returns a snapshot of a space by ID.
    pub fn get_space(&self, space_id: &str) -> Result<Option<Space>, ErrCode> {
        let map = self.read_spaces()?;
        Ok(map.get(space_id).map(|entry| entry.space.clone()))
    }

    /// Returns all spaces sorted deterministically by `space_id`.
    pub fn list_spaces(&self) -> Result<Vec<Space>, ErrCode> {
        let map = self.read_spaces()?;
        let mut spaces: Vec<Space> = map.values().map(|entry| entry.space.clone()).collect();
        spaces.sort_by(|a, b| a.space_id.cmp(&b.space_id));
        Ok(spaces)
    }

    /// Returns current turn/token usage for a space.
    pub fn get_usage(&self, space_id: &str) -> Result<SpaceUsage, ErrCode> {
        let map = self.read_spaces()?;
        let entry = map.get(space_id).ok_or(ErrCode::SpaceNotFoundOrNotMember)?;
        Ok(entry.usage)
    }

    /// Validates space membership (enforced for `Exclusive` & `DynamicGroup`; open for `GlobalPublic`)
    /// and executes the turn-count and token-budget circuit-breaker guard.
    pub fn validate_dispatch(
        &self,
        space_id: &str,
        node_id: &str,
        node_state: LifecycleState,
    ) -> Result<SpaceDispatchContext, ErrCode> {
        let map = self.read_spaces()?;
        let entry = map.get(space_id).ok_or(ErrCode::SpaceNotFoundOrNotMember)?;

        if entry.space.space_type != SpaceType::GlobalPublic
            && !entry.space.member_ids.iter().any(|m| m == node_id)
        {
            return Err(ErrCode::SpaceNotFoundOrNotMember);
        }

        check_dispatch_guard(
            node_state,
            entry.usage.turns_executed,
            entry.space.max_turns,
            entry.usage.spent_tokens,
            entry.space.token_budget_cap,
        )?;

        let remaining_token_budget = if entry.space.token_budget_cap > 0 {
            entry
                .space
                .token_budget_cap
                .saturating_sub(entry.usage.spent_tokens)
        } else {
            0
        };

        Ok(SpaceDispatchContext {
            space: entry.space.clone(),
            usage: entry.usage,
            remaining_token_budget,
        })
    }

    /// Records completed turn usage against the space circuit-breaker counters.
    pub fn record_turn_usage(
        &self,
        space_id: &str,
        usage: &UsageStats,
    ) -> Result<SpaceUsage, ErrCode> {
        let mut map = self.write_spaces()?;
        let entry = map
            .get_mut(space_id)
            .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;

        entry.usage.turns_executed = entry.usage.turns_executed.saturating_add(1);
        let uncached_in = if usage.cached_in_tokens > usage.in_tokens {
            usage.in_tokens
        } else {
            usage.in_tokens.saturating_sub(usage.cached_in_tokens)
        };
        let turn_tokens = uncached_in
            .saturating_add(usage.cached_in_tokens)
            .saturating_add(usage.out_tokens);
        entry.usage.spent_tokens = entry.usage.spent_tokens.saturating_add(turn_tokens);
        Ok(entry.usage)
    }
}

#[cfg(test)]
mod tests {
    use khora_proto::GovPolicy;

    use super::*;

    fn make_space(space_id: &str, space_type: SpaceType, max_turns: u32, cap: u64) -> Space {
        Space {
            space_id: space_id.to_string(),
            space_type,
            gov_policy: GovPolicy::SteppedTurn,
            member_ids: Vec::new(),
            shared_mem_scope_id: format!("mem_{space_id}"),
            stage_hint: None,
            max_turns,
            token_budget_cap: cap,
            on_close_archive_mode: 0,
        }
    }

    #[test]
    fn exclusive_space_allows_only_single_member() -> Result<(), ErrCode> {
        let mgr = SpaceManager::new();
        mgr.create_space(make_space("sp_ex", SpaceType::Exclusive, 10, 1000))?;

        let joined = mgr.join_space("sp_ex", "n_1")?;
        assert!(joined.is_some());
        assert_eq!(mgr.join_space("sp_ex", "n_1")?, None);
        assert_eq!(
            mgr.join_space("sp_ex", "n_2"),
            Err(ErrCode::PermissionDenied)
        );

        let left = mgr.leave_space("sp_ex", "n_1")?;
        assert!(left.is_some());
        assert!(mgr.join_space("sp_ex", "n_2")?.is_some());
        Ok(())
    }

    #[test]
    fn dynamic_group_and_global_public_membership_and_budget_caps() -> Result<(), ErrCode> {
        let mgr = SpaceManager::new();
        mgr.create_space(make_space("sp_grp", SpaceType::DynamicGroup, 2, 500))?;
        mgr.create_space(make_space("sp_pub", SpaceType::GlobalPublic, 5, 1000))?;

        assert_eq!(
            mgr.validate_dispatch("sp_grp", "n_1", LifecycleState::Idle),
            Err(ErrCode::SpaceNotFoundOrNotMember)
        );
        mgr.join_space("sp_grp", "n_1")?;
        mgr.join_space("sp_grp", "n_2")?;
        assert!(
            mgr.validate_dispatch("sp_grp", "n_1", LifecycleState::Idle)
                .is_ok()
        );
        assert!(
            mgr.validate_dispatch("sp_pub", "n_unlisted", LifecycleState::Idle)
                .is_ok()
        );

        mgr.record_turn_usage(
            "sp_grp",
            &UsageStats {
                in_tokens: 200,
                cached_in_tokens: 0,
                out_tokens: 100,
                latency_ms: 50,
            },
        )?;
        assert_eq!(
            mgr.validate_dispatch("sp_grp", "n_1", LifecycleState::Idle)?
                .remaining_token_budget,
            200
        );

        mgr.record_turn_usage(
            "sp_grp",
            &UsageStats {
                in_tokens: 50,
                cached_in_tokens: 0,
                out_tokens: 50,
                latency_ms: 40,
            },
        )?;
        assert_eq!(
            mgr.validate_dispatch("sp_grp", "n_1", LifecycleState::Idle),
            Err(ErrCode::MaxTurnsExceeded)
        );

        mgr.create_space(make_space("sp_tok", SpaceType::DynamicGroup, 10, 100))?;
        mgr.join_space("sp_tok", "n_1")?;
        mgr.record_turn_usage(
            "sp_tok",
            &UsageStats {
                in_tokens: 60,
                cached_in_tokens: 0,
                out_tokens: 40,
                latency_ms: 20,
            },
        )?;
        assert_eq!(
            mgr.validate_dispatch("sp_tok", "n_1", LifecycleState::Idle),
            Err(ErrCode::TokenBudgetExceeded)
        );

        let listed = mgr.list_spaces()?;
        let ids: Vec<&str> = listed.iter().map(|s| s.space_id.as_str()).collect();
        assert_eq!(ids, vec!["sp_grp", "sp_pub", "sp_tok"]);
        Ok(())
    }
}
