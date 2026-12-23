//! End-to-end integration tests for `khora-adapter` against a real `khorad` daemon (Host A)
//! and real WebSocket Client B:
//! 1. Full A-B-C live loop (`B -> A -> C(khora-adapter) -> A -> B`):
//!    - `op=101 -> 102` registration & `CorePayload` caching
//!    - `op=105` (`NodeMetaSync`) hot refresh
//!    - `op=201` submission -> ordered Client B broadcasts:
//!      `op=401(2->3)` -> `op=403(chunk)` -> `op=403(done)` -> `op=401(3->2)`
//!    - Graceful shutdown -> `op=401(next_state=1, reason_code=301)`
//! 2. Full A-B-C live loop backed by real OS `SubprocessBackend`.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_adapter::{
    AdapterConfig, AdapterError, BackendChunk, BackendFuture, BackendOutput, ExternalBackend,
    SubprocessBackend, run_adapter,
};
use khora_core::HubEngine;
use khora_proto::{
    AckPayload, ClientInputPayload, CorePayload, EmpiricalStats, Envelope, FeatureFlags, GovPolicy,
    LifecycleState, MetaSyncPayload, NodeContract, NodeMeta, OpCode, PROTOCOL_VERSION, PhaseCode,
    ReasonCode, Space, SpaceType, StateChangePayload, StreamEventKind, TokenRole,
    TurnDispatchPayload, TurnStreamPayload, UsageStats,
};
use khorad::{HubState, TokenStore, build_router};
use serde::Serialize;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type WsClient = WebSocketStream<MaybeTlsStream<TcpStream>>;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const NODE_TOKEN: &str = "adapter_node_secret_1";
const CLIENT_TOKEN: &str = "adapter_client_secret_2";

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

async fn spawn_adapter_hub() -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(NODE_TOKEN, "node_c", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_b", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    engine.nodes().upsert_profile(NodeMeta {
        node_id: "node_c".to_string(),
        meta_version: 2,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::AUTO_SLEEP,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 32_000,
            protocol_caps: 3,
            allowed_tools: vec!["fs.read".to_string()],
            approval_required_tools: vec![],
            idle_sleep_sec: 900,
            token_budget_daily: 50_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: "codex_v2".to_string(),
            samples: vec!["s_v2".to_string()],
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
        member_ids: vec!["node_c".to_string()],
        shared_mem_scope_id: "mem_sp_07".to_string(),
        stage_hint: Some("phase_2b".to_string()),
        max_turns: 10,
        token_budget_cap: 20_000,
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
        ts: 1_796_200_100,
        p: serde_json::to_value(payload)?,
    };
    let wire = serde_json::to_string(&env)?;
    ws.send(Message::Text(wire.into())).await?;
    Ok(())
}

async fn recv_ws_envelope(ws: &mut WsClient) -> TestResult<Envelope> {
    let env = timeout(Duration::from_secs(5), async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(text))) => {
                    let parsed: Envelope = serde_json::from_str(&text)
                        .map_err(|e| format!("bad_envelope:{e}"))?;
                    if parsed.op == OpCode::ExtDocBroadcast {
                        continue;
                    }
                    return Ok::<Envelope, String>(parsed);
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(other)) => return Err(format!("unexpected_ws_frame:{other:?}")),
                Some(Err(err)) => return Err(format!("ws_err:{err}")),
                None => return Err("ws_closed".to_string()),
            }
        }
    })
    .await??;

    Ok(env)
}

/// Simulated Codex backend emitting streaming chunks and returning final deliverable + UsageStats.
struct MockCodexBackend;

impl ExternalBackend for MockCodexBackend {
    fn execute_turn<'a>(
        &'a self,
        dispatch: TurnDispatchPayload,
        core_payload: Option<CorePayload>,
        chunk_tx: mpsc::UnboundedSender<BackendChunk>,
    ) -> BackendFuture<'a, Result<BackendOutput, AdapterError>> {
        Box::pin(async move {
            let essence = core_payload
                .map(|c| c.essence)
                .unwrap_or_else(|| "none".to_string());
            let _ = chunk_tx.send(BackendChunk {
                phase_code: PhaseCode::OutputDelta,
                delta: format!("chunk:{essence}:{}", dispatch.input.content),
                usage: None,
            });
            tokio::time::sleep(Duration::from_millis(20)).await;
            Ok(BackendOutput {
                status_code: 0,
                output: format!("done:{essence}:{}", dispatch.input.content),
                usage: UsageStats {
                    in_tokens: 150,
                    cached_in_tokens: 90,
                    out_tokens: 45,
                    latency_ms: 25,
                },
            })
        })
    }
}

#[tokio::test]
async fn adapter_abc_live_loop_meta_sync_and_graceful_disconnect() -> TestResult {
    let hub = spawn_adapter_hub().await?;

    // 1. Client B connects first to observe all real-time broadcasts.
    let mut client_b = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    // 2. Start real khora-adapter (Host C) with MockCodexBackend.
    let mut cfg = AdapterConfig::new(
        format!("ws://{}/v1/ws/node", hub.addr),
        "node_c",
        NODE_TOKEN,
    );
    cfg.local_tools = vec!["fs.read".to_string()];
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    let adapter_handle = tokio::spawn(async move {
        run_adapter(cfg, Arc::new(MockCodexBackend), async move {
            let _ = shutdown_rx.await;
        })
        .await
    });

    // Client B receives op=401 Unregistered(0) -> Idle(2) when adapter registers.
    let reg_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(reg_bcast.op, OpCode::NodeStateBroadcast);
    let reg_state: StateChangePayload = serde_json::from_value(reg_bcast.p)?;
    assert_eq!(reg_state.node_id, "node_c");
    assert_eq!(reg_state.next_state, LifecycleState::Idle);

    // 3. Push op=105 NodeMetaSync hot refresh from Hub A to khora-adapter.
    hub.state.send_meta_sync(&MetaSyncPayload {
        node_id: "node_c".to_string(),
        meta_version: 3,
        feature_flags: FeatureFlags::AUTO_SLEEP | FeatureFlags::METRIC_INJECTION,
        core_payload: Some(CorePayload {
            essence: "codex_v3".to_string(),
            samples: vec!["s_v3".to_string()],
        }),
        tool_stubs: vec![],
        security_policy: None,
        runtime_control: None,
        capability_note: None,
    })?;
    // Give the adapter a brief moment to apply op=105 before turn dispatch.
    tokio::time::sleep(Duration::from_millis(30)).await;

    // 4. Client B submits op=201 ClientInput targeting node_c.
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        10,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_c".to_string()),
            input_type: 0,
            content: "verify_patch".to_string(),
        },
    )
    .await?;

    let ack_env = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(ack_env.op, OpCode::Ack);
    assert_eq!(ack_env.ref_seq, Some(10));
    let ack: AckPayload = serde_json::from_value(ack_env.p)?;
    let turn_id = ack.turn_id.ok_or("missing_turn_id")?;

    // 5. Assert strict ordered live broadcasts on Client B:
    // (a) op=401 Idle(2) -> Busy(3) (reason_code=EventWake(102))
    let busy_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(busy_bcast.op, OpCode::NodeStateBroadcast);
    let busy_state: StateChangePayload = serde_json::from_value(busy_bcast.p)?;
    assert_eq!(busy_state.node_id, "node_c");
    assert_eq!(busy_state.prev_state, LifecycleState::Idle);
    assert_eq!(busy_state.next_state, LifecycleState::Busy);
    assert_eq!(busy_state.reason_code, ReasonCode::EventWake);
    assert_eq!(busy_state.turn_id.as_deref(), Some(turn_id.as_str()));

    // (b) op=403 streaming delta (using hot-refreshed codex_v3 core_payload)
    let chunk_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(chunk_bcast.op, OpCode::TurnStreamBroadcast);
    let chunk_payload: TurnStreamPayload = serde_json::from_value(chunk_bcast.p)?;
    assert_eq!(chunk_payload.turn_id, turn_id);
    assert_eq!(chunk_payload.event_kind, StreamEventKind::Chunk);
    assert_eq!(chunk_payload.phase_code, PhaseCode::OutputDelta);
    assert_eq!(chunk_payload.delta, "chunk:codex_v3:verify_patch");

    // (c) op=403 final completion with UsageStats
    let done_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(done_bcast.op, OpCode::TurnStreamBroadcast);
    let done_payload: TurnStreamPayload = serde_json::from_value(done_bcast.p)?;
    assert_eq!(done_payload.turn_id, turn_id);
    assert_eq!(done_payload.event_kind, StreamEventKind::Done);
    assert_eq!(done_payload.status_code, Some(0));
    assert_eq!(done_payload.delta, "done:codex_v3:verify_patch");
    let usage = done_payload.usage.ok_or("missing_usage")?;
    assert_eq!(usage.in_tokens, 150);
    assert_eq!(usage.cached_in_tokens, 90);
    assert_eq!(usage.out_tokens, 45);

    // (d) op=401 Busy(3) -> Idle(2) (reason_code=Normal(0))
    let idle_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(idle_bcast.op, OpCode::NodeStateBroadcast);
    let idle_state: StateChangePayload = serde_json::from_value(idle_bcast.p)?;
    assert_eq!(idle_state.node_id, "node_c");
    assert_eq!(idle_state.prev_state, LifecycleState::Busy);
    assert_eq!(idle_state.next_state, LifecycleState::Idle);
    assert_eq!(idle_state.reason_code, ReasonCode::Normal);

    // 6. Trigger graceful shutdown -> Client B receives op=401(next_state=1, reason_code=301).
    let _ = shutdown_tx.send(());
    let offline_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(offline_bcast.op, OpCode::NodeStateBroadcast);
    assert_eq!(offline_bcast.p["next_state"], serde_json::json!(1));
    assert_eq!(offline_bcast.p["reason_code"], serde_json::json!(301));
    let offline_state: StateChangePayload = serde_json::from_value(offline_bcast.p)?;
    assert_eq!(offline_state.node_id, "node_c");
    assert_eq!(offline_state.prev_state, LifecycleState::Idle);
    assert_eq!(offline_state.next_state, LifecycleState::Offline);
    assert_eq!(offline_state.reason_code, ReasonCode::GracefulDisconnect);

    let final_meta = timeout(Duration::from_secs(3), adapter_handle).await???;
    assert_eq!(final_meta.meta_version, 3);
    assert_eq!(
        final_meta.core_payload.as_ref().map(|c| c.essence.as_str()),
        Some("codex_v3")
    );

    Ok(())
}

#[tokio::test]
async fn adapter_with_real_subprocess_backend_end_to_end() -> TestResult {
    let hub = spawn_adapter_hub().await?;
    let mut client_b = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    #[cfg(windows)]
    let backend = Arc::new(SubprocessBackend::new(
        "cmd",
        vec!["/C".to_string(), "echo real_os_stream_ok".to_string()],
    ));
    #[cfg(not(windows))]
    let backend = Arc::new(SubprocessBackend::new(
        "sh",
        vec![
            "-c".to_string(),
            "printf 'real_os_stream_ok\\n'".to_string(),
        ],
    ));

    let cfg = AdapterConfig::new(
        format!("ws://{}/v1/ws/node", hub.addr),
        "node_c",
        NODE_TOKEN,
    );
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let adapter_handle = tokio::spawn(async move {
        run_adapter(cfg, backend, async move {
            let _ = shutdown_rx.await;
        })
        .await
    });

    // Registration op=401 -> Idle(2).
    let reg_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(reg_bcast.op, OpCode::NodeStateBroadcast);

    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        1,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_c".to_string()),
            input_type: 0,
            content: "echo_test".to_string(),
        },
    )
    .await?;

    let ack = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(ack.op, OpCode::Ack);

    let busy = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(busy.op, OpCode::NodeStateBroadcast);
    assert_eq!(busy.p["next_state"], serde_json::json!(3));

    let chunk = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(chunk.op, OpCode::TurnStreamBroadcast);
    let chunk_p: TurnStreamPayload = serde_json::from_value(chunk.p)?;
    assert_eq!(chunk_p.event_kind, StreamEventKind::Chunk);
    assert_eq!(chunk_p.delta.trim(), "real_os_stream_ok");

    let done = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(done.op, OpCode::TurnStreamBroadcast);
    let done_p: TurnStreamPayload = serde_json::from_value(done.p)?;
    assert_eq!(done_p.event_kind, StreamEventKind::Done);
    assert_eq!(done_p.status_code, Some(0));
    assert_eq!(done_p.delta.trim(), "real_os_stream_ok");

    let idle = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(idle.op, OpCode::NodeStateBroadcast);
    assert_eq!(idle.p["next_state"], serde_json::json!(2));

    let _ = shutdown_tx.send(());
    let offline = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(offline.op, OpCode::NodeStateBroadcast);
    assert_eq!(offline.p["next_state"], serde_json::json!(1));
    assert_eq!(offline.p["reason_code"], serde_json::json!(301));

    timeout(Duration::from_secs(3), adapter_handle).await???;
    Ok(())
}

#[tokio::test]
async fn hub_cancel_node_turns_aborts_running_adapter_turn_and_unblocks_next_turn() -> TestResult {
    use std::sync::atomic::{AtomicBool, Ordering};

    struct AbortDropGuard(Arc<AtomicBool>);
    impl Drop for AbortDropGuard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    struct HangingThenFastBackend {
        started_tx: tokio::sync::Mutex<Option<oneshot::Sender<()>>>,
        aborted: Arc<AtomicBool>,
    }

    impl ExternalBackend for HangingThenFastBackend {
        fn execute_turn<'a>(
            &'a self,
            dispatch: TurnDispatchPayload,
            _core_payload: Option<CorePayload>,
            chunk_tx: mpsc::UnboundedSender<BackendChunk>,
        ) -> BackendFuture<'a, Result<BackendOutput, AdapterError>> {
            Box::pin(async move {
                if dispatch.input.content == "hang_forever" {
                    let _guard = AbortDropGuard(Arc::clone(&self.aborted));
                    if let Some(tx) = self.started_tx.lock().await.take() {
                        let _ = tx.send(());
                    }
                    std::future::pending::<()>().await;
                }
                let reply = format!("done:{}", dispatch.input.content);
                let _ = chunk_tx.send(BackendChunk {
                    phase_code: PhaseCode::OutputDelta,
                    delta: reply.clone(),
                    usage: None,
                });
                Ok(BackendOutput {
                    status_code: 0,
                    output: reply,
                    usage: UsageStats::default(),
                })
            })
        }
    }

    let hub = spawn_adapter_hub().await?;
    let mut client_b = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    let (started_tx, started_rx) = oneshot::channel::<()>();
    let aborted = Arc::new(AtomicBool::new(false));
    let backend = Arc::new(HangingThenFastBackend {
        started_tx: tokio::sync::Mutex::new(Some(started_tx)),
        aborted: Arc::clone(&aborted),
    });

    let cfg = AdapterConfig::new(
        format!("ws://{}/v1/ws/node", hub.addr),
        "node_c",
        NODE_TOKEN,
    );
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let adapter_handle = tokio::spawn(async move {
        run_adapter(cfg, backend, async move {
            let _ = shutdown_rx.await;
        })
        .await
    });

    // Wait for node_c registration.
    let reg_bcast = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(reg_bcast.op, OpCode::NodeStateBroadcast);

    // 1. Dispatch a hanging turn.
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        101,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_c".to_string()),
            input_type: 0,
            content: "hang_forever".to_string(),
        },
    )
    .await?;
    let ack1 = recv_ws_envelope(&mut client_b).await?;
    assert_eq!(ack1.op, OpCode::Ack);
    timeout(Duration::from_secs(3), started_rx).await??;
    assert!(!aborted.load(Ordering::SeqCst));

    // 2. Hub cancels node_c active turns -> sends op=107 cancel_turn -> adapter MUST abort future!
    let (cancelled_ids, _) = hub.state.cancel_node_turns(
        "node_c",
        Some("admin_abort_test"),
        true,
        hub.state.now_ts(),
    )?;
    assert_eq!(cancelled_ids.len(), 1);

    // Poll briefly for the real WS op=107 cancel frame to abort the hanging backend future.
    let mut was_aborted = false;
    for _ in 0..40 {
        if aborted.load(Ordering::SeqCst) {
            was_aborted = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        was_aborted,
        "khora-adapter must immediately abort running local turn on Hub cancel_turn control frame"
    );

    // 3. Submit a follow-up turn immediately -> must NOT be blocked behind the cancelled turn!
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        102,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_c".to_string()),
            input_type: 0,
            content: "fast_followup".to_string(),
        },
    )
    .await?;

    let mut got_fast_done = false;
    for _ in 0..16 {
        let ev = recv_ws_envelope(&mut client_b).await?;
        if ev.op == OpCode::TurnStreamBroadcast
            && let Ok(ts) = serde_json::from_value::<TurnStreamPayload>(ev.p)
            && ts.event_kind == StreamEventKind::Done
            && ts.delta == "done:fast_followup"
        {
            got_fast_done = true;
            break;
        }
    }
    assert!(
        got_fast_done,
        "follow-up turn must complete immediately after previous turn was cancelled"
    );

    let _ = shutdown_tx.send(());
    timeout(Duration::from_secs(3), adapter_handle).await???;
    Ok(())
}
