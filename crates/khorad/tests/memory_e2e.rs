//! End-to-end async integration tests for Phase 2A cognitive memory engine in `khorad`:
//! 1. Private scope isolation (`node_a` private memory never leaks to `node_b`, `4001` on unauthorized access)
//! 2. Space-shared memory + 1-hop entity associative recall injected into `TurnDispatchPayload.recalled_cards`
//! 3. 0-Token decay cold archive exclusion + REST `PATCH` unfreeze (`2 -> 0`) restoring recall + REST `GET`/`DELETE`
//! 4. Admin offboard (`POST /v1/nodes/{id}/offboard`) preserving shared cards while purging/sealing private cards,
//!    removing from spaces, and broadcasting `op=401` + `op=402`.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_core::{DecayConfig, HubEngine};
use khora_proto::{
    AckPayload, ClientInputPayload, Envelope, ErrCode, ErrorBody, GovPolicy, LifecycleState,
    MemCardPatchPayload, MemScope, MemSearchReqPayload, MemSearchResPayload, MemTier,
    MemTierUpdateReqPayload, MemWriteReqPayload, MemWriteResPayload, MemoryCard, NodeKind,
    OffboardMemPolicy, OffboardReqPayload, OffboardResPayload, OpCode, PROTOCOL_VERSION,
    ReasonCode, RegisterPayload, Space, SpaceMemberAction, SpaceMemberPayload, SpaceType,
    StateChangePayload, TokenRole, TurnDispatchPayload, TurnDonePayload, UsageStats,
};
use khorad::{HubState, TokenStore, build_router};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type WsClient = WebSocketStream<MaybeTlsStream<TcpStream>>;
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ADMIN_TOKEN: &str = "mem_admin_secret_0";
const NODE_A_TOKEN: &str = "mem_node_a_secret_1";
const NODE_B_TOKEN: &str = "mem_node_b_secret_1";
const CLIENT_TOKEN: &str = "mem_client_secret_2";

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

async fn spawn_memory_hub() -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin_0", TokenRole::Admin)?;
    tokens.insert_token(NODE_A_TOKEN, "node_a", TokenRole::Node)?;
    tokens.insert_token(NODE_B_TOKEN, "node_b", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_0", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    engine.create_space(Space {
        space_id: "sp_07".to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::SteppedTurn,
        member_ids: vec!["node_a".to_string(), "node_b".to_string()],
        shared_mem_scope_id: "mem_sp_07".to_string(),
        stage_hint: Some("phase_2a".to_string()),
        max_turns: 20,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    })?;
    engine.create_space(Space {
        space_id: "sp_private_a".to_string(),
        space_type: SpaceType::Exclusive,
        gov_policy: GovPolicy::StrictFlow,
        member_ids: vec!["node_a".to_string()],
        shared_mem_scope_id: "mem_sp_private_a".to_string(),
        stage_hint: None,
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
        ts: 1_796_250_000,
        p: serde_json::to_value(payload)?,
    };
    let wire = serde_json::to_string(&env)?;
    ws.send(Message::Text(wire.into())).await?;
    Ok(())
}

async fn recv_ws_envelope(ws: &mut WsClient) -> TestResult<Envelope> {
    let frame = timeout(Duration::from_secs(3), async {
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
    .await??;

    let env: Envelope = serde_json::from_str(&frame)?;
    Ok(env)
}

async fn register_node(ws: &mut WsClient, node_id: &str, seq: u64) -> TestResult {
    send_ws_envelope(
        ws,
        OpCode::NodeRegister,
        seq,
        &RegisterPayload {
            node_id: node_id.to_string(),
            node_kind: NodeKind::ExternalAdapter,
            cached_meta_version: 0,
            local_tools: vec![],
            quota_ratio: 1.0,
            load_ratio: 0.1,
            security_policy: None,
        },
    )
    .await?;
    let welcome = recv_ws_envelope(ws).await?;
    assert_eq!(welcome.op, OpCode::NodeWelcome);
    Ok(())
}

async fn raw_http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> TestResult<(u16, String)> {
    let mut stream = TcpStream::connect(addr).await?;
    let payload = body.unwrap_or("");
    let auth_line = match token {
        Some(t) => format!("Authorization: Bearer {t}\r\n"),
        None => String::new(),
    };
    let content_headers = if body.is_some() {
        format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            payload.len()
        )
    } else {
        "Content-Length: 0\r\n".to_string()
    };
    let raw_req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n{auth_line}{content_headers}\r\n{payload}"
    );
    stream.write_all(raw_req.as_bytes()).await?;
    stream.flush().await?;

    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await?;
    let text = String::from_utf8(resp)?;
    let (head, resp_body) = text
        .split_once("\r\n\r\n")
        .ok_or("malformed_http_response")?;
    let status_line = head.lines().next().ok_or("missing_status_line")?;
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .ok_or("missing_status_code")?
        .parse()?;
    Ok((status_code, resp_body.to_string()))
}

#[tokio::test]
async fn private_scope_isolation_never_leaks_and_returns_4001_on_unauthorized_access() -> TestResult
{
    let hub = spawn_memory_hub().await?;
    let mut node_a = connect_ws(hub.addr, "/v1/ws/node", NODE_A_TOKEN).await?;
    let mut node_b = connect_ws(hub.addr, "/v1/ws/node", NODE_B_TOKEN).await?;
    register_node(&mut node_a, "node_a", 1).await?;
    register_node(&mut node_b, "node_b", 1).await?;

    // 1. node_a writes a Private memory card (op=303 -> 304).
    send_ws_envelope(
        &mut node_a,
        OpCode::MemWriteReq,
        2,
        &MemWriteReqPayload {
            mem_scope: MemScope::Private,
            space_id: None,
            summary: "node_a secret vault password rotation schedule".to_string(),
            entity_ids: vec!["ent_vault".to_string()],
            source_event_ids: vec![],
            importance: 0.95,
        },
    )
    .await?;
    let write_res_env = recv_ws_envelope(&mut node_a).await?;
    assert_eq!(write_res_env.op, OpCode::MemWriteRes);
    assert_eq!(write_res_env.ref_seq, Some(2));
    let write_res: MemWriteResPayload = serde_json::from_value(write_res_env.p)?;
    let priv_card_id = write_res.card_id;

    // 2. node_b searches Private scope with exact matching query (op=301 -> 302) -> MUST be empty.
    send_ws_envelope(
        &mut node_b,
        OpCode::MemSearchReq,
        2,
        &MemSearchReqPayload {
            query: "secret vault password rotation".to_string(),
            scopes: vec![MemScope::Private],
            space_id: None,
            max_tokens: Some(512),
            include_cold: true,
        },
    )
    .await?;
    let search_b_env = recv_ws_envelope(&mut node_b).await?;
    assert_eq!(search_b_env.op, OpCode::MemSearchRes);
    let search_b: MemSearchResPayload = serde_json::from_value(search_b_env.p)?;
    assert!(search_b.cards.is_empty());

    // 3. node_b attempts op=305 (MemTierUpdateReq) on node_a's private card -> err_code=4001.
    send_ws_envelope(
        &mut node_b,
        OpCode::MemTierUpdateReq,
        3,
        &MemTierUpdateReqPayload {
            card_id: priv_card_id.clone(),
            mem_tier: Some(MemTier::ColdArchive),
            pinned: None,
            delete: false,
        },
    )
    .await?;
    let forbidden_env = recv_ws_envelope(&mut node_b).await?;
    assert_eq!(forbidden_env.op, OpCode::Error);
    assert_eq!(forbidden_env.ref_seq, Some(3));
    let err_body: ErrorBody = serde_json::from_value(forbidden_env.p)?;
    assert_eq!(err_body.err_code, ErrCode::MemScopeForbidden);
    assert_eq!(err_body.err_code as u16, 4001);

    // 4. node_b attempts op=301 searching SpaceShared of `sp_private_a` (not a member) -> 4001.
    send_ws_envelope(
        &mut node_b,
        OpCode::MemSearchReq,
        4,
        &MemSearchReqPayload {
            query: "anything".to_string(),
            scopes: vec![MemScope::SpaceShared],
            space_id: Some("sp_private_a".to_string()),
            max_tokens: Some(256),
            include_cold: false,
        },
    )
    .await?;
    let space_forbid_env = recv_ws_envelope(&mut node_b).await?;
    assert_eq!(space_forbid_env.op, OpCode::Error);
    assert_eq!(space_forbid_env.p, serde_json::json!({ "err_code": 4001 }));

    // 5. node_a attempts op=305 on a non-existent card -> err_code=4002.
    send_ws_envelope(
        &mut node_a,
        OpCode::MemTierUpdateReq,
        3,
        &MemTierUpdateReqPayload {
            card_id: "mc_does_not_exist".to_string(),
            mem_tier: Some(MemTier::Warm),
            pinned: None,
            delete: false,
        },
    )
    .await?;
    let not_found_env = recv_ws_envelope(&mut node_a).await?;
    assert_eq!(not_found_env.op, OpCode::Error);
    assert_eq!(not_found_env.p, serde_json::json!({ "err_code": 4002 }));

    // 6. node_a itself can update its own private card (op=305 -> Ack 900).
    send_ws_envelope(
        &mut node_a,
        OpCode::MemTierUpdateReq,
        4,
        &MemTierUpdateReqPayload {
            card_id: priv_card_id,
            mem_tier: None,
            pinned: Some(true),
            delete: false,
        },
    )
    .await?;
    let ok_ack = recv_ws_envelope(&mut node_a).await?;
    assert_eq!(ok_ack.op, OpCode::Ack);
    assert_eq!(ok_ack.ref_seq, Some(4));

    Ok(())
}

#[tokio::test]
async fn space_shared_and_one_hop_associative_recall_auto_injects_into_turn_dispatch() -> TestResult
{
    let hub = spawn_memory_hub().await?;
    let mut node_a = connect_ws(hub.addr, "/v1/ws/node", NODE_A_TOKEN).await?;
    let mut node_b = connect_ws(hub.addr, "/v1/ws/node", NODE_B_TOKEN).await?;
    let mut client = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    register_node(&mut node_a, "node_a", 1).await?;
    let _ = recv_ws_envelope(&mut client).await?;
    register_node(&mut node_b, "node_b", 1).await?;
    let _ = recv_ws_envelope(&mut client).await?;

    // node_a writes two SpaceShared cards linked via shared entity `svc_pg_main` (different wording).
    send_ws_envelope(
        &mut node_a,
        OpCode::MemWriteReq,
        2,
        &MemWriteReqPayload {
            mem_scope: MemScope::SpaceShared,
            space_id: Some("sp_07".to_string()),
            summary: "postgres cluster failover procedure uses patroni leader election".to_string(),
            entity_ids: vec!["svc_pg_main".to_string()],
            source_event_ids: vec![],
            importance: 0.9,
        },
    )
    .await?;
    let c1: MemWriteResPayload = serde_json::from_value(recv_ws_envelope(&mut node_a).await?.p)?;

    send_ws_envelope(
        &mut node_a,
        OpCode::MemWriteReq,
        3,
        &MemWriteReqPayload {
            mem_scope: MemScope::SpaceShared,
            space_id: Some("sp_07".to_string()),
            summary: "connection limit capped at 64 with 200ms retry ceiling".to_string(),
            entity_ids: vec!["svc_pg_main".to_string()],
            source_event_ids: vec![],
            importance: 0.85,
        },
    )
    .await?;
    let c2: MemWriteResPayload = serde_json::from_value(recv_ws_envelope(&mut node_a).await?.p)?;

    // Client submits op=201 targeting node_b referencing only the first card's vocabulary.
    send_ws_envelope(
        &mut client,
        OpCode::ClientInput,
        10,
        &ClientInputPayload {
            space_id: "sp_07".to_string(),
            target_node_id: Some("node_b".to_string()),
            input_type: 0,
            content: "execute postgres cluster failover procedure".to_string(),
        },
    )
    .await?;
    let ack_env = recv_ws_envelope(&mut client).await?;
    assert_eq!(ack_env.op, OpCode::Ack);
    let ack: AckPayload = serde_json::from_value(ack_env.p)?;
    let turn_id = ack.turn_id.ok_or("missing_turn_id")?;

    // node_b receives op=202 TurnDispatch with BOTH direct seed card and 1-hop associative card!
    let dispatch_env = recv_ws_envelope(&mut node_b).await?;
    assert_eq!(dispatch_env.op, OpCode::TurnDispatch);
    let dispatch: TurnDispatchPayload = serde_json::from_value(dispatch_env.p)?;
    let recalled_ids: Vec<&str> = dispatch
        .recalled_cards
        .iter()
        .map(|c| c.card_id.as_str())
        .collect();
    assert_eq!(recalled_ids, vec![c1.card_id.as_str(), c2.card_id.as_str()]);

    // Complete the turn and verify 0-Token event_log captured ClientInput, NodeStateChange, TurnDone.
    send_ws_envelope(
        &mut node_b,
        OpCode::NodeStateChange,
        2,
        &StateChangePayload {
            node_id: "node_b".to_string(),
            space_id: Some("sp_07".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Busy,
            reason_code: ReasonCode::EventWake,
            turn_id: Some(turn_id.clone()),
        },
    )
    .await?;
    let _ = recv_ws_envelope(&mut node_b).await?;

    send_ws_envelope(
        &mut node_b,
        OpCode::TurnDone,
        3,
        &TurnDonePayload {
            turn_id,
            status_code: 0,
            output: "failover_verified".to_string(),
            usage: UsageStats {
                in_tokens: 80,
                cached_in_tokens: 40,
                out_tokens: 20,
                latency_ms: 55,
            },
            phases: Vec::new(),
        },
    )
    .await?;
    let _ = recv_ws_envelope(&mut node_b).await?;

    let logged = hub.state.engine().poll_events(Some("sp_07"), None, 20)?;
    let ops: Vec<OpCode> = logged.iter().map(|e| e.op).collect();
    assert_eq!(
        ops,
        vec![
            OpCode::ClientInput,
            OpCode::NodeStateChange,
            OpCode::TurnDone,
        ]
    );
    Ok(())
}

#[tokio::test]
async fn decay_cold_archive_exclusion_and_rest_unfreeze_restores_recall() -> TestResult {
    let hub = spawn_memory_hub().await?;
    let mut node_a = connect_ws(hub.addr, "/v1/ws/node", NODE_A_TOKEN).await?;
    register_node(&mut node_a, "node_a", 1).await?;

    // Write a GlobalShared card.
    send_ws_envelope(
        &mut node_a,
        OpCode::MemWriteReq,
        2,
        &MemWriteReqPayload {
            mem_scope: MemScope::GlobalShared,
            space_id: None,
            summary: "telemetry exporter endpoint runs on port 9091".to_string(),
            entity_ids: vec!["svc_metrics".to_string()],
            source_event_ids: vec![],
            importance: 0.5,
        },
    )
    .await?;
    let write_res: MemWriteResPayload =
        serde_json::from_value(recv_ws_envelope(&mut node_a).await?.p)?;
    let card_id = write_res.card_id;

    // Trigger 0-Token decay sweep 45 days into the future -> card drops into ColdArchive (2).
    let future_ts = hub.state.now_ts() + 45 * 86_400;
    let swept = hub
        .state
        .engine()
        .run_memory_decay_sweep(future_ts, DecayConfig::default())?;
    assert_eq!(swept, 1);

    // Default WS search (include_cold = false) MUST exclude the decayed card.
    send_ws_envelope(
        &mut node_a,
        OpCode::MemSearchReq,
        3,
        &MemSearchReqPayload {
            query: "telemetry exporter endpoint".to_string(),
            scopes: vec![MemScope::GlobalShared],
            space_id: None,
            max_tokens: Some(512),
            include_cold: false,
        },
    )
    .await?;
    let cold_search: MemSearchResPayload =
        serde_json::from_value(recv_ws_envelope(&mut node_a).await?.p)?;
    assert!(cold_search.cards.is_empty());

    // Client audit GET /v1/memory/cards?scope=2&include_cold=true sees the cold card.
    let (get_status, get_body) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/memory/cards?scope=2&include_cold=true",
        Some(CLIENT_TOKEN),
        None,
    )
    .await?;
    assert_eq!(get_status, 200);
    let audit: MemSearchResPayload = serde_json::from_str(&get_body)?;
    assert_eq!(audit.cards.len(), 1);
    assert_eq!(audit.cards[0].mem_tier, MemTier::ColdArchive);

    // Client token attempting PATCH /v1/memory/cards/{id} -> 403 {"err_code":2001}.
    let patch_body = serde_json::to_string(&MemCardPatchPayload {
        mem_tier: Some(MemTier::Hot),
        pinned: None,
    })?;
    let (client_patch_status, client_patch_body) = raw_http_request(
        hub.addr,
        "PATCH",
        &format!("/v1/memory/cards/{card_id}"),
        Some(CLIENT_TOKEN),
        Some(&patch_body),
    )
    .await?;
    assert_eq!(client_patch_status, 403);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&client_patch_body)?,
        serde_json::json!({ "err_code": 2001 })
    );

    // Admin unfreezes card via PATCH /v1/memory/cards/{id} (2 -> 0).
    let (patch_status, patch_resp) = raw_http_request(
        hub.addr,
        "PATCH",
        &format!("/v1/memory/cards/{card_id}"),
        Some(ADMIN_TOKEN),
        Some(&patch_body),
    )
    .await?;
    assert_eq!(patch_status, 200);
    let unfrozen: MemoryCard = serde_json::from_str(&patch_resp)?;
    assert_eq!(unfrozen.mem_tier, MemTier::Hot);

    // Default WS search now immediately recalls the unfrozen card!
    send_ws_envelope(
        &mut node_a,
        OpCode::MemSearchReq,
        4,
        &MemSearchReqPayload {
            query: "telemetry exporter endpoint".to_string(),
            scopes: vec![MemScope::GlobalShared],
            space_id: None,
            max_tokens: Some(512),
            include_cold: false,
        },
    )
    .await?;
    let restored_search: MemSearchResPayload =
        serde_json::from_value(recv_ws_envelope(&mut node_a).await?.p)?;
    assert_eq!(restored_search.cards.len(), 1);
    assert_eq!(restored_search.cards[0].card_id, card_id);

    // Admin deletes the card via DELETE /v1/memory/cards/{id}.
    let (del_status, _) = raw_http_request(
        hub.addr,
        "DELETE",
        &format!("/v1/memory/cards/{card_id}"),
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(del_status, 200);

    let (after_del_status, after_del_body) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/memory/cards?scope=2&include_cold=true",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(after_del_status, 200);
    let after_del: MemSearchResPayload = serde_json::from_str(&after_del_body)?;
    assert!(after_del.cards.is_empty());

    Ok(())
}

#[tokio::test]
async fn offboard_preserves_shared_cards_purges_or_seals_private_and_broadcasts_401_402()
-> TestResult {
    let hub = spawn_memory_hub().await?;
    let mut client = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    let mut node_a = connect_ws(hub.addr, "/v1/ws/node", NODE_A_TOKEN).await?;
    let mut node_b = connect_ws(hub.addr, "/v1/ws/node", NODE_B_TOKEN).await?;

    register_node(&mut node_a, "node_a", 1).await?;
    let _ = recv_ws_envelope(&mut client).await?;
    register_node(&mut node_b, "node_b", 1).await?;
    let _ = recv_ws_envelope(&mut client).await?;

    // node_a writes Private + SpaceShared + GlobalShared cards.
    send_ws_envelope(
        &mut node_a,
        OpCode::MemWriteReq,
        2,
        &MemWriteReqPayload {
            mem_scope: MemScope::Private,
            space_id: None,
            summary: "node_a temporary scratchpad".to_string(),
            entity_ids: vec![],
            source_event_ids: vec![],
            importance: 0.8,
        },
    )
    .await?;
    let _ = recv_ws_envelope(&mut node_a).await?;

    send_ws_envelope(
        &mut node_a,
        OpCode::MemWriteReq,
        3,
        &MemWriteReqPayload {
            mem_scope: MemScope::SpaceShared,
            space_id: Some("sp_07".to_string()),
            summary: "shared team release checklist".to_string(),
            entity_ids: vec![],
            source_event_ids: vec![],
            importance: 0.9,
        },
    )
    .await?;
    let _ = recv_ws_envelope(&mut node_a).await?;

    send_ws_envelope(
        &mut node_a,
        OpCode::MemWriteReq,
        4,
        &MemWriteReqPayload {
            mem_scope: MemScope::GlobalShared,
            space_id: None,
            summary: "global deployment policy".to_string(),
            entity_ids: vec![],
            source_event_ids: vec![],
            importance: 0.9,
        },
    )
    .await?;
    let _ = recv_ws_envelope(&mut node_a).await?;

    // node_b writes a Private card to test ColdSeal policy as well.
    send_ws_envelope(
        &mut node_b,
        OpCode::MemWriteReq,
        2,
        &MemWriteReqPayload {
            mem_scope: MemScope::Private,
            space_id: None,
            summary: "node_b sealed audit note".to_string(),
            entity_ids: vec![],
            source_event_ids: vec![],
            importance: 0.8,
        },
    )
    .await?;
    let _ = recv_ws_envelope(&mut node_b).await?;

    // Non-admin attempting offboard -> 403 {"err_code":2001}.
    let purge_body = serde_json::to_string(&OffboardReqPayload {
        offboard_mem_policy: OffboardMemPolicy::PurgePrivate,
        target_node_id: None,
    })?;
    let (forbid_status, forbid_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/nodes/node_a/offboard",
        Some(CLIENT_TOKEN),
        Some(&purge_body),
    )
    .await?;
    assert_eq!(forbid_status, 403);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&forbid_body)?,
        serde_json::json!({ "err_code": 2001 })
    );

    // Admin offboards node_a with PurgePrivate (2).
    let (off_a_status, off_a_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/nodes/node_a/offboard",
        Some(ADMIN_TOKEN),
        Some(&purge_body),
    )
    .await?;
    assert_eq!(off_a_status, 200);
    let off_a: OffboardResPayload = serde_json::from_str(&off_a_body)?;
    assert_eq!(off_a.node_id, "node_a");
    assert_eq!(off_a.lifecycle_state, LifecycleState::Offboarded);
    assert_eq!(off_a.reason_code, ReasonCode::OffboardCommand);
    assert_eq!(off_a.affected_cards, 1);
    assert_eq!(off_a.removed_spaces, 2);

    // Client receives op=401 (Offboarded=6, OffboardCommand=501) and op=402 (Left=2) for both spaces.
    let state_bcast = recv_ws_envelope(&mut client).await?;
    assert_eq!(state_bcast.op, OpCode::NodeStateBroadcast);
    assert_eq!(state_bcast.p["next_state"], serde_json::json!(6));
    assert_eq!(state_bcast.p["reason_code"], serde_json::json!(501));
    let state_ev: StateChangePayload = serde_json::from_value(state_bcast.p)?;
    assert_eq!(state_ev.node_id, "node_a");

    let left_1_env = recv_ws_envelope(&mut client).await?;
    assert_eq!(left_1_env.op, OpCode::SpaceMemberBroadcast);
    let left_1: SpaceMemberPayload = serde_json::from_value(left_1_env.p)?;
    assert_eq!(left_1.node_id, "node_a");
    assert_eq!(left_1.action, SpaceMemberAction::Left);

    let left_2_env = recv_ws_envelope(&mut client).await?;
    assert_eq!(left_2_env.op, OpCode::SpaceMemberBroadcast);
    let left_2: SpaceMemberPayload = serde_json::from_value(left_2_env.p)?;
    assert_eq!(left_2.node_id, "node_a");
    assert_eq!(left_2.action, SpaceMemberAction::Left);

    // Verify node_a Private card was purged, while SpaceShared and GlobalShared cards remain intact!
    let (_, priv_a_body) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/memory/cards?scope=0&owner_id=node_a&include_cold=true",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    let priv_a: MemSearchResPayload = serde_json::from_str(&priv_a_body)?;
    assert!(priv_a.cards.is_empty());

    let (_, shared_body) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/memory/cards?scope=1&owner_id=sp_07&include_cold=false",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    let shared: MemSearchResPayload = serde_json::from_str(&shared_body)?;
    assert_eq!(shared.cards.len(), 1);

    let (_, global_body) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/memory/cards?scope=2&include_cold=false",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    let global: MemSearchResPayload = serde_json::from_str(&global_body)?;
    assert_eq!(global.cards.len(), 1);

    // Admin offboards node_b with ColdSeal (0) -> node_b Private card is sealed as ColdArchive (2).
    let seal_body = serde_json::to_string(&OffboardReqPayload {
        offboard_mem_policy: OffboardMemPolicy::ColdSeal,
        target_node_id: None,
    })?;
    let (off_b_status, _) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/nodes/node_b/offboard",
        Some(ADMIN_TOKEN),
        Some(&seal_body),
    )
    .await?;
    assert_eq!(off_b_status, 200);

    let (_, priv_b_body) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/memory/cards?scope=0&owner_id=node_b&include_cold=true",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    let priv_b: MemSearchResPayload = serde_json::from_str(&priv_b_body)?;
    assert_eq!(priv_b.cards.len(), 1);
    assert_eq!(priv_b.cards[0].mem_tier, MemTier::ColdArchive);

    Ok(())
}
