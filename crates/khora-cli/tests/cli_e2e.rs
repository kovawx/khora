//! End-to-end integration tests for `khora-cli` client commands against a live `khorad` server.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;

use clap::Parser;
use khora_cli::{Cli, KhoraClient};
use khora_core::{HubEngine, ToolExecOutcome};
use khora_proto::{
    ApprovalDecision, CorePayload, EmpiricalStats, FeatureFlags, GovPolicy, LifecycleState,
    MemScope, MemTier, MemWriteReqPayload, NodeContract, NodeKind, NodeMeta, PROTOCOL_VERSION,
    ReasonCode, RegisterPayload, Space, SpaceType, TokenRole, ToolExecReqPayload,
};
use khorad::{HubState, TokenStore, build_router};
use tokio::net::TcpListener;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ADMIN_TOKEN: &str = "cli_admin_secret_0";
const CLIENT_TOKEN: &str = "cli_client_secret_2";

struct TestHub {
    addr: SocketAddr,
    state: Arc<HubState>,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for TestHub {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn spawn_cli_hub() -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin_a", TokenRole::Admin)?;
    tokens.insert_token(CLIENT_TOKEN, "client_b", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    engine.nodes().upsert_profile(NodeMeta {
        node_id: "node_cli_1".to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::AUTO_SLEEP,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 16_384,
            protocol_caps: 3,
            allowed_tools: vec!["fs.read".to_string()],
            approval_required_tools: vec!["net.send".to_string()],
            idle_sleep_sec: 900,
            token_budget_daily: 50_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: "cli_worker".to_string(),
            samples: vec![],
        },
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    })?;

    // Register node so it transitions to Idle and can hold pending approvals
    engine.handle_node_register(
        RegisterPayload {
            node_id: "node_cli_1".to_string(),
            node_kind: NodeKind::ApiShell,
            cached_meta_version: 0,
            local_tools: vec![],
            quota_ratio: 1.0,
            load_ratio: 0.0,
            security_policy: None,
        },
        1_796_240_000,
    )?;

    let state = Arc::new(HubState::new(engine, tokens));
    let router = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;

    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    Ok(TestHub {
        addr,
        state,
        handle,
    })
}

#[tokio::test]
async fn cli_commands_spec_nodes_spaces_mem_approve_and_offboard_e2e() -> TestResult {
    let hub = spawn_cli_hub().await?;
    let base_url = format!("http://{}", hub.addr);

    let admin_client = KhoraClient::new(&base_url, Some(ADMIN_TOKEN.to_string()));
    let client_role = KhoraClient::new(&base_url, Some(CLIENT_TOKEN.to_string()));

    // 1. spec (GET /v1/spec)
    let spec_val = KhoraClient::new(&base_url, None).spec().await?;
    assert_eq!(spec_val["v"], serde_json::json!(PROTOCOL_VERSION));
    assert_eq!(spec_val["mcp_path"], serde_json::json!("/v1/mcp"));

    // 2. nodes list (GET /v1/nodes)
    let nodes_val = client_role.nodes_list().await?;
    let nodes_arr = nodes_val.as_array().ok_or("nodes_not_array")?;
    assert_eq!(nodes_arr.len(), 1);
    assert_eq!(nodes_arr[0]["node_id"], serde_json::json!("node_cli_1"));
    assert_eq!(nodes_arr[0]["lifecycle_state"], serde_json::json!(2));

    // 3. spaces create (POST /v1/spaces via CLI parser -> execute)
    let create_cli = Cli::try_parse_from([
        "khora-cli",
        "--hub-url",
        &base_url,
        "--token",
        ADMIN_TOKEN,
        "spaces",
        "create",
        "--space-id",
        "sp_cli_01",
        "--space-type",
        "1",
        "--gov-policy",
        "1",
    ])?;
    let created_val = admin_client.execute(create_cli.command).await?;
    let created_space: Space = serde_json::from_value(created_val)?;
    assert_eq!(created_space.space_id, "sp_cli_01");
    assert_eq!(created_space.space_type, SpaceType::DynamicGroup);
    assert_eq!(created_space.gov_policy, GovPolicy::SteppedTurn);

    // Join node_cli_1 to sp_cli_01 and write a memory card so mem list & mem tier can verify it
    hub.state.engine().join_space("sp_cli_01", "node_cli_1")?;
    let write_res = hub.state.engine().handle_mem_write(
        "node_cli_1",
        TokenRole::Node,
        MemWriteReqPayload {
            mem_scope: MemScope::Private,
            space_id: None,
            summary: "cli_private_card".to_string(),
            entity_ids: vec!["ent_cli".to_string()],
            source_event_ids: vec![],
            importance: 0.9,
        },
        1_796_240_005,
    )?;

    // 4. mem list (GET /v1/memory/cards)
    let mem_val = admin_client
        .mem_list(Some(MemScope::Private), Some("node_cli_1"), false)
        .await?;
    let cards = mem_val["cards"].as_array().ok_or("cards_not_array")?;
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0]["card_id"], serde_json::json!(write_res.card_id));

    // 5. mem tier (PATCH /v1/memory/cards/{card_id})
    let tier_val = admin_client
        .mem_tier(&write_res.card_id, MemTier::Warm, Some(true))
        .await?;
    assert_eq!(tier_val["mem_tier"], serde_json::json!(1));
    assert_eq!(tier_val["pinned"], serde_json::json!(true));

    // 6. approve (POST /v1/approvals/{approval_id})
    let exec_out = hub.state.engine().handle_tool_exec(
        "node_cli_1",
        ToolExecReqPayload {
            turn_id: "t_cli_1".to_string(),
            tool_id: "net.send".to_string(),
            args: serde_json::json!({"dst": "10.0.0.9"}),
        },
        1_796_240_010,
    )?;
    let approval_id = match exec_out {
        ToolExecOutcome::PendingApproval(p) => p.approval_id,
        ToolExecOutcome::Executed(_) => return Err("expected_pending_approval".into()),
    };

    let approve_val = client_role
        .approve(&approval_id, ApprovalDecision::AllowOnce)
        .await?;
    assert_eq!(approve_val["status_code"], serde_json::json!(0));
    assert_eq!(approve_val["node_id"], serde_json::json!("node_cli_1"));

    // Verify node_cli_1 transitioned Blocked(4) -> Busy(3)
    let node_after = hub
        .state
        .engine()
        .nodes()
        .get_node("node_cli_1")?
        .ok_or("node_missing")?;
    assert_eq!(node_after.meta.lifecycle_state, LifecycleState::Busy);

    // 7. nodes offboard (POST /v1/nodes/{node_id}/offboard via CLI parser -> execute)
    let offboard_cli = Cli::try_parse_from([
        "khora-cli",
        "--hub-url",
        &base_url,
        "--token",
        ADMIN_TOKEN,
        "nodes",
        "offboard",
        "--node-id",
        "node_cli_1",
        "--policy",
        "0",
    ])?;
    let offboard_val = admin_client.execute(offboard_cli.command).await?;
    assert_eq!(offboard_val["lifecycle_state"], serde_json::json!(6));
    assert_eq!(offboard_val["reason_code"], serde_json::json!(501));
    assert_eq!(offboard_val["status_code"], serde_json::json!(0));

    Ok(())
}
