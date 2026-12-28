//! Wire-contract integration tests for `khora-proto`.
//!
//! These tests pin the pure-numeric protocol surface (ADR-002): enum discriminants,
//! serde rejection of unmapped values, model defaults, feature-flag bit truncation,
//! and pricing-window arithmetic. They exercise only the public API and must never
//! require production-code changes.

use std::collections::HashSet;

use khora_proto::{
    CorePayload, ErrCode, FeatureFlags, GoalRecord, GoalStatus, LifecycleState, NodePricing,
    OpCode, PROTOCOL_VERSION, PricingWindow, ProtocolSpec, ReasonCode, ReasoningEffort,
    RuntimeControl, SubtaskRecord, SubtaskStatus, UsageStats,
};

/// Asserts that a protocol list has no duplicate wire codes.
fn assert_unique_wire_codes<T: Copy>(label: &str, values: &[T], to_wire: impl Fn(T) -> u16) {
    let mut seen = HashSet::new();
    for value in values {
        assert!(
            seen.insert(to_wire(*value)),
            "{label} contains a duplicate wire code"
        );
    }
}

#[test]
fn status_code_wire_values_are_frozen() -> Result<(), serde_json::Error> {
    assert_eq!(PROTOCOL_VERSION, 1);

    // Goal board lifecycle stays in 0..=3 and is never reordered.
    assert_eq!(GoalStatus::Active as u8, 0);
    assert_eq!(GoalStatus::Blocked as u8, 1);
    assert_eq!(GoalStatus::Completed as u8, 2);
    assert_eq!(GoalStatus::Failed as u8, 3);
    assert_eq!(serde_json::to_string(&GoalStatus::Active)?, "0");
    assert_eq!(serde_json::to_string(&GoalStatus::Failed)?, "3");

    // Subtask lifecycle: 0..=5 with InReview (3) and Done (4) fixed for the verifier flow.
    assert_eq!(SubtaskStatus::Pending as u8, 0);
    assert_eq!(SubtaskStatus::Ready as u8, 1);
    assert_eq!(SubtaskStatus::Running as u8, 2);
    assert_eq!(SubtaskStatus::InReview as u8, 3);
    assert_eq!(SubtaskStatus::Done as u8, 4);
    assert_eq!(SubtaskStatus::Failed as u8, 5);
    assert_eq!(serde_json::to_string(&SubtaskStatus::InReview)?, "3");
    assert_eq!(serde_json::to_string(&SubtaskStatus::Done)?, "4");

    // Node lifecycle is a closed 0..=6 ladder; Offboarded remains the final rung.
    assert_eq!(LifecycleState::Unregistered as u8, 0);
    assert_eq!(LifecycleState::Idle as u8, 2);
    assert_eq!(LifecycleState::Sleeping as u8, 5);
    assert_eq!(LifecycleState::Offboarded as u8, 6);
    assert_eq!(serde_json::to_string(&LifecycleState::Offboarded)?, "6");

    // Reason codes use sparse, semantically grouped u16 values (never renumbered).
    assert_eq!(ReasonCode::IdleTimeout as u16, 101);
    assert_eq!(ReasonCode::EventWake as u16, 102);
    assert_eq!(ReasonCode::ApprovalRequired as u16, 401);
    assert_eq!(ReasonCode::OffboardCommand as u16, 501);
    assert_eq!(serde_json::to_string(&ReasonCode::HeartbeatTimeout)?, "302");

    // OpCode ranges are contractual: 1xx node, 2xx turn/tool, 3xx memory,
    // 4xx broadcast, plus the Ack/Error sentinels.
    assert_eq!(OpCode::NodeRegister as u16, 101);
    assert_eq!(OpCode::ApprovalDecision as u16, 209);
    assert_eq!(OpCode::MemTierUpdateReq as u16, 305);
    assert_eq!(OpCode::WorldStimulus as u16, 407);
    assert_eq!(OpCode::Ack as u16, 900);
    assert_eq!(OpCode::Error as u16, 999);
    assert_eq!(serde_json::to_string(&OpCode::WorldStimulus)?, "407");

    // Error codes keep their 1xxx..5xxx family layout.
    assert_eq!(ErrCode::AuthInvalid as u16, 1001);
    assert_eq!(ErrCode::ProtoVersionMismatch as u16, 1002);
    assert_eq!(ErrCode::InvalidPayload as u16, 1003);
    assert_eq!(ErrCode::PermissionDenied as u16, 2001);
    assert_eq!(ErrCode::NodeNotFound as u16, 3001);
    assert_eq!(ErrCode::InternalError as u16, 5000);
    assert_eq!(serde_json::to_string(&ErrCode::InvalidPayload)?, "1003");
    assert_eq!(ErrCode::InvalidPayload.to_string(), "1003");

    Ok(())
}

#[test]
fn unmapped_or_mistyped_discriminants_are_rejected() -> Result<(), serde_json::Error> {
    // Unmapped numeric discriminants must fail, not silently coerce.
    assert!(serde_json::from_str::<LifecycleState>("7").is_err());
    assert!(serde_json::from_str::<LifecycleState>("-1").is_err());
    assert!(serde_json::from_str::<SubtaskStatus>("8").is_err());
    assert_eq!(serde_json::from_str::<SubtaskStatus>("6")?, SubtaskStatus::Waiting);
    assert_eq!(
        serde_json::from_str::<SubtaskStatus>("7")?,
        SubtaskStatus::NeedsDecision
    );
    assert!(serde_json::from_str::<GoalStatus>("4").is_err());
    assert!(serde_json::from_str::<OpCode>("100").is_err());
    assert_eq!(OpCode::try_from(100), Err(ErrCode::InvalidPayload));

    // The largest valid sentinel still round-trips.
    assert_eq!(serde_json::from_str::<OpCode>("999")?, OpCode::Error);
    assert_eq!(OpCode::try_from(999), Ok(OpCode::Error));

    // Wrong JSON types are rejected: a numeric enum never accepts strings or floats.
    assert!(serde_json::from_str::<OpCode>("\"999\"").is_err());
    assert!(serde_json::from_str::<OpCode>("999.0").is_err());
    assert!(serde_json::from_str::<SubtaskStatus>("true").is_err());

    // serde and TryFrom must agree across the whole u16 opcode scan window, and
    // both must agree with the published ProtocolSpec table.
    let spec = ProtocolSpec::current();
    let known: HashSet<u16> = spec.op_codes.iter().map(|op| *op as u16).collect();
    for raw in 0u16..=1000 {
        let via_serde = serde_json::from_str::<OpCode>(&raw.to_string()).is_ok();
        let via_try_from = OpCode::try_from(raw).is_ok();
        assert_eq!(
            via_serde, via_try_from,
            "OpCode {raw}: serde and TryFrom disagree"
        );
        assert_eq!(
            via_serde,
            known.contains(&raw),
            "OpCode {raw}: decode parity with ProtocolSpec broken"
        );
    }

    Ok(())
}

#[test]
fn protocol_spec_publishes_every_wire_variant_once() -> Result<(), serde_json::Error> {
    let spec = ProtocolSpec::current();
    assert_eq!(spec.v, PROTOCOL_VERSION);
    assert_eq!(spec.mcp_path, "/v1/mcp");

    // Exact list sizes are part of the handshake contract: changing a variant count
    // without updating ProtocolSpec::current() must fail here.
    assert_eq!(spec.lifecycle_states.len(), 7);
    assert_eq!(spec.reason_codes.len(), 10);
    assert_eq!(spec.space_types.len(), 3);
    assert_eq!(spec.gov_policies.len(), 3);
    assert_eq!(spec.mem_scopes.len(), 3);
    assert_eq!(spec.mem_tiers.len(), 3);
    assert_eq!(spec.offboard_mem_policies.len(), 3);
    assert_eq!(spec.node_kinds.len(), 3);
    assert_eq!(spec.token_roles.len(), 3);
    assert_eq!(spec.phase_codes.len(), 4);
    assert_eq!(spec.approval_decisions.len(), 3);
    assert_eq!(spec.security_tiers.len(), 3);
    assert_eq!(spec.approval_timeout_actions.len(), 2);
    assert_eq!(spec.sync_modes.len(), 3);
    assert_eq!(spec.sync_resolutions.len(), 4);
    assert_eq!(spec.goal_statuses.len(), 4);
    assert_eq!(spec.subtask_statuses.len(), 7);
    assert_eq!(spec.reasoning_efforts.len(), 6);
    assert_eq!(spec.metric_ops.len(), 4);
    assert_eq!(spec.space_member_actions.len(), 2);
    assert_eq!(spec.stream_event_kinds.len(), 2);
    assert_eq!(spec.op_codes.len(), 30);
    assert_eq!(spec.err_codes.len(), 15);

    // No duplicates in any numeric table.
    assert_unique_wire_codes("lifecycle_states", &spec.lifecycle_states, |v| {
        v as u8 as u16
    });
    assert_unique_wire_codes("reason_codes", &spec.reason_codes, |v| v as u16);
    assert_unique_wire_codes("space_types", &spec.space_types, |v| v as u8 as u16);
    assert_unique_wire_codes("gov_policies", &spec.gov_policies, |v| v as u8 as u16);
    assert_unique_wire_codes("mem_scopes", &spec.mem_scopes, |v| v as u8 as u16);
    assert_unique_wire_codes("mem_tiers", &spec.mem_tiers, |v| v as u8 as u16);
    assert_unique_wire_codes("offboard_mem_policies", &spec.offboard_mem_policies, |v| {
        v as u8 as u16
    });
    assert_unique_wire_codes("node_kinds", &spec.node_kinds, |v| v as u8 as u16);
    assert_unique_wire_codes("token_roles", &spec.token_roles, |v| v as u8 as u16);
    assert_unique_wire_codes("phase_codes", &spec.phase_codes, |v| v as u8 as u16);
    assert_unique_wire_codes("approval_decisions", &spec.approval_decisions, |v| {
        v as u8 as u16
    });
    assert_unique_wire_codes("security_tiers", &spec.security_tiers, |v| v as u8 as u16);
    assert_unique_wire_codes(
        "approval_timeout_actions",
        &spec.approval_timeout_actions,
        |v| v as u8 as u16,
    );
    assert_unique_wire_codes("sync_modes", &spec.sync_modes, |v| v as u8 as u16);
    assert_unique_wire_codes("sync_resolutions", &spec.sync_resolutions, |v| {
        v as u8 as u16
    });
    assert_unique_wire_codes("goal_statuses", &spec.goal_statuses, |v| v as u8 as u16);
    assert_unique_wire_codes("subtask_statuses", &spec.subtask_statuses, |v| {
        v as u8 as u16
    });
    assert_unique_wire_codes("reasoning_efforts", &spec.reasoning_efforts, |v| {
        v as u8 as u16
    });
    assert_unique_wire_codes("metric_ops", &spec.metric_ops, |v| v as u8 as u16);
    assert_unique_wire_codes("space_member_actions", &spec.space_member_actions, |v| {
        v as u8 as u16
    });
    assert_unique_wire_codes("stream_event_kinds", &spec.stream_event_kinds, |v| {
        v as u8 as u16
    });
    assert_unique_wire_codes("op_codes", &spec.op_codes, |v| v as u16);
    assert_unique_wire_codes("err_codes", &spec.err_codes, |v| v as u16);

    // Every published value must decode back to itself.
    for lifecycle in &spec.lifecycle_states {
        assert_eq!(LifecycleState::try_from(*lifecycle as u8), Ok(*lifecycle));
    }
    for reason in &spec.reason_codes {
        assert_eq!(ReasonCode::try_from(*reason as u16), Ok(*reason));
    }
    for status in &spec.subtask_statuses {
        assert_eq!(SubtaskStatus::try_from(*status as u8), Ok(*status));
    }
    for op in &spec.op_codes {
        assert_eq!(OpCode::try_from(*op as u16), Ok(*op));
    }
    for err in &spec.err_codes {
        assert_eq!(serde_json::from_str::<ErrCode>(&err.to_string())?, *err);
    }

    // Crucial entries must be present for the verifier/World flows.
    assert!(spec.op_codes.contains(&OpCode::WorldStimulus));
    assert!(spec.op_codes.contains(&OpCode::Ack));
    assert!(spec.subtask_statuses.contains(&SubtaskStatus::InReview));
    assert!(spec.err_codes.contains(&ErrCode::InvalidPayload));
    assert_eq!(spec.feature_flags_mask, FeatureFlags::all());
    assert_eq!(spec.feature_flags_mask.bits(), 0xFF);

    Ok(())
}

#[test]
fn minimal_models_apply_contract_defaults() -> Result<(), serde_json::Error> {
    // Goal records default to Active and the documented 2 retries.
    let goal: GoalRecord = serde_json::from_str(
        r#"{
            "goal_id": "goal_1",
            "space_id": "sp_1",
            "created_by": "n_1",
            "objective": "ship it",
            "created_at": 10,
            "updated_at": 20
        }"#,
    )?;
    assert_eq!(goal.status, GoalStatus::Active);
    assert_eq!(goal.max_retries, 2);
    assert_eq!(goal.acceptance_criteria, None);
    assert_eq!(goal.distilled_card_id, None);

    // Subtasks default to Pending/0 retries, with no owner, verifier, or deps.
    let subtask: SubtaskRecord = serde_json::from_str(
        r#"{
            "subtask_id": "st_1",
            "goal_id": "goal_1",
            "space_id": "sp_1",
            "content": "write tests",
            "created_at": 10,
            "updated_at": 20
        }"#,
    )?;
    assert_eq!(subtask.status, SubtaskStatus::Pending);
    assert_eq!(subtask.retries, 0);
    assert_eq!(subtask.max_retries, 2);
    assert!(subtask.depends_on.is_empty());
    assert_eq!(subtask.owner_node_id, None);
    assert_eq!(subtask.verifier_node_id, None);
    assert_eq!(subtask.active_turn_id, None);
    assert_eq!(subtask.last_feedback, None);
    assert_eq!(subtask.result_summary, None);

    // Full round-trip must be lossless for the minimal subtask.
    let encoded = serde_json::to_string(&subtask)?;
    let decoded: SubtaskRecord = serde_json::from_str(&encoded)?;
    assert_eq!(decoded, subtask);

    // RuntimeControl tolerates `{}` and skips empty optionals when re-encoded.
    let control: RuntimeControl = serde_json::from_str("{}")?;
    assert_eq!(control, RuntimeControl::default());
    assert_eq!(control.reasoning_effort, ReasoningEffort::Auto);
    assert_eq!(control.thinking_budget_tokens, 0);
    assert_eq!(
        serde_json::to_string(&control)?,
        r#"{"reasoning_effort":0,"thinking_budget_tokens":0}"#
    );

    // Empty core payload keeps its stable two-field shape.
    assert_eq!(
        serde_json::to_string(&CorePayload::default())?,
        r#"{"essence":"","samples":[]}"#
    );

    Ok(())
}

#[test]
fn feature_flags_encode_as_u64_and_truncate_unknown_bits() -> Result<(), serde_json::Error> {
    // Eight defined bits: the full mask is 0xFF.
    assert_eq!(FeatureFlags::all().bits(), 0xFF);
    assert_eq!(FeatureFlags::METRIC_INJECTION.bits(), 1);
    assert_eq!(FeatureFlags::PERSONA_EVOLUTION.bits(), 1 << 2);
    assert_eq!(FeatureFlags::WORLD_PERCEPTION.bits(), 1 << 7);

    // Custom Serialize emits a JSON number, not a string or bit-name list.
    assert_eq!(serde_json::to_string(&FeatureFlags::all())?, "255");
    assert_eq!(
        serde_json::to_string(&(FeatureFlags::METRIC_INJECTION | FeatureFlags::WORLD_PERCEPTION))?,
        "129"
    );

    // Known combinations decode exactly.
    assert_eq!(
        serde_json::from_str::<FeatureFlags>("3")?,
        FeatureFlags::METRIC_INJECTION | FeatureFlags::RELATION_IMPRESSION
    );

    // Unknown high bits are rejected by `from_bits` and truncated on the wire.
    assert_eq!(FeatureFlags::from_bits(1u64 << 63), None);
    assert_eq!(
        FeatureFlags::from_bits_truncate(0x1_0000_0001),
        FeatureFlags::METRIC_INJECTION
    );
    assert_eq!(
        serde_json::from_str::<FeatureFlags>(&u64::MAX.to_string())?,
        FeatureFlags::all()
    );

    Ok(())
}

#[test]
fn pricing_window_boundaries_handle_overnight_wrap() {
    // start == end means "all day" rather than an empty window.
    let full_day = PricingWindow {
        start_min_utc: 0,
        end_min_utc: 0,
        cost_bps: 10_000,
    };
    for minute in [0u16, 1, 719, 1_439] {
        assert!(full_day.contains_utc_minute(minute));
    }

    // DeepSeek off-peak: [16:30, 00:30) UTC wraps midnight.
    let offpeak = PricingWindow::deepseek_offpeak_utc();
    assert_eq!(offpeak.start_min_utc, 990);
    assert_eq!(offpeak.end_min_utc, 30);
    assert_eq!(offpeak.cost_bps, 5_000);
    assert!(!offpeak.contains_utc_minute(989)); // 16:29 exclusive
    assert!(offpeak.contains_utc_minute(990)); // 16:30 inclusive
    assert!(offpeak.contains_utc_minute(1_439)); // 23:59
    assert!(offpeak.contains_utc_minute(0)); // 00:00
    assert!(offpeak.contains_utc_minute(29)); // 00:29
    assert!(!offpeak.contains_utc_minute(30)); // 00:30 exclusive
    assert!(offpeak.contains_utc_minute(990 + 1_440)); // modulo 1440

    // Negative Unix timestamps wrap with rem_euclid instead of going negative.
    assert_eq!(NodePricing::utc_minute_of_day(0), 0);
    assert_eq!(NodePricing::utc_minute_of_day(86_400), 0);
    assert_eq!(NodePricing::utc_minute_of_day(-60), 1_439);
    assert_eq!(NodePricing::utc_minute_of_day(-1), 1_439);

    let pricing = NodePricing {
        base_in_micros_per_1m: 1_000_000,
        base_cached_in_micros_per_1m: 0,
        base_out_micros_per_1m: 4_000_000,
        windows: vec![offpeak],
    };
    let usage = UsageStats {
        in_tokens: 1_000_000,
        cached_in_tokens: 0,
        out_tokens: 500_000,
        latency_ms: 0,
    };
    // 16:29 UTC -> standard 1.0x -> $3.00; 16:30 UTC -> 0.5x -> $1.50.
    assert_eq!(pricing.current_cost_bps(16 * 3_600 + 29 * 60), 10_000);
    assert_eq!(
        pricing.estimate_turn_cost_micros(&usage, 16 * 3_600 + 29 * 60),
        3_000_000
    );
    assert_eq!(pricing.current_cost_bps(16 * 3_600 + 30 * 60), 5_000);
    assert_eq!(
        pricing.estimate_turn_cost_micros(&usage, 16 * 3_600 + 30 * 60),
        1_500_000
    );

    // Overlapping windows pick the cheapest multiplier; no match falls back to 1.0x.
    let overlapping = NodePricing {
        windows: vec![
            full_day,
            PricingWindow {
                start_min_utc: 990,
                end_min_utc: 1_000,
                cost_bps: 3_000,
            },
        ],
        ..NodePricing::default()
    };
    // `current_cost_bps` takes a Unix timestamp, so 990 minutes is `990 * 60` seconds.
    assert_eq!(overlapping.current_cost_bps(990 * 60), 3_000);
    assert_eq!(overlapping.current_cost_bps(989 * 60), 10_000);
    assert_eq!(NodePricing::default().current_cost_bps(990 * 60), 10_000);
}
