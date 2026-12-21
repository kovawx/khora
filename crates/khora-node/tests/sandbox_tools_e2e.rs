//! End-to-end integration test for `khora-node` `SandboxToolExecutor`:
//! - Real `khorad` + `run_node` (default `SandboxToolExecutor` rooted at `work_dir`)
//! - JIT mount (`205/206`) & single-turn schema eviction verified across turns
//! - `fs.list`, `fs.read` (including `..` path traversal defense), `http.get` (bounded)
//! - `fs.write` strictly gated by `approval_required_tools` (`207/404/209/208`):
//!   never touches disk before approval or on rejection, writes only after `AllowOnce`.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use khora_core::HubEngine;
use khora_node::{
    ChatMessage, LlmProvider, LlmResponse, LlmToolCall, NodeConfig, ProviderError, ProviderFuture,
    SandboxToolExecutor, TOOL_FS_LIST, TOOL_FS_READ, TOOL_FS_WRITE, TOOL_HTTP_GET, run_node,
};
use khora_proto::{
    ApprovalDecision, ApprovalDecisionPayload, ApprovalPendingPayload, ClientInputPayload,
    CorePayload, EmpiricalStats, Envelope, FeatureFlags, GovPolicy, LifecycleState, NodeContract,
    NodeMeta, OpCode, PROTOCOL_VERSION, ReasonCode, Space, SpaceType, StreamEventKind, TokenRole,
    TurnStreamPayload, UsageStats,
};
use khorad::{HubState, TokenStore, build_router};
use serde::Serialize;
use serde_json::json;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type WsClient = WebSocketStream<MaybeTlsStream<TcpStream>>;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const NODE_TOKEN: &str = "sandbox_node_tok_1";
const CLIENT_TOKEN: &str = "sandbox_client_tok_2";

static SANDBOX_TEST_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempSandboxDir(PathBuf);

impl TempSandboxDir {
    fn new() -> TestResult<Self> {
        let n = SANDBOX_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("khora_node_e2e_{}_{}", std::process::id(), n));
        fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for TempSandboxDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct TestHub {
    addr: SocketAddr,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for TestHub {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn spawn_sandbox_hub() -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(NODE_TOKEN, "node_sbx", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_sbx", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    for (tool_id, schema) in SandboxToolExecutor::builtin_tool_schemas() {
        engine.tools().register_tool(tool_id, schema)?;
    }

    engine.nodes().upsert_profile(NodeMeta {
        node_id: "node_sbx".to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::empty(),
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 32_000,
            protocol_caps: 3,
            allowed_tools: vec![
                TOOL_FS_LIST.to_string(),
                TOOL_FS_READ.to_string(),
                TOOL_HTTP_GET.to_string(),
            ],
            approval_required_tools: vec![TOOL_FS_WRITE.to_string()],
            idle_sleep_sec: 900,
            token_budget_daily: 50_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: "SANDBOX_ESSENCE".to_string(),
            samples: vec!["SANDBOX_SAMPLE".to_string()],
        },
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    })?;

    engine.create_space(Space {
        space_id: "sp_sbx".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::SteppedTurn,
        member_ids: vec!["node_sbx".to_string()],
        shared_mem_scope_id: "mem_sp_sbx".to_string(),
        stage_hint: Some("sandbox_e2e".to_string()),
        max_turns: 20,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    })?;

    let state = Arc::new(HubState::new(engine, tokens));
    let router = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;

    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    Ok(TestHub { addr, handle })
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

async fn send_ws<T: Serialize>(ws: &mut WsClient, op: OpCode, seq: u64, payload: &T) -> TestResult {
    let env = Envelope {
        v: PROTOCOL_VERSION,
        op,
        seq,
        ref_seq: None,
        ts: 1_796_300_000,
        p: serde_json::to_value(payload)?,
    };
    ws.send(Message::Text(serde_json::to_string(&env)?.into()))
        .await?;
    Ok(())
}

async fn recv_ws(ws: &mut WsClient) -> TestResult<Envelope> {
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

struct SandboxFlowMockProvider {
    http_url: String,
    recorded: Arc<Mutex<Vec<Vec<ChatMessage>>>>,
    step: Arc<AtomicUsize>,
}

impl LlmProvider for SandboxFlowMockProvider {
    fn complete<'a>(
        &'a self,
        messages: Vec<ChatMessage>,
        _turn_token_budget: u64,
    ) -> ProviderFuture<'a, Result<LlmResponse, ProviderError>> {
        let http_url = self.http_url.clone();
        let recorded = Arc::clone(&self.recorded);
        let idx = self.step.fetch_add(1, Ordering::Relaxed);
        Box::pin(async move {
            if let Ok(mut guard) = recorded.lock() {
                guard.push(messages.clone());
            }
            let usage = UsageStats {
                in_tokens: 10,
                cached_in_tokens: 5,
                out_tokens: 10,
                latency_ms: 2,
            };
            match idx {
                0 => {
                    // Turn 1 Hop 0: exercise fs.list, fs.read, path traversal block, and http.get.
                    Ok(LlmResponse {
                        output: String::new(),
                        chunks: Vec::new(),
                        reasoning: None,
                        usage,
                        tool_calls: vec![
                            LlmToolCall {
                                call_id: "c_list".to_string(),
                                tool_id: TOOL_FS_LIST.to_string(),
                                args: json!({ "path": "." }),
                            },
                            LlmToolCall {
                                call_id: "c_read".to_string(),
                                tool_id: TOOL_FS_READ.to_string(),
                                args: json!({ "path": "seed.txt" }),
                            },
                            LlmToolCall {
                                call_id: "c_escape".to_string(),
                                tool_id: TOOL_FS_READ.to_string(),
                                args: json!({ "path": "../outside.txt" }),
                            },
                            LlmToolCall {
                                call_id: "c_http".to_string(),
                                tool_id: TOOL_HTTP_GET.to_string(),
                                args: json!({ "url": http_url, "max_bytes": 16 }),
                            },
                        ],
                    })
                }
                1 => {
                    // Turn 1 Hop 1: attempt approval-gated fs.write (will be REJECTED first).
                    Ok(LlmResponse {
                        output: String::new(),
                        chunks: Vec::new(),
                        reasoning: None,
                        usage,
                        tool_calls: vec![LlmToolCall {
                            call_id: "c_write_reject".to_string(),
                            tool_id: TOOL_FS_WRITE.to_string(),
                            args: json!({
                                "path": "out/rejected.txt",
                                "content": "must_not_exist"
                            }),
                        }],
                    })
                }
                2 => {
                    // Turn 1 Hop 2: attempt approval-gated fs.write (will be APPROVED).
                    Ok(LlmResponse {
                        output: String::new(),
                        chunks: Vec::new(),
                        reasoning: None,
                        usage,
                        tool_calls: vec![LlmToolCall {
                            call_id: "c_write_ok".to_string(),
                            tool_id: TOOL_FS_WRITE.to_string(),
                            args: json!({
                                "path": "out/approved.txt",
                                "content": "approved_payload_42"
                            }),
                        }],
                    })
                }
                3 => {
                    // Turn 1 Hop 3: summarize all tool outputs.
                    let tool_msgs: Vec<&str> = messages
                        .iter()
                        .filter(|m| m.role == "tool")
                        .map(|m| m.content.as_str())
                        .collect();
                    Ok(LlmResponse {
                        output: tool_msgs.join("||"),
                        chunks: Vec::new(),
                        reasoning: None,
                        usage,
                        tool_calls: Vec::new(),
                    })
                }
                _ => {
                    // Turn 2: verify mounted_tool_schema was evicted after Turn 1.
                    Ok(LlmResponse {
                        output: "turn2_evicted".to_string(),
                        chunks: Vec::new(),
                        reasoning: None,
                        usage,
                        tool_calls: Vec::new(),
                    })
                }
            }
        })
    }
}

#[tokio::test]
async fn sandbox_tool_executor_e2e_covers_fs_http_approval_and_jit_eviction() -> TestResult {
    let tmp = TempSandboxDir::new()?;
    fs::write(tmp.0.join("seed.txt"), "seed_data_123")?;

    // Local mock HTTP target for http.get.
    let mock_http = Router::new().route("/ping", get(|| async { "0123456789ABCDEF_EXTRA" }));
    let http_listener = TcpListener::bind("127.0.0.1:0").await?;
    let http_addr = http_listener.local_addr()?;
    let http_srv = tokio::spawn(async move {
        let _ = axum::serve(http_listener, mock_http).await;
    });

    let hub = spawn_sandbox_hub().await?;
    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    let recorded = Arc::new(Mutex::new(Vec::new()));
    let provider = Arc::new(SandboxFlowMockProvider {
        http_url: format!("http://{http_addr}/ping"),
        recorded: Arc::clone(&recorded),
        step: Arc::new(AtomicUsize::new(0)),
    });

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let mut cfg = NodeConfig::new(
        format!("ws://{}/v1/ws/node", hub.addr),
        "node_sbx",
        NODE_TOKEN,
    );
    cfg.work_dir = Some(tmp.0.clone());

    let node_task = tokio::spawn(async move {
        run_node(cfg, provider, async {
            let _ = shutdown_rx.await;
        })
        .await
    });

    // Wait for node registration broadcast (op=401).
    let reg = recv_ws(&mut client_ws).await?;
    assert_eq!(reg.op, OpCode::NodeStateBroadcast);

    // Submit Turn 1.
    send_ws(
        &mut client_ws,
        OpCode::ClientInput,
        1,
        &ClientInputPayload {
            space_id: "sp_sbx".to_string(),
            target_node_id: Some("node_sbx".to_string()),
            input_type: 0,
            content: "run_sandbox_tools".to_string(),
        },
    )
    .await?;

    // Wait for first op=404 approval pending (fs.write -> out/rejected.txt).
    let first_approval = loop {
        let env = recv_ws(&mut client_ws).await?;
        if env.op == OpCode::ApprovalPendingBroadcast {
            break serde_json::from_value::<ApprovalPendingPayload>(env.p)?;
        }
    };
    assert_eq!(first_approval.tool_id, TOOL_FS_WRITE);
    // File MUST NOT exist on disk while waiting for approval.
    assert!(!tmp.0.join("out/rejected.txt").exists());

    // Human REJECTS first fs.write.
    send_ws(
        &mut client_ws,
        OpCode::ApprovalDecision,
        2,
        &ApprovalDecisionPayload {
            approval_id: first_approval.approval_id,
            decision: ApprovalDecision::Reject,
        },
    )
    .await?;

    // Wait for second op=404 approval pending (fs.write -> out/approved.txt).
    let second_approval = loop {
        let env = recv_ws(&mut client_ws).await?;
        if env.op == OpCode::ApprovalPendingBroadcast {
            break serde_json::from_value::<ApprovalPendingPayload>(env.p)?;
        }
    };
    assert_eq!(second_approval.tool_id, TOOL_FS_WRITE);
    // Rejected file STILL MUST NOT exist, and approved file MUST NOT exist before decision.
    assert!(!tmp.0.join("out/rejected.txt").exists());
    assert!(!tmp.0.join("out/approved.txt").exists());

    // Human APPROVES second fs.write (`AllowOnce`).
    send_ws(
        &mut client_ws,
        OpCode::ApprovalDecision,
        3,
        &ApprovalDecisionPayload {
            approval_id: second_approval.approval_id,
            decision: ApprovalDecision::AllowOnce,
        },
    )
    .await?;

    // Wait for Turn 1 completion (`op=403`, `StreamEventKind::Done`).
    let turn1_output = loop {
        let env = recv_ws(&mut client_ws).await?;
        if env.op == OpCode::TurnStreamBroadcast {
            let ts: TurnStreamPayload = serde_json::from_value(env.p)?;
            if ts.event_kind == StreamEventKind::Done {
                break ts.delta;
            }
        }
    };

    // Verify real tool outcomes inside the aggregated trace.
    assert!(turn1_output.contains("seed.txt"));
    assert!(turn1_output.contains("seed_data_123"));
    assert!(turn1_output.contains("\"err_code\":2001"));
    assert!(turn1_output.contains("0123456789ABCDEF"));
    assert!(turn1_output.contains("\"truncated\":true"));
    assert!(turn1_output.contains("\"status_code\":2001"));
    assert!(turn1_output.contains("out/approved.txt"));

    // Verify real disk state inside KHORA_WORK_DIR.
    assert!(!tmp.0.join("out/rejected.txt").exists());
    assert_eq!(
        fs::read_to_string(tmp.0.join("out/approved.txt"))?,
        "approved_payload_42"
    );

    // Wait for node to return to Idle (2), then submit Turn 2 to confirm JIT schema eviction.
    let _idle = loop {
        let env = recv_ws(&mut client_ws).await?;
        if env.op == OpCode::NodeStateBroadcast
            && env.p["next_state"] == json!(LifecycleState::Idle as u8)
        {
            break env;
        }
    };

    send_ws(
        &mut client_ws,
        OpCode::ClientInput,
        4,
        &ClientInputPayload {
            space_id: "sp_sbx".to_string(),
            target_node_id: Some("node_sbx".to_string()),
            input_type: 0,
            content: "check_eviction".to_string(),
        },
    )
    .await?;

    loop {
        let env = recv_ws(&mut client_ws).await?;
        if env.op == OpCode::TurnStreamBroadcast {
            let ts: TurnStreamPayload = serde_json::from_value(env.p)?;
            if ts.event_kind == StreamEventKind::Done {
                assert_eq!(ts.delta, "turn2_evicted");
                break;
            }
        }
    }

    // Verify JIT mount happened during Turn 1 and was evicted before Turn 2.
    {
        let calls = recorded.lock().map_err(|_| "lock_poisoned")?;
        assert_eq!(calls.len(), 5);
        // Hop 0 had no mounted schema yet.
        assert!(!calls[0][1].content.contains("mounted_tool_schema"));
        // Hop 1..3 had mounted schema during Turn 1.
        assert!(calls[1][1].content.contains("mounted_tool_schema"));
        assert!(calls[3][1].content.contains("mounted_tool_schema"));
        // Turn 2 has ZERO mounted_tool_schema (single-turn eviction verified!).
        assert!(!calls[4][1].content.contains("mounted_tool_schema"));
    }

    let _ = shutdown_tx.send(());
    let _ = node_task.await??;
    http_srv.abort();
    Ok(())
}
