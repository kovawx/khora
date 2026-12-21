//! Thread-safe multi-agent flow router (`FlowEdge`) and organization graph (`OrgEdge`).

use std::collections::HashMap;
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use khora_proto::{ErrCode, FlowEdge, OrgEdge};

#[derive(Debug, Default)]
struct FlowRouterState {
    flows: HashMap<String, FlowEdge>,
    org_edges: Vec<OrgEdge>,
}

/// Thread-safe router managing directed `FlowEdge` auto-handoff rules and `OrgEdge` links.
#[derive(Debug, Default)]
pub struct FlowRouter {
    inner: RwLock<FlowRouterState>,
}

impl FlowRouter {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn read_state(&self) -> Result<RwLockReadGuard<'_, FlowRouterState>, ErrCode> {
        self.inner.read().map_err(|_| ErrCode::InternalError)
    }

    fn write_state(&self) -> Result<RwLockWriteGuard<'_, FlowRouterState>, ErrCode> {
        self.inner.write().map_err(|_| ErrCode::InternalError)
    }

    /// Registers or replaces a directed auto-handoff `FlowEdge` keyed by `flow_id`.
    pub fn register_flow(&self, edge: FlowEdge) -> Result<FlowEdge, ErrCode> {
        if edge.flow_id.trim().is_empty()
            || edge.space_id.trim().is_empty()
            || edge.from_node_id.trim().is_empty()
            || edge.to_node_id.trim().is_empty()
        {
            return Err(ErrCode::InvalidPayload);
        }
        let mut state = self.write_state()?;
        state.flows.insert(edge.flow_id.clone(), edge.clone());
        Ok(edge)
    }

    /// Fetches a single `FlowEdge` by `flow_id`.
    pub fn get_flow(&self, flow_id: &str) -> Result<Option<FlowEdge>, ErrCode> {
        let state = self.read_state()?;
        Ok(state.flows.get(flow_id).cloned())
    }

    /// Lists registered `FlowEdge`s in deterministic `flow_id` order, optionally filtered by `space_id`.
    pub fn list_flows(&self, space_id: Option<&str>) -> Result<Vec<FlowEdge>, ErrCode> {
        let state = self.read_state()?;
        let mut list: Vec<FlowEdge> = state
            .flows
            .values()
            .filter(|edge| space_id.is_none_or(|sid| edge.space_id == sid))
            .cloned()
            .collect();
        list.sort_by(|a, b| a.flow_id.cmp(&b.flow_id));
        Ok(list)
    }

    /// Deletes a registered `FlowEdge` by `flow_id`, returning `true` if it existed.
    pub fn delete_flow(&self, flow_id: &str) -> Result<bool, ErrCode> {
        let mut state = self.write_state()?;
        Ok(state.flows.remove(flow_id).is_some())
    }

    /// Returns enabled `FlowEdge`s matching `(space_id, from_node_id, trigger_status_code)`
    /// in deterministic `flow_id` order.
    pub fn matching_flows(
        &self,
        space_id: &str,
        from_node_id: &str,
        status_code: u16,
    ) -> Result<Vec<FlowEdge>, ErrCode> {
        let state = self.read_state()?;
        let mut matches: Vec<FlowEdge> = state
            .flows
            .values()
            .filter(|edge| {
                edge.enabled
                    && edge.space_id == space_id
                    && edge.from_node_id == from_node_id
                    && edge.trigger_status_code == status_code
            })
            .cloned()
            .collect();
        matches.sort_by(|a, b| a.flow_id.cmp(&b.flow_id));
        Ok(matches)
    }

    /// Registers an organizational relation edge (`OrgEdge`), deduplicating identical edges.
    pub fn register_org_edge(&self, edge: OrgEdge) -> Result<OrgEdge, ErrCode> {
        if edge.from_node_id.trim().is_empty() || edge.to_node_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let mut state = self.write_state()?;
        if !state.org_edges.contains(&edge) {
            state.org_edges.push(edge.clone());
        }
        Ok(edge)
    }

    /// Lists registered `OrgEdge`s, optionally filtered by `from_node_id`.
    pub fn list_org_edges(&self, from_node_id: Option<&str>) -> Result<Vec<OrgEdge>, ErrCode> {
        let state = self.read_state()?;
        let mut list: Vec<OrgEdge> = state
            .org_edges
            .iter()
            .filter(|edge| from_node_id.is_none_or(|id| edge.from_node_id == id))
            .cloned()
            .collect();
        list.sort_by(|a, b| {
            a.from_node_id
                .cmp(&b.from_node_id)
                .then_with(|| a.to_node_id.cmp(&b.to_node_id))
                .then_with(|| (a.rel_code as u8).cmp(&(b.rel_code as u8)))
        });
        Ok(list)
    }

    /// Removes all matching `OrgEdge`s.
    pub fn delete_org_edge(&self, edge: &OrgEdge) -> Result<bool, ErrCode> {
        let mut state = self.write_state()?;
        let before = state.org_edges.len();
        state.org_edges.retain(|existing| existing != edge);
        Ok(state.org_edges.len() < before)
    }
}

#[cfg(test)]
mod tests {
    use khora_proto::OrgRelCode;

    use super::*;

    #[test]
    fn flow_router_registers_matches_filters_and_deletes_edges() -> Result<(), ErrCode> {
        let router = FlowRouter::new();

        let e1 = FlowEdge {
            flow_id: "fl_1".to_string(),
            space_id: "sp_1".to_string(),
            from_node_id: "n_worker".to_string(),
            to_node_id: "n_reviewer".to_string(),
            trigger_status_code: 0,
            enabled: true,
        };
        let e2 = FlowEdge {
            flow_id: "fl_2".to_string(),
            space_id: "sp_1".to_string(),
            from_node_id: "n_worker".to_string(),
            to_node_id: "n_audit".to_string(),
            trigger_status_code: 0,
            enabled: false,
        };
        let e3 = FlowEdge {
            flow_id: "fl_3".to_string(),
            space_id: "sp_2".to_string(),
            from_node_id: "n_worker".to_string(),
            to_node_id: "n_other".to_string(),
            trigger_status_code: 5000,
            enabled: true,
        };

        router.register_flow(e1.clone())?;
        router.register_flow(e2)?;
        router.register_flow(e3)?;

        assert_eq!(router.list_flows(None)?.len(), 3);
        assert_eq!(router.list_flows(Some("sp_1"))?.len(), 2);

        let matched = router.matching_flows("sp_1", "n_worker", 0)?;
        assert_eq!(matched, vec![e1]);
        assert!(router.matching_flows("sp_1", "n_worker", 5000)?.is_empty());

        assert!(router.delete_flow("fl_1")?);
        assert!(!router.delete_flow("fl_1")?);
        assert!(router.matching_flows("sp_1", "n_worker", 0)?.is_empty());

        let org = OrgEdge {
            from_node_id: "n_lead".to_string(),
            to_node_id: "n_worker".to_string(),
            rel_code: OrgRelCode::DelegatesTo,
        };
        router.register_org_edge(org.clone())?;
        router.register_org_edge(org.clone())?;
        assert_eq!(router.list_org_edges(Some("n_lead"))?, vec![org.clone()]);
        assert!(router.delete_org_edge(&org)?);
        assert!(router.list_org_edges(None)?.is_empty());
        Ok(())
    }
}
