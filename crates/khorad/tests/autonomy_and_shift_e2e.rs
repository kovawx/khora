//! End-to-end tests for:
//! 1. Standard 3-tier `SecurityPolicy` (`RequireApproval` / `Allowlist` / `FullAccess`):
//!    - Agent self-declaration on `op=101` (`RegisterPayload`) takes precedence over Hub defaults
//!    - Full pass-through via `op=102` (`WelcomePayload`), `op=105` (`MetaSyncPayload`), and `op=202` (`TurnDispatchPayload`)
//!    - Non-blocking timeout resolution (`sweep_approval_timeouts`) unblocking waiting nodes via `op=208`
//! 2. Decoupled `NodePricing` (pure rate card — never restricts daytime availability) and explicit
//!    `ScheduledTask` (start time + responsible `owner_node_id`), created via both REST `POST /v1/schedules`
//!    and Hub-native agent tool `khora.schedule_task`, persisted across SQLite Hub restarts.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use khora_core::{HubEngine, WORLD_TOOL_SCHEDULE_TASK};
use khora_proto::{
    ApprovalTimeoutAction, ClientInputPayload, CorePayload, CreateScheduledTaskBody,
    EmpiricalStats, Envelope, ErrCode, FeatureFlags, GovPolicy, LifecycleState, MetaSyncPayload,
    NodeContract, NodeKind, NodeMeta, NodePricing, OpCode, PROTOCOL_VERSION, PricingWindow,
    ReasonCode, RegisterPayload, ScheduledTask, SecurityPolicy, SecurityTier, Space, SpaceType,
    StateChangePayload, TokenRole, ToolExecReqPayload, ToolExecResPayload, TurnDispatchPayload,
    TurnDonePayload, UsageStats, WelcomePayload,
};
use khorad::{HubState, TokenStore, build_router};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type WsClient = WebSocketStream<MaybeTlsStream<TcpStream>>;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ADMIN_TOKEN: &str = "sec_admin_tok_1";
const CLIENT_TOKEN: &str = "sec_client_tok_2";
const NODE_A_TOKEN: &str = "sec_node_a_tok_3";
const NODE_B_TOKEN: &str = "sec_node_b_tok_4";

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

fn temp_db_path(tag: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("khora_sched_{tag}_{nanos}_{seq}.sqlite3"))
}

fn make_node_meta(node_id: &str, approval_tools: Vec<String>) -> NodeMeta {
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::AUTO_SLEEP | FeatureFlags::SLEEP_CONSOLIDATION,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 32_000,
            protocol_caps: 3,
            allowed_tools: vec![
                "fs.read".to_string(),
                "fs.write".to_string(),
                "fs.patch".to_string(),
                "cmd.exec".to_string(),
                "net.send".to_string(),
                WORLD_TOOL_SCHEDULE_TASK.to_string(),
            ],
            approval_required_tools: approval_tools,
            idle_sleep_sec: 300,
            token_budget_daily: 200_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload::default(),
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    }
}

async fn spawn_hub_with_engine(
    engine: Arc<HubEngine>,
    node_bindings: &[(&str, &str)],
) -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin_sched", TokenRole::Admin)?;
    tokens.insert_token(CLIENT_TOKEN, "client_sched", TokenRole::Client)?;
    for (tok, nid) in node_bindings {
        tokens.insert_token(*tok, *nid, TokenRole::Node)?;
    }

    let state = Arc::new(HubState::new(engine, tokens));
    let app = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(TestHub {
        addr,
        state,
        handle,
    })
}

async fn raw_http_json(
    addr: SocketAddr,
    method: &str,
    path: &str,
    auth_token: Option<&str>,
    body: Option<&str>,
) -> TestResult<(u16, String)> {
    let mut stream = TcpStream::connect(addr).await?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if let Some(tok) = auth_token {
        req.push_str(&format!("Authorization: Bearer {tok}\r\n"));
    }
    if let Some(payload) = body {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
        req.push_str("\r\n");
        req.push_str(payload);
    } else {
        req.push_str("\r\n");
    }

    stream.write_all(req.as_bytes()).await?;
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await?;
    let raw = String::from_utf8(buf)?;
    let (head, resp_body) = raw
        .split_once("\r\n\r\n")
        .ok_or("malformed_http_response")?;
    let status_line = head.lines().next().ok_or("missing_status_line")?;
    let code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .ok_or("missing_status_code")?
        .parse()?;
    Ok((code, resp_body.to_string()))
}

async fn connect_ws(addr: SocketAddr, path: &str, token: &str) -> TestResult<WsClient> {
    let url = format!("ws://{addr}{path}");
    let mut req = url.into_client_request()?;
    req.headers_mut().insert(
        "Authorization",
        HeaderValue::from_str(&format!("Bearer {token}"))?,
    );
    let (ws, _) = tokio_tungstenite::connect_async(req).await?;
    Ok(ws)
}

async fn send_frame<T: Serialize>(ws: &mut WsClient, op: OpCode, payload: &T) -> TestResult {
    static FRAME_SEQ: AtomicU64 = AtomicU64::new(1);
    let env = Envelope {
        v: PROTOCOL_VERSION,
        op,
        seq: FRAME_SEQ.fetch_add(1, Ordering::Relaxed),
        ref_seq: None,
        ts: 0,
        p: serde_json::to_value(payload)?,
    };
    ws.send(Message::Text(serde_json::to_string(&env)?.into()))
        .await?;
    Ok(())
}

async fn recv_frame(ws: &mut WsClient) -> TestResult<Envelope> {
    let maybe = timeout(Duration::from_secs(3), ws.next()).await?;
    let msg = maybe.ok_or("ws_closed")??;
    match msg {
        Message::Text(text) => Ok(serde_json::from_str(&text)?),
        other => Err(format!("unexpected_ws_msg:{other:?}").into()),
    }
}

async fn recv_until_op(ws: &mut WsClient, target_op: OpCode) -> TestResult<Envelope> {
    for _ in 0..16 {
        let env = recv_frame(ws).await?;
        if env.op == target_op {
            return Ok(env);
        }
    }
    Err(format!("op_not_received:{target_op:?}").into())
}

fn node_state(engine: &HubEngine, node_id: &str) -> TestResult<LifecycleState> {
    Ok(engine
        .nodes()
        .get_node(node_id)?
        .ok_or("missing_node")?
        .meta
        .lifecycle_state)
}

async fn register_node_ws(
    addr: SocketAddr,
    token: &str,
    node_id: &str,
    declared_policy: Option<SecurityPolicy>,
) -> TestResult<(WsClient, WelcomePayload)> {
    let mut ws = connect_ws(addr, "/v1/ws/node", token).await?;
    send_frame(
        &mut ws,
        OpCode::NodeRegister,
        &RegisterPayload {
            node_id: node_id.to_string(),
            node_kind: NodeKind::ApiShell,
            cached_meta_version: 0,
            local_tools: Vec::new(),
            quota_ratio: 1.0,
            load_ratio: 0.0,
            security_policy: declared_policy,
        },
    )
    .await?;
    let welcome_env = recv_frame(&mut ws).await?;
    assert_eq!(welcome_env.op, OpCode::NodeWelcome);
    let welcome: WelcomePayload = serde_json::from_value(welcome_env.p)?;
    Ok((ws, welcome))
}

#[tokio::test]
async fn security_tier_agent_self_declaration_passthrough_and_timeout_e2e() -> TestResult {
    let engine = Arc::new(HubEngine::new()?);
    engine.upsert_node_meta(make_node_meta(
        "n_agent",
        vec![
            "fs.write".to_string(),
            "fs.patch".to_string(),
            "cmd.exec".to_string(),
            "net.send".to_string(),
        ],
    ))?;
    engine.create_space(Space {
        space_id: "sp_sec".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_agent".to_string()],
        shared_mem_scope_id: "mem_sp_sec".to_string(),
        stage_hint: None,
        max_turns: 20,
        token_budget_cap: 100_000,
        on_close_archive_mode: 0,
    })?;

    // Hub default is strict RequireApproval (0)
    engine.set_node_security_policy("n_agent", SecurityPolicy::default(), 100)?;

    let hub = spawn_hub_with_engine(Arc::clone(&engine), &[(NODE_A_TOKEN, "n_agent")]).await?;

    // 1. Agent connects and self-declares Allowlist (1) -> Agent declaration takes precedence!
    let agent_declared = SecurityPolicy {
        tier: SecurityTier::Allowlist,
        tool_allowlist: vec!["fs.write".to_string()],
        cmd_allowlist: vec!["cargo".to_string()],
        approval_timeout_sec: 10,
        approval_timeout_action: ApprovalTimeoutAction::RejectAndContinue,
    };
    let (mut node_ws, welcome) = register_node_ws(
        hub.addr,
        NODE_A_TOKEN,
        "n_agent",
        Some(agent_declared.clone()),
    )
    .await?;
    assert_eq!(welcome.security_policy.as_ref(), Some(&agent_declared));

    let (get_code, get_body) = raw_http_json(
        hub.addr,
        "GET",
        "/v1/nodes/n_agent/security",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(get_code, 200);
    let got_policy: SecurityPolicy = serde_json::from_str(&get_body)?;
    assert_eq!(got_policy, agent_declared);

    let mut client_ws = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    // 2. Dispatch passes through effective security_policy inside op=202 TurnDispatchPayload
    let dispatched = hub.state.submit_and_dispatch(
        "client_1",
        ClientInputPayload {
            space_id: "sp_sec".to_string(),
            target_node_id: Some("n_agent".to_string()),
            input_type: 0,
            content: "implement_feature".to_string(),
        },
    )?;
    let turn_id = dispatched.payload.turn_id.clone();
    let dispatch_env = recv_until_op(&mut node_ws, OpCode::TurnDispatch).await?;
    let dispatch_payload: TurnDispatchPayload = serde_json::from_value(dispatch_env.p)?;
    assert_eq!(dispatch_payload.security_policy, Some(agent_declared));

    // 3. Allowlisted tool (`fs.write`) & allowlisted command (`cargo`) execute without pausing
    send_frame(
        &mut node_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: turn_id.clone(),
            tool_id: "fs.write".to_string(),
            args: json!({"path": "src/lib.rs", "content": "pub fn ok() {}"}),
        },
    )
    .await?;
    let write_res: ToolExecResPayload =
        serde_json::from_value(recv_until_op(&mut node_ws, OpCode::ToolExecRes).await?.p)?;
    assert_eq!(write_res.status_code, 0);

    send_frame(
        &mut node_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: turn_id.clone(),
            tool_id: "cmd.exec".to_string(),
            args: json!({"program": "cargo", "args": ["test"]}),
        },
    )
    .await?;
    let cargo_res: ToolExecResPayload =
        serde_json::from_value(recv_until_op(&mut node_ws, OpCode::ToolExecRes).await?.p)?;
    assert_eq!(cargo_res.status_code, 0);

    // 4. Non-allowlisted command (`powershell`) pauses with op=404 and unblocks via timeout sweep
    send_frame(
        &mut node_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: turn_id.clone(),
            tool_id: "cmd.exec".to_string(),
            args: json!({"program": "powershell", "args": ["-Command", "echo hi"]}),
        },
    )
    .await?;
    let pending_env = recv_until_op(&mut client_ws, OpCode::ApprovalPendingBroadcast).await?;
    assert_eq!(pending_env.op, OpCode::ApprovalPendingBroadcast);
    assert_eq!(node_state(&engine, "n_agent")?, LifecycleState::Blocked);

    let future_ts = hub.state.now_ts() + 30;
    assert_eq!(hub.state.sweep_approval_timeouts(future_ts)?, 1);

    let unblock_res: ToolExecResPayload =
        serde_json::from_value(recv_until_op(&mut node_ws, OpCode::ToolExecRes).await?.p)?;
    assert_eq!(unblock_res.status_code, ErrCode::PermissionDenied as u16);
    assert_eq!(node_state(&engine, "n_agent")?, LifecycleState::Busy);

    // 5. Admin updates security tier to FullAccess (2) -> hot-pushes op=105 to live node!
    let full_policy = SecurityPolicy {
        tier: SecurityTier::FullAccess,
        tool_allowlist: Vec::new(),
        cmd_allowlist: Vec::new(),
        approval_timeout_sec: 0,
        approval_timeout_action: ApprovalTimeoutAction::RejectAndContinue,
    };
    let (put_code, _) = raw_http_json(
        hub.addr,
        "PUT",
        "/v1/nodes/n_agent/security",
        Some(ADMIN_TOKEN),
        Some(&serde_json::to_string(&full_policy)?),
    )
    .await?;
    assert_eq!(put_code, 200);

    let sync_env = recv_until_op(&mut node_ws, OpCode::NodeMetaSync).await?;
    let sync: MetaSyncPayload = serde_json::from_value(sync_env.p)?;
    assert_eq!(sync.security_policy, Some(full_policy));

    // FullAccess auto-approves `net.send`, while disallowed `shell.rm_rf` still gets 2001
    send_frame(
        &mut node_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: turn_id.clone(),
            tool_id: "net.send".to_string(),
            args: json!({"url": "https://example.invalid"}),
        },
    )
    .await?;
    let net_res: ToolExecResPayload =
        serde_json::from_value(recv_until_op(&mut node_ws, OpCode::ToolExecRes).await?.p)?;
    assert_eq!(net_res.status_code, 0);

    send_frame(
        &mut node_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id,
            tool_id: "shell.rm_rf".to_string(),
            args: json!({}),
        },
    )
    .await?;
    let err_env = recv_until_op(&mut node_ws, OpCode::Error).await?;
    assert_eq!(
        err_env.p.get("err_code").and_then(Value::as_u64),
        Some(u64::from(ErrCode::PermissionDenied as u16))
    );

    Ok(())
}

#[tokio::test]
async fn pricing_decoupled_daytime_usable_and_scheduled_tasks_rest_plus_agent_tool_e2e()
-> TestResult {
    let db_path = temp_db_path("pricing_and_schedules");

    // Fixed UTC day timestamps:
    let day_base: i64 = 20_000 * 86_400;
    let ts_daytime = day_base + 10 * 3600; // 10:00 UTC = 18:00 Beijing (standard price)
    let ts_night_open = day_base + 16 * 3600 + 35 * 60; // 16:35 UTC = 00:35 Beijing (DeepSeek 50% off)
    let ts_followup = ts_night_open + 300; // 16:40 UTC

    let ds_pricing = NodePricing {
        base_in_micros_per_1m: 270_000,
        base_cached_in_micros_per_1m: 70_000,
        base_out_micros_per_1m: 1_100_000,
        windows: vec![PricingWindow::deepseek_offpeak_utc()],
    };

    let recurring_task_id: String;

    // === Boot 1: Configure pricing, verify daytime immediate execution, schedule via REST + Agent tool ===
    {
        let engine = Arc::new(HubEngine::with_db_path(&db_path)?);
        engine.upsert_node_meta(make_node_meta("n_deepseek", Vec::new()))?;
        engine.upsert_node_meta(make_node_meta("n_standard", Vec::new()))?;
        engine.create_space(Space {
            space_id: "sp_team".to_string(),
            space_type: SpaceType::DynamicGroup,
            gov_policy: GovPolicy::Autonomous,
            member_ids: vec!["n_deepseek".to_string(), "n_standard".to_string()],
            shared_mem_scope_id: "mem_sp_team".to_string(),
            stage_hint: None,
            max_turns: 30,
            token_budget_cap: 500_000,
            on_close_archive_mode: 0,
        })?;

        let hub = spawn_hub_with_engine(
            Arc::clone(&engine),
            &[(NODE_A_TOKEN, "n_deepseek"), (NODE_B_TOKEN, "n_standard")],
        )
        .await?;

        // 1. Configure DeepSeek time-of-day pricing via REST
        let (put_code, _) = raw_http_json(
            hub.addr,
            "PUT",
            "/v1/nodes/n_deepseek/pricing",
            Some(ADMIN_TOKEN),
            Some(&serde_json::to_string(&ds_pricing)?),
        )
        .await?;
        assert_eq!(put_code, 200);

        let (get_code, get_body) = raw_http_json(
            hub.addr,
            "GET",
            "/v1/nodes/n_deepseek/pricing",
            Some(ADMIN_TOKEN),
            None,
        )
        .await?;
        assert_eq!(get_code, 200);
        let got_pricing: NodePricing = serde_json::from_str(&get_body)?;
        assert_eq!(got_pricing, ds_pricing);

        let (mut ws_ds, _) = register_node_ws(hub.addr, NODE_A_TOKEN, "n_deepseek", None).await?;
        let (mut ws_std, _) = register_node_ws(hub.addr, NODE_B_TOKEN, "n_standard", None).await?;

        // 2. Daytime immediate usability: n_deepseek is NEVER locked or forcibly queued during daytime!
        let day_dispatch = engine.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_team".to_string(),
                target_node_id: Some("n_deepseek".to_string()),
                input_type: 0,
                content: "urgent_daytime_task".to_string(),
            },
            ts_daytime,
        )?;
        assert_eq!(day_dispatch.target_node_id, "n_deepseek");
        hub.state.send_dispatch(&day_dispatch)?;
        let recv_day: TurnDispatchPayload =
            serde_json::from_value(recv_until_op(&mut ws_ds, OpCode::TurnDispatch).await?.p)?;
        assert_eq!(recv_day.input.content, "urgent_daytime_task");
        send_frame(
            &mut ws_ds,
            OpCode::TurnDone,
            &TurnDonePayload {
                turn_id: recv_day.turn_id,
                status_code: 0,
                output: "daytime_ok".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
        )
        .await?;
        let _ack = recv_until_op(&mut ws_ds, OpCode::Ack).await?;

        // 3. Cost-aware routing during discount window (16:35 UTC = 50% off) picks n_deepseek over n_standard
        let cheap_dispatch = engine.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_team".to_string(),
                target_node_id: None,
                input_type: 0,
                content: "auto_pick_cheapest".to_string(),
            },
            ts_night_open,
        )?;
        assert_eq!(cheap_dispatch.target_node_id, "n_deepseek");
        engine.handle_turn_done(
            "n_deepseek",
            TurnDonePayload {
                turn_id: cheap_dispatch.payload.turn_id,
                status_code: 0,
                output: "cheap_ok".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            ts_night_open + 5,
        )?;

        // 4. Create a daily recurring scheduled task via REST POST /v1/schedules (explicit time + owner)
        let body = CreateScheduledTaskBody {
            space_id: "sp_team".to_string(),
            owner_node_id: "n_deepseek".to_string(),
            content: "nightly_batch_audit".to_string(),
            start_at_ts: Some(ts_night_open),
            delay_sec: None,
            repeat_interval_sec: 86_400,
        };
        let (post_code, post_body) = raw_http_json(
            hub.addr,
            "POST",
            "/v1/schedules",
            Some(CLIENT_TOKEN),
            Some(&serde_json::to_string(&body)?),
        )
        .await?;
        assert_eq!(post_code, 201);
        let created: ScheduledTask = serde_json::from_str(&post_body)?;
        assert_eq!(created.owner_node_id, "n_deepseek");
        assert_eq!(created.start_at_ts, ts_night_open);
        assert_eq!(created.repeat_interval_sec, 86_400);
        recurring_task_id = created.task_id;

        // 5. Agent `n_standard` invokes `khora.schedule_task` tool to schedule a task for `n_deepseek`!
        let std_dispatch = hub.state.submit_and_dispatch(
            "client_1",
            ClientInputPayload {
                space_id: "sp_team".to_string(),
                target_node_id: Some("n_standard".to_string()),
                input_type: 0,
                content: "plan_overnight_followup".to_string(),
            },
        )?;
        let _std_env = recv_until_op(&mut ws_std, OpCode::TurnDispatch).await?;
        send_frame(
            &mut ws_std,
            OpCode::ToolExecReq,
            &ToolExecReqPayload {
                turn_id: std_dispatch.payload.turn_id,
                tool_id: WORLD_TOOL_SCHEDULE_TASK.to_string(),
                args: json!({
                    "owner_node_id": "n_deepseek",
                    "content": "agent_scheduled_followup",
                    "start_at_ts": ts_followup
                }),
            },
        )
        .await?;
        let tool_res: ToolExecResPayload =
            serde_json::from_value(recv_until_op(&mut ws_std, OpCode::ToolExecRes).await?.p)?;
        assert_eq!(tool_res.status_code, 0);
        assert_eq!(
            tool_res
                .result
                .get("executed_by_hub")
                .and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            tool_res.result.get("owner_node_id").and_then(Value::as_str),
            Some("n_deepseek")
        );
    }

    // === Boot 2: Restart Hub from same SQLite DB; verify pricing & scheduled tasks fire on time ===
    {
        let engine = Arc::new(HubEngine::with_db_path(&db_path)?);
        assert_eq!(engine.get_node_pricing("n_deepseek")?, ds_pricing);
        assert_eq!(engine.list_scheduled_tasks()?.len(), 2);

        let hub = spawn_hub_with_engine(
            Arc::clone(&engine),
            &[(NODE_A_TOKEN, "n_deepseek"), (NODE_B_TOKEN, "n_standard")],
        )
        .await?;

        let (mut ws_ds, _) = register_node_ws(hub.addr, NODE_A_TOKEN, "n_deepseek", None).await?;

        // Put n_deepseek into Sleeping(5) to verify scheduled task auto-wakes the designated owner
        engine.handle_node_state_change(
            StateChangePayload {
                node_id: "n_deepseek".to_string(),
                space_id: None,
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Sleeping,
                reason_code: ReasonCode::IdleTimeout,
                turn_id: None,
            },
            ts_daytime,
        )?;
        assert_eq!(node_state(&engine, "n_deepseek")?, LifecycleState::Sleeping);

        // Before start_at_ts: nothing fires
        let early = hub.state.sweep_scheduled_tasks(ts_night_open - 60)?;
        assert!(early.dispatches.is_empty());
        assert_eq!(node_state(&engine, "n_deepseek")?, LifecycleState::Sleeping);

        // At start_at_ts (ts_night_open): recurring task wakes n_deepseek and dispatches op=202!
        let due_1 = hub.state.sweep_scheduled_tasks(ts_night_open)?;
        assert_eq!(due_1.dispatched_task_ids, vec![recurring_task_id.clone()]);
        assert_eq!(due_1.dispatches.len(), 1);
        let d1: TurnDispatchPayload =
            serde_json::from_value(recv_until_op(&mut ws_ds, OpCode::TurnDispatch).await?.p)?;
        assert_eq!(d1.input.content, "nightly_batch_audit");

        // Complete turn 1
        send_frame(
            &mut ws_ds,
            OpCode::TurnDone,
            &TurnDonePayload {
                turn_id: d1.turn_id,
                status_code: 0,
                output: "audit_done".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
        )
        .await?;
        let _ack = recv_until_op(&mut ws_ds, OpCode::Ack).await?;

        // At ts_followup: agent-scheduled one-shot task fires!
        let due_2 = hub.state.sweep_scheduled_tasks(ts_followup)?;
        assert_eq!(due_2.dispatches.len(), 1);
        let d2: TurnDispatchPayload =
            serde_json::from_value(recv_until_op(&mut ws_ds, OpCode::TurnDispatch).await?.p)?;
        assert_eq!(d2.input.content, "agent_scheduled_followup");

        // Verify recurring task advanced +86_400s and one-shot task is now disabled with last_run_ts
        let (list_code, list_body) =
            raw_http_json(hub.addr, "GET", "/v1/schedules", Some(CLIENT_TOKEN), None).await?;
        assert_eq!(list_code, 200);
        let tasks: Vec<ScheduledTask> = serde_json::from_str(&list_body)?;
        let rec = tasks
            .iter()
            .find(|t| t.task_id == recurring_task_id)
            .ok_or("missing_recurring")?;
        assert!(rec.enabled);
        assert_eq!(rec.start_at_ts, ts_night_open + 86_400);
        assert_eq!(rec.last_run_ts, Some(ts_night_open));

        let oneshot = tasks
            .iter()
            .find(|t| t.content == "agent_scheduled_followup")
            .ok_or("missing_oneshot")?;
        assert!(!oneshot.enabled);
        assert_eq!(oneshot.last_run_ts, Some(ts_followup));

        // Cancel recurring task via DELETE /v1/schedules/{task_id}
        let (del_code, _) = raw_http_json(
            hub.addr,
            "DELETE",
            &format!("/v1/schedules/{recurring_task_id}"),
            Some(CLIENT_TOKEN),
            None,
        )
        .await?;
        assert_eq!(del_code, 200);
        assert_eq!(engine.list_scheduled_tasks()?.len(), 1);
    }

    let _ = std::fs::remove_file(&db_path);
    Ok(())
}
