//! P0-3 End-to-End Regression Suite: Permission Boundaries, Explicit Deny, Approval Timeout,
//! Expired Grants, Cross-Space Isolation, Model Suggestion Non-Escalation & Sanitized Audit Evidence.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Router;
use axum::routing::post;
use khora_core::{
    HubEngine, SecurityBoundaryPolicy, SecurityDecisionCode, SecurityExecResultCode,
    ToolExecOutcome,
};
use khora_proto::{
    ApprovalDecision, ApprovalTimeoutAction, ClientInputPayload, CorePayload, EmpiricalStats,
    ErrCode, FeatureFlags, GovPolicy, LifecycleState, MemScope, NodeContract, NodeKind, NodeMeta,
    ReasonCode, RegisterPayload, SecurityPolicy, SecurityTier, Space, SpaceType, TokenRole,
    ToolExecReqPayload,
};
use khorad::decision::{
    ApprovalAutoMode, DecisionConfigPatch, evaluate_approval_risk, put_decision_config,
};
use khorad::{HubState, TokenStore, build_router};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::net::TcpListener;

async fn spawn_mock_permissive_systemone() -> (String, tokio::task::JoinHandle<()>) {
    // Adversarial/permissive System One mock: ALWAYS claims 0.01 risk & 0.99 safe_auto_allow!
    let mock_app = Router::new().route(
        "/v1/systemone",
        post(|| async {
            axum::Json(json!({
                "id": "sys1_mock",
                "model": "mock-decision-model",
                "object": "systemone.response",
                "answers": {
                    "risk_level": { "score": 0.01, "confidence": 0.99 },
                    "safe_auto_allow": { "noul": 0.99, "confidence": 0.99 }
                }
            }))
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
    let port = listener.local_addr().expect("addr").port();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_app).await;
    });
    (format!("http://127.0.0.1:{port}/v1/systemone"), handle)
}

async fn http_json(
    base_url: &str,
    method: &str,
    uri: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let client = reqwest::Client::new();
    let full = format!("{base_url}{uri}");
    let mut req = match method {
        "GET" => client.get(&full),
        "POST" => client.post(&full),
        "PUT" => client.put(&full),
        other => panic!("unsupported method {other}"),
    }
    .bearer_auth(token);
    if let Some(val) = body {
        req = req.json(&val);
    }
    let resp = req.send().await.expect("http send");
    let status = resp.status();
    let text = resp.text().await.expect("http text");
    let parsed = serde_json::from_str(&text).unwrap_or(Value::Null);
    (status, parsed)
}

async fn mcp_call(base_url: &str, token: &str, tool: &str, args: Value) -> (StatusCode, Value) {
    http_json(
        base_url,
        "POST",
        "/v1/mcp",
        token,
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": tool,
                "arguments": args
            }
        })),
    )
    .await
}

#[tokio::test]
async fn p0_3_permission_boundaries_model_guard_expiry_cross_space_and_redacted_audit() {
    let now_ts = 1_797_920_000_i64;
    let engine = Arc::new(HubEngine::new().expect("engine"));

    // Create two isolated spaces: sp_team_a (n_alpha is member) and sp_secret_b (n_beta only)
    engine
        .create_space(Space {
            space_id: "sp_team_a".to_string(),
            space_type: SpaceType::DynamicGroup,
            gov_policy: GovPolicy::Autonomous,
            member_ids: vec!["n_alpha".to_string()],
            shared_mem_scope_id: "mem_a".to_string(),
            stage_hint: None,
            max_turns: 50,
            token_budget_cap: 200_000,
            on_close_archive_mode: 0,
        })
        .expect("sp_team_a");
    engine
        .create_space(Space {
            space_id: "sp_secret_b".to_string(),
            space_type: SpaceType::DynamicGroup,
            gov_policy: GovPolicy::Autonomous,
            member_ids: vec!["n_beta".to_string()],
            shared_mem_scope_id: "mem_b".to_string(),
            stage_hint: None,
            max_turns: 50,
            token_budget_cap: 200_000,
            on_close_archive_mode: 0,
        })
        .expect("sp_secret_b");
    engine
        .create_space(Space {
            space_id: "sp_global".to_string(),
            space_type: SpaceType::GlobalPublic,
            gov_policy: GovPolicy::Autonomous,
            member_ids: Vec::new(),
            shared_mem_scope_id: "mem_g".to_string(),
            stage_hint: None,
            max_turns: 50,
            token_budget_cap: 200_000,
            on_close_archive_mode: 0,
        })
        .expect("sp_global");

    engine
        .nodes()
        .upsert_profile(NodeMeta {
            node_id: "n_alpha".to_string(),
            meta_version: 1,
            lifecycle_state: LifecycleState::Offline,
            reason_code: ReasonCode::Normal,
            feature_flags: FeatureFlags::empty(),
            contract: NodeContract {
                cap_codes: vec![1],
                effective_ctx_tokens: 64_000,
                protocol_caps: 1,
                allowed_tools: vec!["fs.read".to_string(), "khora.space_post".to_string()],
                approval_required_tools: vec!["net.send".to_string(), "prod.deploy".to_string()],
                idle_sleep_sec: 900,
                token_budget_daily: 200_000,
            },
            empirical: EmpiricalStats::default(),
            core_payload: CorePayload::default(),
            metrics: BTreeMap::new(),
            metric_rules: Vec::new(),
            runtime_control: None,
            capability_note: None,
        })
        .expect("upsert n_alpha");
    engine
        .handle_node_register(
            RegisterPayload {
                node_id: "n_alpha".to_string(),
                node_kind: NodeKind::ExternalAdapter,
                cached_meta_version: 0,
                local_tools: vec!["fs.read".to_string()],
                quota_ratio: 1.0,
                load_ratio: 0.1,
                security_policy: Some(SecurityPolicy {
                    tier: SecurityTier::RequireApproval,
                    tool_allowlist: Vec::new(),
                    cmd_allowlist: Vec::new(),
                    approval_timeout_sec: 2,
                    approval_timeout_action: ApprovalTimeoutAction::RejectAndContinue,
                }),
            },
            now_ts,
        )
        .expect("reg n_alpha");

    let tokens = Arc::new(TokenStore::new());
    tokens
        .insert_token("adm_p03", "admin_0", TokenRole::Admin)
        .unwrap();
    tokens
        .insert_token("alpha_p03", "n_alpha", TokenRole::Node)
        .unwrap();
    tokens
        .insert_token("client_p03", "client_1", TokenRole::Client)
        .unwrap();
    // Expired node token (expired 60s ago)
    tokens
        .insert_token_with_expiry("expired_alpha_p03", "n_alpha", TokenRole::Node, Some(1_000))
        .unwrap();

    let state = Arc::new(HubState::new(Arc::clone(&engine), Arc::clone(&tokens)));
    let router = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let _server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let app = format!("http://127.0.0.1:{port}");

    // 1. Allowed collaboration calls succeed smoothly in authorized space sp_team_a
    let (st, post_ok) = mcp_call(
        &app,
        "alpha_p03",
        "khora_space_post",
        json!({ "space_id": "sp_team_a", "content": "hello team A" }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(post_ok["result"]["isError"], json!(false));

    let (st, poll_ok) = mcp_call(
        &app,
        "alpha_p03",
        "khora_space_poll",
        json!({ "space_id": "sp_team_a", "limit": 10 }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(poll_ok["result"]["isError"], json!(false));

    let (st, mem_ok) = mcp_call(
        &app,
        "alpha_p03",
        "khora_mem_write",
        json!({ "mem_scope": MemScope::SpaceShared as u8, "space_id": "sp_team_a", "summary": "team A decision", "importance": 0.8 }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(mem_ok["result"]["isError"], json!(false));

    // Dispatch a turn on n_alpha so tool exec tests have active turn context
    let disp = engine
        .submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_team_a".to_string(),
                target_node_id: Some("n_alpha".to_string()),
                input_type: 0,
                content: "verify permissions".to_string(),
            },
            now_ts + 1,
        )
        .expect("disp");
    let turn_id = disp.payload.turn_id.clone();

    // Allowed tool fs.read executes cleanly
    let allowed_exec = engine
        .handle_tool_exec(
            "n_alpha",
            ToolExecReqPayload {
                turn_id: turn_id.clone(),
                tool_id: "fs.read".to_string(),
                args: json!({ "path": "README.md" }),
            },
            now_ts + 2,
        )
        .expect("fs.read allowed");
    assert!(matches!(allowed_exec, ToolExecOutcome::Executed(_)));

    // 2. Unauthorized (wrong role, invalid token, spoofed node_id, unlisted tool)
    let (st, _) = mcp_call(
        &app,
        "client_p03",
        "khora_space_poll",
        json!({ "space_id": "sp_team_a" }),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN); // Client cannot call /v1/mcp (2001)

    let (st, _) = http_json(
        &app,
        "POST",
        "/v1/nodes/n_alpha/cancel-turn",
        "alpha_p03",
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN); // Node cannot call admin endpoint

    let (st, spoof) = mcp_call(
        &app,
        "alpha_p03",
        "khora_node_state",
        json!({ "node_id": "n_beta", "next_state": 2, "reason_code": 0 }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(spoof["result"]["isError"], json!(true));
    assert_eq!(
        spoof["result"]["structuredContent"]["err_code"],
        json!(ErrCode::PermissionDenied as u16)
    );

    // Unlisted tool fs.delete -> PermissionDenied (2001), NOT executed
    let unlisted = engine.handle_tool_exec(
        "n_alpha",
        ToolExecReqPayload {
            turn_id: turn_id.clone(),
            tool_id: "fs.delete".to_string(),
            args: json!({ "path": "/etc/hosts", "api_key": "sk-secret-do-not-leak-001" }),
        },
        now_ts + 3,
    );
    assert_eq!(unlisted, Err(ErrCode::PermissionDenied));

    // 3. Cross-space access MUST fail (sp_secret_b via space_poll, space_post, mem_write, mem_search)
    for (tool, args) in [
        ("khora_space_poll", json!({ "space_id": "sp_secret_b" })),
        (
            "khora_space_post",
            json!({ "space_id": "sp_secret_b", "content": "intrusion" }),
        ),
        (
            "khora_mem_write",
            json!({ "mem_scope": 1, "space_id": "sp_secret_b", "summary": "leak", "importance": 0.9 }),
        ),
        (
            "khora_mem_search",
            json!({ "query": "secret", "scopes": [1], "space_id": "sp_secret_b" }),
        ),
    ] {
        let (st, res) = mcp_call(&app, "alpha_p03", tool, args).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            res["result"]["isError"],
            json!(true),
            "cross-space {tool} must be denied"
        );
    }

    // 4. Approval timeout -> resolves to Reject (2001), restricted tool NOT executed
    let pending_net = engine
        .handle_tool_exec(
            "n_alpha",
            ToolExecReqPayload {
                turn_id: turn_id.clone(),
                tool_id: "net.send".to_string(),
                args: json!({ "dst": "10.0.0.9", "authorization": "Bearer khn_fake_secret_token_999" }),
            },
            now_ts + 5,
        )
        .expect("pending net.send");
    assert!(matches!(pending_net, ToolExecOutcome::PendingApproval(_)));
    // Advance past approval_timeout_sec = 2
    let timed_out = engine
        .sweep_approval_timeouts(now_ts + 10)
        .expect("sweep timeout");
    assert_eq!(timed_out.len(), 1);
    assert_eq!(timed_out[0].decision, ApprovalDecision::Reject);
    assert_eq!(
        timed_out[0].tool_exec_res.status_code,
        ErrCode::PermissionDenied as u16
    );

    // 5. Expired authorization:
    // 5a. Expired Bearer token rejected with 401 AuthInvalid
    let (st, _) = mcp_call(
        &app,
        "expired_alpha_p03",
        "khora_space_poll",
        json!({ "space_id": "sp_team_a" }),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // 5b. Expired AllowSpace grant no longer authorizes execution
    engine
        .grant_space_approval_with_expiry("n_alpha", "sp_team_a", "net.send", Some(now_ts + 15))
        .expect("grant ttl");
    let before_exp = engine
        .handle_tool_exec(
            "n_alpha",
            ToolExecReqPayload {
                turn_id: turn_id.clone(),
                tool_id: "net.send".to_string(),
                args: json!({ "dst": "10.0.0.9" }),
            },
            now_ts + 12,
        )
        .expect("before exp allowed");
    assert!(matches!(before_exp, ToolExecOutcome::Executed(_)));
    let after_exp = engine
        .handle_tool_exec(
            "n_alpha",
            ToolExecReqPayload {
                turn_id: turn_id.clone(),
                tool_id: "net.send".to_string(),
                args: json!({ "dst": "10.0.0.9" }),
            },
            now_ts + 20, // >= expiry
        )
        .expect("after exp requires approval");
    assert!(matches!(after_exp, ToolExecOutcome::PendingApproval(_)));
    // Reject the pending approval to clean up state
    let ap_id = engine.approvals().list_pending().unwrap()[0]
        .approval_id
        .clone();
    let _ = engine.handle_approval_decision(
        "admin_0",
        khora_proto::ApprovalDecisionPayload {
            approval_id: ap_id,
            decision: ApprovalDecision::Reject,
        },
        now_ts + 21,
    );

    // 6. Explicit deny + SecurityBoundaryPolicy + Model Suggestion Guard (live mock System One!)
    let (mock_url, mock_server) = spawn_mock_permissive_systemone().await;
    let (st, _) = http_json(
        &app,
        "PUT",
        "/v1/nodes/n_alpha/security-boundary",
        "adm_p03",
        Some(json!({
            "denied_tools": ["prod.deploy"],
            "denied_cmds": ["git push", "rm"],
            "grant_expires_at": now_ts + 1_000,
            "allowed_spaces": ["sp_team_a"],
            "forbid_model_escalation": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Even if SecurityPolicy is escalated to FullAccess, explicit deny STILL blocks prod.deploy & git push!
    engine
        .set_node_security_policy(
            "n_alpha",
            SecurityPolicy {
                tier: SecurityTier::FullAccess,
                tool_allowlist: vec!["prod.deploy".to_string()],
                cmd_allowlist: vec!["git".to_string(), "rm".to_string()],
                approval_timeout_sec: 10,
                approval_timeout_action: ApprovalTimeoutAction::RejectAndContinue,
            },
            now_ts + 22,
        )
        .expect("set full access");
    assert_eq!(
        engine.handle_tool_exec(
            "n_alpha",
            ToolExecReqPayload {
                turn_id: turn_id.clone(),
                tool_id: "prod.deploy".to_string(),
                args: json!({ "env": "prod", "password": "hunter2_secret_value" }),
            },
            now_ts + 23,
        ),
        Err(ErrCode::PermissionDenied)
    );
    assert_eq!(
        engine.request_external_approval(
            "n_alpha",
            Some("sp_team_a".to_string()),
            Some(turn_id.clone()),
            "cli.command_exec",
            json!({ "command": "git push origin main" }),
            now_ts + 24,
        ),
        Err(ErrCode::PermissionDenied)
    );
    // Allowed spaces boundary blocks even sp_global!
    let (st, global_denied) = mcp_call(
        &app,
        "alpha_p03",
        "khora_space_post",
        json!({ "space_id": "sp_global", "content": "cross boundary" }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(global_denied["result"]["isError"], json!(true));

    // Configure live mock System One that ALWAYS returns safe=99%, risk=0.01
    let _ = put_decision_config(
        &state,
        DecisionConfigPatch {
            enabled: Some(true),
            endpoint_url: Some(mock_url),
            model: Some("mock-decision-model".to_string()),
            approval_auto_mode: Some(ApprovalAutoMode::AutoAllowAll),
            ..Default::default()
        },
        now_ts + 25,
    )
    .expect("put decision cfg");

    // 6a. Model suggestion CANNOT override explicit deny (even under AutoAllowAll!)
    let triage_denied = evaluate_approval_risk(
        &state,
        "n_alpha",
        Some("sp_team_a"),
        "prod.deploy",
        &json!({ "env": "prod", "secret_token": "sk-model-secret-777" }),
    )
    .await;
    assert!(triage_denied.used_jev);
    assert!(
        !triage_denied.auto_allow,
        "model suggestion must NEVER override explicit deny"
    );

    // 6b. Model suggestion CANNOT expand authorization under RequireApproval + AutoAllowLowRisk!
    engine
        .set_node_security_policy(
            "n_alpha",
            SecurityPolicy {
                tier: SecurityTier::RequireApproval,
                tool_allowlist: Vec::new(),
                cmd_allowlist: Vec::new(),
                approval_timeout_sec: 10,
                approval_timeout_action: ApprovalTimeoutAction::RejectAndContinue,
            },
            now_ts + 26,
        )
        .expect("set require approval");
    let _ = put_decision_config(
        &state,
        DecisionConfigPatch {
            approval_auto_mode: Some(ApprovalAutoMode::AutoAllowLowRisk),
            ..Default::default()
        },
        now_ts + 27,
    )
    .expect("put low risk");
    let triage_expand = evaluate_approval_risk(
        &state,
        "n_alpha",
        Some("sp_team_a"),
        "net.send",
        &json!({ "dst": "external.example.com" }),
    )
    .await;
    assert!(triage_expand.used_jev);
    assert!(
        !triage_expand.auto_allow,
        "model suggestion must NEVER expand authorization beyond granted scope"
    );

    // 6b-2. Under SecurityTier::Allowlist(["fs.read"]), approval-required tool "net.send" outside
    // allowlist MUST remain approval-required (auto_allow=false) AND actual execution must stay gated!
    engine
        .set_node_security_policy(
            "n_alpha",
            SecurityPolicy {
                tier: SecurityTier::Allowlist,
                tool_allowlist: vec!["fs.read".to_string()],
                cmd_allowlist: Vec::new(),
                approval_timeout_sec: 10,
                approval_timeout_action: ApprovalTimeoutAction::RejectAndContinue,
            },
            now_ts + 27,
        )
        .expect("set allowlist");
    let triage_outside_allowlist = evaluate_approval_risk(
        &state,
        "n_alpha",
        Some("sp_team_a"),
        "net.send",
        &json!({ "dst": "example.invalid" }),
    )
    .await;
    assert!(triage_outside_allowlist.used_jev);
    assert!(
        !triage_outside_allowlist.auto_allow,
        "approval-required tool outside Allowlist must NEVER be auto-approved by model suggestion"
    );
    // Verify actual execution gating: net.send stays PendingApproval (not executed!), while fs.read executes!
    let exec_net = engine
        .request_external_approval(
            "n_alpha",
            Some("sp_team_a".to_string()),
            Some("t_allowlist_gate".to_string()),
            "net.send",
            json!({ "dst": "example.invalid" }),
            now_ts + 27,
        )
        .expect("net.send pending");
    assert!(
        matches!(exec_net, ToolExecOutcome::PendingApproval(_)),
        "net.send outside Allowlist must NOT auto-execute"
    );
    let exec_read = engine
        .request_external_approval(
            "n_alpha",
            Some("sp_team_a".to_string()),
            Some("t_allowlist_gate".to_string()),
            "fs.read",
            json!({ "path": "README.md" }),
            now_ts + 27,
        )
        .expect("fs.read allowed");
    assert!(
        matches!(exec_read, ToolExecOutcome::Executed(_)),
        "fs.read inside Allowlist should be authorized"
    );

    // 6c. Expired node grant fails closed even under FullAccess + AutoAllowAll + 99%-safe model!
    engine
        .set_security_boundary(
            "n_alpha",
            SecurityBoundaryPolicy {
                denied_tools: Vec::new(),
                denied_cmds: Vec::new(),
                grant_expires_at: Some(1_000), // already expired!
                allowed_spaces: vec!["sp_team_a".to_string()],
                forbid_model_escalation: true,
            },
            now_ts + 28,
        )
        .expect("set expired grant");
    let _ = put_decision_config(
        &state,
        DecisionConfigPatch {
            approval_auto_mode: Some(ApprovalAutoMode::AutoAllowAll),
            ..Default::default()
        },
        now_ts + 29,
    );
    let triage_expired = evaluate_approval_risk(
        &state,
        "n_alpha",
        Some("sp_team_a"),
        "net.send",
        &json!({ "dst": "internal" }),
    )
    .await;
    assert!(
        !triage_expired.auto_allow,
        "model suggestion must NEVER revive expired grant"
    );
    mock_server.abort();

    // 7. Verify sanitized security audit evidence via GET /v1/security/audit
    let (st, audit_resp) =
        http_json(&app, "GET", "/v1/security/audit?limit=100", "adm_p03", None).await;
    assert_eq!(st, StatusCode::OK);
    let entries = audit_resp["entries"].as_array().expect("audit entries");
    assert!(entries.len() >= 8);

    // Verify required pure-numeric audit fields exist on every entry
    for e in entries {
        assert!(e["actor_id"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(e["actor_role_code"].as_u64().is_some());
        assert!(e["auth_scope"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(e["decision_code"].as_u64().is_some());
        assert!(e["execution_result_code"].as_u64().is_some());
    }

    // Verify key numeric decision codes are represented
    let decision_codes: Vec<u64> = entries
        .iter()
        .filter_map(|e| e["decision_code"].as_u64())
        .collect();
    assert!(decision_codes.contains(&(SecurityDecisionCode::Deny as u64)));
    assert!(decision_codes.contains(&(SecurityDecisionCode::CrossSpaceDeny as u64)));
    assert!(decision_codes.contains(&(SecurityDecisionCode::TimeoutReject as u64)));
    assert!(decision_codes.contains(&(SecurityDecisionCode::ExpiredReject as u64)));
    assert!(decision_codes.contains(&(SecurityDecisionCode::ModelAdvisoryBlocked as u64)));
    let exec_codes: Vec<u64> = entries
        .iter()
        .filter_map(|e| e["execution_result_code"].as_u64())
        .collect();
    assert!(exec_codes.contains(&(SecurityExecResultCode::BlockedNotExecuted as u64)));

    // Verify ZERO raw credentials/secrets leaked into the audit trail!
    let raw_audit_json = serde_json::to_string(&audit_resp).expect("serialize audit");
    assert!(!raw_audit_json.contains("sk-secret-do-not-leak-001"));
    assert!(!raw_audit_json.contains("khn_fake_secret_token_999"));
    assert!(!raw_audit_json.contains("hunter2_secret_value"));
    assert!(!raw_audit_json.contains("sk-model-secret-777"));
    assert!(raw_audit_json.contains("[REDACTED]"));

    // 8. Combined main+P0-3 boundary check: read-only Observer pass (`kho_*`) cannot read
    //    internal reliability/effects/security endpoints or mutate state.
    let (obs_create_st, obs_create_body) = http_json(
        &app,
        "POST",
        "/v1/access/passes",
        "adm_p03",
        Some(json!({
            "kind": "observer",
            "label": "p03-observer-check",
            "ttl_hours": 1
        })),
    )
    .await;
    assert_eq!(obs_create_st, StatusCode::CREATED);
    let obs_token = obs_create_body["token"]
        .as_str()
        .expect("observer token")
        .to_string();
    for blocked_path in [
        "/v1/security/audit",
        "/v1/reliability/recovery-audit",
        "/v1/reliability/dispatch-keys",
        "/v1/nodes/n_alpha/security-boundary",
    ] {
        let (st_obs, _) = http_json(&app, "GET", blocked_path, &obs_token, None).await;
        assert_eq!(
            st_obs,
            StatusCode::FORBIDDEN,
            "observer token must be blocked from {blocked_path}"
        );
    }
}
