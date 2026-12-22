use std::collections::BTreeMap;
use std::sync::Arc;

use axum::routing::post;
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use khora_core::HubEngine;
use khora_proto::{
    CorePayload, Envelope, FeatureFlags, GovPolicy, NodeContract, NodeKind, NodeMeta, OpCode,
    PROTOCOL_VERSION, RegisterPayload, SecurityPolicy, SecurityTier, Space, SpaceType, TokenRole,
};
use khorad::{HubState, TokenStore, build_router};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

/// In-process mock `/v1/systemone` server speaking the exact Generic System One JSON schema.
async fn spawn_mock_systemone() -> String {
    let app = Router::new().route(
        "/v1/systemone",
        post(|Json(body): Json<Value>| async move {
            let model = body
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("decision-model");
            let state_str = body.get("state").map(|v| v.to_string()).unwrap_or_default();
            let qmap = body
                .get("questions")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();

            let mut answers = serde_json::Map::new();
            for (k, _v) in &qmap {
                let ans = match k.as_str() {
                    "is_engineering_task" => json!({ "noul": 0.96 }),
                    "route_target" => json!({
                        "choice": "coder_agent",
                        "confidence": 0.95,
                        "probabilities": { "coder_agent": 0.95, "ops_agent": 0.05 }
                    }),
                    "complexity" => json!({
                        "score": 1.85,
                        "confidence": 0.91,
                        "probabilities": { "0": 0.02, "1": 0.11, "2": 0.87 }
                    }),
                    "intent" => json!({
                        "choice": "direct_chat",
                        "confidence": 0.93,
                        "probabilities": { "direct_chat": 0.93, "create_goal": 0.05, "world_status": 0.02 }
                    }),
                    "target_node" | "best_node" => {
                        let winner = if state_str.to_ascii_lowercase().contains("android")
                            || state_str.to_ascii_lowercase().contains("apk")
                        {
                            "n_android_qa"
                        } else {
                            "n_rust_dev"
                        };
                        json!({
                            "choice": winner,
                            "confidence": 0.94,
                            "probabilities": { winner: 0.94 }
                        })
                    }
                    "effort_level" => json!({
                        "score": 1.6,
                        "confidence": 0.88
                    }),
                    "risk_level" => {
                        if state_str.contains("rm -rf") || state_str.contains("drop_prod") {
                            json!({ "score": 1.95, "confidence": 0.97 })
                        } else {
                            json!({ "score": 0.15, "confidence": 0.95 })
                        }
                    }
                    "safe_auto_allow" => {
                        if state_str.contains("rm -rf") || state_str.contains("drop_prod") {
                            json!({ "noul": 0.03 })
                        } else {
                            json!({ "noul": 0.96 })
                        }
                    }
                    "worth_persisting" => {
                        if state_str.contains("ok done") {
                            json!({ "noul": 0.12 })
                        } else {
                            json!({ "noul": 0.94 })
                        }
                    }
                    "importance_tier" => {
                        if state_str.contains("ok done") {
                            json!({ "score": 0.15, "confidence": 0.92 })
                        } else {
                            json!({ "score": 1.85, "confidence": 0.91 })
                        }
                    }
                    _ => json!({ "noul": 0.5 }),
                };
                answers.insert(k.clone(), ans);
            }

            Json(json!({
                "id": "sys-mock-001",
                "model": model,
                "object": "decision.completion",
                "answers": answers,
                "usage": { "prompt_tokens": 42, "output_tokens": 0, "total_tokens": 42 }
            }))
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}/v1/systemone")
}

async fn connect_ws_node(hub_addr: &str, node_id: &str, token: &str) {
    let ws_url = format!("ws://{hub_addr}/v1/ws/node");
    let mut req = ws_url.into_client_request().expect("ws req");
    req.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {token}")).expect("hdr"),
    );
    let (mut stream, _) = tokio_tungstenite::connect_async(req)
        .await
        .expect("ws connect");
    let reg = Envelope {
        v: PROTOCOL_VERSION,
        op: OpCode::NodeRegister,
        seq: 1,
        ref_seq: None,
        ts: 1_797_850_000,
        p: serde_json::to_value(RegisterPayload {
            node_id: node_id.to_string(),
            node_kind: NodeKind::ExternalAdapter,
            cached_meta_version: 0,
            local_tools: vec![],
            quota_ratio: 1.0,
            load_ratio: 0.0,
            security_policy: Some(SecurityPolicy {
                tier: SecurityTier::RequireApproval,
                tool_allowlist: vec![],
                cmd_allowlist: vec![],
                approval_timeout_sec: 5,
                approval_timeout_action: khora_proto::ApprovalTimeoutAction::RejectAndContinue,
            }),
        })
        .expect("reg json"),
    };
    stream
        .send(Message::Text(serde_json::to_string(&reg).expect("ser").into()))
        .await
        .expect("send reg");
    let _welcome = stream.next().await.expect("welcome frame");
    tokio::spawn(async move {
        while let Some(Ok(_)) = stream.next().await {}
    });
}

fn make_node_meta(node_id: &str, cap_note: &str, essence: &str) -> NodeMeta {
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: khora_proto::LifecycleState::Offline,
        reason_code: khora_proto::ReasonCode::Normal,
        feature_flags: FeatureFlags::empty(),
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 32_000,
            protocol_caps: 0,
            allowed_tools: vec![],
            approval_required_tools: vec!["cli.command_exec".to_string()],
            idle_sleep_sec: 0,
            token_budget_daily: 0,
        },
        empirical: Default::default(),
        core_payload: CorePayload {
            essence: essence.to_string(),
            samples: vec![],
        },
        metrics: BTreeMap::new(),
        metric_rules: vec![],
        runtime_control: None,
        capability_note: Some(cap_note.to_string()),
    }
}

#[tokio::test]
async fn generic_systemone_end_to_end_covers_all_five_decision_points() {
    let mock_url = spawn_mock_systemone().await;

    let engine = Arc::new(HubEngine::new().expect("engine"));
    engine
        .upsert_node_meta(make_node_meta(
            "n_rust_dev",
            "Rust backend systems",
            "Rust kernel engineer",
        ))
        .expect("n1");
    engine
        .upsert_node_meta(make_node_meta(
            "n_android_qa",
            "Android APK build and ADB testing",
            "Android QA engineer",
        ))
        .expect("n2");
    engine
        .create_space(Space {
            space_id: "sp_global".to_string(),
            space_type: SpaceType::GlobalPublic,
            gov_policy: GovPolicy::SteppedTurn,
            member_ids: vec!["n_rust_dev".to_string(), "n_android_qa".to_string()],
            shared_mem_scope_id: "sp_global".to_string(),
            stage_hint: None,
            max_turns: 20,
            token_budget_cap: 0,
            on_close_archive_mode: 0,
        })
        .expect("space");

    let tokens = Arc::new(TokenStore::new());
    tokens
        .insert_token("kha_test_admin", "admin_0", TokenRole::Admin)
        .expect("adm");
    tokens
        .insert_token("khn_rust", "n_rust_dev", TokenRole::Node)
        .expect("n1 tok");
    tokens
        .insert_token("khn_android", "n_android_qa", TokenRole::Node)
        .expect("n2 tok");

    let state = Arc::new(HubState::new(engine, tokens));
    let app = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind hub");
    let addr = listener.local_addr().expect("hub addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let base = format!("http://{addr}");

    connect_ws_node(&addr.to_string(), "n_rust_dev", "khn_rust").await;
    connect_ws_node(&addr.to_string(), "n_android_qa", "khn_android").await;

    let http = reqwest::Client::new();

    // 1. Configure JEV via PUT /v1/world/decision & verify secret masking + live test probe
    let put_res: Value = http
        .put(format!("{base}/v1/world/decision"))
        .bearer_auth("kha_test_admin")
        .json(&json!({
            "enabled": true,
            "endpoint_url": mock_url,
            "model": "decision-model",
            "api_key": "sk-test-secret",
            "approval_auto_mode": "auto_allow_low_risk"
        }))
        .send()
        .await
        .expect("put decision")
        .json()
        .await
        .expect("put json");
    assert_eq!(put_res["ok"], json!(true));
    assert_eq!(put_res["config"]["has_api_key"], json!(true));
    assert!(put_res["config"].get("api_key").is_none());

    let test_res: Value = http
        .post(format!("{base}/v1/world/decision/test"))
        .bearer_auth("kha_test_admin")
        .json(&json!({}))
        .send()
        .await
        .expect("test decision")
        .json()
        .await
        .expect("test json");
    assert_eq!(test_res["ok"], json!(true));
    assert_eq!(test_res["answers"]["route_target"]["choice"], json!("coder_agent"));

    // 2. Decision Point 1: HTTP /v1/input auto-routing without target_node_id
    let route_ack: Value = http
        .post(format!("{base}/v1/input"))
        .bearer_auth("kha_test_admin")
        .json(&json!({
            "space_id": "sp_global",
            "input_type": 0,
            "content": "Please build the Android APK and run ADB connectivity tests"
        }))
        .send()
        .await
        .expect("post input")
        .json()
        .await
        .expect("ack json");
    assert_eq!(route_ack["node_id"], json!("n_android_qa"));

    // 3. Decision Point 3: auto_allow_low_risk approves safe read-only tool
    let safe_apr: Value = http
        .post(format!("{base}/v1/approvals/request"))
        .bearer_auth("khn_rust")
        .json(&json!({
            "space_id": "sp_global",
            "tool_id": "cli.command_exec",
            "args": { "command": "git status" }
        }))
        .send()
        .await
        .expect("safe approval")
        .json()
        .await
        .expect("safe json");
    assert_eq!(safe_apr["behavior"], json!("allow"));
    assert_eq!(safe_apr["auto_approved"], json!(true));

    // Switch to auto_allow_all (unattended mode) -> approves even high-risk command without blocking
    let _ = http
        .put(format!("{base}/v1/world/decision"))
        .bearer_auth("kha_test_admin")
        .json(&json!({ "approval_auto_mode": "auto_allow_all" }))
        .send()
        .await
        .expect("put auto_allow_all");
    let full_apr: Value = http
        .post(format!("{base}/v1/approvals/request"))
        .bearer_auth("khn_rust")
        .json(&json!({
            "space_id": "sp_global",
            "tool_id": "cli.command_exec",
            "args": { "command": "rm -rf ./tmp_build" }
        }))
        .send()
        .await
        .expect("full approval")
        .json()
        .await
        .expect("full json");
    assert_eq!(full_apr["behavior"], json!("allow"));
    assert_eq!(full_apr["decision_triage"]["mode"], json!("auto_allow_all"));

    // 4. Decision Point 4: Unassigned Ready subtask matched to specialist node
    let goal: Value = http
        .post(format!("{base}/v1/goals"))
        .bearer_auth("kha_test_admin")
        .json(&json!({
            "space_id": "sp_global",
            "objective": "Ship Android client verification"
        }))
        .send()
        .await
        .expect("create goal")
        .json()
        .await
        .expect("goal json");
    let goal_id = goal["goal_id"].as_str().expect("goal_id");
    let _ = http
        .post(format!("{base}/v1/goals/{goal_id}/subtasks"))
        .bearer_auth("kha_test_admin")
        .json(&json!({
            "content": "Compile Android APK and run device smoke test",
            "depends_on": []
        }))
        .send()
        .await
        .expect("add subtask");
    let advanced: Value = http
        .post(format!("{base}/v1/goals/{goal_id}/advance"))
        .bearer_auth("kha_test_admin")
        .send()
        .await
        .expect("advance goal")
        .json()
        .await
        .expect("advanced json");
    assert_eq!(
        advanced["subtasks"][0]["owner_node_id"],
        json!("n_android_qa")
    );

    // 5. Decision Point 5: MCP khora_mem_write calibrates noisy chatter to ColdArchive
    let mcp_res: Value = http
        .post(format!("{base}/v1/mcp"))
        .bearer_auth("khn_rust")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "khora_mem_write",
                "arguments": {
                    "mem_scope": 0,
                    "summary": "ok done",
                    "entity_ids": ["misc"]
                }
            }
        }))
        .send()
        .await
        .expect("mcp mem_write")
        .json()
        .await
        .expect("mcp json");
    let text_payload = mcp_res["result"]["content"][0]["text"]
        .as_str()
        .expect("mcp text");
    let write_obj: Value = serde_json::from_str(text_payload).expect("write json");
    let card_id = write_obj["card_id"].as_str().expect("card_id");
    let cards_resp: Value = http
        .get(format!("{base}/v1/memory/cards?include_cold=true"))
        .bearer_auth("kha_test_admin")
        .send()
        .await
        .expect("list cards")
        .json()
        .await
        .expect("cards json");
    let cards = cards_resp["cards"].as_array().expect("cards array");
    let written = cards
        .iter()
        .find(|c| c["card_id"] == json!(card_id))
        .expect("card found");
    assert_eq!(written["mem_tier"], json!(2));

    // 6. Audit ledger captured all decision points
    let audit: Value = http
        .get(format!("{base}/v1/world/decision/audit"))
        .bearer_auth("kha_test_admin")
        .send()
        .await
        .expect("audit")
        .json()
        .await
        .expect("audit json");
    let entries = audit["entries"].as_array().expect("entries");
    assert!(entries.len() >= 5);
    assert!(entries.iter().any(|e| e["decision_point"] == "inbound_route"));
    assert!(entries.iter().any(|e| e["decision_point"] == "approval_triage"));
    assert!(entries.iter().any(|e| e["decision_point"] == "subtask_matching"));
    assert!(entries.iter().any(|e| e["decision_point"] == "memory_admission"));

    // 7. JEV cost accounting: tracked as engine service (sys_decision_engine), never as an Agent node
    let listed_nodes: Vec<Value> = http
        .get(format!("{base}/v1/nodes"))
        .bearer_auth("kha_test_admin")
        .send()
        .await
        .expect("list nodes")
        .json()
        .await
        .expect("nodes json");
    assert!(
        !listed_nodes
            .iter()
            .any(|n| n["node_id"] == json!("sys_decision_engine")),
        "sys_decision_engine must never appear in /v1/nodes"
    );

    let price_res = http
        .put(format!("{base}/v1/nodes/sys_decision_engine/pricing"))
        .bearer_auth("kha_test_admin")
        .json(&json!({
            "base_in_micros_per_1m": 10_000_000u64,
            "base_cached_in_micros_per_1m": 2_000_000u64,
            "base_out_micros_per_1m": 0u64
        }))
        .send()
        .await
        .expect("put sys_decision_engine pricing");
    assert!(price_res.status().is_success());

    let usage: Value = http
        .get(format!("{base}/v1/world/usage?granularity=hour&count=12"))
        .bearer_auth("kha_test_admin")
        .send()
        .await
        .expect("get world usage")
        .json()
        .await
        .expect("usage json");
    let sys_node = usage["nodes"]
        .as_array()
        .expect("usage nodes array")
        .iter()
        .find(|n| n["node_id"] == json!("sys_decision_engine"))
        .expect("sys_decision_engine present in /v1/world/usage");
    assert_eq!(sys_node["is_system_service"], json!(true));
    assert!(sys_node["window_turns"].as_u64().unwrap_or(0) >= 5);
    assert!(sys_node["window_in_tokens"].as_u64().unwrap_or(0) >= 210);
    assert!(sys_node["window_cost_usd"].as_f64().unwrap_or(0.0) > 0.0);
    assert!(usage["totals"]["estimated_cost_usd"].as_f64().unwrap_or(0.0) > 0.0);

    let guardrails: Value = http
        .get(format!("{base}/v1/world/guardrails"))
        .bearer_auth("kha_test_admin")
        .send()
        .await
        .expect("get guardrails")
        .json()
        .await
        .expect("guardrails json");
    assert!(guardrails["total_in_tokens"].as_u64().unwrap_or(0) >= 210);
    assert!(guardrails["total_cost_usd"].as_f64().unwrap_or(0.0) > 0.0);
}
