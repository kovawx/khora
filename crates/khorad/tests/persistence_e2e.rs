//! End-to-end restart persistence tests for `khorad` + `khora-core` + `khora-memory`:
//! Verifies that dynamic spaces, patched `NodeMeta` (`meta_version`, `core_payload`, metrics),
//! `FlowEdge`s, and permanent `LifecycleState::Offboarded (6)` survive SQLite close & reopen
//! as well as re-applying `HubConfig`.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use khora_core::HubEngine;
use khora_proto::{
    CorePayload, EmpiricalStats, ErrCode, FeatureFlags, FlowEdge, GovPolicy, LifecycleState,
    MetricOp, MetricRule, NodeContract, NodeKind, NodeMeta, NodeMetaPatchPayload,
    OffboardMemPolicy, OffboardReqPayload, ReasonCode, RegisterPayload, Space, SpaceType,
    TokenRole,
};
use khorad::{EnvOverrides, HubConfig, TokenConfigEntry};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

static DB_SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_db_path(tag: &str) -> PathBuf {
    let seq = DB_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    env::temp_dir().join(format!("khora_persist_{tag}_{pid}_{seq}.sqlite3"))
}

fn cleanup_sqlite(path: &Path) {
    let _ = fs::remove_file(path);
    let _ = fs::remove_file(format!("{}-wal", path.display()));
    let _ = fs::remove_file(format!("{}-shm", path.display()));
}

fn sample_node(node_id: &str, essence: &str) -> NodeMeta {
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Offline,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::AUTO_SLEEP,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 32_000,
            protocol_caps: 7,
            allowed_tools: vec!["demo.echo".to_string()],
            approval_required_tools: Vec::new(),
            idle_sleep_sec: 900,
            token_budget_daily: 200_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: essence.to_string(),
            samples: vec!["base_sample".to_string()],
        },
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    }
}

#[test]
fn runtime_state_survives_hub_restart_and_config_reapply() -> TestResult {
    let db_path = temp_db_path("restart");

    let cfg = HubConfig {
        bind_addr: Some("127.0.0.1:19890".to_string()),
        db_path: Some(db_path.to_string_lossy().into_owned()),
        mdns_enable: Some(false),
        maintenance: None,
        tokens: vec![
            TokenConfigEntry {
                token: "tok_admin".to_string(),
                role: TokenRole::Admin,
                node_id: None,
            },
            TokenConfigEntry {
                token: "tok_n1".to_string(),
                role: TokenRole::Node,
                node_id: Some("n_persist_1".to_string()),
            },
            TokenConfigEntry {
                token: "tok_n2".to_string(),
                role: TokenRole::Node,
                node_id: Some("n_persist_2".to_string()),
            },
        ],
        nodes: vec![
            sample_node("n_persist_1", "initial_essence_v1"),
            sample_node("n_persist_2", "retiring_essence_v1"),
        ],
        spaces: vec![Space {
            space_id: "sp_cfg".to_string(),
            space_type: SpaceType::DynamicGroup,
            gov_policy: GovPolicy::SteppedTurn,
            member_ids: vec!["n_persist_1".to_string(), "n_persist_2".to_string()],
            shared_mem_scope_id: "mem_sp_cfg".to_string(),
            stage_hint: None,
            max_turns: 0,
            token_budget_cap: 0,
            on_close_archive_mode: 0,
        }],
        tools: Vec::new(),
        flows: vec![FlowEdge {
            flow_id: "fl_cfg_base".to_string(),
            space_id: "sp_cfg".to_string(),
            from_node_id: "n_persist_1".to_string(),
            to_node_id: "n_persist_2".to_string(),
            trigger_status_code: 0,
            enabled: true,
        }],
        node_security: std::collections::BTreeMap::new(),
        node_pricing: std::collections::BTreeMap::new(),
    };

    // === Boot 1: Mutate spaces, node meta, metrics, flows, and offboard node 2 ===
    {
        let (state, _tokens) = cfg.apply_to_runtime(&EnvOverrides::default())?;
        let engine = state.engine();

        // Register n_persist_1 online (Idle=2)
        let welcome = engine.handle_node_register(
            RegisterPayload {
                node_id: "n_persist_1".to_string(),
                node_kind: NodeKind::ApiShell,
                cached_meta_version: 0,
                local_tools: vec![],
                quota_ratio: 1.0,
                load_ratio: 0.0,
                security_policy: None,
            },
            1_000,
        )?;
        assert_eq!(welcome.lifecycle_state, LifecycleState::Idle);
        assert_eq!(welcome.meta_version, 1);

        // Create dynamic space and add member
        engine.create_space(Space {
            space_id: "sp_dynamic".to_string(),
            space_type: SpaceType::DynamicGroup,
            gov_policy: GovPolicy::SteppedTurn,
            member_ids: Vec::new(),
            shared_mem_scope_id: "mem_sp_dynamic".to_string(),
            stage_hint: Some("stage_dyn".to_string()),
            max_turns: 20,
            token_budget_cap: 50_000,
            on_close_archive_mode: 0,
        })?;
        engine.join_space("sp_dynamic", "n_persist_1")?;

        // Patch n_persist_1 meta (meta_version 1 -> 2) + update metric
        let (patched, _sync) = engine.patch_node_meta(
            "n_persist_1",
            NodeMetaPatchPayload {
                core_payload: Some(CorePayload {
                    essence: "patched_essence_v2".to_string(),
                    samples: vec!["patched_sample".to_string()],
                }),
                feature_flags: Some(FeatureFlags::AUTO_SLEEP | FeatureFlags::METRIC_INJECTION),
                allowed_tools: Some(vec!["demo.echo".to_string(), "fs.read".to_string()]),
                approval_required_tools: None,
                runtime_control: None,
                idle_sleep_sec: Some(480),
                token_budget_daily: Some(320_000),
                metric_rules: Some(vec![MetricRule {
                    metric_id: "energy".to_string(),
                    op: MetricOp::Lt,
                    threshold: 0.5,
                    ephemeral_hint: "low_energy_persist".to_string(),
                }]),
                capability_note: Some("  persisted rust peer specialist  ".to_string()),
            },
        )?;
        assert_eq!(patched.meta_version, 2);
        engine.update_node_metric("n_persist_1", "energy", 0.42)?;

        // Register dynamic FlowEdge
        engine.register_flow(FlowEdge {
            flow_id: "fl_dynamic_1".to_string(),
            space_id: "sp_dynamic".to_string(),
            from_node_id: "n_persist_1".to_string(),
            to_node_id: "n_persist_1".to_string(),
            trigger_status_code: 0,
            enabled: true,
        })?;

        // Offboard n_persist_2 permanently (LifecycleState::Offboarded = 6)
        let off = engine.offboard_node(
            "n_persist_2",
            OffboardReqPayload {
                offboard_mem_policy: OffboardMemPolicy::ColdSeal,
                target_node_id: None,
            },
            1_010,
        )?;
        assert_eq!(off.response.lifecycle_state, LifecycleState::Offboarded);
    }

    // === Boot 2: Direct HubEngine::with_db_path hydration check ===
    {
        let engine = HubEngine::with_db_path(&db_path)?;

        let n1 = engine
            .nodes()
            .get_node("n_persist_1")?
            .ok_or("missing_n_persist_1")?;
        assert_eq!(n1.meta.lifecycle_state, LifecycleState::Offline);
        assert_eq!(n1.meta.reason_code, ReasonCode::Normal);
        assert_eq!(n1.meta.meta_version, 2);
        assert_eq!(n1.meta.core_payload.essence, "patched_essence_v2");
        assert_eq!(
            n1.meta.core_payload.samples,
            vec!["patched_sample".to_string()]
        );
        assert_eq!(
            n1.meta.contract.allowed_tools,
            vec!["demo.echo".to_string(), "fs.read".to_string()]
        );
        assert_eq!(n1.meta.contract.idle_sleep_sec, 480);
        assert_eq!(n1.meta.contract.token_budget_daily, 320_000);
        assert_eq!(n1.meta.metric_rules.len(), 1);
        assert_eq!(n1.meta.metric_rules[0].metric_id, "energy");
        assert_eq!(n1.meta.metric_rules[0].ephemeral_hint, "low_energy_persist");
        assert_eq!(n1.meta.metrics.get("energy").copied(), Some(0.42));
        assert_eq!(
            n1.meta.capability_note.as_deref(),
            Some("persisted rust peer specialist")
        );

        let n2 = engine
            .nodes()
            .get_node("n_persist_2")?
            .ok_or("missing_n_persist_2")?;
        assert_eq!(n2.meta.lifecycle_state, LifecycleState::Offboarded);

        let sp_dyn = engine
            .spaces()
            .get_space("sp_dynamic")?
            .ok_or("missing_sp_dynamic")?;
        assert_eq!(sp_dyn.member_ids, vec!["n_persist_1".to_string()]);
        assert_eq!(sp_dyn.stage_hint.as_deref(), Some("stage_dyn"));

        let sp_cfg = engine
            .spaces()
            .get_space("sp_cfg")?
            .ok_or("missing_sp_cfg")?;
        // n_persist_2 was removed during offboard and stays removed across restart.
        assert_eq!(sp_cfg.member_ids, vec!["n_persist_1".to_string()]);

        let dyn_flows = engine.list_flows(Some("sp_dynamic"))?;
        assert_eq!(dyn_flows.len(), 1);
        assert_eq!(dyn_flows[0].flow_id, "fl_dynamic_1");
    }

    // === Boot 3: Re-apply HubConfig against same DB �?never resurrect or downgrade ===
    {
        let (state, _tokens) = cfg.apply_to_runtime(&EnvOverrides::default())?;
        let engine = state.engine();

        // n_persist_1 was NOT downgraded back to meta_version=1 or initial_essence_v1!
        let n1 = engine
            .nodes()
            .get_node("n_persist_1")?
            .ok_or("missing_n_persist_1_after_cfg")?;
        assert_eq!(n1.meta.lifecycle_state, LifecycleState::Offline);
        assert_eq!(n1.meta.reason_code, ReasonCode::Normal);
        assert_eq!(n1.meta.meta_version, 2);
        assert_eq!(n1.meta.core_payload.essence, "patched_essence_v2");
        assert_eq!(n1.meta.metrics.get("energy").copied(), Some(0.42));

        // n_persist_2 was NOT resurrected from Offboarded(6)!
        let n2 = engine
            .nodes()
            .get_node("n_persist_2")?
            .ok_or("missing_n_persist_2_after_cfg")?;
        assert_eq!(n2.meta.lifecycle_state, LifecycleState::Offboarded);

        // Attempt to re-register offboarded node must fail with NodeNotFound(3001).
        let reg_err = engine.handle_node_register(
            RegisterPayload {
                node_id: "n_persist_2".to_string(),
                node_kind: NodeKind::ApiShell,
                cached_meta_version: 0,
                local_tools: vec![],
                quota_ratio: 1.0,
                load_ratio: 0.0,
                security_policy: None,
            },
            2_000,
        );
        assert_eq!(reg_err, Err(ErrCode::NodeNotFound));

        // Dynamic space and updated sp_cfg membership survived HubConfig re-apply!
        let sp_dyn = engine
            .spaces()
            .get_space("sp_dynamic")?
            .ok_or("missing_sp_dynamic_after_cfg")?;
        assert_eq!(sp_dyn.member_ids, vec!["n_persist_1".to_string()]);
        let sp_cfg = engine
            .spaces()
            .get_space("sp_cfg")?
            .ok_or("missing_sp_cfg_after_cfg")?;
        assert_eq!(sp_cfg.member_ids, vec!["n_persist_1".to_string()]);

        // Both persisted dynamic flow and configured base flow are intact.
        let dyn_flows = engine.list_flows(Some("sp_dynamic"))?;
        assert_eq!(dyn_flows.len(), 1);
        assert_eq!(dyn_flows[0].flow_id, "fl_dynamic_1");
        let cfg_flows = engine.list_flows(Some("sp_cfg"))?;
        assert_eq!(cfg_flows.len(), 1);
        assert_eq!(cfg_flows[0].flow_id, "fl_cfg_base");
    }

    cleanup_sqlite(&db_path);
    Ok(())
}
