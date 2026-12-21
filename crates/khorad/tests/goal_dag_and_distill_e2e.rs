//! End-to-end tests for Goal DAG Collaboration & Long-Term Knowledge Distillation Closed Loops:
//! 1. Persistent Goal/Subtask DAG (`POST /v1/goals`, `POST /v1/goals/{id}/subtasks`),
//!    dependency unlocking, independent auto-verification (`InReview`), failure/rejection
//!    self-healing retry with feedback injection, Goal-completion pinned card auto-distillation,
//!    and SQLite WAL restart durability.
//! 2. Long-Term Memory Closed Loops: Bit 4 + Bit 2 automatic Sleep-to-Evolution proposal
//!    generation (idempotent) + `POST /v1/memory/distill` high-signal knowledge promotion
//!    (idempotent).

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_core::{
    DISTILLED_KNOWLEDGE_TAG, HubEngine, WORLD_TOOL_GOAL_ADD_SUBTASK, WORLD_TOOL_GOAL_CREATE,
    WORLD_TOOL_GOAL_STATUS, WORLD_TOOL_SUBTASK_COMPLETE, WORLD_TOOL_SUBTASK_VERIFY,
};
use khora_proto::{
    CorePayload, CreateGoalBody, CreateSubtaskBody, DistillMemoryOutcome, DistillMemoryReq,
    EmpiricalStats, Envelope, EvolutionProposal, FeatureFlags, GoalRecord, GoalStatus,
    GoalWithSubtasks, GovPolicy, LifecycleState, MemScope, MemSearchReqPayload,
    MemSearchResPayload, MemTier, MemWriteReqPayload, NodeContract, NodeKind, NodeMeta, OpCode,
    PROTOCOL_VERSION, ProposalStatus, ReasonCode, RegisterPayload, Space, SpaceType,
    StateChangePayload, SubtaskRecord, SubtaskStatus, TokenRole, ToolExecReqPayload,
    ToolExecResPayload, TurnDispatchPayload, TurnDonePayload, UsageStats,
};
use khorad::{HubState, TokenStore, build_router};
use serde::Serialize;
use serde::de::DeserializeOwned;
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

const ADMIN_TOKEN: &str = "dag_admin_tok";
const DEV_TOKEN: &str = "dag_dev_tok";
const REV_TOKEN: &str = "dag_rev_tok";

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDb {
    dir: PathBuf,
    db_path: PathBuf,
}

impl TempDb {
    fn new(tag: &str) -> TestResult<Self> {
        let n = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("khora_dag_e2e_{tag}_{}_{}", std::process::id(), n));
        fs::create_dir_all(&dir)?;
        let db_path = dir.join("khora.db");
        Ok(Self { dir, db_path })
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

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

fn make_dag_node_meta(node_id: &str, flags: FeatureFlags) -> NodeMeta {
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags: flags,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 32_000,
            protocol_caps: 3,
            allowed_tools: vec![
                WORLD_TOOL_GOAL_CREATE.to_string(),
                WORLD_TOOL_GOAL_ADD_SUBTASK.to_string(),
                WORLD_TOOL_GOAL_STATUS.to_string(),
                WORLD_TOOL_SUBTASK_COMPLETE.to_string(),
                WORLD_TOOL_SUBTASK_VERIFY.to_string(),
            ],
            approval_required_tools: Vec::new(),
            idle_sleep_sec: 300,
            token_budget_daily: 100_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: format!("essence_{node_id}"),
            samples: Vec::new(),
        },
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    }
}

async fn boot_hub(engine: HubEngine) -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin", TokenRole::Admin)?;
    tokens.insert_token(DEV_TOKEN, "n_dev", TokenRole::Node)?;
    tokens.insert_token(REV_TOKEN, "n_rev", TokenRole::Node)?;

    let state = Arc::new(HubState::new(Arc::new(engine), tokens));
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

async fn http_json<T: DeserializeOwned>(
    addr: SocketAddr,
    method: &str,
    path: &str,
    auth_token: &str,
    body: Option<&impl Serialize>,
) -> TestResult<(u16, T)> {
    let mut stream = TcpStream::connect(addr).await?;
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nAuthorization: Bearer {auth_token}\r\n"
    );
    if let Some(payload) = body {
        let encoded = serde_json::to_string(payload)?;
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n\r\n", encoded.len()));
        req.push_str(&encoded);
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
    let parsed: T = serde_json::from_str(resp_body)?;
    Ok((code, parsed))
}

async fn http_get_json<T: DeserializeOwned>(
    addr: SocketAddr,
    path: &str,
    auth_token: &str,
) -> TestResult<(u16, T)> {
    let none: Option<&Value> = None;
    http_json(addr, "GET", path, auth_token, none).await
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
    for _ in 0..32 {
        let env = recv_frame(ws).await?;
        if env.op == target_op {
            return Ok(env);
        }
    }
    Err(format!("op_not_received:{target_op:?}").into())
}

async fn register_node(addr: SocketAddr, token: &str, node_id: &str) -> TestResult<WsClient> {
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
            security_policy: None,
        },
    )
    .await?;
    let welcome = recv_until_op(&mut ws, OpCode::NodeWelcome).await?;
    assert_eq!(welcome.op, OpCode::NodeWelcome);
    Ok(ws)
}

async fn finish_turn_and_idle(
    ws: &mut WsClient,
    node_id: &str,
    space_id: &str,
    turn_id: &str,
    output: &str,
) -> TestResult {
    send_frame(
        ws,
        OpCode::TurnDone,
        &TurnDonePayload {
            turn_id: turn_id.to_string(),
            status_code: 0,
            output: output.to_string(),
            usage: UsageStats {
                in_tokens: 10,
                cached_in_tokens: 0,
                out_tokens: 12,
                latency_ms: 15,
            },
            phases: Vec::new(),
        },
    )
    .await?;
    let _ = recv_until_op(ws, OpCode::Ack).await?;
    send_frame(
        ws,
        OpCode::NodeStateChange,
        &StateChangePayload {
            node_id: node_id.to_string(),
            space_id: Some(space_id.to_string()),
            prev_state: LifecycleState::Busy,
            next_state: LifecycleState::Idle,
            reason_code: ReasonCode::Normal,
            turn_id: Some(turn_id.to_string()),
        },
    )
    .await?;
    let _ = recv_until_op(ws, OpCode::Ack).await?;
    Ok(())
}

#[tokio::test]
async fn goal_dag_auto_verify_self_heal_distill_and_persist_e2e() -> TestResult {
    let tmp = TempDb::new("goal_dag")?;
    let engine = HubEngine::with_db_path(&tmp.db_path)?;
    engine
        .nodes()
        .upsert_profile(make_dag_node_meta("n_dev", FeatureFlags::empty()))?;
    engine
        .nodes()
        .upsert_profile(make_dag_node_meta("n_rev", FeatureFlags::empty()))?;
    engine.create_space(Space {
        space_id: "sp_dag".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_dev".to_string(), "n_rev".to_string()],
        shared_mem_scope_id: "mem_sp_dag".to_string(),
        stage_hint: Some("dag_collab".to_string()),
        max_turns: 40,
        token_budget_cap: 100_000,
        on_close_archive_mode: 0,
    })?;

    let hub = boot_hub(engine).await?;
    let mut dev_ws = register_node(hub.addr, DEV_TOKEN, "n_dev").await?;
    let mut rev_ws = register_node(hub.addr, REV_TOKEN, "n_rev").await?;

    // 1. Create Goal via REST.
    let (code, goal): (u16, GoalRecord) = http_json(
        hub.addr,
        "POST",
        "/v1/goals",
        ADMIN_TOKEN,
        Some(&CreateGoalBody {
            goal_id: Some("goal_dag_01".to_string()),
            space_id: "sp_dag".to_string(),
            objective: "ship_auth_guard".to_string(),
            acceptance_criteria: Some("edge_case_tests_pass".to_string()),
            max_retries: Some(2),
        }),
    )
    .await?;
    assert_eq!(code, 201);
    assert_eq!(goal.goal_id, "goal_dag_01");
    assert_eq!(goal.status, GoalStatus::Active);

    // 2. Add st_1 (n_dev + verifier n_rev) -> unlocks & dispatches immediately.
    let (code, st1): (u16, SubtaskRecord) = http_json(
        hub.addr,
        "POST",
        "/v1/goals/goal_dag_01/subtasks",
        ADMIN_TOKEN,
        Some(&CreateSubtaskBody {
            subtask_id: Some("st_1".to_string()),
            owner_node_id: Some("n_dev".to_string()),
            verifier_node_id: Some("n_rev".to_string()),
            depends_on: Vec::new(),
            required_caps: Vec::new(),
            resource_locks: Vec::new(),
            reasoning_effort: None,
            content: "implement_jwt_guard".to_string(),
            max_retries: Some(2),
        }),
    )
    .await?;
    assert_eq!(code, 201);
    assert_eq!(st1.status, SubtaskStatus::Running);

    let dev_disp_1: TurnDispatchPayload =
        serde_json::from_value(recv_until_op(&mut dev_ws, OpCode::TurnDispatch).await?.p)?;
    let prompt_1: Value = serde_json::from_str(&dev_disp_1.input.content)?;
    assert_eq!(prompt_1["kind"], "goal_subtask");
    assert_eq!(prompt_1["subtask_id"], "st_1");
    assert_eq!(prompt_1["retry"], 0);

    // 3. Add st_2 depending on st_1 -> MUST remain Pending (0) while st_1 is incomplete.
    let (code, st2): (u16, SubtaskRecord) = http_json(
        hub.addr,
        "POST",
        "/v1/goals/goal_dag_01/subtasks",
        ADMIN_TOKEN,
        Some(&CreateSubtaskBody {
            subtask_id: Some("st_2".to_string()),
            owner_node_id: Some("n_dev".to_string()),
            verifier_node_id: None,
            depends_on: vec!["st_1".to_string()],
            required_caps: Vec::new(),
            resource_locks: Vec::new(),
            reasoning_effort: None,
            content: "deploy_auth_guard".to_string(),
            max_retries: Some(1),
        }),
    )
    .await?;
    assert_eq!(code, 201);
    assert_eq!(st2.status, SubtaskStatus::Pending);

    // 4. n_dev marks Busy, completes st_1 attempt 1 -> auto-dispatches verification to n_rev!
    send_frame(
        &mut dev_ws,
        OpCode::NodeStateChange,
        &StateChangePayload {
            node_id: "n_dev".to_string(),
            space_id: Some("sp_dag".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Busy,
            reason_code: ReasonCode::EventWake,
            turn_id: Some(dev_disp_1.turn_id.clone()),
        },
    )
    .await?;
    let _ = recv_until_op(&mut dev_ws, OpCode::Ack).await?;

    send_frame(
        &mut dev_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: dev_disp_1.turn_id.clone(),
            tool_id: WORLD_TOOL_SUBTASK_COMPLETE.to_string(),
            args: json!({
                "subtask_id": "st_1",
                "ok": true,
                "summary": "draft_v1",
            }),
        },
    )
    .await?;
    let exec_res_1: ToolExecResPayload =
        serde_json::from_value(recv_until_op(&mut dev_ws, OpCode::ToolExecRes).await?.p)?;
    assert_eq!(exec_res_1.status_code, 0);
    finish_turn_and_idle(
        &mut dev_ws,
        "n_dev",
        "sp_dag",
        &dev_disp_1.turn_id,
        "done_1",
    )
    .await?;

    // n_rev automatically receives verification turn.
    let rev_disp_1: TurnDispatchPayload =
        serde_json::from_value(recv_until_op(&mut rev_ws, OpCode::TurnDispatch).await?.p)?;
    let verify_prompt_1: Value = serde_json::from_str(&rev_disp_1.input.content)?;
    assert_eq!(verify_prompt_1["kind"], "goal_subtask_verify");
    assert_eq!(verify_prompt_1["subtask_id"], "st_1");
    assert_eq!(verify_prompt_1["result_summary"], "draft_v1");

    // 5. n_rev REJECTS -> engine self-heals (retries = 1) and auto-dispatches retry w/ feedback to n_dev!
    send_frame(
        &mut rev_ws,
        OpCode::NodeStateChange,
        &StateChangePayload {
            node_id: "n_rev".to_string(),
            space_id: Some("sp_dag".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Busy,
            reason_code: ReasonCode::EventWake,
            turn_id: Some(rev_disp_1.turn_id.clone()),
        },
    )
    .await?;
    let _ = recv_until_op(&mut rev_ws, OpCode::Ack).await?;

    send_frame(
        &mut rev_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: rev_disp_1.turn_id.clone(),
            tool_id: WORLD_TOOL_SUBTASK_VERIFY.to_string(),
            args: json!({
                "subtask_id": "st_1",
                "approved": false,
                "feedback": "missing_edge_case_test",
            }),
        },
    )
    .await?;
    let verify_res_1: ToolExecResPayload =
        serde_json::from_value(recv_until_op(&mut rev_ws, OpCode::ToolExecRes).await?.p)?;
    assert_eq!(verify_res_1.status_code, 0);
    finish_turn_and_idle(
        &mut rev_ws,
        "n_rev",
        "sp_dag",
        &rev_disp_1.turn_id,
        "rejected",
    )
    .await?;

    // n_dev automatically receives self-healed retry #1 with reviewer feedback!
    let dev_disp_retry: TurnDispatchPayload =
        serde_json::from_value(recv_until_op(&mut dev_ws, OpCode::TurnDispatch).await?.p)?;
    let prompt_retry: Value = serde_json::from_str(&dev_disp_retry.input.content)?;
    assert_eq!(prompt_retry["kind"], "goal_subtask");
    assert_eq!(prompt_retry["subtask_id"], "st_1");
    assert_eq!(prompt_retry["retry"], 1);
    assert_eq!(prompt_retry["last_feedback"], "missing_edge_case_test");

    // 6. n_dev fixes st_1 and completes -> n_rev approves -> st_2 auto-unlocks and dispatches!
    send_frame(
        &mut dev_ws,
        OpCode::NodeStateChange,
        &StateChangePayload {
            node_id: "n_dev".to_string(),
            space_id: Some("sp_dag".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Busy,
            reason_code: ReasonCode::EventWake,
            turn_id: Some(dev_disp_retry.turn_id.clone()),
        },
    )
    .await?;
    let _ = recv_until_op(&mut dev_ws, OpCode::Ack).await?;
    send_frame(
        &mut dev_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: dev_disp_retry.turn_id.clone(),
            tool_id: WORLD_TOOL_SUBTASK_COMPLETE.to_string(),
            args: json!({
                "subtask_id": "st_1",
                "ok": true,
                "summary": "fixed_with_edge_tests",
            }),
        },
    )
    .await?;
    let _ = recv_until_op(&mut dev_ws, OpCode::ToolExecRes).await?;
    finish_turn_and_idle(
        &mut dev_ws,
        "n_dev",
        "sp_dag",
        &dev_disp_retry.turn_id,
        "fixed",
    )
    .await?;

    let rev_disp_2: TurnDispatchPayload =
        serde_json::from_value(recv_until_op(&mut rev_ws, OpCode::TurnDispatch).await?.p)?;
    send_frame(
        &mut rev_ws,
        OpCode::NodeStateChange,
        &StateChangePayload {
            node_id: "n_rev".to_string(),
            space_id: Some("sp_dag".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Busy,
            reason_code: ReasonCode::EventWake,
            turn_id: Some(rev_disp_2.turn_id.clone()),
        },
    )
    .await?;
    let _ = recv_until_op(&mut rev_ws, OpCode::Ack).await?;
    send_frame(
        &mut rev_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: rev_disp_2.turn_id.clone(),
            tool_id: WORLD_TOOL_SUBTASK_VERIFY.to_string(),
            args: json!({
                "subtask_id": "st_1",
                "approved": true,
                "feedback": "lgtm",
            }),
        },
    )
    .await?;
    let _ = recv_until_op(&mut rev_ws, OpCode::ToolExecRes).await?;
    finish_turn_and_idle(&mut rev_ws, "n_rev", "sp_dag", &rev_disp_2.turn_id, "lgtm").await?;

    // st_2 MUST now be automatically dispatched to n_dev!
    let dev_disp_st2: TurnDispatchPayload =
        serde_json::from_value(recv_until_op(&mut dev_ws, OpCode::TurnDispatch).await?.p)?;
    let prompt_st2: Value = serde_json::from_str(&dev_disp_st2.input.content)?;
    assert_eq!(prompt_st2["subtask_id"], "st_2");

    // 7. n_dev completes st_2 -> Goal reaches Completed (2) and auto-distills pinned card!
    send_frame(
        &mut dev_ws,
        OpCode::NodeStateChange,
        &StateChangePayload {
            node_id: "n_dev".to_string(),
            space_id: Some("sp_dag".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Busy,
            reason_code: ReasonCode::EventWake,
            turn_id: Some(dev_disp_st2.turn_id.clone()),
        },
    )
    .await?;
    let _ = recv_until_op(&mut dev_ws, OpCode::Ack).await?;
    send_frame(
        &mut dev_ws,
        OpCode::ToolExecReq,
        &ToolExecReqPayload {
            turn_id: dev_disp_st2.turn_id.clone(),
            tool_id: WORLD_TOOL_SUBTASK_COMPLETE.to_string(),
            args: json!({
                "subtask_id": "st_2",
                "ok": true,
                "summary": "deployed_ok",
            }),
        },
    )
    .await?;
    let _ = recv_until_op(&mut dev_ws, OpCode::ToolExecRes).await?;
    finish_turn_and_idle(
        &mut dev_ws,
        "n_dev",
        "sp_dag",
        &dev_disp_st2.turn_id,
        "deployed",
    )
    .await?;

    let (code, detail): (u16, GoalWithSubtasks) =
        http_get_json(hub.addr, "/v1/goals/goal_dag_01", ADMIN_TOKEN).await?;
    assert_eq!(code, 200);
    assert_eq!(detail.goal.status, GoalStatus::Completed);
    let distilled_id = detail
        .goal
        .distilled_card_id
        .clone()
        .ok_or("missing_distilled_card_id")?;
    assert_eq!(detail.subtasks.len(), 2);
    assert!(
        detail
            .subtasks
            .iter()
            .all(|s| s.status == SubtaskStatus::Done)
    );
    assert_eq!(detail.subtasks[0].retries, 1);

    let (code, cards_res): (u16, MemSearchResPayload) = http_get_json(
        hub.addr,
        "/v1/memory/cards?scope=1&owner_id=sp_dag",
        ADMIN_TOKEN,
    )
    .await?;
    assert_eq!(code, 200);
    let distilled_card = cards_res
        .cards
        .iter()
        .find(|c| c.card_id == distilled_id)
        .ok_or("distilled_goal_card_missing")?;
    assert!(distilled_card.pinned);
    assert_eq!(distilled_card.mem_tier, MemTier::Hot);
    assert!(
        distilled_card
            .entity_ids
            .iter()
            .any(|e| e == DISTILLED_KNOWLEDGE_TAG)
    );
    assert!(distilled_card.summary.contains("ship_auth_guard"));

    // 8. Drop Hub and reopen SQLite WAL -> verify full durability across restart.
    drop(dev_ws);
    drop(rev_ws);
    drop(hub);

    let restarted = HubEngine::with_db_path(&tmp.db_path)?;
    let persisted = restarted.get_goal_with_subtasks("goal_dag_01")?;
    assert_eq!(persisted.goal.status, GoalStatus::Completed);
    assert_eq!(persisted.goal.distilled_card_id, Some(distilled_id));
    assert_eq!(persisted.subtasks.len(), 2);
    assert_eq!(persisted.subtasks[0].retries, 1);
    Ok(())
}

#[tokio::test]
async fn sleep_auto_evolution_and_knowledge_distillation_e2e() -> TestResult {
    let engine = HubEngine::new()?;
    let evo_flags = FeatureFlags::SLEEP_CONSOLIDATION | FeatureFlags::PERSONA_EVOLUTION;
    engine
        .nodes()
        .upsert_profile(make_dag_node_meta("n_dev", evo_flags))?;
    engine.create_space(Space {
        space_id: "sp_mem".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::Autonomous,
        member_ids: vec!["n_dev".to_string()],
        shared_mem_scope_id: "mem_sp_mem".to_string(),
        stage_hint: None,
        max_turns: 20,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    })?;

    let hub = boot_hub(engine).await?;

    // 1. Register n_dev and write 3 Hot private cards.
    hub.state.engine().handle_node_register(
        RegisterPayload {
            node_id: "n_dev".to_string(),
            node_kind: NodeKind::ApiShell,
            cached_meta_version: 0,
            local_tools: Vec::new(),
            quota_ratio: 1.0,
            load_ratio: 0.0,
            security_policy: None,
        },
        1_000,
    )?;
    for idx in 1..=3 {
        hub.state.engine().handle_mem_write(
            "n_dev",
            TokenRole::Node,
            MemWriteReqPayload {
                mem_scope: MemScope::Private,
                space_id: None,
                summary: format!("hot_private_lesson_{idx}"),
                entity_ids: vec!["rust_style".to_string()],
                source_event_ids: Vec::new(),
                importance: 0.9,
            },
            1_000 + idx,
        )?;
    }

    // Enter Sleeping (5) -> Bit 4 + Bit 2 auto-applies 1 Accepted EvolutionProposal (rollbackable).
    hub.state.engine().handle_node_state_change(
        StateChangePayload {
            node_id: "n_dev".to_string(),
            space_id: Some("sp_mem".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Sleeping,
            reason_code: ReasonCode::IdleTimeout,
            turn_id: None,
        },
        1_020,
    )?;

    let (code, proposals_1): (u16, Vec<EvolutionProposal>) = http_get_json(
        hub.addr,
        "/v1/evolution/proposals?node_id=n_dev&status=1",
        ADMIN_TOKEN,
    )
    .await?;
    assert_eq!(code, 200);
    assert_eq!(proposals_1.len(), 1);
    assert_eq!(proposals_1[0].status_code, ProposalStatus::Accepted);
    assert!(proposals_1[0].previous_essence.is_some());
    assert!(
        proposals_1[0]
            .proposed_essence
            .contains("hot_private_lesson_1")
    );

    // Wake and sleep again -> idempotent: MUST NOT create duplicate auto-applied proposals.
    hub.state.engine().handle_node_state_change(
        StateChangePayload {
            node_id: "n_dev".to_string(),
            space_id: Some("sp_mem".to_string()),
            prev_state: LifecycleState::Sleeping,
            next_state: LifecycleState::Idle,
            reason_code: ReasonCode::EventWake,
            turn_id: None,
        },
        1_030,
    )?;
    hub.state.engine().handle_node_state_change(
        StateChangePayload {
            node_id: "n_dev".to_string(),
            space_id: Some("sp_mem".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Sleeping,
            reason_code: ReasonCode::IdleTimeout,
            turn_id: None,
        },
        1_040,
    )?;
    let (code, proposals_2): (u16, Vec<EvolutionProposal>) = http_get_json(
        hub.addr,
        "/v1/evolution/proposals?node_id=n_dev&status=1",
        ADMIN_TOKEN,
    )
    .await?;
    assert_eq!(code, 200);
    assert_eq!(proposals_2.len(), 1);

    // 2. Write 2 high-importance SpaceShared cards and recall them twice so recall_count >= 2.
    hub.state.engine().handle_mem_write(
        "n_dev",
        TokenRole::Node,
        MemWriteReqPayload {
            mem_scope: MemScope::SpaceShared,
            space_id: Some("sp_mem".to_string()),
            summary: "auth_token_rotation_every_24h".to_string(),
            entity_ids: vec!["svc_auth".to_string()],
            source_event_ids: Vec::new(),
            importance: 0.92,
        },
        1_050,
    )?;
    hub.state.engine().handle_mem_write(
        "n_dev",
        TokenRole::Node,
        MemWriteReqPayload {
            mem_scope: MemScope::SpaceShared,
            space_id: Some("sp_mem".to_string()),
            summary: "auth_jwt_clock_skew_le_30s".to_string(),
            entity_ids: vec!["svc_auth".to_string()],
            source_event_ids: Vec::new(),
            importance: 0.90,
        },
        1_051,
    )?;
    for ts in [1_060, 1_061] {
        let recalled = hub.state.engine().handle_mem_search(
            "n_dev",
            TokenRole::Node,
            MemSearchReqPayload {
                query: "auth".to_string(),
                scopes: vec![MemScope::SpaceShared],
                space_id: Some("sp_mem".to_string()),
                max_tokens: Some(1_024),
                include_cold: false,
            },
            ts,
        )?;
        assert_eq!(recalled.cards.len(), 2);
    }

    // Distill recurring high-signal cards -> pinned GlobalShared card via REST.
    let (code, distill_1): (u16, DistillMemoryOutcome) = http_json(
        hub.addr,
        "POST",
        "/v1/memory/distill",
        ADMIN_TOKEN,
        Some(&DistillMemoryReq {
            space_id: Some("sp_mem".to_string()),
            node_id: None,
            promote_global: true,
        }),
    )
    .await?;
    assert_eq!(code, 200);
    assert_eq!(distill_1.created_card_ids.len(), 1);
    assert_eq!(distill_1.skipped_existing, 0);

    // Repeat call -> strictly idempotent.
    let (code, distill_2): (u16, DistillMemoryOutcome) = http_json(
        hub.addr,
        "POST",
        "/v1/memory/distill",
        ADMIN_TOKEN,
        Some(&DistillMemoryReq {
            space_id: Some("sp_mem".to_string()),
            node_id: None,
            promote_global: true,
        }),
    )
    .await?;
    assert_eq!(code, 200);
    assert!(distill_2.created_card_ids.is_empty());
    assert_eq!(distill_2.skipped_existing, 1);

    let (code, global_res): (u16, MemSearchResPayload) =
        http_get_json(hub.addr, "/v1/memory/cards?scope=2", ADMIN_TOKEN).await?;
    assert_eq!(code, 200);
    let promoted = global_res
        .cards
        .iter()
        .find(|c| c.card_id == distill_1.created_card_ids[0])
        .ok_or("promoted_distilled_card_missing")?;
    assert!(promoted.pinned);
    assert_eq!(promoted.mem_tier, MemTier::Hot);
    assert!(
        promoted
            .entity_ids
            .iter()
            .any(|e| e == DISTILLED_KNOWLEDGE_TAG)
    );
    assert!(promoted.entity_ids.iter().any(|e| e == "svc_auth"));
    assert!(promoted.summary.contains("auth_token_rotation_every_24h"));
    assert!(promoted.summary.contains("auth_jwt_clock_skew_le_30s"));
    Ok(())
}
