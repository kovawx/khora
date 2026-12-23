use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codes::{
    ApprovalDecision, FeatureFlags, GovPolicy, LifecycleState, MemScope, MemTier, NodeKind,
    OffboardMemPolicy, OpCode, PhaseCode, ReasonCode, SpaceMemberAction, SpaceType,
    StreamEventKind,
};
use crate::models::{
    AdapterPolicy, CorePayload, HistoryMessage, MemoryCard, MetricRule, RecalledCardSlice,
    RuntimeControl, SecurityPolicy, UsageStats,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub v: u16,
    pub op: OpCode,
    pub seq: u64,
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub ref_seq: Option<u64>,
    pub ts: i64,
    pub p: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolStub {
    pub id: String,
    pub hint_code: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegisterPayload {
    pub node_id: String,
    pub node_kind: NodeKind,
    pub cached_meta_version: u64,
    pub local_tools: Vec<String>,
    pub quota_ratio: f32,
    pub load_ratio: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_policy: Option<SecurityPolicy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WelcomePayload {
    pub node_id: String,
    pub lifecycle_state: LifecycleState,
    pub meta_version: u64,
    pub feature_flags: FeatureFlags,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_payload: Option<CorePayload>,
    pub tool_stubs: Vec<ToolStub>,
    pub heartbeat_interval_sec: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_policy: Option<SecurityPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_control: Option<RuntimeControl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetaSyncPayload {
    pub node_id: String,
    pub meta_version: u64,
    pub feature_flags: FeatureFlags,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_payload: Option<CorePayload>,
    #[serde(default)]
    pub tool_stubs: Vec<ToolStub>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_policy: Option<SecurityPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_control: Option<RuntimeControl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeartbeatPayload {
    pub node_id: String,
    pub lifecycle_state: LifecycleState,
    pub quota_ratio: f32,
    pub load_ratio: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateChangePayload {
    pub node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    pub prev_state: LifecycleState,
    pub next_state: LifecycleState,
    pub reason_code: ReasonCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientInputPayload {
    pub space_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_node_id: Option<String>,
    pub input_type: u8,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnInputRef {
    pub from_id: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnDispatchPayload {
    pub turn_id: String,
    pub event_id: String,
    pub space_id: String,
    pub gov_policy: GovPolicy,
    pub meta_version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_hint: Option<String>,
    pub ephemeral_hints: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relation_hints: Vec<String>,
    pub recalled_cards: Vec<RecalledCardSlice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_history: Vec<HistoryMessage>,
    pub input: TurnInputRef,
    pub turn_token_budget: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_policy: Option<SecurityPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_control: Option<RuntimeControl>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnChunkPayload {
    pub turn_id: String,
    pub phase_code: PhaseCode,
    pub delta: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<UsageStats>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnPhaseTrace {
    pub phase_code: PhaseCode,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnDonePayload {
    pub turn_id: String,
    pub status_code: u16,
    pub output: String,
    pub usage: UsageStats,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub phases: Vec<TurnPhaseTrace>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolMountReqPayload {
    pub turn_id: String,
    pub tool_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolMountResPayload {
    pub turn_id: String,
    pub tool_id: String,
    pub schema: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolExecReqPayload {
    pub turn_id: String,
    pub tool_id: String,
    pub args: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolExecResPayload {
    pub turn_id: String,
    pub tool_id: String,
    pub status_code: u16,
    pub result: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalDecisionPayload {
    pub approval_id: String,
    pub decision: ApprovalDecision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalDecisionBody {
    pub decision: ApprovalDecision,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalPendingPayload {
    pub approval_id: String,
    pub node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    pub turn_id: String,
    pub tool_id: String,
    pub args: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeMetaPatchPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_payload: Option<CorePayload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_flags: Option<FeatureFlags>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_required_tools: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_control: Option<RuntimeControl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_sleep_sec: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget_daily: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric_rules: Option<Vec<MetricRule>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceMemberPayload {
    pub space_id: String,
    pub space_type: SpaceType,
    pub node_id: String,
    pub action: SpaceMemberAction,
    pub member_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnStreamPayload {
    pub turn_id: String,
    pub space_id: String,
    pub node_id: String,
    pub event_kind: StreamEventKind,
    pub phase_code: PhaseCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_code: Option<u16>,
    pub delta: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<UsageStats>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricDeltaPayload {
    pub node_id: String,
    pub metric_id: String,
    pub prev_value: f32,
    pub next_value: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtDocDeltaPayload {
    pub namespace: String,
    pub key: String,
    pub version: u64,
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AckPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    pub status_code: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemSearchReqPayload {
    pub query: String,
    #[serde(default)]
    pub scopes: Vec<MemScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub include_cold: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemSearchResPayload {
    pub cards: Vec<MemoryCard>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemWriteReqPayload {
    pub mem_scope: MemScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    pub summary: String,
    #[serde(default)]
    pub entity_ids: Vec<String>,
    #[serde(default)]
    pub source_event_ids: Vec<String>,
    pub importance: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemWriteResPayload {
    pub card_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemTierUpdateReqPayload {
    pub card_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_tier: Option<MemTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub delete: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemCardPatchPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_tier: Option<MemTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OffboardReqPayload {
    pub offboard_mem_policy: OffboardMemPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_node_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OffboardResPayload {
    pub node_id: String,
    pub lifecycle_state: LifecycleState,
    pub reason_code: ReasonCode,
    pub offboard_mem_policy: OffboardMemPolicy,
    pub affected_cards: u32,
    pub removed_spaces: u32,
    pub status_code: u16,
}

/// Hub-to-node live control frame (`op=107`, `OpCode::NodeControl`) for hot policy sync,
/// on-demand memory sync, idle-safe self-upgrade, and real-time turn cancellation/recovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeControlPayload {
    pub node_id: String,
    pub command_id: String,
    /// `"upgrade"` | `"config_sync"` | `"sync_now"` | `"cancel_turn"` | `"recover_turn"`
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_commit: Option<String>,
    #[serde(default)]
    pub allow_source_build: bool,
    #[serde(default)]
    pub force: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter_policy: Option<AdapterPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_progress_seq: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventLogRecord {
    pub event_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    pub actor_id: String,
    pub op: OpCode,
    pub payload: Value,
    pub ts: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codes::{ErrCode, MemScope, MemTier, PROTOCOL_VERSION};
    use crate::models::ErrorBody;

    #[test]
    fn numeric_enums_serialize_strictly_as_integers() -> Result<(), serde_json::Error> {
        let state_json = serde_json::to_string(&LifecycleState::Busy)?;
        assert_eq!(state_json, "3");

        let reason_json = serde_json::to_string(&ReasonCode::QuotaExhausted)?;
        assert_eq!(reason_json, "201");

        let scope_json = serde_json::to_string(&MemScope::SpaceShared)?;
        assert_eq!(scope_json, "1");

        let tier_json = serde_json::to_string(&MemTier::ColdArchive)?;
        assert_eq!(tier_json, "2");

        let err_json = serde_json::to_string(&ErrorBody {
            err_code: ErrCode::PermissionDenied,
        })?;
        assert_eq!(err_json, r#"{"err_code":2001}"#);
        Ok(())
    }

    #[test]
    fn feature_flags_serialize_as_u64_bitmask() -> Result<(), serde_json::Error> {
        let flags = FeatureFlags::METRIC_INJECTION
            | FeatureFlags::AUTO_SLEEP
            | FeatureFlags::SLEEP_CONSOLIDATION;
        let json = serde_json::to_string(&flags)?;
        assert_eq!(json, "25");

        let parsed: FeatureFlags = serde_json::from_str(&json)?;
        assert_eq!(parsed, flags);
        Ok(())
    }

    #[test]
    fn envelope_round_trip_preserves_compact_wire_schema() -> Result<(), serde_json::Error> {
        let state_payload = StateChangePayload {
            node_id: "n_c_codex".to_string(),
            space_id: Some("sp_07".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Busy,
            reason_code: ReasonCode::EventWake,
            turn_id: Some("t_9001".to_string()),
        };

        let env = Envelope {
            v: PROTOCOL_VERSION,
            op: OpCode::NodeStateChange,
            seq: 15,
            ref_seq: None,
            ts: 1_796_198_500,
            p: serde_json::to_value(&state_payload)?,
        };

        let wire = serde_json::to_string(&env)?;
        assert!(wire.contains(r#""op":104"#));
        assert!(wire.contains(r#""prev_state":2"#));
        assert!(wire.contains(r#""next_state":3"#));
        assert!(wire.contains(r#""reason_code":102"#));

        let decoded: Envelope = serde_json::from_str(&wire)?;
        assert_eq!(decoded, env);
        Ok(())
    }

    #[test]
    fn broadcast_and_spec_payloads_use_pure_numeric_codes() -> Result<(), serde_json::Error> {
        let member = SpaceMemberPayload {
            space_id: "sp_01".to_string(),
            space_type: SpaceType::DynamicGroup,
            node_id: "n_01".to_string(),
            action: SpaceMemberAction::Joined,
            member_count: 2,
        };
        let member_wire = serde_json::to_string(&member)?;
        assert!(member_wire.contains(r#""space_type":1"#));
        assert!(member_wire.contains(r#""action":1"#));

        let stream = TurnStreamPayload {
            turn_id: "t_01".to_string(),
            space_id: "sp_01".to_string(),
            node_id: "n_01".to_string(),
            event_kind: StreamEventKind::Done,
            phase_code: PhaseCode::OutputDelta,
            status_code: Some(0),
            delta: "ok".to_string(),
            usage: Some(UsageStats::default()),
        };
        let stream_wire = serde_json::to_string(&stream)?;
        assert!(stream_wire.contains(r#""event_kind":1"#));
        assert!(stream_wire.contains(r#""phase_code":0"#));

        let spec = crate::models::ProtocolSpec::current();
        let spec_val = serde_json::to_value(&spec)?;
        assert_eq!(spec_val["v"], serde_json::json!(PROTOCOL_VERSION));
        assert_eq!(spec_val["mcp_path"], serde_json::json!("/v1/mcp"));
        assert_eq!(spec_val["feature_flags_mask"], serde_json::json!(255));

        assert_eq!(LifecycleState::try_from(3), Ok(LifecycleState::Busy));
        assert_eq!(LifecycleState::try_from(99), Err(ErrCode::InvalidPayload));
        assert_eq!(
            ReasonCode::try_from(301),
            Ok(ReasonCode::GracefulDisconnect)
        );
        assert_eq!(ReasonCode::try_from(999), Err(ErrCode::InvalidPayload));

        let sync = MetaSyncPayload {
            node_id: "n_c".to_string(),
            meta_version: 5,
            feature_flags: FeatureFlags::AUTO_SLEEP,
            core_payload: Some(CorePayload {
                essence: "core_v5".to_string(),
                samples: vec![],
            }),
            tool_stubs: vec![ToolStub {
                id: "fs.read".to_string(),
                hint_code: 1,
            }],
            security_policy: None,
            runtime_control: None,
            capability_note: None,
        };
        let sync_wire = serde_json::to_string(&sync)?;
        assert!(sync_wire.contains(r#""feature_flags":8"#));
        let sync_decoded: MetaSyncPayload = serde_json::from_str(&sync_wire)?;
        assert_eq!(sync_decoded, sync);
        assert!(
            spec_val["op_codes"]
                .as_array()
                .is_some_and(|arr| arr.iter().all(|v| v.is_u64()))
        );
        assert!(
            spec_val["err_codes"]
                .as_array()
                .is_some_and(|arr| arr.iter().all(|v| v.is_u64()))
        );
        Ok(())
    }

    #[test]
    fn memory_offboard_and_event_log_payloads_serialize_strictly_as_integers()
    -> Result<(), serde_json::Error> {
        let search_default: MemSearchReqPayload =
            serde_json::from_str(r#"{"query":"db_pool","scopes":[0,1,2]}"#)?;
        assert!(!search_default.include_cold);
        assert_eq!(
            search_default.scopes,
            vec![
                MemScope::Private,
                MemScope::SpaceShared,
                MemScope::GlobalShared
            ]
        );
        let search_wire = serde_json::to_string(&search_default)?;
        assert!(search_wire.contains(r#""scopes":[0,1,2]"#));
        assert!(search_wire.contains(r#""include_cold":false"#));

        let card = MemoryCard {
            card_id: "mc_01".to_string(),
            mem_scope: MemScope::SpaceShared,
            owner_id: "sp_07".to_string(),
            mem_tier: MemTier::Warm,
            pinned: false,
            summary: "pool_config".to_string(),
            entity_ids: vec!["ent_db".to_string()],
            source_event_ids: vec!["e_1".to_string()],
            importance: 0.8,
            heat_score: 0.6,
            recall_count: 2,
            created_at: 100,
            last_recalled_at: 200,
        };
        let search_res = MemSearchResPayload { cards: vec![card] };
        let search_res_wire = serde_json::to_string(&search_res)?;
        assert!(search_res_wire.contains(r#""mem_scope":1"#));
        assert!(search_res_wire.contains(r#""mem_tier":1"#));

        let write_req = MemWriteReqPayload {
            mem_scope: MemScope::Private,
            space_id: None,
            summary: "note".to_string(),
            entity_ids: vec!["ent_a".to_string()],
            source_event_ids: vec!["e_2".to_string()],
            importance: 0.9,
        };
        let write_req_wire = serde_json::to_string(&write_req)?;
        assert!(write_req_wire.contains(r#""mem_scope":0"#));

        let write_res = MemWriteResPayload {
            card_id: "mc_02".to_string(),
        };
        let write_res_decoded: MemWriteResPayload =
            serde_json::from_str(&serde_json::to_string(&write_res)?)?;
        assert_eq!(write_res_decoded, write_res);

        let tier_req = MemTierUpdateReqPayload {
            card_id: "mc_01".to_string(),
            mem_tier: Some(MemTier::ColdArchive),
            pinned: Some(true),
            delete: false,
        };
        let tier_wire = serde_json::to_string(&tier_req)?;
        assert!(tier_wire.contains(r#""mem_tier":2"#));

        let offboard_req = OffboardReqPayload {
            offboard_mem_policy: OffboardMemPolicy::DistillHandover,
            target_node_id: Some("node_b".to_string()),
        };
        let offboard_wire = serde_json::to_string(&offboard_req)?;
        assert!(offboard_wire.contains(r#""offboard_mem_policy":1"#));

        let offboard_res = OffboardResPayload {
            node_id: "node_a".to_string(),
            lifecycle_state: LifecycleState::Offboarded,
            reason_code: ReasonCode::OffboardCommand,
            offboard_mem_policy: OffboardMemPolicy::PurgePrivate,
            affected_cards: 3,
            removed_spaces: 1,
            status_code: 0,
        };
        let offboard_res_wire = serde_json::to_string(&offboard_res)?;
        assert!(offboard_res_wire.contains(r#""lifecycle_state":6"#));
        assert!(offboard_res_wire.contains(r#""reason_code":501"#));
        assert!(offboard_res_wire.contains(r#""offboard_mem_policy":2"#));

        let ev = EventLogRecord {
            event_id: "e_10".to_string(),
            space_id: Some("sp_07".to_string()),
            actor_id: "client_b".to_string(),
            op: OpCode::ClientInput,
            payload: serde_json::json!({"input_type": 0}),
            ts: 1_796_200_123,
        };
        let ev_wire = serde_json::to_string(&ev)?;
        assert!(ev_wire.contains(r#""op":201"#));
        let ev_decoded: EventLogRecord = serde_json::from_str(&ev_wire)?;
        assert_eq!(ev_decoded, ev);

        Ok(())
    }

    #[test]
    fn tool_approval_and_meta_patch_payloads_serialize_strictly_as_integers()
    -> Result<(), serde_json::Error> {
        let mount_req = ToolMountReqPayload {
            turn_id: "t_10".to_string(),
            tool_id: "fs.read".to_string(),
        };
        let mount_req_env = Envelope {
            v: PROTOCOL_VERSION,
            op: OpCode::ToolMountReq,
            seq: 1,
            ref_seq: None,
            ts: 1_796_210_000,
            p: serde_json::to_value(&mount_req)?,
        };
        let mount_req_wire = serde_json::to_string(&mount_req_env)?;
        assert!(mount_req_wire.contains(r#""op":205"#));
        let mount_req_decoded: ToolMountReqPayload = serde_json::from_value(mount_req_env.p)?;
        assert_eq!(mount_req_decoded, mount_req);

        let mount_res = ToolMountResPayload {
            turn_id: "t_10".to_string(),
            tool_id: "fs.read".to_string(),
            schema: serde_json::json!({
                "type": "object",
                "properties": { "path": { "type": "string" } }
            }),
        };
        let mount_res_env = Envelope {
            v: PROTOCOL_VERSION,
            op: OpCode::ToolMountRes,
            seq: 2,
            ref_seq: Some(1),
            ts: 1_796_210_001,
            p: serde_json::to_value(&mount_res)?,
        };
        let mount_res_wire = serde_json::to_string(&mount_res_env)?;
        assert!(mount_res_wire.contains(r#""op":206"#));
        let mount_res_decoded: ToolMountResPayload = serde_json::from_value(mount_res_env.p)?;
        assert_eq!(mount_res_decoded, mount_res);

        let exec_req = ToolExecReqPayload {
            turn_id: "t_10".to_string(),
            tool_id: "net.send".to_string(),
            args: serde_json::json!({ "dst": "10.0.0.1" }),
        };
        let exec_req_env = Envelope {
            v: PROTOCOL_VERSION,
            op: OpCode::ToolExecReq,
            seq: 3,
            ref_seq: None,
            ts: 1_796_210_002,
            p: serde_json::to_value(&exec_req)?,
        };
        assert!(serde_json::to_string(&exec_req_env)?.contains(r#""op":207"#));
        let exec_req_decoded: ToolExecReqPayload = serde_json::from_value(exec_req_env.p)?;
        assert_eq!(exec_req_decoded, exec_req);

        let exec_res = ToolExecResPayload {
            turn_id: "t_10".to_string(),
            tool_id: "net.send".to_string(),
            status_code: 0,
            result: serde_json::json!({ "ok": true }),
        };
        let exec_res_env = Envelope {
            v: PROTOCOL_VERSION,
            op: OpCode::ToolExecRes,
            seq: 4,
            ref_seq: Some(3),
            ts: 1_796_210_003,
            p: serde_json::to_value(&exec_res)?,
        };
        let exec_res_wire = serde_json::to_string(&exec_res_env)?;
        assert!(exec_res_wire.contains(r#""op":208"#));
        assert!(exec_res_wire.contains(r#""status_code":0"#));
        let exec_res_decoded: ToolExecResPayload = serde_json::from_value(exec_res_env.p)?;
        assert_eq!(exec_res_decoded, exec_res);

        let pending = ApprovalPendingPayload {
            approval_id: "apr_1".to_string(),
            node_id: "node_c".to_string(),
            space_id: Some("sp_07".to_string()),
            turn_id: "t_10".to_string(),
            tool_id: "net.send".to_string(),
            args: serde_json::json!({ "dst": "10.0.0.1" }),
        };
        let pending_env = Envelope {
            v: PROTOCOL_VERSION,
            op: OpCode::ApprovalPendingBroadcast,
            seq: 5,
            ref_seq: None,
            ts: 1_796_210_004,
            p: serde_json::to_value(&pending)?,
        };
        assert!(serde_json::to_string(&pending_env)?.contains(r#""op":404"#));
        let pending_decoded: ApprovalPendingPayload = serde_json::from_value(pending_env.p)?;
        assert_eq!(pending_decoded, pending);

        let decision = ApprovalDecisionPayload {
            approval_id: "apr_1".to_string(),
            decision: ApprovalDecision::AllowSpace,
        };
        let decision_wire = serde_json::to_string(&decision)?;
        assert!(decision_wire.contains(r#""decision":2"#));
        assert_eq!(
            ApprovalDecision::try_from(2),
            Ok(ApprovalDecision::AllowSpace)
        );
        assert_eq!(ApprovalDecision::try_from(9), Err(ErrCode::InvalidPayload));

        let body = ApprovalDecisionBody {
            decision: ApprovalDecision::AllowOnce,
        };
        assert_eq!(serde_json::to_string(&body)?, r#"{"decision":1}"#);

        let patch = NodeMetaPatchPayload {
            core_payload: Some(CorePayload {
                essence: "v9".to_string(),
                samples: vec!["s1".to_string()],
            }),
            feature_flags: Some(FeatureFlags::METRIC_INJECTION | FeatureFlags::AUTO_SLEEP),
            allowed_tools: Some(vec!["fs.read".to_string()]),
            approval_required_tools: Some(vec!["net.send".to_string()]),
            runtime_control: None,
            idle_sleep_sec: Some(600),
            token_budget_daily: Some(250_000),
            metric_rules: Some(vec![MetricRule {
                metric_id: "energy".to_string(),
                op: crate::codes::MetricOp::Lt,
                threshold: 0.3,
                ephemeral_hint: "low_energy_hint".to_string(),
            }]),
            capability_note: None,
        };
        let patch_wire = serde_json::to_string(&patch)?;
        assert!(patch_wire.contains(r#""feature_flags":9"#));
        assert!(patch_wire.contains(r#""idle_sleep_sec":600"#));
        assert!(patch_wire.contains(r#""token_budget_daily":250000"#));
        assert!(patch_wire.contains(r#""op":0"#));
        let patch_decoded: NodeMetaPatchPayload = serde_json::from_str(&patch_wire)?;
        assert_eq!(patch_decoded, patch);

        // Backwards compatibility: legacy JSON omitting the 3 new optional fields deserializes cleanly.
        let legacy_patch: NodeMetaPatchPayload = serde_json::from_str(r#"{"feature_flags":8}"#)?;
        assert_eq!(legacy_patch.feature_flags, Some(FeatureFlags::AUTO_SLEEP));
        assert_eq!(legacy_patch.idle_sleep_sec, None);
        assert_eq!(legacy_patch.token_budget_daily, None);
        assert_eq!(legacy_patch.metric_rules, None);
        assert_eq!(
            serde_json::to_string(&legacy_patch)?,
            r#"{"feature_flags":8}"#
        );

        assert_eq!(SpaceType::try_from(1), Ok(SpaceType::DynamicGroup));
        assert_eq!(GovPolicy::try_from(2), Ok(GovPolicy::Autonomous));
        assert_eq!(
            OffboardMemPolicy::try_from(0),
            Ok(OffboardMemPolicy::ColdSeal)
        );
        Ok(())
    }

    #[test]
    fn cognitive_and_metric_delta_payloads_serialize_strictly_and_omit_empty_relation_hints()
    -> Result<(), serde_json::Error> {
        use crate::codes::ProposalStatus;
        use crate::models::{
            EvolutionDecisionBody, EvolutionProposal, MetricUpdateBody, RelationImpression,
            RelationUpsertBody,
        };

        assert_eq!(serde_json::to_string(&ProposalStatus::Pending)?, "0");
        assert_eq!(serde_json::to_string(&ProposalStatus::Accepted)?, "1");
        assert_eq!(serde_json::to_string(&ProposalStatus::Rejected)?, "2");
        assert_eq!(ProposalStatus::try_from(0), Ok(ProposalStatus::Pending));
        assert_eq!(ProposalStatus::try_from(1), Ok(ProposalStatus::Accepted));
        assert_eq!(ProposalStatus::try_from(2), Ok(ProposalStatus::Rejected));
        assert_eq!(ProposalStatus::try_from(3), Err(ErrCode::InvalidPayload));

        let rel = RelationImpression {
            source_node_id: "n_a".to_string(),
            target_node_id: "n_b".to_string(),
            affinity: 0.75,
            note: "peer_fast".to_string(),
            updated_at: 1_796_220_000,
        };
        let rel_decoded: RelationImpression = serde_json::from_str(&serde_json::to_string(&rel)?)?;
        assert_eq!(rel_decoded, rel);

        let rel_body = RelationUpsertBody {
            affinity: -0.25,
            note: "strict_reviewer".to_string(),
        };
        let rel_body_decoded: RelationUpsertBody =
            serde_json::from_str(&serde_json::to_string(&rel_body)?)?;
        assert_eq!(rel_body_decoded, rel_body);

        let proposal = EvolutionProposal {
            proposal_id: "ep_1".to_string(),
            node_id: "n_a".to_string(),
            proposed_essence: "essence_v2".to_string(),
            previous_essence: Some("essence_v1".to_string()),
            source_card_ids: vec!["mc_1".to_string(), "mc_2".to_string()],
            status_code: ProposalStatus::Pending,
            created_at: 1_796_220_100,
        };
        let prop_wire = serde_json::to_string(&proposal)?;
        assert!(prop_wire.contains(r#""status_code":0"#));
        assert!(prop_wire.contains(r#""previous_essence":"essence_v1""#));
        let prop_decoded: EvolutionProposal = serde_json::from_str(&prop_wire)?;
        assert_eq!(prop_decoded, proposal);

        let propose_default: crate::ProposeEvolutionBody = serde_json::from_str("{}")?;
        assert!(!propose_default.auto_apply);
        let propose_auto: crate::ProposeEvolutionBody =
            serde_json::from_str(r#"{"auto_apply":true}"#)?;
        assert!(propose_auto.auto_apply);

        let reflect_req = crate::ReflectRelationBody {
            target_node_id: "n_b".to_string(),
            space_id: Some("sp_1".to_string()),
            context_excerpt: Some("reviewed pr".to_string()),
        };
        let reflect_decoded: crate::ReflectRelationBody =
            serde_json::from_str(&serde_json::to_string(&reflect_req)?)?;
        assert_eq!(reflect_decoded, reflect_req);

        let reflect_res = crate::ReflectRelationResponse {
            relation: rel.clone(),
            dispatched: true,
        };
        let reflect_res_decoded: crate::ReflectRelationResponse =
            serde_json::from_str(&serde_json::to_string(&reflect_res)?)?;
        assert_eq!(reflect_res_decoded, reflect_res);

        let decision = EvolutionDecisionBody { decision: 1 };
        assert_eq!(serde_json::to_string(&decision)?, r#"{"decision":1}"#);

        let metric_upd = MetricUpdateBody { value: 0.2 };
        let metric_upd_decoded: MetricUpdateBody =
            serde_json::from_str(&serde_json::to_string(&metric_upd)?)?;
        assert_eq!(metric_upd_decoded, metric_upd);

        let delta = MetricDeltaPayload {
            node_id: "n_a".to_string(),
            metric_id: "m_01".to_string(),
            prev_value: 0.8,
            next_value: 0.2,
        };
        let delta_env = Envelope {
            v: PROTOCOL_VERSION,
            op: OpCode::MetricDeltaBroadcast,
            seq: 9,
            ref_seq: None,
            ts: 1_796_220_200,
            p: serde_json::to_value(&delta)?,
        };
        let delta_wire = serde_json::to_string(&delta_env)?;
        assert!(delta_wire.contains(r#""op":405"#));
        let delta_decoded: MetricDeltaPayload = serde_json::from_value(delta_env.p)?;
        assert_eq!(delta_decoded, delta);

        // TurnDispatchPayload omits relation_hints and recent_history when empty for 0 overhead.
        let empty_dispatch = TurnDispatchPayload {
            turn_id: "t_1".to_string(),
            event_id: "e_1".to_string(),
            space_id: "sp_1".to_string(),
            gov_policy: GovPolicy::SteppedTurn,
            meta_version: 1,
            stage_hint: None,
            ephemeral_hints: vec![],
            relation_hints: vec![],
            recalled_cards: vec![],
            recent_history: vec![],
            input: TurnInputRef {
                from_id: "c_1".to_string(),
                content: "hi".to_string(),
            },
            turn_token_budget: 512,
            security_policy: None,
            runtime_control: None,
        };
        let empty_wire = serde_json::to_string(&empty_dispatch)?;
        assert!(!empty_wire.contains("relation_hints"));
        assert!(!empty_wire.contains("recent_history"));
        let empty_decoded: TurnDispatchPayload = serde_json::from_str(&empty_wire)?;
        assert!(empty_decoded.relation_hints.is_empty());
        assert!(empty_decoded.recent_history.is_empty());

        // TurnDispatchPayload includes relation_hints when populated.
        let mut with_hints = empty_dispatch;
        with_hints.relation_hints = vec!["n_b:0.75:peer_fast".to_string()];
        let hints_wire = serde_json::to_string(&with_hints)?;
        assert!(hints_wire.contains(r#""relation_hints":["n_b:0.75:peer_fast"]"#));
        let hints_decoded: TurnDispatchPayload = serde_json::from_str(&hints_wire)?;
        assert_eq!(hints_decoded.relation_hints, with_hints.relation_hints);

        Ok(())
    }

    #[test]
    fn history_flow_and_org_types_serialize_strictly_as_integers() -> Result<(), serde_json::Error>
    {
        use crate::codes::{HistoryRole, OrgRelCode};
        use crate::models::{FlowEdge, OrgEdge};

        assert_eq!(serde_json::to_string(&HistoryRole::User)?, "0");
        assert_eq!(serde_json::to_string(&HistoryRole::Assistant)?, "1");
        assert_eq!(serde_json::to_string(&HistoryRole::Tool)?, "2");
        assert_eq!(HistoryRole::try_from(0), Ok(HistoryRole::User));
        assert_eq!(HistoryRole::try_from(1), Ok(HistoryRole::Assistant));
        assert_eq!(HistoryRole::try_from(2), Ok(HistoryRole::Tool));
        assert_eq!(HistoryRole::try_from(3), Err(ErrCode::InvalidPayload));

        assert_eq!(serde_json::to_string(&OrgRelCode::ReportsTo)?, "0");
        assert_eq!(serde_json::to_string(&OrgRelCode::DelegatesTo)?, "1");
        assert_eq!(serde_json::to_string(&OrgRelCode::PeersWith)?, "2");
        assert_eq!(serde_json::to_string(&OrgRelCode::CanSummon)?, "3");
        assert_eq!(OrgRelCode::try_from(0), Ok(OrgRelCode::ReportsTo));
        assert_eq!(OrgRelCode::try_from(1), Ok(OrgRelCode::DelegatesTo));
        assert_eq!(OrgRelCode::try_from(2), Ok(OrgRelCode::PeersWith));
        assert_eq!(OrgRelCode::try_from(3), Ok(OrgRelCode::CanSummon));
        assert_eq!(OrgRelCode::try_from(4), Err(ErrCode::InvalidPayload));

        let msg = HistoryMessage {
            role: HistoryRole::Assistant,
            from_id: "n_worker_1".to_string(),
            content: "reply_1".to_string(),
        };
        let msg_wire = serde_json::to_string(&msg)?;
        assert!(msg_wire.contains(r#""role":1"#));
        let msg_decoded: HistoryMessage = serde_json::from_str(&msg_wire)?;
        assert_eq!(msg_decoded, msg);

        let dispatch = TurnDispatchPayload {
            turn_id: "t_hist".to_string(),
            event_id: "e_hist".to_string(),
            space_id: "sp_1".to_string(),
            gov_policy: GovPolicy::SteppedTurn,
            meta_version: 1,
            stage_hint: None,
            ephemeral_hints: vec![],
            relation_hints: vec![],
            recalled_cards: vec![],
            recent_history: vec![
                HistoryMessage {
                    role: HistoryRole::User,
                    from_id: "client_b".to_string(),
                    content: "q1".to_string(),
                },
                msg.clone(),
            ],
            input: TurnInputRef {
                from_id: "client_b".to_string(),
                content: "q2".to_string(),
            },
            turn_token_budget: 1024,
            security_policy: None,
            runtime_control: None,
        };
        let disp_wire = serde_json::to_string(&dispatch)?;
        assert!(disp_wire.contains(r#""recent_history":[{"role":0"#));
        let disp_decoded: TurnDispatchPayload = serde_json::from_str(&disp_wire)?;
        assert_eq!(disp_decoded.recent_history, dispatch.recent_history);

        let flow = FlowEdge {
            flow_id: "fl_1".to_string(),
            space_id: "sp_1".to_string(),
            from_node_id: "n_1".to_string(),
            to_node_id: "n_2".to_string(),
            trigger_status_code: 0,
            enabled: true,
        };
        let flow_decoded: FlowEdge = serde_json::from_str(&serde_json::to_string(&flow)?)?;
        assert_eq!(flow_decoded, flow);

        let org = OrgEdge {
            from_node_id: "n_lead".to_string(),
            to_node_id: "n_worker".to_string(),
            rel_code: OrgRelCode::DelegatesTo,
        };
        let org_wire = serde_json::to_string(&org)?;
        assert!(org_wire.contains(r#""rel_code":1"#));
        let org_decoded: OrgEdge = serde_json::from_str(&org_wire)?;
        assert_eq!(org_decoded, org);

        Ok(())
    }

    #[test]
    fn ext_doc_codes_and_payloads_serialize_strictly_as_integers() -> Result<(), serde_json::Error>
    {
        use crate::models::{ExtDocUpsertBody, ExtDocument, ProtocolSpec};

        assert_eq!(serde_json::to_string(&ErrCode::ExtDocNotFound)?, "4003");
        let err_wire = serde_json::to_string(&ErrorBody {
            err_code: ErrCode::ExtDocNotFound,
        })?;
        assert_eq!(err_wire, r#"{"err_code":4003}"#);

        assert_eq!(serde_json::to_string(&OpCode::ExtDocBroadcast)?, "406");
        assert_eq!(OpCode::try_from(406), Ok(OpCode::ExtDocBroadcast));

        let doc = ExtDocument {
            namespace: "ext_ns".to_string(),
            key: "doc_1".to_string(),
            version: 2,
            data: serde_json::json!({ "grid": [1, 2, 3], "nested": { "flag": true } }),
            updated_at: 1_796_250_000,
        };
        let doc_decoded: ExtDocument = serde_json::from_str(&serde_json::to_string(&doc)?)?;
        assert_eq!(doc_decoded, doc);

        let upsert = ExtDocUpsertBody {
            data: serde_json::json!({ "k": "v" }),
        };
        let upsert_decoded: ExtDocUpsertBody =
            serde_json::from_str(&serde_json::to_string(&upsert)?)?;
        assert_eq!(upsert_decoded, upsert);

        let delta = ExtDocDeltaPayload {
            namespace: "ext_ns".to_string(),
            key: "doc_1".to_string(),
            version: 2,
            deleted: false,
        };
        let env = Envelope {
            v: PROTOCOL_VERSION,
            op: OpCode::ExtDocBroadcast,
            seq: 42,
            ref_seq: None,
            ts: 1_796_250_001,
            p: serde_json::to_value(&delta)?,
        };
        let env_wire = serde_json::to_string(&env)?;
        assert!(env_wire.contains(r#""op":406"#));
        let delta_decoded: ExtDocDeltaPayload = serde_json::from_value(env.p)?;
        assert_eq!(delta_decoded, delta);

        let spec = ProtocolSpec::current();
        assert!(spec.op_codes.contains(&OpCode::ExtDocBroadcast));
        assert!(spec.err_codes.contains(&ErrCode::ExtDocNotFound));
        Ok(())
    }
}
