//! End-to-end integration tests for `khora-node`:
//! 1. Real `khorad` + `khora-node` with mock `LlmProvider` enforcing immutable prefix order & `op=105` hot refresh.
//! 2. Quota exhaustion triggering `op=104(next_state=1, reason_code=201)` -> Client B receives `401(reason=201)` -> subsequent dispatch fails with `3002`.
//! 3. `OpenAiCompatProvider` against a local mock axum HTTP server handling both `200 OK` and `402` quota exhaustion.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use axum::routing::post;
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use khora_core::HubEngine;
use khora_node::{
    ANTHROPIC_API_VERSION, AnthropicProvider, ChatMessage, LlmProvider, LlmResponse, LlmToolCall,
    LocalNodeEntry, LocalToolExecutor, NodeConfig, NodeError, NodesBundleConfig,
    OpenAiCompatProvider, PlatformPreset, ProviderError, ProviderFuture, ProviderSpec,
    ReconnectPolicy, WireFormat, build_provider, run_node, run_node_with_reconnect,
    run_node_with_tools, run_nodes_bundle,
};
use khora_proto::{
    AckPayload, ApprovalDecision, ApprovalDecisionPayload, ApprovalPendingPayload,
    ClientInputPayload, CorePayload, EmpiricalStats, Envelope, ErrCode, ErrorBody, FeatureFlags,
    GovPolicy, LifecycleState, MetaSyncPayload, NodeContract, NodeMeta, OpCode, PROTOCOL_VERSION,
    PhaseCode, ReasonCode, Space, SpaceType, StateChangePayload, StreamEventKind, TokenRole,
    TurnStreamPayload, UsageStats,
};
use khorad::{HubState, TokenStore, build_router};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type WsClient = WebSocketStream<MaybeTlsStream<TcpStream>>;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const NODE_TOKEN: &str = "node_e2e_secret_1";
const CLIENT_TOKEN: &str = "node_e2e_client_2";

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

async fn spawn_node_hub() -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(NODE_TOKEN, "node_api", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_b", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    engine.nodes().upsert_profile(NodeMeta {
        node_id: "node_api".to_string(),
        meta_version: 2,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::AUTO_SLEEP,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 32_000,
            protocol_caps: 3,
            allowed_tools: vec!["fs.read".to_string()],
            approval_required_tools: vec!["net.send".to_string()],
            idle_sleep_sec: 900,
            token_budget_daily: 50_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: "ESSENCE_V2".to_string(),
            samples: vec!["SAMPLE_V2_A".to_string()],
        },
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    })?;

    engine.create_space(Space {
        space_id: "sp_07".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::SteppedTurn,
        member_ids: vec!["node_api".to_string()],
        shared_mem_scope_id: "mem_sp_07".to_string(),
        stage_hint: Some("stage_node_e2e".to_string()),
        max_turns: 20,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    })?;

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

async fn connect_ws(addr: SocketAddr, path: &str, token: &str) -> TestResult<WsClient> {
    let url = format!("ws://{addr}{path}");
    let mut req = url.into_client_request()?;
    req.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {token}"))?,
    );
    let (stream, _) = tokio_tungstenite::connect_async(req).await?;
    Ok(stream)
}

async fn send_ws_envelope<T: Serialize>(
    ws: &mut WsClient,
    op: OpCode,
    seq: u64,
    payload: &T,
) -> TestResult {
    let env = Envelope {
        v: PROTOCOL_VERSION,
        op,
        seq,
        ref_seq: None,
        ts: 1_796_230_000,
        p: serde_json::to_value(payload)?,
    };
    let wire = serde_json::to_string(&env)?;
    ws.send(Message::Text(wire.into())).await?;
    Ok(())
}

async fn recv_ws_envelope(ws: &mut WsClient) -> TestResult<Envelope> {
    let frame = timeout(Duration::from_secs(5), async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(text))) => return Ok::<String, String>(text.to_string()),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(other)) => return Err(format!("unexpected_ws_frame:{other:?}")),
                Some(Err(err)) => return Err(format!("ws_err:{err}")),
                None => return Err("ws_closed".to_string()),
            }
        }
    })
    .await
    .map_err(|_| "ws_recv_timeout")??;

    Ok(serde_json::from_str(&frame)?)
}

struct RecordingMockProvider {
    recorded: Arc<Mutex<Vec<Vec<ChatMessage>>>>,
    fail_with_quota: bool,
    tokens_per_call: u64,
}

impl LlmProvider for RecordingMockProvider {
    fn complete<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        _turn_token_budget: u64,
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        let recorded = Arc::clone(&self.recorded);
        let fail_with_quota = self.fail_with_quota;
        let tokens_per_call = self.tokens_per_call;
        Box::pin(async move {
            if let Ok(mut guard) = recorded.lock() {
                guard.push(messages.clone());
            }
            if fail_with_quota {
                return Err(ProviderError::QuotaExhausted);
            }
            let prefix = messages.first().map_or("", |m| m.content.as_str());
            let user = messages.last().map_or("", |m| m.content.as_str());
            Ok(LlmResponse {
                output: format!("{prefix}|{user}"),
                chunks: vec![format!("{prefix}|{user}")],
                reasoning: None,
                usage: UsageStats {
                    in_tokens: tokens_per_call / 2,
                    cached_in_tokens: tokens_per_call / 4,
                    out_tokens: tokens_per_call / 2,
                    latency_ms: 8,
                },
                tool_calls: Vec::new(),
            })
        })
    }
}

#[tokio::test]
async fn node_enforces_immutable_prefix_order_and_meta_sync_hot_refresh() -> TestResult {
    let hub = spawn_node_hub().await?;
    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    let recorded = Arc::new(Mutex::new(Vec::new()));
    let provider = Arc::new(RecordingMockProvider {
        recorded: Arc::clone(&recorded),
        fail_with_quota: false,
        tokens_per_call: 40,
    });

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let cfg = NodeConfig::new(
        format!("ws://{}/v1/ws/node", hub.addr),
        "node_api",
        NODE_TOKEN,
    );
    let node_task = tokio::spawn(async move {
        run_node(cfg, provider, async {
            let _ = shutdown_rx.await;
        })
        .await
    });

    // Wait for registration broadcast op=401 (0 -> 2)
    let reg_bcast = recv_ws_envelope(&mut client_ws).await?;
    assert_eq!(reg_bcast.op, OpCode::NodeStateBroadcast);

    // Turn 1 with cached core_payload v2
    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        1,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_api".to_string()),
            input_type: 0,
            content: "turn_one".to_string(),
        },
    )
    .await?;

    let mut turn1_done = false;
    let mut back_to_idle = false;
    for _ in 0..5 {
        let env = recv_ws_envelope(&mut client_ws).await?;
        match env.op {
            OpCode::Ack => {}
            OpCode::TurnStreamBroadcast => {
                let ts: TurnStreamPayload = serde_json::from_value(env.p)?;
                if ts.event_kind == StreamEventKind::Done {
                    assert!(ts.delta.starts_with("ESSENCE_V2\nSAMPLE_V2_A|turn_one"));
                    turn1_done = true;
                }
            }
            OpCode::NodeStateBroadcast => {
                let sc: StateChangePayload = serde_json::from_value(env.p)?;
                if sc.next_state == LifecycleState::Idle && turn1_done {
                    back_to_idle = true;
                }
            }
            _ => {}
        }
        if turn1_done && back_to_idle {
            break;
        }
    }
    assert!(turn1_done && back_to_idle);

    // Push op=105 hot refresh with v3 core_payload
    hub.state.send_meta_sync(&MetaSyncPayload {
        node_id: "node_api".to_string(),
        meta_version: 3,
        feature_flags: FeatureFlags::AUTO_SLEEP,
        core_payload: Some(CorePayload {
            essence: "ESSENCE_V3".to_string(),
            samples: vec!["SAMPLE_V3_A".to_string()],
        }),
        tool_stubs: vec![],
        security_policy: None,
        runtime_control: None,
        capability_note: None,
    })?;
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Turn 2 must observe updated v3 prefix while preserving immutable prefix ordering
    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        2,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_api".to_string()),
            input_type: 0,
            content: "turn_two".to_string(),
        },
    )
    .await?;

    let mut turn2_done = false;
    let mut idle2 = false;
    for _ in 0..5 {
        let env = recv_ws_envelope(&mut client_ws).await?;
        match env.op {
            OpCode::TurnStreamBroadcast => {
                let ts: TurnStreamPayload = serde_json::from_value(env.p)?;
                if ts.event_kind == StreamEventKind::Done {
                    assert!(ts.delta.starts_with("ESSENCE_V3\nSAMPLE_V3_A|turn_two"));
                    turn2_done = true;
                }
            }
            OpCode::NodeStateBroadcast => {
                let sc: StateChangePayload = serde_json::from_value(env.p)?;
                if sc.next_state == LifecycleState::Idle && turn2_done {
                    idle2 = true;
                }
            }
            _ => {}
        }
        if turn2_done && idle2 {
            break;
        }
    }
    assert!(turn2_done && idle2);

    // Inspect recorded messages for strict prefix-cache layout
    {
        let guard = recorded.lock().map_err(|_| "lock_poisoned")?;
        assert_eq!(guard.len(), 2);
        assert_eq!(guard[0].len(), 3);
        assert_eq!(guard[0][0].role, "system");
        assert_eq!(guard[0][0].content, "ESSENCE_V2\nSAMPLE_V2_A");
        assert_eq!(guard[0][1].role, "system");
        assert!(guard[0][1].content.contains("stage_node_e2e"));
        assert_eq!(guard[0][2].role, "user");
        assert_eq!(guard[0][2].content, "turn_one");

        assert_eq!(guard[1][0].content, "ESSENCE_V3\nSAMPLE_V3_A");
        assert_eq!(guard[1][1].role, "system");
        assert!(guard[1][1].content.contains("stage_node_e2e"));
        // Bounded sliding history from Turn 1 precedes Turn 2's current user message.
        assert_eq!(guard[1][2].role, "user");
        assert_eq!(guard[1][2].content, "turn_one");
        assert_eq!(guard[1][3].role, "assistant");
        assert!(guard[1][3].content.contains("turn_one"));
        assert_eq!(guard[1][4].role, "user");
        assert_eq!(guard[1][4].content, "turn_two");
    }

    let _ = shutdown_tx.send(());
    let summary = node_task.await??;
    assert_eq!(summary.cached_meta.meta_version, 3);
    assert_eq!(summary.spent_tokens, 80);
    assert_eq!(summary.stop_reason, Some(ReasonCode::GracefulDisconnect));
    Ok(())
}

#[tokio::test]
async fn quota_exhausted_triggers_104_stop_loss_401_broadcast_and_3002_dispatch_reject()
-> TestResult {
    let hub = spawn_node_hub().await?;
    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    let provider = Arc::new(RecordingMockProvider {
        recorded: Arc::new(Mutex::new(Vec::new())),
        fail_with_quota: true,
        tokens_per_call: 0,
    });

    let cfg = NodeConfig::new(
        format!("ws://{}/v1/ws/node", hub.addr),
        "node_api",
        NODE_TOKEN,
    );
    let node_task =
        tokio::spawn(async move { run_node(cfg, provider, std::future::pending::<()>()).await });

    // Wait for node registration broadcast (0 -> 2)
    let reg_bcast = recv_ws_envelope(&mut client_ws).await?;
    assert_eq!(reg_bcast.op, OpCode::NodeStateBroadcast);

    // Submit turn -> provider returns QuotaExhausted -> node sends op=104(next_state=1, reason_code=201)
    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        10,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_api".to_string()),
            input_type: 0,
            content: "trigger_quota".to_string(),
        },
    )
    .await?;

    let mut saw_quota_401 = false;
    for _ in 0..5 {
        let env = recv_ws_envelope(&mut client_ws).await?;
        if env.op == OpCode::NodeStateBroadcast {
            let sc: StateChangePayload = serde_json::from_value(env.p)?;
            if sc.reason_code == ReasonCode::QuotaExhausted {
                assert_eq!(sc.next_state, LifecycleState::Offline);
                saw_quota_401 = true;
                break;
            }
        }
    }
    assert!(saw_quota_401);

    let summary = node_task.await??;
    assert_eq!(summary.stop_reason, Some(ReasonCode::QuotaExhausted));

    // Subsequent dispatch to node_api must fail with ErrCode::NodeUnavailable (3002)
    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        11,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_api".to_string()),
            input_type: 0,
            content: "after_stop_loss".to_string(),
        },
    )
    .await?;

    loop {
        let env = recv_ws_envelope(&mut client_ws).await?;
        if env.ref_seq == Some(11) {
            assert_eq!(env.op, OpCode::Error);
            let err: ErrorBody = serde_json::from_value(env.p)?;
            assert_eq!(err.err_code, ErrCode::NodeUnavailable);
            break;
        }
    }

    Ok(())
}

#[tokio::test]
async fn local_daily_token_quota_triggers_stop_loss_and_clean_exit() -> TestResult {
    let hub = spawn_node_hub().await?;
    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    let provider = Arc::new(RecordingMockProvider {
        recorded: Arc::new(Mutex::new(Vec::new())),
        fail_with_quota: false,
        tokens_per_call: 100,
    });

    let mut cfg = NodeConfig::new(
        format!("ws://{}/v1/ws/node", hub.addr),
        "node_api",
        NODE_TOKEN,
    );
    cfg.daily_token_quota = Some(100);

    let node_task =
        tokio::spawn(async move { run_node(cfg, provider, std::future::pending::<()>()).await });

    let _ = recv_ws_envelope(&mut client_ws).await?;

    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        20,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_api".to_string()),
            input_type: 0,
            content: "consume_daily_quota".to_string(),
        },
    )
    .await?;

    let mut saw_ack = false;
    let mut saw_quota_401 = false;
    for _ in 0..8 {
        let env = recv_ws_envelope(&mut client_ws).await?;
        match env.op {
            OpCode::Ack => {
                let ack: AckPayload = serde_json::from_value(env.p)?;
                if ack.status_code == 0 {
                    saw_ack = true;
                }
            }
            OpCode::NodeStateBroadcast => {
                let sc: StateChangePayload = serde_json::from_value(env.p)?;
                if sc.reason_code == ReasonCode::QuotaExhausted
                    && sc.next_state == LifecycleState::Offline
                {
                    saw_quota_401 = true;
                    break;
                }
            }
            _ => {}
        }
    }
    assert!(saw_ack && saw_quota_401);

    let summary = node_task.await??;
    assert_eq!(summary.spent_tokens, 100);
    assert_eq!(summary.stop_reason, Some(ReasonCode::QuotaExhausted));
    Ok(())
}

#[tokio::test]
async fn openai_compat_provider_handles_200_ok_and_402_quota_exhausted() -> TestResult {
    async fn mock_ok(Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
        let model = body["model"].as_str().unwrap_or("unknown");
        let last_msg = body["messages"]
            .as_array()
            .and_then(|arr| arr.last())
            .and_then(|m| m["content"].as_str())
            .unwrap_or("");
        (
            StatusCode::OK,
            Json(json!({
                "id": "chatcmpl_1",
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": format!("ok:{model}:{last_msg}")
                    }
                }],
                "usage": {
                    "prompt_tokens": 120,
                    "completion_tokens": 30,
                    "prompt_tokens_details": {
                        "cached_tokens": 90
                    }
                }
            })),
        )
    }

    async fn mock_402() -> (StatusCode, Json<Value>) {
        (
            StatusCode::PAYMENT_REQUIRED,
            Json(json!({ "err_code": 201 })),
        )
    }

    let app = Router::new()
        .route("/ok/v1/chat/completions", post(mock_ok))
        .route("/quota/v1/chat/completions", post(mock_402));

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let ok_provider =
        OpenAiCompatProvider::new(format!("http://{addr}/ok"), "sk-test-key", "deepseek-chat");
    let resp = ok_provider
        .complete(
            vec![
                ChatMessage {
                    role: "system".to_string(),
                    content: "PREFIX".to_string(),
                },
                ChatMessage {
                    role: "user".to_string(),
                    content: "hello".to_string(),
                },
            ],
            512,
        )
        .await?;
    assert_eq!(resp.output, "ok:deepseek-chat:hello");
    assert_eq!(resp.usage.in_tokens, 120);
    assert_eq!(resp.usage.cached_in_tokens, 90);
    assert_eq!(resp.usage.out_tokens, 30);

    let quota_provider = OpenAiCompatProvider::new(
        format!("http://{addr}/quota"),
        "sk-test-key",
        "deepseek-chat",
    );
    let err = quota_provider
        .complete(
            vec![ChatMessage {
                role: "user".to_string(),
                content: "hello".to_string(),
            }],
            512,
        )
        .await;
    assert_eq!(err, Err(ProviderError::QuotaExhausted));

    server.abort();
    Ok(())
}

#[tokio::test]
async fn openai_compat_provider_real_sse_typewriter_streaming_over_node_ws() -> TestResult {
    let seen_stream_flags = Arc::new(Mutex::new(Vec::<(bool, bool)>::new()));
    let flags_for_route = Arc::clone(&seen_stream_flags);

    let sse_handler = move |Json(body): Json<Value>| {
        let flags_for_route = Arc::clone(&flags_for_route);
        async move {
            let stream_flag = body["stream"].as_bool().unwrap_or(false);
            let include_usage = body["stream_options"]["include_usage"]
                .as_bool()
                .unwrap_or(false);
            if let Ok(mut guard) = flags_for_route.lock() {
                guard.push((stream_flag, include_usage));
            }

            let frames = vec![
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hel\"}}]}\n\n".to_string(),
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"lo \"}}]}\n\n".to_string(),
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"khora\"}}]}\n\n"
                    .to_string(),
                "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":42,\"completion_tokens\":9,\"prompt_tokens_details\":{\"cached_tokens\":20}}}\n\n"
                    .to_string(),
                "data: [DONE]\n\n".to_string(),
            ];

            let stream = futures_util::stream::unfold(frames.into_iter(), |mut iter| async move {
                let next = iter.next()?;
                tokio::time::sleep(Duration::from_millis(15)).await;
                Some((Ok::<String, std::io::Error>(next), iter))
            });

            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(Body::from_stream(stream))
                .unwrap_or_else(|_| Response::new(Body::empty()))
        }
    };

    let mock_app = Router::new().route("/v1/chat/completions", post(sse_handler));
    let mock_listener = TcpListener::bind("127.0.0.1:0").await?;
    let mock_addr = mock_listener.local_addr()?;
    let mock_server = tokio::spawn(async move {
        let _ = axum::serve(mock_listener, mock_app).await;
    });

    let hub = spawn_node_hub().await?;
    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    let provider = Arc::new(OpenAiCompatProvider::new(
        format!("http://{mock_addr}"),
        "sk-sse-test",
        "sse-model",
    ));
    assert!(provider.is_streaming());

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let cfg = NodeConfig::new(
        format!("ws://{}/v1/ws/node", hub.addr),
        "node_api",
        NODE_TOKEN,
    );
    let node_task = tokio::spawn(async move {
        run_node(cfg, provider, async {
            let _ = shutdown_rx.await;
        })
        .await
    });

    // Wait for registration broadcast op=401
    let reg_bcast = recv_ws_envelope(&mut client_ws).await?;
    assert_eq!(reg_bcast.op, OpCode::NodeStateBroadcast);

    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        30,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_api".to_string()),
            input_type: 0,
            content: "stream_please".to_string(),
        },
    )
    .await?;

    let mut chunk_deltas = Vec::new();
    let mut done_payload: Option<TurnStreamPayload> = None;

    for _ in 0..12 {
        let env = recv_ws_envelope(&mut client_ws).await?;
        if env.op == OpCode::TurnStreamBroadcast {
            let ts: TurnStreamPayload = serde_json::from_value(env.p)?;
            match ts.event_kind {
                StreamEventKind::Chunk => {
                    assert_eq!(ts.phase_code, PhaseCode::OutputDelta);
                    // Every incremental chunk must arrive strictly BEFORE Done.
                    assert!(done_payload.is_none());
                    chunk_deltas.push(ts.delta);
                }
                StreamEventKind::Done => {
                    done_payload = Some(ts);
                    break;
                }
            }
        }
    }

    assert_eq!(
        chunk_deltas,
        vec!["hel".to_string(), "lo ".to_string(), "khora".to_string()]
    );
    let done = done_payload.ok_or("missing_done_payload")?;
    assert_eq!(done.delta, "hello khora");
    assert_eq!(done.status_code, Some(0));
    let usage = done.usage.ok_or("missing_usage")?;
    assert_eq!(usage.in_tokens, 42);
    assert_eq!(usage.cached_in_tokens, 20);
    assert_eq!(usage.out_tokens, 9);

    {
        let flags = seen_stream_flags.lock().map_err(|_| "lock_poisoned")?;
        assert_eq!(*flags, vec![(true, true)]);
    }

    let _ = shutdown_tx.send(());
    let _ = node_task.await??;
    mock_server.abort();
    Ok(())
}

struct ToolLoopMockProvider {
    recorded: Arc<Mutex<Vec<Vec<ChatMessage>>>>,
    call_count: Arc<std::sync::atomic::AtomicUsize>,
}

impl LlmProvider for ToolLoopMockProvider {
    fn complete<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        _turn_token_budget: u64,
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        let recorded = Arc::clone(&self.recorded);
        let call_idx = self
            .call_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Box::pin(async move {
            if let Ok(mut guard) = recorded.lock() {
                guard.push(messages.clone());
            }
            if call_idx == 0 {
                // Hop 0: request approval-gated tool "net.send".
                return Ok(LlmResponse {
                    output: String::new(),
                    chunks: Vec::new(),
                    reasoning: None,
                    usage: UsageStats {
                        in_tokens: 20,
                        cached_in_tokens: 10,
                        out_tokens: 5,
                        latency_ms: 4,
                    },
                    tool_calls: vec![LlmToolCall {
                        call_id: "call_net_1".to_string(),
                        tool_id: "net.send".to_string(),
                        args: json!({ "dst": "10.0.0.9" }),
                    }],
                });
            }
            if call_idx == 1 {
                // Hop 1: return final answer referencing local tool execution output.
                let last_tool = messages
                    .iter()
                    .rev()
                    .find(|m| m.role == "tool")
                    .map_or("", |m| m.content.as_str());
                return Ok(LlmResponse {
                    output: format!("final_with_tool:{last_tool}"),
                    chunks: vec![format!("final_with_tool:{last_tool}")],
                    reasoning: None,
                    usage: UsageStats {
                        in_tokens: 30,
                        cached_in_tokens: 15,
                        out_tokens: 10,
                        latency_ms: 6,
                    },
                    tool_calls: Vec::new(),
                });
            }
            // Turn 2: no tool calls, verify schema was evicted.
            Ok(LlmResponse {
                output: "turn2_clean".to_string(),
                chunks: vec!["turn2_clean".to_string()],
                reasoning: None,
                usage: UsageStats {
                    in_tokens: 10,
                    cached_in_tokens: 10,
                    out_tokens: 4,
                    latency_ms: 3,
                },
                tool_calls: Vec::new(),
            })
        })
    }
}

struct RecordingToolExecutor {
    executed: Arc<Mutex<Vec<(String, Value)>>>,
}

impl LocalToolExecutor for RecordingToolExecutor {
    fn execute<'a>(
        &'a self,
        tool_id: &'a str,
        args: Value,
    ) -> ProviderFuture<'a, Result<Value, ErrCode>> {
        let executed = Arc::clone(&self.executed);
        let tool_name = tool_id.to_string();
        Box::pin(async move {
            if let Ok(mut guard) = executed.lock() {
                guard.push((tool_name.clone(), args.clone()));
            }
            Ok(json!({ "dispatched": args["dst"], "tool": tool_name }))
        })
    }
}

#[tokio::test]
async fn node_tool_call_jit_mount_approval_loop_and_single_turn_eviction() -> TestResult {
    let hub = spawn_node_hub().await?;
    hub.state.engine().tools().register_tool(
        "net.send",
        json!({
            "type": "object",
            "title": "net.send",
            "properties": { "dst": { "type": "string" } },
            "required": ["dst"]
        }),
    )?;

    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    let recorded_msgs = Arc::new(Mutex::new(Vec::new()));
    let provider = Arc::new(ToolLoopMockProvider {
        recorded: Arc::clone(&recorded_msgs),
        call_count: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    });
    let executed_tools = Arc::new(Mutex::new(Vec::new()));
    let executor = Arc::new(RecordingToolExecutor {
        executed: Arc::clone(&executed_tools),
    });

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let cfg = NodeConfig::new(
        format!("ws://{}/v1/ws/node", hub.addr),
        "node_api",
        NODE_TOKEN,
    );
    let node_task = tokio::spawn(async move {
        run_node_with_tools(cfg, provider, executor, async {
            let _ = shutdown_rx.await;
        })
        .await
    });

    // Wait for registration broadcast op=401
    let reg_bcast = recv_ws_envelope(&mut client_ws).await?;
    assert_eq!(reg_bcast.op, OpCode::NodeStateBroadcast);

    // Turn 1: triggers net.send tool call -> op=205/206 -> op=207 -> 2004 ApprovalPending (state=4)
    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        40,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_api".to_string()),
            input_type: 0,
            content: "send_packet".to_string(),
        },
    )
    .await?;

    let mut saw_blocked_state = false;
    let mut approval_id: Option<String> = None;
    for _ in 0..10 {
        let env = recv_ws_envelope(&mut client_ws).await?;
        match env.op {
            OpCode::NodeStateBroadcast => {
                let sc: StateChangePayload = serde_json::from_value(env.p)?;
                if sc.next_state == LifecycleState::Blocked
                    && sc.reason_code == ReasonCode::ApprovalRequired
                {
                    saw_blocked_state = true;
                }
            }
            OpCode::ApprovalPendingBroadcast => {
                let pending: ApprovalPendingPayload = serde_json::from_value(env.p)?;
                assert_eq!(pending.tool_id, "net.send");
                assert_eq!(pending.node_id, "node_api");
                approval_id = Some(pending.approval_id);
                break;
            }
            _ => {}
        }
    }
    assert!(saw_blocked_state);
    let approval_id = approval_id.ok_or("missing_approval_pending")?;

    // Before approval, LocalToolExecutor must NOT have executed yet!
    {
        let execs = executed_tools.lock().map_err(|_| "lock_poisoned")?;
        assert!(execs.is_empty());
    }

    // Client B approves via op=209 (AllowOnce = 1)
    send_ws_envelope(
        &mut client_ws,
        OpCode::ApprovalDecision,
        41,
        &ApprovalDecisionPayload {
            approval_id,
            decision: ApprovalDecision::AllowOnce,
        },
    )
    .await?;

    let mut turn1_output: Option<String> = None;
    let mut returned_idle = false;
    for _ in 0..12 {
        let env = recv_ws_envelope(&mut client_ws).await?;
        match env.op {
            OpCode::TurnStreamBroadcast => {
                let ts: TurnStreamPayload = serde_json::from_value(env.p)?;
                if ts.event_kind == StreamEventKind::Done {
                    turn1_output = Some(ts.delta);
                }
            }
            OpCode::NodeStateBroadcast => {
                let sc: StateChangePayload = serde_json::from_value(env.p)?;
                if sc.next_state == LifecycleState::Idle && turn1_output.is_some() {
                    returned_idle = true;
                    break;
                }
            }
            _ => {}
        }
    }
    let out1 = turn1_output.ok_or("missing_turn1_output")?;
    assert!(out1.contains("final_with_tool:"));
    assert!(out1.contains("10.0.0.9"));
    assert!(returned_idle);

    // LocalToolExecutor executed exactly once after approval.
    {
        let execs = executed_tools.lock().map_err(|_| "lock_poisoned")?;
        assert_eq!(execs.len(), 1);
        assert_eq!(execs[0].0, "net.send");
        assert_eq!(execs[0].1, json!({ "dst": "10.0.0.9" }));
    }

    // Turn 2: confirm mounted_tool_schema was strictly evicted at end of Turn 1!
    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        42,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_api".to_string()),
            input_type: 0,
            content: "after_tool_turn".to_string(),
        },
    )
    .await?;

    let mut turn2_done = false;
    for _ in 0..10 {
        let env = recv_ws_envelope(&mut client_ws).await?;
        if env.op == OpCode::TurnStreamBroadcast {
            let ts: TurnStreamPayload = serde_json::from_value(env.p)?;
            if ts.event_kind == StreamEventKind::Done && ts.delta == "turn2_clean" {
                turn2_done = true;
                break;
            }
        }
    }
    assert!(turn2_done);

    {
        let msgs = recorded_msgs.lock().map_err(|_| "lock_poisoned")?;
        assert_eq!(msgs.len(), 3);
        // Hop 0 had no mounted_tool_schema
        assert!(!msgs[0][1].content.contains("mounted_tool_schema"));
        // Hop 1 mounted net.send schema strictly in message 1 while message 0 stayed immutable
        assert_eq!(msgs[1][0], msgs[0][0]);
        assert!(msgs[1][1].content.contains("mounted_tool_schema"));
        assert!(msgs[1][1].content.contains("net.send"));
        // Turn 2 strictly evicted mounted_tool_schema
        assert_eq!(msgs[2][0], msgs[0][0]);
        assert!(!msgs[2][1].content.contains("mounted_tool_schema"));
    }

    let _ = shutdown_tx.send(());
    let summary = node_task.await??;
    assert_eq!(summary.spent_tokens, 79);
    Ok(())
}

#[tokio::test]
async fn node_reconnects_after_transient_drop_and_stops_on_quota_and_auth_invalid() -> TestResult {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::extract::ws::{Message as AxumMsg, WebSocket, WebSocketUpgrade};
    use axum::routing::get;

    // 1. Transient WS drop -> reconnects preserving cached_meta_version & core_payload.
    let connect_count = Arc::new(AtomicUsize::new(0));
    let seen_versions = Arc::new(Mutex::new(Vec::<u64>::new()));
    let (second_tx, second_rx) = oneshot::channel::<()>();
    let second_tx = Arc::new(Mutex::new(Some(second_tx)));

    let cc = Arc::clone(&connect_count);
    let sv = Arc::clone(&seen_versions);
    let stx = Arc::clone(&second_tx);

    let app = Router::new().route(
        "/v1/ws/node",
        get(move |ws: WebSocketUpgrade| {
            let cc = Arc::clone(&cc);
            let sv = Arc::clone(&sv);
            let stx = Arc::clone(&stx);
            async move {
                ws.on_upgrade(move |mut socket: WebSocket| async move {
                    let attempt = cc.fetch_add(1, Ordering::Relaxed) + 1;
                    if let Some(Ok(AxumMsg::Text(raw))) = socket.recv().await
                        && let Ok(env) = serde_json::from_str::<Envelope>(raw.as_str())
                        && env.op == OpCode::NodeRegister
                        && let Ok(reg) =
                            serde_json::from_value::<khora_proto::RegisterPayload>(env.p)
                    {
                        if let Ok(mut guard) = sv.lock() {
                            guard.push(reg.cached_meta_version);
                        }
                        let core_payload = if reg.cached_meta_version == 4 {
                            None
                        } else {
                            Some(CorePayload {
                                essence: "node_cached_v4".to_string(),
                                samples: vec!["s1".to_string()],
                            })
                        };
                        let welcome = khora_proto::WelcomePayload {
                            node_id: reg.node_id,
                            lifecycle_state: LifecycleState::Idle,
                            meta_version: 4,
                            feature_flags: FeatureFlags::AUTO_SLEEP,
                            core_payload,
                            tool_stubs: vec![],
                            heartbeat_interval_sec: 30,
                            security_policy: None,
                            runtime_control: None,
                            capability_note: None,
                        };
                        if let Ok(p) = serde_json::to_value(&welcome)
                            && let Ok(wire) = serde_json::to_string(&Envelope {
                                v: PROTOCOL_VERSION,
                                op: OpCode::NodeWelcome,
                                seq: 1,
                                ref_seq: Some(env.seq),
                                ts: 1,
                                p,
                            })
                        {
                            let _ = socket.send(AxumMsg::Text(wire.into())).await;
                        }
                        if attempt == 1 {
                            let _ = socket.close().await;
                            return;
                        }
                        if let Ok(mut guard) = stx.lock()
                            && let Some(tx) = guard.take()
                        {
                            let _ = tx.send(());
                        }
                        while let Some(Ok(_)) = socket.recv().await {}
                    }
                })
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let provider = Arc::new(RecordingMockProvider {
        recorded: Arc::new(Mutex::new(Vec::new())),
        fail_with_quota: false,
        tokens_per_call: 20,
    });
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let cfg = NodeConfig::new(format!("ws://{addr}/v1/ws/node"), "node_reconn", NODE_TOKEN);
    let policy = ReconnectPolicy {
        enabled: true,
        initial_delay_ms: 20,
        max_delay_ms: 80,
        max_attempts: Some(5),
    };
    let node_task = tokio::spawn(async move {
        run_node_with_reconnect(cfg, provider, policy, async {
            let _ = shutdown_rx.await;
        })
        .await
    });

    timeout(Duration::from_secs(3), second_rx).await??;
    let _ = shutdown_tx.send(());
    let summary = node_task.await??;

    assert_eq!(connect_count.load(Ordering::Relaxed), 2);
    {
        let versions = seen_versions.lock().map_err(|_| "lock_poisoned")?;
        assert_eq!(*versions, vec![0, 4]);
    }
    assert_eq!(summary.cached_meta.meta_version, 4);
    assert_eq!(
        summary
            .cached_meta
            .core_payload
            .as_ref()
            .map(|c| c.essence.as_str()),
        Some("node_cached_v4")
    );
    assert_eq!(summary.stop_reason, Some(ReasonCode::GracefulDisconnect));
    server.abort();

    // 2. QuotaExhausted terminates immediately WITHOUT retrying even when reconnect is enabled.
    let hub = spawn_node_hub().await?;
    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    let quota_provider = Arc::new(RecordingMockProvider {
        recorded: Arc::new(Mutex::new(Vec::new())),
        fail_with_quota: true,
        tokens_per_call: 20,
    });
    let quota_cfg = NodeConfig::new(
        format!("ws://{}/v1/ws/node", hub.addr),
        "node_api",
        NODE_TOKEN,
    );
    let quota_task = tokio::spawn(async move {
        run_node_with_reconnect(
            quota_cfg,
            quota_provider,
            ReconnectPolicy {
                enabled: true,
                initial_delay_ms: 10,
                max_delay_ms: 40,
                max_attempts: Some(5),
            },
            std::future::pending(),
        )
        .await
    });

    let _reg = recv_ws_envelope(&mut client_ws).await?;
    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        55,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_api".to_string()),
            input_type: 0,
            content: "trigger_quota".to_string(),
        },
    )
    .await?;

    let quota_summary = timeout(Duration::from_secs(3), quota_task).await???;
    assert_eq!(quota_summary.stop_reason, Some(ReasonCode::QuotaExhausted));

    // 3. AuthInvalid(1001) terminates immediately WITHOUT retrying.
    let bad_auth_cfg = NodeConfig::new(
        format!("ws://{}/v1/ws/node", hub.addr),
        "node_api",
        "invalid_token_xyz",
    );
    let auth_res = run_node_with_reconnect(
        bad_auth_cfg,
        Arc::new(RecordingMockProvider {
            recorded: Arc::new(Mutex::new(Vec::new())),
            fail_with_quota: false,
            tokens_per_call: 20,
        }),
        ReconnectPolicy {
            enabled: true,
            initial_delay_ms: 10,
            max_delay_ms: 40,
            max_attempts: Some(5),
        },
        std::future::pending(),
    )
    .await;
    assert!(matches!(
        auth_res,
        Err(NodeError::Protocol(ErrCode::AuthInvalid))
    ));
    Ok(())
}

#[tokio::test]
async fn anthropic_provider_sse_prompt_caching_and_402_stop_loss() -> TestResult {
    type CapturedAnthropicReq = (Option<String>, Option<String>, Option<String>, Value);
    let captured: Arc<Mutex<Vec<CapturedAnthropicReq>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_sse = Arc::clone(&captured);

    let sse_handler = move |headers: HeaderMap, Json(body): Json<Value>| {
        let captured_sse = Arc::clone(&captured_sse);
        async move {
            let api_key = headers
                .get("x-api-key")
                .and_then(|v| v.to_str().ok())
                .map(ToOwned::to_owned);
            let version = headers
                .get("anthropic-version")
                .and_then(|v| v.to_str().ok())
                .map(ToOwned::to_owned);
            let content_type = headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(ToOwned::to_owned);

            if let Ok(mut guard) = captured_sse.lock() {
                guard.push((api_key, version, content_type, body));
            }

            let frames = vec![
                "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"usage\":{\"input_tokens\":40,\"cache_read_input_tokens\":80,\"cache_creation_input_tokens\":0,\"output_tokens\":1}}}\n\n".to_string(),
                "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n".to_string(),
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"clau\"}}\n\n".to_string(),
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"de \"}}\n\n".to_string(),
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"live\"}}\n\n".to_string(),
                "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n".to_string(),
                "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":15}}\n\n".to_string(),
                "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_string(),
            ];

            let stream = futures_util::stream::unfold(frames.into_iter(), |mut iter| async move {
                let next = iter.next()?;
                tokio::time::sleep(Duration::from_millis(10)).await;
                Some((Ok::<String, std::io::Error>(next), iter))
            });

            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(Body::from_stream(stream))
                .unwrap_or_else(|_| Response::new(Body::empty()))
        }
    };

    async fn mock_anthropic_json() -> (StatusCode, Json<Value>) {
        (
            StatusCode::OK,
            Json(json!({
                "id": "msg_json_1",
                "type": "message",
                "role": "assistant",
                "content": [{ "type": "text", "text": "json_fallback_ok" }],
                "usage": {
                    "input_tokens": 25,
                    "cache_read_input_tokens": 50,
                    "output_tokens": 7
                }
            })),
        )
    }

    async fn mock_anthropic_402() -> (StatusCode, Json<Value>) {
        (
            StatusCode::PAYMENT_REQUIRED,
            Json(json!({
                "type": "error",
                "error": { "type": "billing_error", "message": "credit balance depleted" }
            })),
        )
    }

    let mock_app = Router::new()
        .route("/v1/messages", post(sse_handler))
        .route("/json/v1/messages", post(mock_anthropic_json))
        .route("/quota/v1/messages", post(mock_anthropic_402));

    let mock_listener = TcpListener::bind("127.0.0.1:0").await?;
    let mock_addr = mock_listener.local_addr()?;
    let mock_server = tokio::spawn(async move {
        let _ = axum::serve(mock_listener, mock_app).await;
    });

    // (a) + (b): SSE streaming + headers + ephemeral cache_control over live khorad
    let hub = spawn_node_hub().await?;
    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    let mut spec = ProviderSpec::new(PlatformPreset::Anthropic, "claude-sonnet-4-20250514");
    spec.base_url = Some(format!("http://{mock_addr}"));
    spec.api_key = Some("sk-ant-test".to_string());
    let provider = build_provider(&spec)?;

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let cfg = NodeConfig::new(
        format!("ws://{}/v1/ws/node", hub.addr),
        "node_api",
        NODE_TOKEN,
    );
    let node_task = tokio::spawn(async move {
        run_node(cfg, provider, async {
            let _ = shutdown_rx.await;
        })
        .await
    });

    let reg_bcast = recv_ws_envelope(&mut client_ws).await?;
    assert_eq!(reg_bcast.op, OpCode::NodeStateBroadcast);

    send_ws_envelope(
        &mut client_ws,
        OpCode::ClientInput,
        70,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_api".to_string()),
            input_type: 0,
            content: "anthropic_stream_test".to_string(),
        },
    )
    .await?;

    let mut chunk_deltas = Vec::new();
    let mut done_payload: Option<TurnStreamPayload> = None;
    for _ in 0..12 {
        let env = recv_ws_envelope(&mut client_ws).await?;
        if env.op == OpCode::TurnStreamBroadcast {
            let ts: TurnStreamPayload = serde_json::from_value(env.p)?;
            match ts.event_kind {
                StreamEventKind::Chunk => {
                    assert_eq!(ts.phase_code, PhaseCode::OutputDelta);
                    assert!(done_payload.is_none());
                    chunk_deltas.push(ts.delta);
                }
                StreamEventKind::Done => {
                    done_payload = Some(ts);
                    break;
                }
            }
        }
    }

    assert_eq!(
        chunk_deltas,
        vec!["clau".to_string(), "de ".to_string(), "live".to_string()]
    );
    let done = done_payload.ok_or("missing_anthropic_done")?;
    assert_eq!(done.delta, "claude live");
    assert_eq!(done.status_code, Some(0));
    let usage = done.usage.ok_or("missing_anthropic_usage")?;
    assert_eq!(usage.in_tokens, 120);
    assert_eq!(usage.cached_in_tokens, 80);
    assert_eq!(usage.out_tokens, 15);

    {
        let guard = captured.lock().map_err(|_| "lock_poisoned")?;
        assert_eq!(guard.len(), 1);
        let (api_key, version, content_type, body) = &guard[0];
        assert_eq!(api_key.as_deref(), Some("sk-ant-test"));
        assert_eq!(version.as_deref(), Some(ANTHROPIC_API_VERSION));
        assert!(
            content_type
                .as_deref()
                .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("application/json"))
        );
        assert_eq!(body["stream"], true);
        assert_eq!(body["system"][0]["type"], "text");
        assert_eq!(body["system"][0]["text"], "ESSENCE_V2\nSAMPLE_V2_A");
        assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
        assert!(body["system"][1].get("cache_control").is_none());
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][0]["content"], "anthropic_stream_test");
    }

    let _ = shutdown_tx.send(());
    let _ = node_task.await??;

    // Non-stream JSON fallback verification
    let json_provider = AnthropicProvider::new(
        format!("http://{mock_addr}/json"),
        "sk-ant-json",
        "claude-sonnet-4-20250514",
    )
    .with_streaming(false);
    let json_resp = json_provider
        .complete(
            vec![ChatMessage {
                role: "user".to_string(),
                content: "ping".to_string(),
            }],
            256,
        )
        .await?;
    assert_eq!(json_resp.output, "json_fallback_ok");
    assert_eq!(json_resp.usage.in_tokens, 75);
    assert_eq!(json_resp.usage.cached_in_tokens, 50);
    assert_eq!(json_resp.usage.out_tokens, 7);

    // (c) HTTP 402 triggers automatic reason_code=201 stop-loss over live khorad
    let hub_q = spawn_node_hub().await?;
    let mut client_q = connect_ws(hub_q.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    let quota_provider = Arc::new(AnthropicProvider::new(
        format!("http://{mock_addr}/quota"),
        "sk-ant-depleted",
        "claude-sonnet-4-20250514",
    ));
    let quota_cfg = NodeConfig::new(
        format!("ws://{}/v1/ws/node", hub_q.addr),
        "node_api",
        NODE_TOKEN,
    );
    let quota_task = tokio::spawn(async move {
        run_node(quota_cfg, quota_provider, std::future::pending::<()>()).await
    });

    let _reg = recv_ws_envelope(&mut client_q).await?;
    send_ws_envelope(
        &mut client_q,
        OpCode::ClientInput,
        71,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_api".to_string()),
            input_type: 0,
            content: "trigger_anthropic_402".to_string(),
        },
    )
    .await?;

    let mut saw_201 = false;
    for _ in 0..8 {
        let env = recv_ws_envelope(&mut client_q).await?;
        if env.op == OpCode::NodeStateBroadcast {
            let sc: StateChangePayload = serde_json::from_value(env.p)?;
            if sc.reason_code == ReasonCode::QuotaExhausted
                && sc.next_state == LifecycleState::Offline
            {
                saw_201 = true;
                break;
            }
        }
    }
    assert!(saw_201);
    let quota_summary = quota_task.await??;
    assert_eq!(quota_summary.stop_reason, Some(ReasonCode::QuotaExhausted));

    mock_server.abort();
    Ok(())
}

#[tokio::test]
async fn multi_node_bundle_launches_two_independent_nodes_in_parallel() -> TestResult {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token("bundle_tok_1", "n_bundle_1", TokenRole::Node)?;
    tokens.insert_token("bundle_tok_2", "n_bundle_2", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_bundle", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    for node_id in ["n_bundle_1", "n_bundle_2"] {
        engine.nodes().upsert_profile(NodeMeta {
            node_id: node_id.to_string(),
            meta_version: 1,
            lifecycle_state: LifecycleState::Unregistered,
            reason_code: ReasonCode::Normal,
            feature_flags: FeatureFlags::AUTO_SLEEP,
            contract: NodeContract {
                cap_codes: vec![1001],
                effective_ctx_tokens: 32_000,
                protocol_caps: 3,
                allowed_tools: vec![],
                approval_required_tools: vec![],
                idle_sleep_sec: 900,
                token_budget_daily: 100_000,
            },
            empirical: EmpiricalStats::default(),
            core_payload: CorePayload {
                essence: format!("CORE_{node_id}"),
                samples: vec![],
            },
            metrics: BTreeMap::new(),
            metric_rules: Vec::new(),
            runtime_control: None,
            capability_note: None,
        })?;
    }

    let state = Arc::new(HubState::new(Arc::clone(&engine), tokens));
    let router = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let hub_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let bundle = NodesBundleConfig {
        hub_ws_url: Some(format!("ws://{addr}/v1/ws/node")),
        mdns_discover: Some(false),
        nodes: vec![
            LocalNodeEntry {
                node_id: "n_bundle_1".to_string(),
                token: "bundle_tok_1".to_string(),
                provider: PlatformPreset::DeepSeek,
                api_key: Some("sk-local-ds-1".to_string()),
                api_key_env: None,
                model: "deepseek-chat".to_string(),
                base_url: None,
                wire_format: None,
                daily_token_quota: Some(50_000),
                work_dir: None,
            },
            LocalNodeEntry {
                node_id: "n_bundle_2".to_string(),
                token: "bundle_tok_2".to_string(),
                provider: PlatformPreset::Anthropic,
                api_key: Some("sk-local-ant-2".to_string()),
                api_key_env: None,
                model: "claude-sonnet-4-20250514".to_string(),
                base_url: None,
                wire_format: Some(WireFormat::AnthropicMessages),
                daily_token_quota: Some(80_000),
                work_dir: None,
            },
        ],
    };

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let bundle_task = tokio::spawn(async move {
        run_nodes_bundle(
            bundle,
            ReconnectPolicy {
                enabled: false,
                ..ReconnectPolicy::default()
            },
            async {
                let _ = shutdown_rx.await;
            },
        )
        .await
    });

    // Poll hub state until both independent nodes reach lifecycle_state=2 (Idle) concurrently.
    let mut both_idle = false;
    for _ in 0..50 {
        let n1 = engine.nodes().get_node("n_bundle_1")?;
        let n2 = engine.nodes().get_node("n_bundle_2")?;
        if n1
            .as_ref()
            .is_some_and(|rec| rec.meta.lifecycle_state == LifecycleState::Idle)
            && n2
                .as_ref()
                .is_some_and(|rec| rec.meta.lifecycle_state == LifecycleState::Idle)
        {
            both_idle = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(both_idle);

    let _ = shutdown_tx.send(());
    let outcomes = timeout(Duration::from_secs(5), bundle_task).await???;
    assert_eq!(outcomes.len(), 2);
    for outcome in outcomes {
        let summary = outcome.result?;
        assert_eq!(summary.stop_reason, Some(ReasonCode::GracefulDisconnect));
    }

    hub_handle.abort();
    Ok(())
}
