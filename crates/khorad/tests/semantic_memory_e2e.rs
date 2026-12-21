//! End-to-end Mock HTTP test verifying HubEngine sleep consolidation (`OpenAiCompatConsolidator`)
//! and optional semantic embedding recall (`OpenAiCompatEmbedder`) gated strictly by Bit 4
//! (`SLEEP_CONSOLIDATION`) and `LifecycleState::Sleeping (5)`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use khora_core::HubEngine;
use khora_memory::{
    ConsolidatorConfig, EmbedderConfig, OpenAiCompatConsolidator, OpenAiCompatEmbedder,
};
use khora_proto::{
    ClientInputPayload, CorePayload, EmpiricalStats, FeatureFlags, GovPolicy, LifecycleState,
    NodeContract, NodeKind, NodeMeta, ReasonCode, RegisterPayload, Space, SpaceType,
    StateChangePayload, TurnDonePayload, UsageStats,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn mock_semantic_vector(text: &str) -> Vec<f32> {
    let lower = text.to_lowercase();
    if lower.contains("pg_pool") || lower.contains("database") || lower.contains("sql_outage") {
        vec![1.0, 0.0, 0.0]
    } else {
        vec![0.0, 1.0, 0.0]
    }
}

fn make_node_meta(node_id: &str, flags: FeatureFlags) -> NodeMeta {
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags: flags,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 16_000,
            protocol_caps: 3,
            allowed_tools: Vec::new(),
            approval_required_tools: Vec::new(),
            idle_sleep_sec: 60,
            token_budget_daily: 100_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload::default(),
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hub_sleep_consolidation_bit4_triggers_openai_consolidator_and_semantic_recall()
-> TestResult {
    let consolidator_calls = Arc::new(AtomicUsize::new(0));
    let embed_calls = Arc::new(AtomicUsize::new(0));

    let c_ref = Arc::clone(&consolidator_calls);
    let e_ref = Arc::clone(&embed_calls);

    let mock_app = Router::new()
        .route(
            "/v1/chat/completions",
            post(move |Json(_body): Json<Value>| {
                let c_ref = Arc::clone(&c_ref);
                async move {
                    c_ref.fetch_add(1, Ordering::Relaxed);
                    (
                        StatusCode::OK,
                        Json(json!({
                            "choices": [{
                                "message": {
                                    "role": "assistant",
                                    "content": "{\"cards\":[{\"summary\":\"pg_pool tuned to 64\",\"entity_ids\":[\"sp_sem\"],\"source_event_ids\":[],\"importance\":0.9}]}"
                                }
                            }]
                        })),
                    )
                }
            }),
        )
        .route(
            "/v1/embeddings",
            post(move |Json(body): Json<Value>| {
                let e_ref = Arc::clone(&e_ref);
                async move {
                    e_ref.fetch_add(1, Ordering::Relaxed);
                    let input = body["input"].as_str().unwrap_or("");
                    (
                        StatusCode::OK,
                        Json(json!({
                            "data": [{ "index": 0, "embedding": mock_semantic_vector(input) }]
                        })),
                    )
                }
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_app).await;
    });

    let consolidator = Arc::new(OpenAiCompatConsolidator::new(ConsolidatorConfig::new(
        format!("http://{addr}"),
        "mini-consolidator",
        Some("sk-cons".to_string()),
    ))?);
    let embedder = Arc::new(OpenAiCompatEmbedder::new(EmbedderConfig::new(
        format!("http://{addr}"),
        "mini-embed",
        Some("sk-emb".to_string()),
    ))?);

    let engine = HubEngine::new()?
        .with_consolidator(consolidator)
        .with_embedder(embedder)?;

    // Node 1: Bit 4 disabled; Node 2: Bit 4 enabled.
    engine
        .nodes()
        .upsert_profile(make_node_meta("n_plain", FeatureFlags::AUTO_SLEEP))?;
    engine.nodes().upsert_profile(make_node_meta(
        "n_sleep",
        FeatureFlags::AUTO_SLEEP | FeatureFlags::SLEEP_CONSOLIDATION,
    ))?;

    engine.create_space(Space {
        space_id: "sp_sem".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::SteppedTurn,
        member_ids: vec!["n_plain".to_string(), "n_sleep".to_string()],
        shared_mem_scope_id: "mem_sp_sem".to_string(),
        stage_hint: None,
        max_turns: 20,
        token_budget_cap: 100_000,
        on_close_archive_mode: 0,
    })?;

    for node_id in ["n_plain", "n_sleep"] {
        engine.handle_node_register(
            RegisterPayload {
                node_id: node_id.to_string(),
                node_kind: NodeKind::ApiShell,
                cached_meta_version: 0,
                local_tools: Vec::new(),
                quota_ratio: 1.0,
                load_ratio: 0.0,
                security_policy: None,
            },
            100,
        )?;
    }

    // Run a turn on n_plain and put it to sleep -> Bit 4 is OFF, so 0 consolidator HTTP calls.
    let d1 = engine.submit_client_input(
        "client_1",
        ClientInputPayload {
            space_id: "sp_sem".to_string(),
            target_node_id: Some("n_plain".to_string()),
            input_type: 0,
            content: "check status".to_string(),
        },
        101,
    )?;
    engine.handle_turn_done(
        "n_plain",
        TurnDonePayload {
            turn_id: d1.payload.turn_id,
            status_code: 0,
            output: "all ok".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
        102,
    )?;
    engine.handle_node_state_change(
        StateChangePayload {
            node_id: "n_plain".to_string(),
            space_id: None,
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Sleeping,
            reason_code: ReasonCode::IdleTimeout,
            turn_id: None,
        },
        103,
    )?;
    assert_eq!(consolidator_calls.load(Ordering::Relaxed), 0);

    // Run a turn on n_sleep (Bit 4 ON) -> still 0 consolidator calls while awake!
    let d2 = engine.submit_client_input(
        "client_1",
        ClientInputPayload {
            space_id: "sp_sem".to_string(),
            target_node_id: Some("n_sleep".to_string()),
            input_type: 0,
            content: "investigate connection limit".to_string(),
        },
        104,
    )?;
    engine.handle_turn_done(
        "n_sleep",
        TurnDonePayload {
            turn_id: d2.payload.turn_id,
            status_code: 0,
            output: "raised pool cap to 64".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
        105,
    )?;
    assert_eq!(consolidator_calls.load(Ordering::Relaxed), 0);

    // Transition n_sleep into Sleeping(5) -> triggers OpenAiCompatConsolidator + card embedding!
    engine.handle_node_state_change(
        StateChangePayload {
            node_id: "n_sleep".to_string(),
            space_id: None,
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Sleeping,
            reason_code: ReasonCode::IdleTimeout,
            turn_id: None,
        },
        106,
    )?;
    assert_eq!(consolidator_calls.load(Ordering::Relaxed), 1);
    assert!(embed_calls.load(Ordering::Relaxed) >= 1);

    // Subsequent dispatch wakes n_sleep with zero-lexical-overlap query "sql_outage" ->
    // semantic vector similarity recalls the sleep-distilled "pg_pool tuned to 64" card!
    let d3 = engine.submit_client_input(
        "client_1",
        ClientInputPayload {
            space_id: "sp_sem".to_string(),
            target_node_id: Some("n_sleep".to_string()),
            input_type: 0,
            content: "sql_outage".to_string(),
        },
        107,
    )?;
    assert!(
        d3.payload
            .recalled_cards
            .iter()
            .any(|c| c.summary == "pg_pool tuned to 64"),
        "expected semantic recall of sleep-consolidated card, got: {:?}",
        d3.payload.recalled_cards
    );

    srv.abort();
    Ok(())
}
