//! End-to-end integration tests for Phase 5A cognitive `FeatureFlags` and `op=405`:
//! 1. Bit 1 (`RELATION_IMPRESSION`): co-located peer relation hints only (0 Token when OFF or solo)
//! 2. Bit 4 (`SLEEP_CONSOLIDATION`): automatic batched consolidation into `Sleeping(5)` + cursor idempotency
//! 3. Bit 2 (`PERSONA_EVOLUTION`): gated proposal generation, non-mutating Pending, approval -> `op=105` push
//! 4. `op=405` (`MetricDeltaBroadcast`): live metric update broadcast to WS Client B + `ephemeral_hints` trigger

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use khora_core::HubEngine;
use khora_proto::{
    AckPayload, ClientInputPayload, CorePayload, EmpiricalStats, Envelope, ErrCode,
    EvolutionDecisionBody, EvolutionProposal, FeatureFlags, GovPolicy, LifecycleState, MemScope,
    MemSearchResPayload, MemWriteReqPayload, MetaSyncPayload, MetricDeltaPayload, MetricOp,
    MetricRule, MetricUpdateBody, NodeContract, NodeKind, NodeMeta, NodeMetaPatchPayload, OpCode,
    PROTOCOL_VERSION, ProposalStatus, ReasonCode, RegisterPayload, RelationImpression,
    RelationUpsertBody, Space, SpaceType, StateChangePayload, TokenRole, TurnDispatchPayload,
    TurnDonePayload, UsageStats,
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

const ADMIN_TOKEN: &str = "khora_admin_phase5a_0";
const NODE_TOKEN: &str = "khora_node_phase5a_1";
const CLIENT_TOKEN: &str = "khora_client_phase5a_2";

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

fn make_node_meta(
    node_id: &str,
    feature_flags: FeatureFlags,
    idle_sleep_sec: u32,
    essence: &str,
) -> NodeMeta {
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags,
        contract: NodeContract {
            cap_codes: vec![1001],
            effective_ctx_tokens: 16_384,
            protocol_caps: 3,
            allowed_tools: vec!["fs.read".to_string()],
            approval_required_tools: Vec::new(),
            idle_sleep_sec,
            token_budget_daily: 50_000,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload {
            essence: essence.to_string(),
            samples: vec!["sample_0".to_string()],
        },
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    }
}

fn make_space(space_id: &str) -> Space {
    Space {
        space_id: space_id.to_string(),
        space_type: SpaceType::DynamicGroup,
        gov_policy: GovPolicy::SteppedTurn,
        member_ids: Vec::new(),
        shared_mem_scope_id: format!("mem_{space_id}"),
        stage_hint: None,
        max_turns: 32,
        token_budget_cap: 50_000,
        on_close_archive_mode: 0,
    }
}

async fn spawn_hub_with(nodes: Vec<NodeMeta>, spaces: Vec<Space>) -> TestResult<TestHub> {
    let tokens = Arc::new(TokenStore::new());
    tokens.insert_token(ADMIN_TOKEN, "admin_a", TokenRole::Admin)?;
    tokens.insert_token(NODE_TOKEN, "node_auth", TokenRole::Node)?;
    tokens.insert_token(CLIENT_TOKEN, "client_b", TokenRole::Client)?;

    let engine = Arc::new(HubEngine::new()?);
    for meta in nodes {
        engine.nodes().upsert_profile(meta)?;
    }
    for sp in spaces {
        engine.create_space(sp)?;
    }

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
    ws.send(Message::Text(serde_json::to_string(&env)?.into()))
        .await?;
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
    Ok(serde_json::from_str(&frame)?)
}

async fn recv_ws_until_op(ws: &mut WsClient, target: OpCode) -> TestResult<Envelope> {
    timeout(Duration::from_secs(3), async {
        loop {
            let env = recv_ws_envelope(ws).await?;
            if env.op == target {
                return Ok::<Envelope, Box<dyn std::error::Error>>(env);
            }
        }
    })
    .await?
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

async fn register_ws_node(ws: &mut WsClient, node_id: &str) -> TestResult {
    send_ws_envelope(
        ws,
        OpCode::NodeRegister,
        1,
        &RegisterPayload {
            node_id: node_id.to_string(),
            node_kind: NodeKind::ApiShell,
            cached_meta_version: 0,
            local_tools: vec![],
            quota_ratio: 1.0,
            load_ratio: 0.0,
            security_policy: None,
        },
    )
    .await?;
    let welcome = recv_ws_envelope(ws).await?;
    assert_eq!(welcome.op, OpCode::NodeWelcome);
    Ok(())
}

#[tokio::test]
async fn relation_impression_bit_mounts_only_colocated_space_peers() -> TestResult {
    let hub = spawn_hub_with(
        vec![
            make_node_meta("node_a", FeatureFlags::empty(), 0, "core_a"),
            make_node_meta("n_peer", FeatureFlags::empty(), 0, "core_peer"),
            make_node_meta("n_unrelated", FeatureFlags::empty(), 0, "core_other"),
        ],
        vec![make_space("sp_shared"), make_space("sp_solo")],
    )
    .await?;

    hub.state.engine().join_space("sp_shared", "node_a")?;
    hub.state.engine().join_space("sp_shared", "n_peer")?;
    hub.state.engine().join_space("sp_solo", "node_a")?;

    let mut node_a = connect_ws(hub.addr, "/v1/ws/node", NODE_TOKEN).await?;
    register_ws_node(&mut node_a, "node_a").await?;
    let mut client_b = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    // Upsert relations for both n_peer (co-located in sp_shared) and n_unrelated (NOT in sp_shared).
    let (st1, _) = raw_http_request(
        hub.addr,
        "PUT",
        "/v1/nodes/node_a/relations/n_peer",
        Some(ADMIN_TOKEN),
        Some(&serde_json::to_string(&RelationUpsertBody {
            affinity: 0.8,
            note: "peer_ally".to_string(),
        })?),
    )
    .await?;
    assert_eq!(st1, 200);

    let (st2, _) = raw_http_request(
        hub.addr,
        "PUT",
        "/v1/nodes/node_a/relations/n_unrelated",
        Some(ADMIN_TOKEN),
        Some(&serde_json::to_string(&RelationUpsertBody {
            affinity: -0.9,
            note: "outside_peer".to_string(),
        })?),
    )
    .await?;
    assert_eq!(st2, 200);

    let (list_st, list_body) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/nodes/node_a/relations",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(list_st, 200);
    let rels: Vec<RelationImpression> = serde_json::from_str(&list_body)?;
    assert_eq!(rels.len(), 2);

    // 1. Bit 1 OFF -> relation_hints MUST be empty and omitted on the wire.
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        10,
        &ClientInputPayload {
            space_id: "sp_shared".to_string(),
            target_node_id: Some("node_a".to_string()),
            input_type: 0,
            content: "turn_flag_off".to_string(),
        },
    )
    .await?;
    let _ack = recv_ws_until_op(&mut client_b, OpCode::Ack).await?;
    let disp_off_env = recv_ws_until_op(&mut node_a, OpCode::TurnDispatch).await?;
    assert!(disp_off_env.p.get("relation_hints").is_none());
    let disp_off: TurnDispatchPayload = serde_json::from_value(disp_off_env.p)?;
    assert!(disp_off.relation_hints.is_empty());

    // 2. Enable Bit 1 (RELATION_IMPRESSION) via admin PATCH.
    let (patch_st, _) = raw_http_request(
        hub.addr,
        "PATCH",
        "/v1/nodes/node_a/meta",
        Some(ADMIN_TOKEN),
        Some(&serde_json::to_string(&NodeMetaPatchPayload {
            feature_flags: Some(FeatureFlags::RELATION_IMPRESSION),
            ..Default::default()
        })?),
    )
    .await?;
    assert_eq!(patch_st, 200);
    let _sync = recv_ws_until_op(&mut node_a, OpCode::NodeMetaSync).await?;

    // 3. Bit 1 ON, solo space -> 0 Token (relation_hints empty & omitted).
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        11,
        &ClientInputPayload {
            space_id: "sp_solo".to_string(),
            target_node_id: Some("node_a".to_string()),
            input_type: 0,
            content: "turn_solo".to_string(),
        },
    )
    .await?;
    let _ack = recv_ws_until_op(&mut client_b, OpCode::Ack).await?;
    let disp_solo_env = recv_ws_until_op(&mut node_a, OpCode::TurnDispatch).await?;
    assert!(disp_solo_env.p.get("relation_hints").is_none());

    // 4. Bit 1 ON, shared space with n_peer -> relation_hints contains ONLY n_peer.
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        12,
        &ClientInputPayload {
            space_id: "sp_shared".to_string(),
            target_node_id: Some("node_a".to_string()),
            input_type: 0,
            content: "turn_shared".to_string(),
        },
    )
    .await?;
    let _ack = recv_ws_until_op(&mut client_b, OpCode::Ack).await?;
    let disp_shared_env = recv_ws_until_op(&mut node_a, OpCode::TurnDispatch).await?;
    let disp_shared: TurnDispatchPayload = serde_json::from_value(disp_shared_env.p)?;
    assert_eq!(disp_shared.relation_hints.len(), 1);
    assert!(disp_shared.relation_hints[0].starts_with("n_peer:"));
    assert!(disp_shared.relation_hints[0].contains("peer_ally"));
    assert!(
        !disp_shared
            .relation_hints
            .iter()
            .any(|h| h.contains("n_unrelated"))
    );

    Ok(())
}

#[tokio::test]
async fn sleep_consolidation_bit_auto_creates_private_cards_and_is_idempotent() -> TestResult {
    let hub = spawn_hub_with(
        vec![
            make_node_meta(
                "node_sleep_on",
                FeatureFlags::AUTO_SLEEP | FeatureFlags::SLEEP_CONSOLIDATION,
                10,
                "core_sleep_on",
            ),
            make_node_meta(
                "node_sleep_off",
                FeatureFlags::AUTO_SLEEP,
                10,
                "core_sleep_off",
            ),
        ],
        vec![make_space("sp_work")],
    )
    .await?;

    hub.state.engine().join_space("sp_work", "node_sleep_on")?;
    hub.state.engine().join_space("sp_work", "node_sleep_off")?;

    let mut ws_on = connect_ws(hub.addr, "/v1/ws/node", NODE_TOKEN).await?;
    register_ws_node(&mut ws_on, "node_sleep_on").await?;
    let mut ws_off = connect_ws(hub.addr, "/v1/ws/node", NODE_TOKEN).await?;
    register_ws_node(&mut ws_off, "node_sleep_off").await?;
    let mut client_b = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;

    // Run one completed turn on each node.
    for (seq, node_id, ws_node, prompt, output) in [
        (
            10_u64,
            "node_sleep_on",
            &mut ws_on,
            "diagnose wal checkpoint",
            "wal checkpoint tuned to 1000 pages",
        ),
        (
            11_u64,
            "node_sleep_off",
            &mut ws_off,
            "diagnose tls cipher",
            "tls cipher suite verified",
        ),
    ] {
        send_ws_envelope(
            &mut client_b,
            OpCode::ClientInput,
            seq,
            &ClientInputPayload {
                space_id: "sp_work".to_string(),
                target_node_id: Some(node_id.to_string()),
                input_type: 0,
                content: prompt.to_string(),
            },
        )
        .await?;
        let ack_env = recv_ws_until_op(&mut client_b, OpCode::Ack).await?;
        let ack: AckPayload = serde_json::from_value(ack_env.p)?;
        let turn_id = ack.turn_id.ok_or("missing_turn_id")?;

        let _disp = recv_ws_until_op(ws_node, OpCode::TurnDispatch).await?;
        send_ws_envelope(
            ws_node,
            OpCode::TurnDone,
            seq + 100,
            &TurnDonePayload {
                turn_id,
                status_code: 0,
                output: output.to_string(),
                usage: UsageStats {
                    in_tokens: 40,
                    cached_in_tokens: 0,
                    out_tokens: 20,
                    latency_ms: 15,
                },
                phases: Vec::new(),
            },
        )
        .await?;
        let _done_ack = recv_ws_until_op(ws_node, OpCode::Ack).await?;
    }

    // Trigger idle auto-sleep (both transition Idle(2) -> Sleeping(5)).
    let future_ts = hub.state.now_ts() + 60;
    let slept = hub.state.sweep_idle_sleep(future_ts)?;
    assert_eq!(slept.len(), 2);
    assert!(
        slept
            .iter()
            .all(|s| s.next_state == LifecycleState::Sleeping)
    );

    // node_sleep_on (Bit 4 ON) automatically created traceable Private MemoryCards.
    let (st_on, body_on) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/memory/cards?scope=0&owner_id=node_sleep_on",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(st_on, 200);
    let cards_on: MemSearchResPayload = serde_json::from_str(&body_on)?;
    assert_eq!(cards_on.cards.len(), 1);
    assert_eq!(cards_on.cards[0].mem_scope, MemScope::Private);
    assert_eq!(cards_on.cards[0].owner_id, "node_sleep_on");
    assert!(!cards_on.cards[0].source_event_ids.is_empty());
    assert!(cards_on.cards[0].summary.contains("wal checkpoint"));

    // Re-running sleep consolidation creates 0 duplicate cards (cursor advanced!).
    let rerun_ids = hub
        .state
        .engine()
        .run_sleep_consolidation("node_sleep_on", future_ts + 1)?;
    assert!(rerun_ids.is_empty());
    let after_rerun = hub.state.engine().list_cards_audit(
        Some(MemScope::Private),
        Some("node_sleep_on"),
        true,
    )?;
    assert_eq!(after_rerun.len(), 1);

    // node_sleep_off (Bit 4 OFF) created 0 cards.
    let cards_off = hub.state.engine().list_cards_audit(
        Some(MemScope::Private),
        Some("node_sleep_off"),
        true,
    )?;
    assert!(cards_off.is_empty());

    // Verify explicit transition into Sleeping(5) via op=104 also triggers consolidation for new events.
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        12,
        &ClientInputPayload {
            space_id: "sp_work".to_string(),
            target_node_id: Some("node_sleep_on".to_string()),
            input_type: 0,
            content: "second_wave_input".to_string(),
        },
    )
    .await?;
    let ack2_env = recv_ws_until_op(&mut client_b, OpCode::Ack).await?;
    let ack2: AckPayload = serde_json::from_value(ack2_env.p)?;
    let turn_id_2 = ack2.turn_id.ok_or("missing_turn_id_2")?;
    let _disp2 = recv_ws_until_op(&mut ws_on, OpCode::TurnDispatch).await?;
    send_ws_envelope(
        &mut ws_on,
        OpCode::TurnDone,
        120,
        &TurnDonePayload {
            turn_id: turn_id_2,
            status_code: 0,
            output: "second_wave_done".to_string(),
            usage: UsageStats::default(),
            phases: Vec::new(),
        },
    )
    .await?;
    let _done_ack2 = recv_ws_until_op(&mut ws_on, OpCode::Ack).await?;

    send_ws_envelope(
        &mut ws_on,
        OpCode::NodeStateChange,
        121,
        &StateChangePayload {
            node_id: "node_sleep_on".to_string(),
            space_id: None,
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Sleeping,
            reason_code: ReasonCode::IdleTimeout,
            turn_id: None,
        },
    )
    .await?;
    let _sleep_ack = recv_ws_until_op(&mut ws_on, OpCode::Ack).await?;

    let after_second_sleep = hub.state.engine().list_cards_audit(
        Some(MemScope::Private),
        Some("node_sleep_on"),
        true,
    )?;
    assert_eq!(after_second_sleep.len(), 2);

    Ok(())
}

#[tokio::test]
async fn persona_evolution_bit_gates_proposals_and_pushes_op_105_on_accept() -> TestResult {
    let hub = spawn_hub_with(
        vec![make_node_meta(
            "node_evo",
            FeatureFlags::empty(),
            0,
            "base_essence_v1",
        )],
        vec![make_space("sp_evo")],
    )
    .await?;

    let mut ws_node = connect_ws(hub.addr, "/v1/ws/node", NODE_TOKEN).await?;
    register_ws_node(&mut ws_node, "node_evo").await?;

    // 1. Bit 2 OFF -> POST /v1/nodes/node_evo/evolution/propose MUST return 403 + err_code=2001.
    let (denied_st, denied_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/nodes/node_evo/evolution/propose",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(denied_st, 403);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&denied_body)?,
        serde_json::json!({ "err_code": ErrCode::PermissionDenied as u16 })
    );

    // 2. Enable Bit 2 (PERSONA_EVOLUTION) -> meta_version becomes 2.
    let (patch_st, _) = raw_http_request(
        hub.addr,
        "PATCH",
        "/v1/nodes/node_evo/meta",
        Some(ADMIN_TOKEN),
        Some(&serde_json::to_string(&NodeMetaPatchPayload {
            feature_flags: Some(FeatureFlags::PERSONA_EVOLUTION),
            ..Default::default()
        })?),
    )
    .await?;
    assert_eq!(patch_st, 200);
    let _flag_sync = recv_ws_until_op(&mut ws_node, OpCode::NodeMetaSync).await?;

    // Write a Hot private memory card for node_evo.
    let card_res = hub.state.engine().handle_mem_write(
        "node_evo",
        TokenRole::Node,
        MemWriteReqPayload {
            mem_scope: MemScope::Private,
            space_id: None,
            summary: "prefers_concise_diffs".to_string(),
            entity_ids: vec!["style".to_string()],
            source_event_ids: vec!["e_style".to_string()],
            importance: 0.9,
        },
        hub.state.now_ts(),
    )?;

    // 3. Generate proposal -> Pending(0), references Hot card, does NOT mutate core_payload.
    let (prop_st, prop_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/nodes/node_evo/evolution/propose",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(prop_st, 201);
    let proposal: EvolutionProposal = serde_json::from_str(&prop_body)?;
    assert_eq!(proposal.status_code, ProposalStatus::Pending);
    assert_eq!(proposal.node_id, "node_evo");
    assert_eq!(proposal.source_card_ids, vec![card_res.card_id.clone()]);
    assert!(proposal.proposed_essence.contains("base_essence_v1"));
    assert!(proposal.proposed_essence.contains("prefers_concise_diffs"));

    let before_accept = hub
        .state
        .engine()
        .nodes()
        .get_node("node_evo")?
        .ok_or("missing_node_evo")?;
    assert_eq!(before_accept.meta.core_payload.essence, "base_essence_v1");
    assert_eq!(before_accept.meta.meta_version, 2);

    // Verify GET /v1/evolution/proposals lists the pending proposal.
    let (list_st, list_body) = raw_http_request(
        hub.addr,
        "GET",
        "/v1/evolution/proposals?node_id=node_evo&status=0",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(list_st, 200);
    let listed: Vec<EvolutionProposal> = serde_json::from_str(&list_body)?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].proposal_id, proposal.proposal_id);

    // 4. Create a second proposal and REJECT it (decision=0) -> core_payload stays untouched.
    let (prop2_st, prop2_body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/nodes/node_evo/evolution/propose",
        Some(ADMIN_TOKEN),
        None,
    )
    .await?;
    assert_eq!(prop2_st, 201);
    let proposal2: EvolutionProposal = serde_json::from_str(&prop2_body)?;
    let (rej_st, rej_body) = raw_http_request(
        hub.addr,
        "POST",
        &format!("/v1/evolution/proposals/{}", proposal2.proposal_id),
        Some(ADMIN_TOKEN),
        Some(&serde_json::to_string(&EvolutionDecisionBody {
            decision: 0,
        })?),
    )
    .await?;
    assert_eq!(rej_st, 200);
    let rejected: EvolutionProposal = serde_json::from_str(&rej_body)?;
    assert_eq!(rejected.status_code, ProposalStatus::Rejected);
    let after_reject = hub
        .state
        .engine()
        .nodes()
        .get_node("node_evo")?
        .ok_or("missing_node_evo")?;
    assert_eq!(after_reject.meta.core_payload.essence, "base_essence_v1");
    assert_eq!(after_reject.meta.meta_version, 2);

    // 5. ACCEPT first proposal (decision=1) -> updates core_payload, bumps meta_version -> 3,
    //    and live-pushes op=105 NodeMetaSync over WS to the connected node!
    let (acc_st, acc_body) = raw_http_request(
        hub.addr,
        "POST",
        &format!("/v1/evolution/proposals/{}", proposal.proposal_id),
        Some(ADMIN_TOKEN),
        Some(&serde_json::to_string(&EvolutionDecisionBody {
            decision: 1,
        })?),
    )
    .await?;
    assert_eq!(acc_st, 200);
    let accepted: EvolutionProposal = serde_json::from_str(&acc_body)?;
    assert_eq!(accepted.status_code, ProposalStatus::Accepted);

    let sync_env = recv_ws_until_op(&mut ws_node, OpCode::NodeMetaSync).await?;
    assert_eq!(sync_env.op, OpCode::NodeMetaSync);
    let sync: MetaSyncPayload = serde_json::from_value(sync_env.p)?;
    assert_eq!(sync.node_id, "node_evo");
    assert_eq!(sync.meta_version, 3);
    let pushed_core = sync.core_payload.ok_or("missing_core_payload_in_105")?;
    assert_eq!(pushed_core.essence, proposal.proposed_essence);
    assert_eq!(pushed_core.samples, vec!["sample_0".to_string()]);

    Ok(())
}

#[tokio::test]
async fn metric_update_broadcasts_op_405_and_triggers_ephemeral_hints() -> TestResult {
    let mut node_meta = make_node_meta(
        "node_m",
        FeatureFlags::METRIC_INJECTION,
        0,
        "core_metric_node",
    );
    node_meta.metrics.insert("m_01".to_string(), 0.8);
    node_meta.metric_rules.push(MetricRule {
        metric_id: "m_01".to_string(),
        op: MetricOp::Lt,
        threshold: 0.3,
        ephemeral_hint: "m_01_below_030".to_string(),
    });

    let hub = spawn_hub_with(vec![node_meta], vec![make_space("sp_m")]).await?;
    hub.state.engine().join_space("sp_m", "node_m")?;

    let mut client_b = connect_ws(hub.addr, "/v1/ws/client", CLIENT_TOKEN).await?;
    let mut ws_node = connect_ws(hub.addr, "/v1/ws/node", NODE_TOKEN).await?;
    register_ws_node(&mut ws_node, "node_m").await?;

    // Before threshold crossing (m_01 = 0.8 >= 0.3) -> ephemeral_hints is empty.
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        10,
        &ClientInputPayload {
            space_id: "sp_m".to_string(),
            target_node_id: Some("node_m".to_string()),
            input_type: 0,
            content: "before_drop".to_string(),
        },
    )
    .await?;
    let _ack1 = recv_ws_until_op(&mut client_b, OpCode::Ack).await?;
    let disp1_env = recv_ws_until_op(&mut ws_node, OpCode::TurnDispatch).await?;
    let disp1: TurnDispatchPayload = serde_json::from_value(disp1_env.p)?;
    assert!(disp1.ephemeral_hints.is_empty());

    // POST /v1/nodes/node_m/metrics/m_01 with value=0.2 -> broadcasts op=405 to Client B.
    let (st, body) = raw_http_request(
        hub.addr,
        "POST",
        "/v1/nodes/node_m/metrics/m_01",
        Some(ADMIN_TOKEN),
        Some(&serde_json::to_string(&MetricUpdateBody { value: 0.2 })?),
    )
    .await?;
    assert_eq!(st, 200);
    let http_delta: MetricDeltaPayload = serde_json::from_str(&body)?;
    assert_eq!(http_delta.node_id, "node_m");
    assert_eq!(http_delta.metric_id, "m_01");
    assert!((http_delta.prev_value - 0.8).abs() < 1e-6);
    assert!((http_delta.next_value - 0.2).abs() < 1e-6);

    let bcast_env = recv_ws_until_op(&mut client_b, OpCode::MetricDeltaBroadcast).await?;
    assert_eq!(bcast_env.op, OpCode::MetricDeltaBroadcast);
    assert_eq!(bcast_env.op as u16, 405);
    let bcast: MetricDeltaPayload = serde_json::from_value(bcast_env.p)?;
    assert_eq!(bcast.node_id, "node_m");
    assert_eq!(bcast.metric_id, "m_01");
    assert!((bcast.prev_value - 0.8).abs() < 1e-6);
    assert!((bcast.next_value - 0.2).abs() < 1e-6);

    // After threshold crossing (m_01 = 0.2 < 0.3) -> ephemeral_hints contains triggered hint.
    send_ws_envelope(
        &mut client_b,
        OpCode::ClientInput,
        11,
        &ClientInputPayload {
            space_id: "sp_m".to_string(),
            target_node_id: Some("node_m".to_string()),
            input_type: 0,
            content: "after_drop".to_string(),
        },
    )
    .await?;
    let _ack2 = recv_ws_until_op(&mut client_b, OpCode::Ack).await?;
    let disp2_env = recv_ws_until_op(&mut ws_node, OpCode::TurnDispatch).await?;
    let disp2: TurnDispatchPayload = serde_json::from_value(disp2_env.p)?;
    assert_eq!(disp2.ephemeral_hints, vec!["m_01_below_030".to_string()]);

    Ok(())
}
