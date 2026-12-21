//! End-to-end tests for distributed Local-First Workspace Sync (`LocalWorkspaceBridge` <-> `khorad`):
//! - Persona ownership modes: `AgentLocal (1)`, `HubManaged (0)`, and `Bidirectional (2)` with
//!   non-destructive `EvolutionProposal` conflict capture
//! - Private memory bidirectional sync (local `MEMORY.md` <-> Hub `Private` scope) with
//!   idempotent content-hash deduplication and zero echo ping-pong
//! - Read-only shared context projection (`SpaceShared` + `GlobalShared` -> `.khora/shared-context.md`)
//! - Strict node-identity isolation (`2001` when another node attempts to sync `n_local`)

use std::collections::BTreeMap;
use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use khora_adapter::{AdapterError, LocalSyncConfig, LocalWorkspaceBridge};
use khora_core::HubEngine;
use khora_proto::{
    CorePayload, EmpiricalStats, ErrCode, FeatureFlags, GovPolicy, LifecycleState, MemScope,
    MemWriteReqPayload, NodeContract, NodeMeta, NodeMetaPatchPayload, ProposalStatus, ReasonCode,
    Space, SpaceType, SyncMode, SyncResolution, TokenRole,
};
use khorad::{HubState, TokenStore, build_router};
use tokio::net::TcpListener;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const LOCAL_NODE_TOKEN: &str = "sync_local_node_tok_1";
const INTRUDER_NODE_TOKEN: &str = "sync_intruder_node_tok_2";
const ADMIN_TOKEN: &str = "sync_admin_tok_3";

struct TestHub {
    addr: SocketAddr,
    engine: Arc<HubEngine>,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for TestHub {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

fn temp_workspace(tag: &str) -> TestResult<PathBuf> {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("khora_sync_{tag}_{nanos}_{seq}"));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn make_node_meta(node_id: &str, essence: &str) -> NodeMeta {
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Idle,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::PERSONA_EVOLUTION | FeatureFlags::SLEEP_CONSOLIDATION,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 32_000,
            protocol_caps: 3,
            allowed_tools: Vec::new(),
            approval_required_tools: Vec::new(),
            idle_sleep_sec: 300,
            token_budget_daily: 100_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: essence.to_string(),
            samples: Vec::new(),
        },
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    }
}

async fn spawn_sync_hub(initial_essence: &str) -> TestResult<TestHub> {
    let engine = Arc::new(HubEngine::new()?);
    engine.upsert_node_meta(make_node_meta("n_local", initial_essence))?;
    engine.upsert_node_meta(make_node_meta("n_intruder", "intruder"))?;
    engine.create_space(Space {
        space_id: "sp_team".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_local".to_string()],
        shared_mem_scope_id: "mem_sp_team".to_string(),
        stage_hint: None,
        max_turns: 20,
        token_budget_cap: 100_000,
        on_close_archive_mode: 0,
    })?;

    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(LOCAL_NODE_TOKEN, "n_local", TokenRole::Node)?;
    tokens.insert_token(INTRUDER_NODE_TOKEN, "n_intruder", TokenRole::Node)?;
    tokens.insert_token(ADMIN_TOKEN, "admin_sync", TokenRole::Admin)?;

    let state = Arc::new(HubState::new(Arc::clone(&engine), tokens));
    let app = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(TestHub {
        addr,
        engine,
        handle,
    })
}

#[tokio::test]
async fn persona_sync_modes_and_bidirectional_conflict_safety_e2e() -> TestResult {
    let ws = temp_workspace("persona")?;
    let hub = spawn_sync_hub("hub_initial_soul_v1").await?;
    let http_url = format!("http://{}", hub.addr);
    let soul_path = ws.join("SOUL.md");
    let state_dir = ws.join(".khora-sync");

    // 1. AgentLocal: local SOUL.md pushes authoritatively to Hub; repeat sync is NoChange
    fs::write(&soul_path, "local_claude_soul_v1\n")?;
    let local_bridge = LocalWorkspaceBridge::new(LocalSyncConfig {
        source_host: "isolated".into(),
        extra_memory_paths: Vec::new(),
        sync_interval_sec: 0,
        hub_http_url: http_url.clone(),
        state_dir: state_dir.clone(),
        persona_file: Some(soul_path.clone()),
        persona_sync_mode: SyncMode::AgentLocal,
        private_memory_file: None,
        shared_context_file: None,
        space_ids: Vec::new(),
        include_global: false,
    });
    let r1 = local_bridge.sync_once("n_local", LOCAL_NODE_TOKEN).await?;
    assert_eq!(r1.persona_resolution, Some(SyncResolution::AppliedToHub));
    assert_eq!(r1.meta_version, 2);
    let hub_meta = hub
        .engine
        .nodes()
        .get_node("n_local")?
        .ok_or("missing_node")?
        .meta;
    assert_eq!(hub_meta.core_payload.essence, "local_claude_soul_v1");

    let r2 = local_bridge.sync_once("n_local", LOCAL_NODE_TOKEN).await?;
    assert_eq!(r2.persona_resolution, Some(SyncResolution::NoChange));

    // 2. HubManaged: admin updates Hub persona -> bridge pulls down into local SOUL.md
    hub.engine.patch_node_meta(
        "n_local",
        NodeMetaPatchPayload {
            core_payload: Some(CorePayload {
                essence: "hub_curated_soul_v3".to_string(),
                samples: Vec::new(),
            }),
            ..NodeMetaPatchPayload::default()
        },
    )?;
    let hub_bridge = LocalWorkspaceBridge::new(LocalSyncConfig {
        source_host: "isolated".into(),
        extra_memory_paths: Vec::new(),
        sync_interval_sec: 0,
        hub_http_url: http_url.clone(),
        state_dir: state_dir.clone(),
        persona_file: Some(soul_path.clone()),
        persona_sync_mode: SyncMode::HubManaged,
        private_memory_file: None,
        shared_context_file: None,
        space_ids: Vec::new(),
        include_global: false,
    });
    let r3 = hub_bridge.sync_once("n_local", LOCAL_NODE_TOKEN).await?;
    assert_eq!(r3.persona_resolution, Some(SyncResolution::PullFromHub));
    assert_eq!(r3.meta_version, 3);
    assert_eq!(
        fs::read_to_string(&soul_path)?.trim(),
        "hub_curated_soul_v3"
    );

    // 3. Bidirectional concurrent edit conflict: both Hub and local SOUL.md change independently!
    hub.engine.patch_node_meta(
        "n_local",
        NodeMetaPatchPayload {
            core_payload: Some(CorePayload {
                essence: "hub_concurrent_edit_v4".to_string(),
                samples: Vec::new(),
            }),
            ..NodeMetaPatchPayload::default()
        },
    )?;
    fs::write(&soul_path, "local_concurrent_edit_v4\n")?;

    let bi_bridge = LocalWorkspaceBridge::new(LocalSyncConfig {
        source_host: "isolated".into(),
        extra_memory_paths: Vec::new(),
        sync_interval_sec: 0,
        hub_http_url: http_url,
        state_dir,
        persona_file: Some(soul_path.clone()),
        persona_sync_mode: SyncMode::Bidirectional,
        private_memory_file: None,
        shared_context_file: None,
        space_ids: Vec::new(),
        include_global: false,
    });
    let r4 = bi_bridge.sync_once("n_local", LOCAL_NODE_TOKEN).await?;
    assert_eq!(
        r4.persona_resolution,
        Some(SyncResolution::ConflictProposed)
    );
    assert!(r4.conflict_proposal_id.is_some());
    // Local SOUL.md MUST NOT be silently overwritten!
    assert_eq!(
        fs::read_to_string(&soul_path)?.trim(),
        "local_concurrent_edit_v4"
    );
    let proposals = hub
        .engine
        .list_evolution_proposals(Some("n_local"), Some(ProposalStatus::Pending))?;
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].proposed_essence, "local_concurrent_edit_v4");

    let _ = fs::remove_dir_all(&ws);
    Ok(())
}

#[tokio::test]
async fn private_memory_bidirectional_sync_shared_projection_and_isolation_e2e() -> TestResult {
    let ws = temp_workspace("memory")?;
    let hub = spawn_sync_hub("soul_v1").await?;
    let http_url = format!("http://{}", hub.addr);

    let priv_path = ws.join("MEMORY.md");
    let shared_path = ws.join(".khora").join("shared-context.md");
    let state_dir = ws.join(".khora-sync");

    // Seed local-first MEMORY.md authored by the external agent
    fs::write(
        &priv_path,
        "# Agent Private Memory\n- prefers_concise_diffs\n- repo_uses_rust_edition_2024\n",
    )?;

    let bridge = LocalWorkspaceBridge::new(LocalSyncConfig {
        source_host: "isolated".into(),
        extra_memory_paths: Vec::new(),
        sync_interval_sec: 0,
        hub_http_url: http_url,
        state_dir,
        persona_file: None,
        persona_sync_mode: SyncMode::Bidirectional,
        private_memory_file: Some(priv_path.clone()),
        shared_context_file: Some(shared_path.clone()),
        space_ids: vec!["sp_team".to_string()],
        include_global: true,
    });

    // 1. First sync pushes 2 local private notes to Hub
    let s1 = bridge.sync_once("n_local", LOCAL_NODE_TOKEN).await?;
    assert_eq!(s1.pushed_private, 2);
    assert_eq!(s1.pulled_private, 0);

    // Second sync with no changes is a pure no-op (zero duplicates)
    let s2 = bridge.sync_once("n_local", LOCAL_NODE_TOKEN).await?;
    assert_eq!(s2.pushed_private, 0);
    assert_eq!(s2.pulled_private, 0);

    // 2. Hub creates a new Private card (e.g., sleep consolidation), a SpaceShared card, and a GlobalShared card
    let future_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
        + 10;
    hub.engine.handle_mem_write(
        "n_local",
        TokenRole::Node,
        MemWriteReqPayload {
            mem_scope: MemScope::Private,
            space_id: None,
            summary: "sleep_distilled_pattern_alpha".to_string(),
            entity_ids: vec!["alpha".to_string()],
            source_event_ids: Vec::new(),
            importance: 0.9,
        },
        future_ts,
    )?;
    hub.engine.handle_mem_write(
        "n_local",
        TokenRole::Node,
        MemWriteReqPayload {
            mem_scope: MemScope::SpaceShared,
            space_id: Some("sp_team".to_string()),
            summary: "team_decision_use_sqlite_wal".to_string(),
            entity_ids: vec!["sqlite".to_string()],
            source_event_ids: Vec::new(),
            importance: 0.95,
        },
        future_ts,
    )?;
    hub.engine.handle_mem_write(
        "admin_sync",
        TokenRole::Admin,
        MemWriteReqPayload {
            mem_scope: MemScope::GlobalShared,
            space_id: None,
            summary: "global_rule_zero_unsafe".to_string(),
            entity_ids: vec!["rust".to_string()],
            source_event_ids: Vec::new(),
            importance: 1.0,
        },
        future_ts,
    )?;

    // 3. Sync pulls the new Hub Private card into MEMORY.md and projects shared cards into shared-context.md
    let s3 = bridge.sync_once("n_local", LOCAL_NODE_TOKEN).await?;
    assert_eq!(s3.pushed_private, 0);
    assert_eq!(s3.pulled_private, 1);
    assert_eq!(s3.projected_shared, 2);

    let priv_contents = fs::read_to_string(&priv_path)?;
    assert!(priv_contents.contains("prefers_concise_diffs"));
    assert!(priv_contents.contains("<!-- khora:private-sync -->"));
    assert!(priv_contents.contains("- sleep_distilled_pattern_alpha"));

    let shared_contents = fs::read_to_string(&shared_path)?;
    assert!(shared_contents.contains("<!-- khora:shared-readonly -->"));
    assert!(shared_contents.contains("team_decision_use_sqlite_wal"));
    assert!(shared_contents.contains("global_rule_zero_unsafe"));

    // 4. Subsequent sync never echoes pulled card back as a duplicate!
    let s4 = bridge.sync_once("n_local", LOCAL_NODE_TOKEN).await?;
    assert_eq!(s4.pushed_private, 0);
    assert_eq!(s4.pulled_private, 0);
    let hub_private =
        hub.engine
            .list_cards_audit(Some(MemScope::Private), Some("n_local"), false)?;
    assert_eq!(hub_private.len(), 3);

    // 5. Cross-node isolation: intruder node token attempting to sync n_local is rejected with 2001!
    let intruder_res = bridge.sync_once("n_local", INTRUDER_NODE_TOKEN).await;
    assert!(matches!(
        intruder_res,
        Err(AdapterError::Protocol(ErrCode::PermissionDenied))
    ));

    let _ = fs::remove_dir_all(&ws);
    Ok(())
}
