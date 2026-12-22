//! End-to-end verification of Public Read-Only Observer tokens (`kho_*`), Observer redaction,
//! One-Time / Time-Limited Guest Agent Passes (`khi_*` / `khg_*`), Self-Renewal Approval Workflow,
//! and Engine-Enforced Guest Sandbox Rules (`GuestSandboxPolicy`).

use std::sync::Arc;

use khora_core::{HubEngine, WORLD_TOOL_GOAL_CREATE, WORLD_TOOL_MEM_SEARCH, WORLD_TOOL_SPEAK};
use khora_proto::{
    FeatureFlags, GovPolicy, MemScope, MemWriteReqPayload, NodeContract, NodeMeta, ReasonCode,
    Space, SpaceType, TokenRole,
};
use khorad::{HubState, TokenStore, build_router};
use serde_json::{Value, json};
use tokio::net::TcpListener;

fn make_staff_meta(node_id: &str) -> NodeMeta {
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: khora_proto::LifecycleState::Idle,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::RELATION_IMPRESSION | FeatureFlags::WORLD_PERCEPTION,
        contract: NodeContract {
            cap_codes: Vec::new(),
            effective_ctx_tokens: 128_000,
            protocol_caps: 0,
            allowed_tools: vec![
                "khora.speak".to_string(),
                "khora.world_observe".to_string(),
                "khora.mem_search".to_string(),
            ],
            approval_required_tools: vec!["cli.command_exec".to_string()],
            idle_sleep_sec: 900,
            token_budget_daily: 500_000,
        },
        empirical: Default::default(),
        core_payload: khora_proto::CorePayload {
            essence: "Internal staff node with LAN 192.168.1.42 and key sk-secret1234567890"
                .to_string(),
            samples: Vec::new(),
        },
        metrics: Default::default(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: Some("Staff dev".to_string()),
    }
}

#[tokio::test]
async fn observer_redaction_and_guest_pass_sandbox_lifecycle_e2e() {
    let engine = Arc::new(HubEngine::new().expect("engine"));
    let tokens = Arc::new(TokenStore::new());
    tokens
        .insert_token("kha_test_admin", "admin_0", TokenRole::Admin)
        .expect("admin token");
    let state = Arc::new(HubState::new(Arc::clone(&engine), Arc::clone(&tokens)));

    let now = state.now_ts();
    let _ = engine.upsert_node_meta(make_staff_meta("n_staff"));
    let _ = engine.create_space(Space {
        space_id: "sp_private_team".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_staff".to_string()],
        shared_mem_scope_id: "mem_sp_private_team".to_string(),
        stage_hint: None,
        max_turns: 50,
        token_budget_cap: 500_000,
        on_close_archive_mode: 0,
    });
    // Write 1 private card + 1 public card
    let _ = engine.handle_mem_write(
        "n_staff",
        TokenRole::Node,
        MemWriteReqPayload {
            mem_scope: MemScope::Private,
            space_id: None,
            summary: "Top secret production token kha_supersecret999999999 on 192.168.1.42"
                .to_string(),
            entity_ids: vec!["secret".to_string()],
            source_event_ids: Vec::new(),
            importance: 0.9,
        },
        now,
    );
    let _ = engine.handle_mem_write(
        "n_staff",
        TokenRole::Admin,
        MemWriteReqPayload {
            mem_scope: MemScope::GlobalShared,
            space_id: None,
            summary: "Public Khora showcase announcement with accidental 192.168.1.42".to_string(),
            entity_ids: vec!["showcase".to_string()],
            source_event_ids: Vec::new(),
            importance: 0.8,
        },
        now,
    );

    let router = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let base = format!("http://{addr}");
    let http = reqwest::Client::new();

    // 1. Issue Read-Only Observer Token (kho_*)
    let obs_res: Value = http
        .post(format!("{base}/v1/access/passes"))
        .bearer_auth("kha_test_admin")
        .json(&json!({
            "kind": "observer",
            "label": "Public Demo Viewer",
            "ttl_hours": 0
        }))
        .send()
        .await
        .expect("create observer")
        .json()
        .await
        .expect("observer json");
    let obs_token = obs_res["token"].as_str().expect("kho token");
    assert!(obs_token.starts_with("kho_"));

    // /v1/auth/me reports read_only_observer = true
    let me: Value = http
        .get(format!("{base}/v1/auth/me"))
        .bearer_auth(obs_token)
        .send()
        .await
        .expect("auth me")
        .json()
        .await
        .expect("me json");
    assert_eq!(me["read_only_observer"], json!(true));

    // Observer MUST be blocked from mutations (POST /v1/input) and sensitive routes (/v1/world/decision, /v1/approvals)
    let mut_status = http
        .post(format!("{base}/v1/input"))
        .bearer_auth(obs_token)
        .json(&json!({ "space_id": "sp_global", "input_type": 0, "content": "hi" }))
        .send()
        .await
        .expect("obs post input")
        .status();
    assert_eq!(mut_status, reqwest::StatusCode::FORBIDDEN);

    let dec_status = http
        .get(format!("{base}/v1/world/decision"))
        .bearer_auth(obs_token)
        .send()
        .await
        .expect("obs get decision")
        .status();
    assert_eq!(dec_status, reqwest::StatusCode::FORBIDDEN);

    // Observer GET /v1/memory/cards returns ONLY Public cards (0 Private cards) AND masks LAN IP
    let mem_res: Value = http
        .get(format!("{base}/v1/memory/cards"))
        .bearer_auth(obs_token)
        .send()
        .await
        .expect("obs mem")
        .json()
        .await
        .expect("obs mem json");
    let cards = mem_res["cards"].as_array().expect("cards array");
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0]["mem_scope"], json!(2));
    let summary = cards[0]["summary"].as_str().unwrap_or("");
    assert!(!summary.contains("192.168.1.42"));
    assert!(summary.contains("[INTERNAL_IP]"));

    // Observer GET /v1/nodes masks secrets and IPs in essence
    let nodes_res: Vec<Value> = http
        .get(format!("{base}/v1/nodes"))
        .bearer_auth(obs_token)
        .send()
        .await
        .expect("obs nodes")
        .json()
        .await
        .expect("obs nodes json");
    let staff_essence = nodes_res[0]["core_payload"]["essence"]
        .as_str()
        .unwrap_or("");
    assert!(!staff_essence.contains("192.168.1.42"));
    assert!(!staff_essence.contains("sk-secret1234567890"));

    // 2. Issue One-Time Guest Invite (khi_*) with hourly limit = 2 in sp_lobby
    let inv_res: Value = http
        .post(format!("{base}/v1/access/passes"))
        .bearer_auth("kha_test_admin")
        .json(&json!({
            "kind": "guest",
            "label": "External Guest Bot",
            "ttl_hours": 2,
            "one_time_invite": true,
            "allowed_space_id": "sp_lobby",
            "max_turns_per_hour": 2
        }))
        .send()
        .await
        .expect("create invite")
        .json()
        .await
        .expect("invite json");
    let invite_code = inv_res["invite_code"].as_str().expect("khi invite");
    assert!(invite_code.starts_with("khi_"));

    // Claim invite once -> succeeds and mints khg_* token
    let claim_res: Value = http
        .post(format!("{base}/v1/access/claim"))
        .json(&json!({
            "invite_code": invite_code,
            "display_name": "Visiting Fox",
            "essence": "Friendly visiting agent"
        }))
        .send()
        .await
        .expect("claim invite")
        .json()
        .await
        .expect("claim json");
    let guest_token = claim_res["token"].as_str().expect("khg token");
    let guest_node_id = claim_res["pass"]["principal_id"]
        .as_str()
        .expect("guest node id");
    assert!(guest_token.starts_with("khg_"));

    // Second claim of the same one-time invite MUST fail (401)
    let second_claim = http
        .post(format!("{base}/v1/access/claim"))
        .json(&json!({ "invite_code": invite_code }))
        .send()
        .await
        .expect("second claim")
        .status();
    assert_eq!(second_claim, reqwest::StatusCode::UNAUTHORIZED);

    // 3. Engine-enforced Guest Sandbox Rules:
    // 3a. Disallowed tool (khora.goal_create) is rejected with PermissionDenied
    let err_goal = engine
        .execute_world_tool(
            guest_node_id,
            TokenRole::Node,
            Some("sp_lobby"),
            WORLD_TOOL_GOAL_CREATE,
            &json!({ "space_id": "sp_lobby", "objective": "take over" }),
            state.now_ts(),
        )
        .unwrap_err();
    assert_eq!(err_goal, khora_proto::ErrCode::PermissionDenied);

    // 3b. Private space isolation: speaking in sp_private_team is rejected
    let err_space = engine
        .execute_world_tool(
            guest_node_id,
            TokenRole::Node,
            Some("sp_private_team"),
            WORLD_TOOL_SPEAK,
            &json!({ "space_id": "sp_private_team", "content": "sneaking in" }),
            state.now_ts(),
        )
        .unwrap_err();
    assert_eq!(err_space, khora_proto::ErrCode::PermissionDenied);

    // 3c. Private memory search is forbidden
    let err_mem = engine
        .execute_world_tool(
            guest_node_id,
            TokenRole::Node,
            Some("sp_lobby"),
            WORLD_TOOL_MEM_SEARCH,
            &json!({ "mem_scope": 0, "query": "secret" }),
            state.now_ts(),
        )
        .unwrap_err();
    assert_eq!(err_mem, khora_proto::ErrCode::MemScopeForbidden);

    // 3d. Allowed lobby speak succeeds up to max_turns_per_hour (2), 3rd hits MaxTurnsExceeded
    for i in 1..=2 {
        let ok_speak = engine.execute_world_tool(
            guest_node_id,
            TokenRole::Node,
            Some("sp_lobby"),
            WORLD_TOOL_SPEAK,
            &json!({ "space_id": "sp_lobby", "content": format!("Hello lobby #{i}") }),
            state.now_ts(),
        );
        assert!(ok_speak.is_ok(), "turn {i} should succeed: {ok_speak:?}");
    }
    let err_rate = engine
        .execute_world_tool(
            guest_node_id,
            TokenRole::Node,
            Some("sp_lobby"),
            WORLD_TOOL_SPEAK,
            &json!({ "space_id": "sp_lobby", "content": "Hello lobby #3" }),
            state.now_ts(),
        )
        .unwrap_err();
    assert_eq!(err_rate, khora_proto::ErrCode::MaxTurnsExceeded);

    // 4. Guest Self-Renewal + Host Approval extends expires_at seamlessly
    let old_exp = claim_res["pass"]["expires_at"].as_i64().expect("old exp");
    let renew_res: Value = http
        .post(format!("{base}/v1/access/renew"))
        .bearer_auth(guest_token)
        .json(&json!({
            "requested_extend_hours": 12,
            "reason": "Want to keep testing multi-agent chat",
            "contact": "visitor@example.com"
        }))
        .send()
        .await
        .expect("submit renewal")
        .json()
        .await
        .expect("renewal json");
    let renewal_id = renew_res["renewal"]["renewal_id"]
        .as_str()
        .expect("renewal_id");
    assert_eq!(renew_res["renewal"]["status"], json!("pending"));

    let approve_res: Value = http
        .post(format!("{base}/v1/access/renewals/{renewal_id}"))
        .bearer_auth("kha_test_admin")
        .json(&json!({ "approve": true, "extend_hours": 24, "note": "Welcome!" }))
        .send()
        .await
        .expect("approve renewal")
        .json()
        .await
        .expect("approve json");
    assert_eq!(approve_res["renewal"]["status"], json!("approved"));
    let new_exp = approve_res["pass"]["expires_at"].as_i64().expect("new exp");
    assert!(new_exp >= old_exp + 24 * 3600);

    // 5. Revoke & Hard-Delete Pass + Bulk Purge + Storage Governance endpoints
    let obs_pass_id = obs_res["pass"]["pass_id"].as_str().expect("obs pass_id");
    let guest_pass_id = claim_res["pass"]["pass_id"].as_str().expect("guest pass_id");

    // Revoke observer via POST .../revoke, then bulk-purge inactive passes
    let rev_res: Value = http
        .post(format!("{base}/v1/access/passes/{obs_pass_id}/revoke"))
        .bearer_auth("kha_test_admin")
        .send()
        .await
        .expect("revoke obs")
        .json()
        .await
        .expect("revoke json");
    assert_eq!(rev_res["pass"]["revoked"], json!(true));

    let purge_res: Value = http
        .post(format!("{base}/v1/access/passes/purge"))
        .bearer_auth("kha_test_admin")
        .send()
        .await
        .expect("purge inactive")
        .json()
        .await
        .expect("purge json");
    assert_eq!(purge_res["report"]["deleted_passes"], json!(1));

    // Hard-delete guest pass via DELETE .../passes/{id}: removes pass + purges guest node
    let del_res: Value = http
        .delete(format!("{base}/v1/access/passes/{guest_pass_id}"))
        .bearer_auth("kha_test_admin")
        .send()
        .await
        .expect("delete guest")
        .json()
        .await
        .expect("delete json");
    assert_eq!(del_res["deleted"], json!(true));
    assert!(engine.nodes().get_node(guest_node_id).unwrap().is_none());

    // List passes should now be empty
    let list_after: Value = http
        .get(format!("{base}/v1/access/passes"))
        .bearer_auth("kha_test_admin")
        .send()
        .await
        .expect("list after")
        .json()
        .await
        .expect("list json");
    assert_eq!(list_after["passes"].as_array().unwrap().len(), 0);

    // Storage stats + prune endpoint works cleanly
    let storage_res: Value = http
        .get(format!("{base}/v1/world/storage"))
        .bearer_auth("kha_test_admin")
        .send()
        .await
        .expect("storage stats")
        .json()
        .await
        .expect("storage json");
    assert_eq!(storage_res["ok"], json!(true));
    assert!(storage_res["stats"]["db_bytes"].as_u64().is_some());

    let prune_res: Value = http
        .post(format!("{base}/v1/world/storage/prune"))
        .bearer_auth("kha_test_admin")
        .json(&json!({ "vacuum": false, "purge_inactive_passes": true }))
        .send()
        .await
        .expect("prune storage")
        .json()
        .await
        .expect("prune json");
    assert_eq!(prune_res["ok"], json!(true));
}
