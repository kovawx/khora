//! Khora headless HTTP/WebSocket daemon library (`khorad`).
#![recursion_limit = "256"]

pub mod access;
pub mod action_links;
pub mod auth;
pub mod channels;
pub mod config;
pub mod decision;
pub mod error;
pub mod maintenance;
pub mod mcp;
pub mod mdns;
pub mod media;
pub mod releases;
pub mod state;
pub mod webhooks;
pub mod ws;

use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::DefaultBodyLimit;
use axum::extract::rejection::QueryRejection;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::{Path, Query, Request, State, WebSocketUpgrade};
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    AUTHORIZATION,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use khora_proto::{
    AckPayload, AdapterPolicy, ApprovalDecisionBody, ApprovalDecisionPayload, ClientInputPayload,
    CreateGoalBody, CreateScheduledTaskBody, CreateSubtaskBody, DistillMemoryOutcome,
    DistillMemoryReq, ErrCode, EvolutionDecisionBody, EvolutionProposal, ExtDocUpsertBody,
    ExtDocument, FlowEdge, GoalRecord, GoalWithSubtasks, MemCardPatchPayload, MemScope,
    MemSearchResPayload, MemoryCard, MemorySyncReq, MemorySyncRes, MetricDeltaPayload,
    MetricUpdateBody, NodeMeta, NodeMetaPatchPayload, NodePricing, NodeRecordsResponse,
    OffboardReqPayload, OffboardResPayload, PatchScheduledTaskBody, PersonaSyncReq, PersonaSyncRes,
    ProposalStatus, ProposeEvolutionBody, ProtocolSpec, ProvisionNodeRequest,
    ProvisionNodeResponse, ReflectRelationBody, ReflectRelationResponse, RelationImpression,
    RelationUpsertBody, ScheduledTask, SecurityPolicy, Space, SubtaskRecord, TokenRole,
    WorldStimulusRequest, WorldStimulusResponse,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

pub use auth::{Principal, TokenStore, generate_node_token};
pub use config::{
    ConfigError, DEFAULT_CONFIG_BIND_ADDR, EnvOverrides, HubConfig, MaintenanceConfigFile,
    ResolvedRuntimeSettings, TokenConfigEntry, ToolConfigEntry,
};
pub use error::{DaemonError, WsSendError, status_for_err_code};
pub use maintenance::{MaintenanceConfig, spawn_maintenance_loop};
pub use mdns::{MdnsBeacon, maybe_start_beacon, maybe_start_beacon_from_env};
pub use state::{DEFAULT_NODE_OUTBOUND_CAPACITY, HubState};
pub use ws::MAX_WS_FRAME_BYTES;

/// Maximum permitted HTTP request body size in bytes (2 MiB).
pub const MAX_HTTP_BODY_BYTES: usize = 2 * 1_048_576;

/// Pure-numeric HTTP error response returning strictly `{ "err_code": <u16> }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiError(pub ErrCode);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        DaemonError::new(self.0, "api").into_response()
    }
}

fn parse_json_body<T: DeserializeOwned>(
    body: &Bytes,
    context: &'static str,
) -> Result<T, DaemonError> {
    serde_json::from_slice(body)
        .map_err(|err| DaemonError::with_detail(ErrCode::InvalidPayload, context, err.to_string()))
}

/// Builds the complete `khorad` Axum router.
pub fn build_router(state: Arc<HubState>) -> Router {
    Router::new()
        .route("/v1/spec", get(get_spec))
        .route("/v1/auth/me", get(get_auth_me))
        .route(
            "/v1/access/passes",
            get(list_access_passes_handler).post(create_access_pass_handler),
        )
        .route("/v1/access/passes/purge", post(purge_access_passes_handler))
        .route(
            "/v1/access/passes/{pass_id}/revoke",
            post(revoke_access_pass_handler),
        )
        .route(
            "/v1/access/passes/{pass_id}",
            delete(delete_access_pass_handler),
        )
        .route("/v1/access/claim", post(claim_guest_invite_handler))
        .route("/v1/access/renew", post(submit_renewal_handler))
        .route("/v1/access/renewals", get(list_renewals_handler))
        .route(
            "/v1/access/renewals/{renewal_id}",
            post(resolve_renewal_handler),
        )
        .route("/v1/spaces", post(create_space).get(list_spaces))
        .route(
            "/v1/spaces/{space_id}/members/{node_id}",
            post(join_space_member).delete(leave_space_member),
        )
        .route("/v1/world/storage", get(get_world_storage_handler))
        .route(
            "/v1/world/retention",
            get(get_world_retention_handler).put(put_world_retention_handler),
        )
        .route(
            "/v1/world/storage/prune",
            post(post_world_storage_prune_handler),
        )
        .route("/v1/flows", post(create_flow).get(list_flows))
        .route("/v1/flows/{flow_id}", delete(delete_flow))
        .route("/v1/memory/cards", get(list_memory_cards))
        .route("/v1/memory/synapses", get(list_memory_synapses))
        .route(
            "/v1/world/memory-policy",
            get(get_world_memory_policy_handler).put(put_world_memory_policy_handler),
        )
        .route("/v1/memory/distill", post(post_distill_memory))
        .route("/v1/memory/sync-status", get(get_memory_sync_status))
        .route(
            "/v1/memory/cards/{card_id}",
            patch(patch_memory_card).delete(delete_memory_card),
        )
        .route("/v1/goals", post(create_goal).get(list_goals))
        .route(
            "/v1/goals/{goal_id}",
            get(get_goal_detail).delete(delete_goal_handler),
        )
        .route(
            "/v1/goals/{goal_id}/budget",
            get(get_goal_budget_handler).put(put_goal_budget_handler),
        )
        .route(
            "/v1/goals/{goal_id}/followups",
            get(get_goal_followups_handler),
        )
        .route("/v1/goals/{goal_id}/subtasks", post(create_goal_subtask))
        .route("/v1/goals/{goal_id}/advance", post(advance_goal_board))
        .route("/v1/goals/{goal_id}/plan", post(plan_goal_board))
        .route("/v1/subtasks/{subtask_id}", patch(patch_goal_subtask))
        .route(
            "/v1/subtasks/{subtask_id}/retry",
            post(retry_subtask_handler),
        )
        .route(
            "/v1/subtasks/{subtask_id}/accept",
            post(accept_subtask_override_handler),
        )
        .route(
            "/v1/subtasks/{subtask_id}/continue",
            post(continue_subtask_decision_handler),
        )
        .route(
            "/v1/subtasks/{subtask_id}/drop",
            post(drop_subtask_decision_handler),
        )
        .route(
            "/v1/subtasks/{subtask_id}/resume",
            post(resume_subtask_handler),
        )
        .route("/v1/nodes", get(list_nodes))
        .route("/v1/nodes/provision", post(provision_node))
        .route("/v1/nodes/{node_id}/records", get(list_node_records))
        .route("/v1/nodes/{node_id}/meta", patch(patch_node_meta))
        .route(
            "/v1/nodes/{node_id}/security",
            put(put_node_security).get(get_node_security),
        )
        .route(
            "/v1/nodes/{node_id}/pricing",
            put(put_node_pricing).get(get_node_pricing),
        )
        .route(
            "/v1/nodes/{node_id}/dispatch-weight",
            put(put_node_dispatch_weight),
        )
        .route("/v1/nodes/{node_id}/sync/persona", post(sync_node_persona))
        .route("/v1/nodes/{node_id}/sync/memory", post(sync_node_memory))
        .route(
            "/v1/schedules",
            post(create_scheduled_task).get(list_scheduled_tasks),
        )
        .route(
            "/v1/schedules/{task_id}",
            patch(patch_scheduled_task).delete(cancel_scheduled_task),
        )
        .route("/v1/input", post(post_client_input))
        .route("/v1/sessions/new", post(post_new_session))
        .route("/v1/nodes/{node_id}/wake", post(wake_node))
        .route("/v1/nodes/{node_id}/recover", post(recover_node))
        .route("/v1/nodes/{node_id}/drain", post(drain_node_handler))
        .route("/v1/nodes/{node_id}/undrain", post(undrain_node_handler))
        .route("/v1/nodes/{node_id}/cancel-turn", post(cancel_node_turn))
        .route("/v1/nodes/{node_id}/execution", get(get_node_execution))
        .route("/v1/nodes/{node_id}/telemetry", post(post_node_telemetry))
        .route(
            "/v1/nodes/{node_id}/turns/{turn_id}/recover",
            post(post_recover_stalled_turn),
        )
        .route(
            "/v1/nodes/{node_id}/turns/{turn_id}/recovery-result",
            post(post_confirm_stalled_turn_recovery),
        )
        .route("/v1/nodes/{node_id}/reconcile", post(post_node_reconcile))
        .route(
            "/v1/nodes/{node_id}/security-boundary",
            get(get_node_security_boundary).put(put_node_security_boundary),
        )
        .route("/v1/world/execution", get(get_world_execution))
        .route(
            "/v1/reliability/recovery-audit",
            get(get_reliability_recovery_audit),
        )
        .route(
            "/v1/reliability/dispatch-keys",
            get(list_reliability_dispatch_keys),
        )
        .route(
            "/v1/reliability/dispatch-keys/{idempotency_key}",
            get(get_reliability_dispatch_key),
        )
        .route(
            "/v1/reliability/dispatch-keys/{idempotency_key}/resolve",
            post(post_dispatch_key_resolve),
        )
        .route("/v1/effects/execute", post(post_effect_execute))
        .route("/v1/effects/{idempotency_key}", get(get_effect_record))
        .route(
            "/v1/effects/{idempotency_key}/resolve",
            post(post_effect_resolve),
        )
        .route("/v1/security/audit", get(get_security_audit))
        .route("/v1/nodes/{node_id}/offboard", post(offboard_node))
        .route("/v1/nodes/{node_id}/relations", get(list_node_relations))
        .route(
            "/v1/nodes/{node_id}/relations/reflect",
            post(post_reflect_node_relation),
        )
        .route(
            "/v1/nodes/{node_id}/relations/{target_node_id}",
            put(upsert_node_relation),
        )
        .route(
            "/v1/nodes/{node_id}/metrics/{metric_id}",
            post(post_node_metric),
        )
        .route(
            "/v1/nodes/{node_id}/evolution/propose",
            post(post_propose_evolution),
        )
        .route("/v1/nodes/{node_id}/reflect", post(post_node_reflect))
        .route(
            "/v1/nodes/{node_id}/runtime-info",
            post(post_node_runtime_info),
        )
        .route(
            "/v1/nodes/{node_id}/policy",
            get(get_node_policy_handler).put(put_node_policy_handler),
        )
        .route("/v1/nodes/{node_id}/upgrade", post(post_node_upgrade))
        .route("/v1/nodes/upgrade-all", post(post_fleet_upgrade))
        .route(
            "/v1/nodes/{node_id}/upgrade-status",
            post(post_node_upgrade_status),
        )
        .route("/v1/nodes/{node_id}/sync-now", post(post_node_sync_now))
        .route(
            "/v1/releases/adapter/manifest",
            get(get_adapter_release_manifest),
        )
        .route(
            "/v1/releases/adapter/announce",
            post(post_announce_source_release),
        )
        .route(
            "/v1/releases/adapter/download/{target}/{version}",
            get(download_adapter_release_binary),
        )
        .route("/v1/evolution/proposals", get(list_evolution_proposals))
        .route(
            "/v1/evolution/proposals/{proposal_id}",
            post(post_evolution_decision).delete(delete_evolution_proposal),
        )
        .route(
            "/v1/evolution/proposals/{proposal_id}/rollback",
            post(post_evolution_rollback),
        )
        .route("/v1/approvals", get(list_pending_approvals))
        .route("/v1/approvals/request", post(post_approval_request))
        .route("/v1/approvals/{approval_id}", post(post_approval_decision))
        .route("/v1/world/stimulus", post(post_world_stimulus))
        .route(
            "/v1/world/objects/{object_id}/interact",
            post(post_world_object_interact),
        )
        .route(
            "/v1/world/guardrails",
            get(get_world_guardrails).post(post_world_guardrails),
        )
        .route("/v1/world/usage", get(get_world_usage))
        .route(
            "/v1/nodes/{node_id}/budget-override",
            post(post_node_budget_override),
        )
        .route("/v1/world/digest", get(get_world_digest))
        .route("/v1/world/laws/tick", post(post_world_laws_tick))
        .route(
            "/v1/world/decision",
            get(get_world_decision).put(put_world_decision),
        )
        .route("/v1/world/decision/test", post(post_world_decision_test))
        .route("/v1/world/decision/audit", get(get_world_decision_audit))
        .route(
            "/v1/world/webhooks",
            get(get_world_webhooks).put(put_world_webhooks),
        )
        .route("/v1/world/webhooks/test", post(post_world_webhooks_test))
        .route(
            "/v1/world/channels",
            get(get_world_channels).put(put_world_channels),
        )
        .route("/v1/world/channels/test", post(post_world_webhooks_test))
        .route(
            "/v1/world/channels/inbound",
            post(post_world_channels_inbound),
        )
        .route(
            "/v1/world/channels/{channel_id}/webhook",
            post(post_world_channel_webhook),
        )
        .route(
            "/v1/actions/confirm",
            get(get_action_confirm).post(post_action_confirm),
        )
        .route("/v1/ext/{namespace}", get(list_ext_docs))
        .route(
            "/v1/ext/{namespace}/{key}",
            get(get_ext_doc).put(put_ext_doc).delete(delete_ext_doc),
        )
        .route("/v1/mcp", post(mcp::handle_mcp_post))
        .route("/v1/ws/node", get(ws_node_upgrade))
        .route("/v1/ws/client", get(ws_client_upgrade))
        .layer(DefaultBodyLimit::max(MAX_HTTP_BODY_BYTES))
        .merge(
            Router::new()
                .route("/v1/files", post(upload_media_file).get(list_media_files))
                .route(
                    "/v1/files/{file_id}",
                    get(download_media_file).delete(delete_media_file_handler),
                )
                .route("/v1/files/{file_id}/meta", get(get_media_file_meta))
                .layer(DefaultBodyLimit::max(media::MAX_MEDIA_UPLOAD_BYTES)),
        )
        .merge(
            Router::new()
                .route("/v1/releases/adapter", post(upload_adapter_release_binary))
                .layer(DefaultBodyLimit::max(releases::MAX_RELEASE_UPLOAD_BYTES)),
        )
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            observer_guard_middleware,
        ))
        .layer(middleware::from_fn(cors_middleware))
        .with_state(state)
}

async fn observer_guard_middleware(
    State(state): State<Arc<HubState>>,
    req: Request,
    next: Next,
) -> Response {
    let method = req.method().clone();
    if method == Method::OPTIONS {
        return next.run(req).await;
    }
    let path = req.uri().path().to_string();
    let is_observer = state
        .tokens()
        .authorize(req.headers(), &[TokenRole::Admin, TokenRole::Client, TokenRole::Node])
        .map(|p| p.read_only_observer)
        .unwrap_or(false);
    if is_observer {
        // Hard read-only gate: block ALL non-read HTTP methods except public guest claim/renew endpoints.
        if !matches!(method, Method::GET | Method::HEAD)
            && path != "/v1/access/claim"
            && path != "/v1/access/renew"
        {
            return ApiError(ErrCode::PermissionDenied).into_response();
        }
        // Block sensitive operator/secret read endpoints from public observers.
        let blocked_prefix = path.starts_with("/v1/approvals")
            || path.starts_with("/v1/world/decision")
            || path.starts_with("/v1/world/channels")
            || path.starts_with("/v1/world/webhooks")
            || path.starts_with("/v1/world/storage")
            || path.starts_with("/v1/world/retention")
            || path.starts_with("/v1/files")
            || path.starts_with("/v1/schedules")
            || path.starts_with("/v1/evolution")
            || path.starts_with("/v1/releases")
            || path.starts_with("/v1/access")
            || path.starts_with("/v1/mcp")
            || path.ends_with("/security")
            || path.ends_with("/pricing")
            || path.ends_with("/policy");
        if blocked_prefix {
            return ApiError(ErrCode::PermissionDenied).into_response();
        }
    }
    next.run(req).await
}

fn apply_cors_headers(headers: &mut HeaderMap, req_headers: Option<&HeaderValue>) {
    headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    if let Some(requested) = req_headers {
        headers.insert(ACCESS_CONTROL_ALLOW_HEADERS, requested.clone());
    } else {
        headers.insert(ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("*"));
    }
    headers.insert(
        ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PATCH, PUT, DELETE, OPTIONS"),
    );
    headers.insert(
        axum::http::header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        axum::http::header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("86400"),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("access-control-allow-private-network"),
        HeaderValue::from_static("true"),
    );
}

async fn cors_middleware(req: Request, next: Next) -> Response {
    let req_allow_headers = req
        .headers()
        .get(axum::http::header::ACCESS_CONTROL_REQUEST_HEADERS)
        .cloned();
    if req.method() == Method::OPTIONS {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        apply_cors_headers(resp.headers_mut(), req_allow_headers.as_ref());
        return resp;
    }
    let mut resp = next.run(req).await;
    apply_cors_headers(resp.headers_mut(), req_allow_headers.as_ref());
    resp
}

#[derive(Debug, Deserialize)]
struct MemoryCardsQuery {
    scope: Option<u8>,
    owner_id: Option<String>,
    #[serde(default)]
    include_cold: bool,
}

#[derive(Debug, Deserialize)]
struct MemorySynapsesQuery {
    owner_node_id: Option<String>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct EvolutionProposalsQuery {
    node_id: Option<String>,
    status: Option<u8>,
}

#[derive(Debug, Deserialize)]
struct FlowsQuery {
    space_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct NodeRecordsQuery {
    space_id: Option<String>,
    ops: Option<String>,
    before_seq: Option<i64>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct WsClientAuthQuery {
    token: Option<String>,
}

async fn get_spec() -> Json<ProtocolSpec> {
    Json(ProtocolSpec::current())
}

async fn list_spaces(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<Space>>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;

    let spaces = state.engine().list_spaces().map_err(ApiError)?;
    Ok(Json(spaces))
}

async fn create_space(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<Space>), DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "create_space_auth"))?;

    let space: Space = parse_json_body(&body, "create_space_body")?;
    let created = state
        .engine()
        .create_space(space)
        .map_err(|code| DaemonError::new(code, "create_space"))?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn join_space_member(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path((space_id, node_id)): Path<(String, String)>,
) -> Result<Json<AckPayload>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;

    state
        .engine()
        .join_space(&space_id, &node_id)
        .map_err(ApiError)?;

    Ok(Json(AckPayload {
        turn_id: None,
        node_id: Some(node_id),
        space_id: Some(space_id),
        status_code: 0,
    }))
}

async fn leave_space_member(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path((space_id, node_id)): Path<(String, String)>,
) -> Result<Json<AckPayload>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;

    state
        .engine()
        .leave_space(&space_id, &node_id)
        .map_err(ApiError)?;

    Ok(Json(AckPayload {
        turn_id: None,
        node_id: Some(node_id),
        space_id: Some(space_id),
        status_code: 0,
    }))
}

async fn create_flow(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<FlowEdge>), DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "create_flow_auth"))?;

    let edge: FlowEdge = parse_json_body(&body, "create_flow_body")?;
    let created = state
        .engine()
        .register_flow(edge)
        .map_err(|code| DaemonError::new(code, "create_flow"))?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn list_flows(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    query: Result<Query<FlowsQuery>, QueryRejection>,
) -> Result<Json<Vec<FlowEdge>>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;

    let Query(params) = query.map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let flows = state
        .engine()
        .list_flows(params.space_id.as_deref())
        .map_err(ApiError)?;
    Ok(Json(flows))
}

async fn delete_flow(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(flow_id): Path<String>,
) -> Result<Json<AckPayload>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;

    let _ = state.engine().delete_flow(&flow_id).map_err(ApiError)?;
    Ok(Json(AckPayload {
        turn_id: None,
        node_id: None,
        space_id: None,
        status_code: 0,
    }))
}

async fn list_memory_cards(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    query: Result<Query<MemoryCardsQuery>, QueryRejection>,
) -> Result<Json<MemSearchResPayload>, ApiError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;

    let Query(params) = query.map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let scope = match params.scope {
        Some(raw) => Some(MemScope::try_from(raw).map_err(ApiError)?),
        None => None,
    };

    let mut cards = state
        .engine()
        .list_cards_audit(scope, params.owner_id.as_deref(), params.include_cold)
        .map_err(ApiError)?;
    if principal.read_only_observer {
        let public_space_ids: std::collections::HashSet<String> = state
            .engine()
            .spaces()
            .list_spaces()
            .unwrap_or_default()
            .into_iter()
            .filter(|s| s.space_type == khora_proto::SpaceType::GlobalPublic)
            .map(|s| s.space_id)
            .collect();
        cards.retain(|c| {
            c.mem_scope == MemScope::GlobalShared
                || (c.mem_scope == MemScope::SpaceShared && public_space_ids.contains(&c.owner_id))
        });
        for c in &mut cards {
            c.summary = access::redact_text_for_observer(&c.summary);
        }
    }
    Ok(Json(MemSearchResPayload { cards }))
}

async fn list_memory_synapses(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    query: Result<Query<MemorySynapsesQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;

    let Query(params) = query.map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let limit = params.limit.unwrap_or(800).clamp(1, 2_000);
    let mut synapses = state
        .engine()
        .list_memory_synapses(params.owner_node_id.as_deref(), limit)
        .map_err(ApiError)?;

    if principal.read_only_observer {
        let public_space_ids: std::collections::HashSet<String> = state
            .engine()
            .spaces()
            .list_spaces()
            .unwrap_or_default()
            .into_iter()
            .filter(|s| s.space_type == khora_proto::SpaceType::GlobalPublic)
            .map(|s| s.space_id)
            .collect();
        let visible_card_ids: std::collections::HashSet<String> = state
            .engine()
            .list_cards_audit(None, None, true)
            .unwrap_or_default()
            .into_iter()
            .filter(|c| {
                c.mem_scope == MemScope::GlobalShared
                    || (c.mem_scope == MemScope::SpaceShared
                        && public_space_ids.contains(&c.owner_id))
            })
            .map(|c| c.card_id)
            .collect();
        synapses.retain(|s| {
            visible_card_ids.contains(&s.src_card_id) && visible_card_ids.contains(&s.dst_card_id)
        });
    }

    Ok(Json(json!({ "synapses": synapses })))
}

async fn get_world_memory_policy_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;
    let mut policy = state.engine().get_memory_policy();
    let has_api_key = policy
        .model_api_key
        .as_deref()
        .is_some_and(|k| !k.trim().is_empty());
    policy.model_api_key = None;
    let mut val = serde_json::to_value(&policy).map_err(|_| ApiError(ErrCode::InternalError))?;
    if let Some(obj) = val.as_object_mut() {
        obj.insert("has_api_key".to_string(), json!(has_api_key));
    }
    Ok(Json(val))
}

async fn put_world_memory_policy_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;
    let req: khora_core::MemoryConsolidationPolicy =
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let mut saved = state
        .engine()
        .set_memory_policy(req, state.now_ts())
        .map_err(ApiError)?;
    let has_api_key = saved
        .model_api_key
        .as_deref()
        .is_some_and(|k| !k.trim().is_empty());
    saved.model_api_key = None;
    let mut val = serde_json::to_value(&saved).map_err(|_| ApiError(ErrCode::InternalError))?;
    if let Some(obj) = val.as_object_mut() {
        obj.insert("has_api_key".to_string(), json!(has_api_key));
    }
    Ok(Json(val))
}

async fn get_memory_sync_status(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;
    let docs = state
        .engine()
        .list_ext_docs("khora.memory_sync")
        .unwrap_or_default();
    let nodes: Vec<Value> = docs.into_iter().map(|d| d.data).collect();
    Ok(Json(json!({ "nodes": nodes })))
}

async fn patch_memory_card(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(card_id): Path<String>,
    body: Bytes,
) -> Result<Json<MemoryCard>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "patch_memory_card_auth"))?;

    let patch: MemCardPatchPayload = parse_json_body(&body, "patch_memory_card_body")?;
    let updated = state
        .engine()
        .admin_update_card(&card_id, patch.mem_tier, patch.pinned)
        .map_err(|code| DaemonError::new(code, "patch_memory_card"))?;
    Ok(Json(updated))
}

async fn delete_memory_card(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(card_id): Path<String>,
) -> Result<Json<AckPayload>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;

    state
        .engine()
        .admin_delete_card(&card_id)
        .map_err(ApiError)?;
    Ok(Json(AckPayload {
        turn_id: None,
        node_id: None,
        space_id: None,
        status_code: 0,
    }))
}

async fn list_nodes(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<NodeMeta>>, ApiError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;

    let mut nodes = state.engine().list_nodes().map_err(ApiError)?;
    if principal.read_only_observer {
        for n in &mut nodes {
            n.core_payload.essence = access::redact_text_for_observer(&n.core_payload.essence);
            if let Some(ref mut cap) = n.capability_note {
                *cap = access::redact_text_for_observer(cap);
            }
            n.contract.approval_required_tools.clear();
        }
    }
    Ok(Json(nodes))
}

async fn provision_node(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<ProvisionNodeResponse>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "provision_node_auth"))?;

    let req: ProvisionNodeRequest = parse_json_body(&body, "provision_node_body")?;
    let node_token = req
        .custom_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(auth::generate_node_token);

    let node = state
        .provision_node(&req)
        .map_err(|code| DaemonError::new(code, "provision_node"))?;

    state
        .tokens()
        .insert_token(&node_token, &node.node_id, TokenRole::Node)
        .map_err(|code| DaemonError::new(code, "provision_node_token"))?;
    state
        .persist_provisioned_node_token(&node.node_id, &node_token)
        .map_err(|code| DaemonError::new(code, "persist_node_token"))?;

    Ok(Json(ProvisionNodeResponse {
        node,
        node_token,
        ws_node_path: "/v1/ws/node".to_string(),
        mcp_path: "/v1/mcp".to_string(),
    }))
}

async fn list_node_records(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    query: Result<Query<NodeRecordsQuery>, QueryRejection>,
) -> Result<Json<NodeRecordsResponse>, ApiError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;

    let Query(params) = query.map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let parsed_ops = match params
        .ops
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            let mut ops_vec = Vec::new();
            for token in raw.split(',') {
                let trimmed = token.trim();
                if trimmed.is_empty() {
                    return Err(ApiError(ErrCode::InvalidPayload));
                }
                let code = trimmed
                    .parse::<u16>()
                    .map_err(|_| ApiError(ErrCode::InvalidPayload))?;
                ops_vec.push(code);
            }
            Some(ops_vec)
        }
        None => None,
    };
    let limit = params.limit.unwrap_or(50).clamp(1, 200);
    let mut records = state
        .engine()
        .query_node_records(
            &node_id,
            params.space_id.as_deref(),
            parsed_ops.as_deref(),
            params.before_seq,
            limit,
        )
        .map_err(ApiError)?;
    if principal.read_only_observer {
        for rec in &mut records.records {
            access::redact_node_record_for_observer(rec);
        }
    }
    Ok(Json(records))
}

async fn patch_node_meta(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<NodeMeta>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "patch_node_meta_auth"))?;

    let patch: NodeMetaPatchPayload = parse_json_body(&body, "patch_node_meta_body")?;
    let updated = state
        .patch_node_meta(&node_id, patch)
        .map_err(|code| DaemonError::new(code, "patch_node_meta"))?;
    Ok(Json(updated))
}

async fn put_node_security(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<SecurityPolicy>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "put_node_security_auth"))?;

    let policy: SecurityPolicy = parse_json_body(&body, "put_node_security_body")?;
    let saved = state
        .set_node_security_policy(&node_id, policy)
        .map_err(|code| DaemonError::new(code, "put_node_security"))?;
    Ok(Json(saved))
}

async fn get_node_security(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<SecurityPolicy>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "get_node_security_auth"))?;

    let policy = state
        .engine()
        .get_node_security_policy(&node_id)
        .map_err(|code| DaemonError::new(code, "get_node_security"))?;
    Ok(Json(policy))
}

async fn put_node_pricing(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<NodePricing>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "put_node_pricing_auth"))?;

    let pricing: NodePricing = parse_json_body(&body, "put_node_pricing_body")?;
    let saved = state
        .engine()
        .set_node_pricing(&node_id, pricing, state.now_ts())
        .map_err(|code| DaemonError::new(code, "put_node_pricing"))?;
    Ok(Json(saved))
}

async fn get_node_pricing(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<NodePricing>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "get_node_pricing_auth"))?;

    let pricing = state
        .engine()
        .get_node_pricing(&node_id)
        .map_err(|code| DaemonError::new(code, "get_node_pricing"))?;
    Ok(Json(pricing))
}

async fn sync_node_persona(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<PersonaSyncRes>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Node])
        .map_err(|code| DaemonError::new(code, "sync_node_persona_auth"))?;
    if principal.role == TokenRole::Node && principal.id != node_id {
        return Err(DaemonError::new(
            ErrCode::PermissionDenied,
            "sync_node_persona_isolation",
        ));
    }

    let req: PersonaSyncReq = parse_json_body(&body, "sync_node_persona_body")?;
    let (res, maybe_sync) = state
        .engine()
        .sync_node_persona(&node_id, req, state.now_ts())
        .map_err(|code| DaemonError::new(code, "sync_node_persona"))?;
    if let Some(sync) = maybe_sync {
        let _ = state.send_meta_sync(&sync);
    }
    Ok(Json(res))
}

async fn sync_node_memory(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<MemorySyncRes>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Node])
        .map_err(|code| DaemonError::new(code, "sync_node_memory_auth"))?;
    if principal.role == TokenRole::Node && principal.id != node_id {
        return Err(DaemonError::new(
            ErrCode::PermissionDenied,
            "sync_node_memory_isolation",
        ));
    }

    let req: MemorySyncReq = parse_json_body(&body, "sync_node_memory_body")?;
    let res = state
        .engine()
        .sync_node_memory(&node_id, req, state.now_ts())
        .map_err(|code| DaemonError::new(code, "sync_node_memory"))?;
    Ok(Json(res))
}

async fn create_scheduled_task(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<ScheduledTask>), DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "create_schedule_auth"))?;

    let req: CreateScheduledTaskBody = parse_json_body(&body, "create_schedule_body")?;
    let now_ts = state.now_ts();
    let start_at_ts = match (req.start_at_ts, req.delay_sec) {
        (Some(ts), _) => ts,
        (None, Some(delay)) => {
            let d = i64::try_from(delay).unwrap_or(i64::MAX);
            now_ts.saturating_add(d)
        }
        (None, None) => return Err(DaemonError::new(ErrCode::InvalidPayload, "schedule_start")),
    };
    let task = state
        .engine()
        .create_scheduled_task(
            &principal.id,
            &req.space_id,
            &req.owner_node_id,
            req.content,
            start_at_ts,
            req.repeat_interval_sec,
            now_ts,
        )
        .map_err(|code| DaemonError::new(code, "create_schedule"))?;
    Ok((StatusCode::CREATED, Json(task)))
}

async fn list_scheduled_tasks(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<ScheduledTask>>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "list_schedules_auth"))?;

    let tasks = state
        .engine()
        .list_scheduled_tasks()
        .map_err(|code| DaemonError::new(code, "list_schedules"))?;
    Ok(Json(tasks))
}

async fn patch_scheduled_task(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Bytes,
) -> Result<Json<ScheduledTask>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "patch_schedule_auth"))?;

    let req: PatchScheduledTaskBody = parse_json_body(&body, "patch_schedule_body")?;
    let updated = state
        .engine()
        .update_scheduled_task(&principal.id, principal.role, &task_id, req, state.now_ts())
        .map_err(|code| DaemonError::new(code, "patch_schedule"))?;
    Ok(Json(updated))
}

async fn cancel_scheduled_task(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
) -> Result<Json<AckPayload>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "cancel_schedule_auth"))?;

    let removed = state
        .engine()
        .cancel_scheduled_task(&task_id)
        .map_err(|code| DaemonError::new(code, "cancel_schedule"))?;
    if !removed {
        return Err(DaemonError::new(
            ErrCode::InvalidPayload,
            "cancel_schedule_missing",
        ));
    }
    Ok(Json(AckPayload {
        turn_id: Some(task_id),
        node_id: None,
        space_id: None,
        status_code: 0,
    }))
}

#[derive(Debug, Deserialize, Default)]
struct NewSessionRequest {
    #[serde(default)]
    space_id: Option<String>,
    #[serde(default)]
    node_id: Option<String>,
}

async fn post_new_session(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "new_session_auth"))?;

    let req: NewSessionRequest = if body.is_empty() {
        NewSessionRequest::default()
    } else {
        parse_json_body(&body, "new_session_body")?
    };
    let now_ts = state.now_ts();
    let target_node = req
        .node_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let space_id = req
        .space_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("sp_zero");

    let reset_nodes = state
        .reset_conversation_sessions(space_id, &principal.id, target_node, now_ts)
        .map_err(|code| DaemonError::new(code, "new_session_reset"))?;
    if space_id != "sp_global" {
        let _ = state
            .engine()
            .reset_space_conversation("sp_global", &principal.id, target_node, now_ts);
    }

    Ok(Json(json!({
        "ok": true,
        "space_id": space_id,
        "node_id": target_node,
        "reset_nodes": reset_nodes,
    })))
}

async fn post_client_input(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<AckPayload>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "client_input_auth"))?;

    let raw: Value = parse_json_body(&body, "client_input_body")?;
    let header_idem = headers
        .get("idempotency-key")
        .or_else(|| headers.get("x-idempotency-key"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let body_idem = raw
        .get("idempotency_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let idem_key = header_idem.or(body_idem);
    let mut req: ClientInputPayload = serde_json::from_value(raw)
        .map_err(|_| DaemonError::new(ErrCode::InvalidPayload, "client_input_body"))?;
    let target_missing = req
        .target_node_id
        .as_deref()
        .map(str::trim)
        .is_none_or(str::is_empty);
    if target_missing
        && let Some(route) =
            decision::decide_inbound_route(&state, Some(&req.space_id), &req.content, 0).await
        && let Some(picked) = route.target_node
    {
        req.target_node_id = Some(picked);
    }
    let out = state
        .submit_and_dispatch_idempotent(&principal.id, req, idem_key.as_deref())
        .map_err(|code| DaemonError::new(code, "client_input_dispatch"))?;
    Ok(Json(AckPayload {
        turn_id: Some(out.turn_id),
        node_id: out.node_id,
        space_id: out.space_id,
        status_code: 0,
    }))
}

async fn wake_node(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<NodeMeta>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "wake_node_auth"))?;

    let woken = state
        .engine()
        .wake_sleeping_node(&node_id, state.now_ts())
        .map_err(|code| DaemonError::new(code, "wake_node"))?;
    Ok(Json(woken))
}

#[derive(Debug, Default, Deserialize)]
struct CancelTurnBody {
    #[serde(default)]
    reason: Option<String>,
    #[serde(default = "default_cancel_reset_subtask")]
    reset_subtask: bool,
}

const fn default_cancel_reset_subtask() -> bool {
    true
}

async fn cancel_node_turn(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "cancel_turn_auth"))?;
    let req: CancelTurnBody = if body.is_empty() {
        CancelTurnBody {
            reason: None,
            reset_subtask: true,
        }
    } else {
        parse_json_body(&body, "cancel_turn_body")?
    };
    let (cancelled_turn_ids, dispatched_count) = state
        .cancel_node_turns(
            &node_id,
            req.reason.as_deref(),
            req.reset_subtask,
            state.now_ts(),
        )
        .map_err(|code| DaemonError::new(code, "cancel_turn_exec"))?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "node_id": node_id,
        "cancelled_turn_ids": cancelled_turn_ids,
        "dispatched_count": dispatched_count,
    })))
}

async fn recover_node(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<NodeMeta>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "recover_node_auth"))?;

    let (recovered, sweep) = state
        .engine()
        .recover_blocked_node(&node_id, state.now_ts())
        .map_err(|code| DaemonError::new(code, "recover_node"))?;
    state.forward_handoffs(&sweep.dispatches);
    Ok(Json(recovered))
}

#[derive(Debug, Default, Deserialize)]
struct DrainNodeBody {
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    deadline_sec: Option<i64>,
}

async fn drain_node_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "drain_node_auth"))?;

    let req: DrainNodeBody = if body.is_empty() {
        DrainNodeBody::default()
    } else {
        parse_json_body(&body, "drain_node_body")?
    };
    let now = state.now_ts();
    let outcome = state
        .engine()
        .drain_node(&node_id, &principal.id, req.reason, req.deadline_sec, now)
        .map_err(|code| DaemonError::new(code, "drain_node"))?;
    state.forward_handoffs(&outcome.dispatches);
    if outcome.immediately_drained {
        state.emit_webhook_event(
            "node_drain_completed",
            format!("Node {node_id} drained"),
            format!(
                "Node `{node_id}` has no remaining active subtasks (reassigned {} queued subtask(s), {} review(s)) and is safe to go offline.",
                outcome.reassigned_subtask_ids.len(),
                outcome.reassigned_verification_ids.len()
            ),
            json!({
                "node_id": node_id,
                "reason": outcome.drain_state.reason,
                "reassigned_subtasks": outcome.reassigned_subtask_ids,
                "reassigned_verifications": outcome.reassigned_verification_ids,
            }),
        );
    }
    Ok(Json(json!({
        "ok": true,
        "drain": outcome.drain_state,
        "reassigned_subtask_ids": outcome.reassigned_subtask_ids,
        "reassigned_verification_ids": outcome.reassigned_verification_ids,
        "active_subtask_ids": outcome.active_subtask_ids,
        "handover_signal_dispatched": outcome.handover_signal_dispatched,
        "immediately_drained": outcome.immediately_drained,
        "dispatched_count": outcome.dispatches.len(),
    })))
}

async fn undrain_node_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<Value>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "undrain_node_auth"))?;

    let sweep = state
        .engine()
        .undrain_node(&node_id, &principal.id, state.now_ts())
        .map_err(|code| DaemonError::new(code, "undrain_node"))?;
    state.forward_handoffs(&sweep.dispatches);
    Ok(Json(json!({
        "ok": true,
        "node_id": node_id,
        "dispatched_count": sweep.dispatches.len(),
    })))
}

async fn offboard_node(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<OffboardResPayload>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "offboard_node_auth"))?;

    let req: OffboardReqPayload = parse_json_body(&body, "offboard_node_body")?;
    let res = state
        .offboard_node(&node_id, req)
        .map_err(|code| DaemonError::new(code, "offboard_node"))?;
    Ok(Json(res))
}

async fn upsert_node_relation(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path((node_id, target_node_id)): Path<(String, String)>,
    body: Bytes,
) -> Result<Json<RelationImpression>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;

    let req: RelationUpsertBody =
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let saved = state
        .engine()
        .upsert_relation(&node_id, &target_node_id, req, state.now_ts())
        .map_err(ApiError)?;
    Ok(Json(saved))
}

async fn list_node_relations(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<Vec<RelationImpression>>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;

    let rels = state.engine().list_relations(&node_id).map_err(ApiError)?;
    Ok(Json(rels))
}

async fn post_reflect_node_relation(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<ReflectRelationResponse>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;

    let req: ReflectRelationBody =
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let outcome = state
        .reflect_node_relation(&node_id, req)
        .map_err(ApiError)?;
    Ok(Json(outcome))
}

async fn post_node_metric(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path((node_id, metric_id)): Path<(String, String)>,
    body: Bytes,
) -> Result<Json<MetricDeltaPayload>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;

    let req: MetricUpdateBody =
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let delta = state
        .engine()
        .update_node_metric(&node_id, &metric_id, req.value)
        .map_err(ApiError)?;
    Ok(Json(delta))
}

async fn post_propose_evolution(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<(StatusCode, Json<EvolutionProposal>), ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;

    let req: ProposeEvolutionBody = if body.iter().all(u8::is_ascii_whitespace) {
        ProposeEvolutionBody::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?
    };

    let proposal = state
        .evolve_persona_from_memory(&node_id, req.auto_apply)
        .map_err(ApiError)?;
    let status = if req.auto_apply {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(proposal)))
}

async fn list_evolution_proposals(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    query: Result<Query<EvolutionProposalsQuery>, QueryRejection>,
) -> Result<Json<Vec<EvolutionProposal>>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;

    let Query(params) = query.map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let status = match params.status {
        Some(raw) => Some(ProposalStatus::try_from(raw).map_err(ApiError)?),
        None => None,
    };
    let proposals = state
        .engine()
        .list_evolution_proposals(params.node_id.as_deref(), status)
        .map_err(ApiError)?;
    Ok(Json(proposals))
}

async fn post_evolution_decision(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(proposal_id): Path<String>,
    body: Bytes,
) -> Result<Json<EvolutionProposal>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;

    let req: EvolutionDecisionBody =
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let resolved = state
        .resolve_evolution_proposal(&proposal_id, req.decision)
        .map_err(ApiError)?;
    Ok(Json(resolved))
}

async fn post_evolution_rollback(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(proposal_id): Path<String>,
) -> Result<Json<EvolutionProposal>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;

    let rolled_back = state
        .rollback_evolution_proposal(&proposal_id)
        .map_err(ApiError)?;
    Ok(Json(rolled_back))
}

#[derive(Debug, Default, Deserialize)]
struct NodeReflectBody {
    #[serde(default)]
    trigger_reason: Option<String>,
    #[serde(default)]
    space_id: Option<String>,
    #[serde(default)]
    context: Option<serde_json::Value>,
}

async fn post_node_reflect(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;

    let req: NodeReflectBody = if body.is_empty() {
        NodeReflectBody::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?
    };
    let reason = req
        .trigger_reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("manual_reflection");
    let dispatched = state
        .trigger_node_reflection(&node_id, reason, req.space_id.as_deref(), req.context)
        .map_err(ApiError)?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "node_id": node_id,
        "trigger_reason": reason,
        "dispatched": dispatched,
    })))
}

#[derive(Debug, Deserialize)]
struct WorldGuardrailsBody {
    #[serde(default)]
    autonomy_paused: Option<bool>,
    #[serde(default)]
    require_independent_verify: Option<bool>,
    #[serde(default)]
    sensory_llm_dispatch: Option<bool>,
    #[serde(default)]
    strict_sleep_guard: Option<bool>,
    #[serde(default)]
    daily_cost_soft_usd: Option<f64>,
    #[serde(default)]
    daily_cost_hard_usd: Option<f64>,
}

async fn get_world_guardrails(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;
    let mut snap = state
        .engine()
        .world_guardrails_snapshot(state.now_ts())
        .map_err(ApiError)?;
    if principal.read_only_observer {
        access::redact_value_strings(&mut snap);
    }
    Ok(Json(snap))
}

async fn post_world_guardrails(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;
    let req: WorldGuardrailsBody =
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    if req.autonomy_paused.is_none()
        && req.require_independent_verify.is_none()
        && req.sensory_llm_dispatch.is_none()
        && req.strict_sleep_guard.is_none()
        && req.daily_cost_soft_usd.is_none()
        && req.daily_cost_hard_usd.is_none()
    {
        return Err(ApiError(ErrCode::InvalidPayload));
    }
    let now = state.now_ts();
    if let Some(paused) = req.autonomy_paused {
        let _ = state
            .engine()
            .set_autonomy_paused(paused, now)
            .map_err(ApiError)?;
    }
    if let Some(req_verify) = req.require_independent_verify {
        let _ = state
            .engine()
            .set_independent_verify_required(req_verify, now)
            .map_err(ApiError)?;
    }
    if let Some(sensory) = req.sensory_llm_dispatch {
        let _ = state
            .engine()
            .set_sensory_llm_dispatch(sensory, now)
            .map_err(ApiError)?;
    }
    if let Some(strict_sleep) = req.strict_sleep_guard {
        let _ = state
            .engine()
            .set_strict_sleep_guard(strict_sleep, now)
            .map_err(ApiError)?;
    }
    if req.daily_cost_soft_usd.is_some() || req.daily_cost_hard_usd.is_some() {
        let _ = state
            .engine()
            .set_daily_cost_limits(req.daily_cost_soft_usd, req.daily_cost_hard_usd, now)
            .map_err(ApiError)?;
        let _ = state.check_daily_cost_guardrail(now);
    }
    let snap = state
        .engine()
        .world_guardrails_snapshot(now)
        .map_err(ApiError)?;
    Ok(Json(snap))
}

#[derive(Debug, Deserialize)]
struct NodeBudgetOverrideBody {
    #[serde(default = "default_true_bool")]
    bypassed: bool,
}

fn default_true_bool() -> bool {
    true
}

async fn post_node_budget_override(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;
    let bypassed = if body.is_empty() {
        true
    } else {
        serde_json::from_slice::<NodeBudgetOverrideBody>(&body)
            .map_err(|_| ApiError(ErrCode::InvalidPayload))?
            .bypassed
    };
    let now = state.now_ts();
    let active = state
        .engine()
        .set_node_budget_override(&node_id, bypassed, now)
        .map_err(ApiError)?;
    let guardrails = state
        .engine()
        .world_guardrails_snapshot(now)
        .map_err(ApiError)?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "node_id": node_id,
        "budget_overridden_today": active,
        "guardrails": guardrails,
    })))
}

#[derive(Debug, Deserialize)]
struct NodeDispatchWeightBody {
    dispatch_weight: u16,
}

async fn put_node_dispatch_weight(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;
    let req: NodeDispatchWeightBody =
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let now = state.now_ts();
    let weight = state
        .engine()
        .set_node_dispatch_weight(&node_id, req.dispatch_weight, now)
        .map_err(ApiError)?;
    let guardrails = state
        .engine()
        .world_guardrails_snapshot(now)
        .map_err(ApiError)?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "node_id": node_id,
        "dispatch_weight": weight,
        "guardrails": guardrails,
    })))
}

async fn delete_evolution_proposal(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(proposal_id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;

    state
        .engine()
        .delete_evolution_proposal(&proposal_id)
        .map_err(ApiError)?;
    Ok(Json(serde_json::json!({
        "deleted": true,
        "proposal_id": proposal_id,
    })))
}

async fn list_pending_approvals(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<khora_proto::ApprovalPendingPayload>>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;
    let items = state.engine().list_pending_approvals().map_err(ApiError)?;
    Ok(Json(items))
}

#[derive(Debug, Deserialize)]
struct ExternalApprovalRequestBody {
    #[serde(default)]
    node_id: Option<String>,
    #[serde(default)]
    space_id: Option<String>,
    #[serde(default)]
    turn_id: Option<String>,
    #[serde(default)]
    tool_id: Option<String>,
    #[serde(default)]
    tool_name: Option<String>,
    #[serde(default)]
    args: Option<Value>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    file_changes: Option<Value>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    input: Option<Value>,
    #[serde(default)]
    timeout_sec: Option<u64>,
}

async fn post_approval_request(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Node, TokenRole::Admin])
        .map_err(ApiError)?;
    let parsed: ExternalApprovalRequestBody =
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?;

    let target_node_id = if principal.role == TokenRole::Admin {
        parsed
            .node_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(ApiError(ErrCode::InvalidPayload))?
            .to_string()
    } else {
        principal.id.clone()
    };

    let tool_id = parsed
        .tool_id
        .as_deref()
        .or(parsed.tool_name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if parsed.file_changes.is_some() {
                "cli.file_change"
            } else if parsed.command.is_some() {
                "cli.command_exec"
            } else {
                "cli.tool_approval"
            }
        });

    let mut args = parsed.args.unwrap_or_else(|| json!({}));
    if let Some(obj) = args.as_object_mut() {
        if let Some(cmd) = parsed.command {
            obj.entry("command".to_string()).or_insert(json!(cmd));
        }
        if let Some(cwd) = parsed.cwd {
            obj.entry("cwd".to_string()).or_insert(json!(cwd));
        }
        if let Some(fc) = parsed.file_changes {
            obj.entry("file_changes".to_string()).or_insert(fc);
        }
        if let Some(reason) = parsed.reason {
            obj.entry("reason".to_string()).or_insert(json!(reason));
        }
        if let Some(host) = parsed.host {
            obj.entry("host".to_string()).or_insert(json!(host));
        }
        if let Some(inp) = parsed.input {
            obj.entry("input".to_string()).or_insert(inp);
        }
    }

    let res = state
        .request_and_wait_external_approval(
            &target_node_id,
            parsed.space_id,
            parsed.turn_id,
            tool_id,
            args,
            parsed.timeout_sec,
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(res))
}

#[derive(Debug, Default, Deserialize)]
struct NodeRuntimeInfoBody {
    #[serde(default)]
    active_model: Option<String>,
    #[serde(default)]
    available_models: Option<Vec<String>>,
    #[serde(default)]
    available_service_tiers: Option<Vec<String>>,
    #[serde(default)]
    adapter_version: Option<String>,
    #[serde(default)]
    target_triple: Option<String>,
    #[serde(default)]
    upgrade_capable: Option<bool>,
    #[serde(default)]
    source_repo_dir: Option<String>,
    #[serde(default)]
    host_name: Option<String>,
}

async fn post_node_runtime_info(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Node, TokenRole::Admin])
        .map_err(ApiError)?;
    if principal.role == TokenRole::Node && principal.id != node_id {
        return Err(ApiError(ErrCode::PermissionDenied));
    }
    let parsed: NodeRuntimeInfoBody =
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let now_ts = state.now_ts();
    let mut changed = false;
    let active_model_clean = parsed
        .active_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref model) = active_model_clean {
        changed = state
            .engine()
            .report_node_active_model(&node_id, model, now_ts)
            .map_err(ApiError)?
            .is_some();
    }
    if let Some(models) = parsed.available_models
        && !models.is_empty()
        && state
            .engine()
            .report_node_available_models(&node_id, models, now_ts)
            .map_err(ApiError)?
    {
        changed = true;
    }
    if let Some(tiers) = parsed.available_service_tiers
        && !tiers.is_empty()
        && state
            .engine()
            .report_node_available_service_tiers(&node_id, tiers, now_ts)
            .map_err(ApiError)?
    {
        changed = true;
    }
    let runtime = releases::record_node_runtime(
        &state,
        &node_id,
        parsed.adapter_version.as_deref(),
        parsed.target_triple.as_deref(),
        parsed.upgrade_capable,
        parsed.source_repo_dir.as_deref(),
        parsed.host_name.as_deref(),
        now_ts,
    )
    .map_err(ApiError)?;
    let policy = releases::get_node_policy(&state, &node_id);
    let (latest_release, upgrade_available) =
        releases::resolve_release_hint_for_node(&state, &runtime, &policy);
    if upgrade_available && let Some(ref hint) = latest_release {
        releases::maybe_notify_upgrade_available(&state, &runtime, &policy, hint, now_ts);
    }
    Ok(Json(json!({
        "ok": true,
        "node_id": node_id,
        "active_model": active_model_clean.unwrap_or_default(),
        "changed": changed,
        "adapter_policy": policy,
        "latest_release": latest_release,
        "upgrade_available": upgrade_available,
    })))
}

async fn post_approval_decision(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(approval_id): Path<String>,
    body: Bytes,
) -> Result<Json<AckPayload>, ApiError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;

    let parsed: ApprovalDecisionBody =
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let outcome = state
        .resolve_approval(
            &principal.id,
            ApprovalDecisionPayload {
                approval_id,
                decision: parsed.decision,
            },
        )
        .map_err(ApiError)?;

    Ok(Json(AckPayload {
        turn_id: Some(outcome.turn_id),
        node_id: Some(outcome.node_id),
        space_id: outcome.space_id,
        status_code: 0,
    }))
}

async fn post_world_stimulus(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<WorldStimulusResponse>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "world_stimulus_auth"))?;

    let req: WorldStimulusRequest = parse_json_body(&body, "world_stimulus_body")?;
    let res = state
        .ingest_world_stimulus(req)
        .map_err(|code| DaemonError::new(code, "world_stimulus"))?;
    Ok(Json(res))
}

fn guard_internal_ext_namespace(namespace: &str) -> Result<(), ApiError> {
    if namespace.eq_ignore_ascii_case(state::PROVISIONED_TOKENS_EXT_NS)
        || namespace.eq_ignore_ascii_case(khora_core::WORLD_ACCESS_EXT_NS)
        || namespace.eq_ignore_ascii_case(decision::DECISION_EXT_NS)
    {
        return Err(ApiError(ErrCode::PermissionDenied));
    }
    Ok(())
}

async fn list_ext_docs(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(namespace): Path<String>,
) -> Result<Json<Vec<ExtDocument>>, ApiError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;
    guard_internal_ext_namespace(&namespace)?;
    if principal.read_only_observer && !access::is_observer_allowed_ext_namespace(&namespace) {
        return Err(ApiError(ErrCode::PermissionDenied));
    }

    let mut docs = state.engine().list_ext_docs(&namespace).map_err(ApiError)?;
    if principal.read_only_observer {
        for d in &mut docs {
            access::redact_value_strings(&mut d.data);
        }
    }
    Ok(Json(docs))
}

async fn get_ext_doc(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path((namespace, key)): Path<(String, String)>,
) -> Result<Json<ExtDocument>, ApiError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;
    guard_internal_ext_namespace(&namespace)?;
    if principal.read_only_observer && !access::is_observer_allowed_ext_namespace(&namespace) {
        return Err(ApiError(ErrCode::PermissionDenied));
    }

    let mut doc = state
        .engine()
        .get_ext_doc(&namespace, &key)
        .map_err(ApiError)?;
    if principal.read_only_observer {
        access::redact_value_strings(&mut doc.data);
    }
    Ok(Json(doc))
}

async fn put_ext_doc(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path((namespace, key)): Path<(String, String)>,
    body: Bytes,
) -> Result<Json<ExtDocument>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;
    guard_internal_ext_namespace(&namespace)?;

    let req: ExtDocUpsertBody =
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let doc = state
        .engine()
        .put_ext_doc(&namespace, &key, req.data, state.now_ts())
        .map_err(ApiError)?;
    Ok(Json(doc))
}

async fn delete_ext_doc(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path((namespace, key)): Path<(String, String)>,
) -> Result<Json<AckPayload>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;
    guard_internal_ext_namespace(&namespace)?;

    let _ = state
        .engine()
        .delete_ext_doc(&namespace, &key)
        .map_err(ApiError)?;
    Ok(Json(AckPayload {
        turn_id: None,
        node_id: None,
        space_id: None,
        status_code: 0,
    }))
}

#[derive(Debug, Deserialize)]
struct GoalsQuery {
    space_id: Option<String>,
}

async fn post_distill_memory(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<DistillMemoryOutcome>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "distill_memory_auth"))?;

    let req: DistillMemoryReq = if body.is_empty() {
        DistillMemoryReq::default()
    } else {
        parse_json_body(&body, "distill_memory_body")?
    };
    let outcome = state
        .engine()
        .distill_knowledge(req, state.now_ts())
        .map_err(|code| DaemonError::new(code, "distill_memory"))?;
    Ok(Json(outcome))
}

async fn create_goal(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<GoalRecord>), DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "create_goal_auth"))?;

    let req: CreateGoalBody = parse_json_body(&body, "create_goal_body")?;
    let goal = state
        .engine()
        .create_goal(&principal.id, req, state.now_ts())
        .map_err(|code| DaemonError::new(code, "create_goal"))?;
    Ok((StatusCode::CREATED, Json(goal)))
}

async fn list_goals(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Query(query): Query<GoalsQuery>,
) -> Result<Json<Vec<GoalRecord>>, ApiError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;

    let mut goals = state
        .engine()
        .list_goals(query.space_id.as_deref())
        .map_err(ApiError)?;
    if principal.read_only_observer {
        for g in &mut goals {
            g.objective = access::redact_text_for_observer(&g.objective);
            if let Some(ref mut ac) = g.acceptance_criteria {
                *ac = access::redact_text_for_observer(ac);
            }
        }
    }
    Ok(Json(goals))
}

async fn get_goal_detail(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(goal_id): Path<String>,
) -> Result<Json<GoalWithSubtasks>, ApiError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;

    let mut detail = state
        .engine()
        .get_goal_with_subtasks(&goal_id)
        .map_err(ApiError)?;
    if principal.read_only_observer {
        detail.goal.objective = access::redact_text_for_observer(&detail.goal.objective);
        if let Some(ref mut ac) = detail.goal.acceptance_criteria {
            *ac = access::redact_text_for_observer(ac);
        }
        for st in &mut detail.subtasks {
            st.content = access::redact_text_for_observer(&st.content);
            if let Some(ref mut summary) = st.result_summary {
                *summary = access::redact_text_for_observer(summary);
            }
        }
    }
    Ok(Json(detail))
}

async fn create_goal_subtask(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(goal_id): Path<String>,
    body: Bytes,
) -> Result<(StatusCode, Json<SubtaskRecord>), DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "create_goal_subtask_auth"))?;

    let mut req: CreateSubtaskBody = parse_json_body(&body, "create_goal_subtask_body")?;
    let owner_missing = req
        .owner_node_id
        .as_deref()
        .map(str::trim)
        .is_none_or(str::is_empty);
    if owner_missing
        && let Some((picked_owner, picked_eff)) = decision::pick_subtask_owner(
            &state,
            &goal_id,
            &req.content,
            &req.required_caps,
        )
        .await
    {
        req.owner_node_id = Some(picked_owner);
        if req.reasoning_effort.is_none() {
            req.reasoning_effort = picked_eff;
        }
    }
    let (subtask, sweep) = state
        .engine()
        .add_subtask(&goal_id, req, state.now_ts())
        .map_err(|code| DaemonError::new(code, "create_goal_subtask"))?;
    state.forward_handoffs(&sweep.dispatches);
    Ok((StatusCode::CREATED, Json(subtask)))
}

async fn advance_goal_board(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(goal_id): Path<String>,
) -> Result<Json<GoalWithSubtasks>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;

    let _ = decision::suggest_and_assign_goal_subtasks(&state, Some(&goal_id)).await;
    let _ = state.sweep_goal_boards(state.now_ts()).map_err(ApiError)?;
    let detail = state
        .engine()
        .get_goal_with_subtasks(&goal_id)
        .map_err(ApiError)?;
    Ok(Json(detail))
}

#[derive(Debug, Deserialize, Default)]
struct PlanGoalBody {
    #[serde(default)]
    planner_node_id: Option<String>,
}

async fn plan_goal_board(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(goal_id): Path<String>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;
    let req: PlanGoalBody = if body.is_empty() {
        PlanGoalBody::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?
    };
    let (planner_id, dispatch) = state
        .engine()
        .plan_goal(&goal_id, req.planner_node_id.as_deref(), state.now_ts())
        .map_err(ApiError)?;
    state.forward_handoffs(std::slice::from_ref(&dispatch));
    Ok(Json(serde_json::json!({
        "ok": true,
        "goal_id": goal_id,
        "planner_node_id": planner_id,
        "turn_id": dispatch.payload.turn_id,
    })))
}

async fn patch_goal_subtask(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(subtask_id): Path<String>,
    body: Bytes,
) -> Result<Json<SubtaskRecord>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "patch_subtask_auth"))?;
    let req: khora_core::PatchSubtaskRequest = parse_json_body(&body, "patch_subtask_body")?;
    let actor = if principal.role == TokenRole::Admin {
        "admin"
    } else {
        principal.id.as_str()
    };
    let now = state.now_ts();
    let (updated, sweep) = state
        .engine()
        .patch_subtask(actor, &subtask_id, req, now)
        .map_err(|code| DaemonError::new(code, "patch_subtask"))?;
    state.forward_handoffs(&sweep.dispatches);
    for gid in &sweep.completed_goal_ids {
        let _ = state.emit_goal_terminal_webhook(gid, now);
    }
    for gid in &sweep.failed_goal_ids {
        let _ = state.emit_goal_terminal_webhook(gid, now);
    }
    Ok(Json(updated))
}

#[derive(Debug, Default, Deserialize)]
struct ResumeSubtaskHttpBody {
    #[serde(default)]
    resume_note: Option<String>,
}

async fn resume_subtask_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(subtask_id): Path<String>,
    body: Bytes,
) -> Result<Json<khora_proto::SubtaskRecord>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(
            &headers,
            &[TokenRole::Admin, TokenRole::Client, TokenRole::Node],
        )
        .map_err(|code| DaemonError::new(code, "resume_subtask_auth"))?;
    let req: ResumeSubtaskHttpBody = if body.is_empty() {
        ResumeSubtaskHttpBody::default()
    } else {
        parse_json_body(&body, "resume_subtask_body")?
    };
    let actor = if principal.role == TokenRole::Admin {
        "admin"
    } else {
        principal.id.as_str()
    };
    let now = state.now_ts();
    let (updated, sweep) = state
        .engine()
        .resume_subtask(actor, &subtask_id, req.resume_note, now)
        .map_err(|code| DaemonError::new(code, "resume_subtask"))?;
    state.forward_handoffs(&sweep.dispatches);
    for gid in &sweep.completed_goal_ids {
        let _ = state.emit_goal_terminal_webhook(gid, now);
    }
    for gid in &sweep.failed_goal_ids {
        let _ = state.emit_goal_terminal_webhook(gid, now);
    }
    Ok(Json(updated))
}

#[derive(Debug, Deserialize)]
struct WorldObjectInteractHttpBody {
    interaction: String,
    #[serde(default)]
    state_patch: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    actor_name: Option<String>,
}

async fn post_world_object_interact(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(object_id): Path<String>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    let principal = state
        .tokens()
        .authorize(
            &headers,
            &[TokenRole::Admin, TokenRole::Client, TokenRole::Node],
        )
        .map_err(ApiError)?;
    let req: WorldObjectInteractHttpBody =
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let actor_id = if principal.role == TokenRole::Node {
        principal.id.clone()
    } else {
        req.actor_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(48).collect::<String>())
            .unwrap_or_else(|| principal.id.clone())
    };
    let args = serde_json::json!({
        "object_id": object_id,
        "interaction": req.interaction,
        "state_patch": req.state_patch,
        "note": req.note,
    });
    let (result, dispatches) = state
        .engine()
        .execute_world_tool(
            &actor_id,
            principal.role,
            None,
            khora_core::WORLD_TOOL_WORLD_INTERACT,
            &args,
            state.now_ts(),
        )
        .map_err(ApiError)?;
    let obj_zone = result.get("zone_id").and_then(serde_json::Value::as_str);
    state.notify_world_object_changed(
        &actor_id,
        obj_zone,
        serde_json::json!({
            "event": "world_object_changed",
            "actor_node_id": actor_id,
            "object_id": result.get("object_id").cloned().unwrap_or(serde_json::Value::Null),
            "object_label": result.get("object_label").cloned().unwrap_or(serde_json::Value::Null),
            "interaction": result.get("interaction").cloned().unwrap_or(serde_json::Value::Null),
            "state": result.get("state").cloned().unwrap_or(serde_json::Value::Null),
            "note": result.get("note").cloned().unwrap_or(serde_json::Value::Null),
        }),
        120,
    );
    state.forward_handoffs(&dispatches);
    Ok(Json(result))
}

#[derive(Debug, Deserialize)]
struct WorldUsageQuery {
    granularity: Option<String>,
    count: Option<u64>,
    hours: Option<u64>,
    days: Option<u64>,
    tz_offset_min: Option<i32>,
}

async fn get_world_usage(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    query: Result<Query<WorldUsageQuery>, QueryRejection>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;
    let q = query.ok().map(|v| v.0);
    let granularity = q
        .as_ref()
        .and_then(|x| x.granularity.as_deref())
        .unwrap_or("hour");
    let is_day = granularity.eq_ignore_ascii_case("day");
    let default_count = if is_day { 14 } else { 24 };
    let count = q
        .as_ref()
        .and_then(|x| {
            x.count
                .or(if is_day { x.days } else { x.hours })
                .or(x.hours)
                .or(x.days)
        })
        .unwrap_or(default_count);
    let tz_offset_min = q.as_ref().and_then(|x| x.tz_offset_min).unwrap_or(0);
    let snap = state
        .engine()
        .world_usage_timeseries(granularity, count, tz_offset_min, state.now_ts())
        .map_err(ApiError)?;
    Ok(Json(snap))
}

#[derive(Debug, Deserialize)]
struct WorldDigestQuery {
    hours: Option<u64>,
}

async fn get_world_digest(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    query: Result<Query<WorldDigestQuery>, QueryRejection>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;
    let hours = query.ok().and_then(|q| q.0.hours).unwrap_or(24);
    let mut snap = state
        .engine()
        .world_digest_snapshot(hours, state.now_ts())
        .map_err(ApiError)?;
    if principal.read_only_observer {
        access::redact_value_strings(&mut snap);
    }
    Ok(Json(snap))
}

#[derive(Debug, Deserialize, Default)]
struct WorldLawsTickBody {
    #[serde(default)]
    force: bool,
}

async fn post_world_laws_tick(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;
    let req: WorldLawsTickBody = if body.is_empty() {
        WorldLawsTickBody::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?
    };
    let summary = state
        .sweep_world_laws(req.force, state.now_ts())
        .map_err(ApiError)?;
    Ok(Json(summary))
}

async fn get_world_webhooks(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<webhooks::WebhookConfigDoc>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(ApiError)?;
    Ok(Json(redact_channel_secrets(state.get_webhook_config())))
}

async fn put_world_webhooks(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<webhooks::WebhookConfigDoc>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;
    let mut cfg: webhooks::WebhookConfigDoc =
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    merge_preserved_channel_secrets(&state.get_webhook_config(), &mut cfg);
    let val = serde_json::to_value(&cfg).map_err(|_| ApiError(ErrCode::InvalidPayload))?;
    let _ = state
        .engine()
        .put_ext_doc(
            khora_core::WORLD_WEBHOOKS_EXT_NS,
            "default",
            val,
            state.now_ts(),
        )
        .map_err(ApiError)?;
    state.trigger_channels_reload();
    Ok(Json(redact_channel_secrets(cfg)))
}

#[derive(Debug, Deserialize, Default)]
struct TestWebhookBody {
    #[serde(default)]
    endpoint: Option<webhooks::WebhookEndpoint>,
    #[serde(default)]
    event: Option<String>,
}

async fn post_world_webhooks_test(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(ApiError)?;
    let req: TestWebhookBody = if body.is_empty() {
        TestWebhookBody::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| ApiError(ErrCode::InvalidPayload))?
    };
    let cfg = state.get_webhook_config();
    let targets = match req.endpoint {
        Some(ep) => vec![ep],
        None => cfg.webhooks.into_iter().filter(|ep| ep.enabled).collect(),
    };
    let event = req.event.unwrap_or_else(|| "webhook_test".to_string());
    let now = state.now_ts();
    let digest = state
        .engine()
        .world_digest_snapshot(24, now)
        .unwrap_or_else(|_| serde_json::json!({}));
    let cost = digest["consumption"]["total_cost_usd"]
        .as_f64()
        .unwrap_or(0.0);
    let turns = digest["consumption"]["total_turns"].as_u64().unwrap_or(0);
    let title = "Khora webhook connectivity test".to_string();
    let summary = format!("{turns} turns active in the last 24h, estimated cost ${cost:.4} USD.");
    let test_data = serde_json::json!({
        "turns": turns,
        "daily_cost_usd": cost,
        "digest": digest,
    });

    let mut results = Vec::with_capacity(targets.len());
    for ep in &targets {
        results.push(
            webhooks::deliver_webhook_once_with_render(
                ep,
                &cfg.render,
                &event,
                &title,
                &summary,
                &test_data,
                now,
            )
            .await,
        );
    }
    Ok(Json(serde_json::json!({
        "ok": results.iter().all(|r| r.ok),
        "count": results.len(),
        "results": results,
    })))
}

async fn ws_node_upgrade(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    query: Result<Query<WsClientAuthQuery>, QueryRejection>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, DaemonError> {
    let allowed = [TokenRole::Node, TokenRole::Admin];
    let principal = if headers.contains_key(AUTHORIZATION) {
        state
            .tokens()
            .authorize(&headers, &allowed)
            .map_err(|code| DaemonError::new(code, "ws_node_auth"))?
    } else {
        let Query(params) = query.map_err(|err| {
            DaemonError::with_detail(ErrCode::AuthInvalid, "ws_node_auth_query", err.to_string())
        })?;
        let raw_token = params
            .token
            .as_deref()
            .ok_or_else(|| DaemonError::new(ErrCode::AuthInvalid, "ws_node_auth_missing"))?;
        state
            .tokens()
            .authorize_raw_token(raw_token, &allowed)
            .map_err(|code| DaemonError::new(code, "ws_node_auth_token"))?
    };
    let ws = ws
        .map_err(|err| {
            DaemonError::with_detail(ErrCode::InvalidPayload, "ws_node_upgrade", err.to_string())
        })?
        .max_message_size(MAX_WS_FRAME_BYTES)
        .max_frame_size(MAX_WS_FRAME_BYTES);
    Ok(ws.on_upgrade(move |socket| ws::handle_node_socket(socket, state, principal)))
}

async fn ws_client_upgrade(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    query: Result<Query<WsClientAuthQuery>, QueryRejection>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, DaemonError> {
    let allowed = [TokenRole::Client, TokenRole::Admin];
    let principal = if headers.contains_key(AUTHORIZATION) {
        state
            .tokens()
            .authorize(&headers, &allowed)
            .map_err(|code| DaemonError::new(code, "ws_client_auth_header"))?
    } else {
        let Query(params) = query.map_err(|err| {
            DaemonError::with_detail(
                ErrCode::AuthInvalid,
                "ws_client_auth_query",
                err.to_string(),
            )
        })?;
        let raw_token = params
            .token
            .as_deref()
            .ok_or_else(|| DaemonError::new(ErrCode::AuthInvalid, "ws_client_auth_missing"))?;
        state
            .tokens()
            .authorize_raw_token(raw_token, &allowed)
            .map_err(|code| DaemonError::new(code, "ws_client_auth_token"))?
    };
    let ws = ws
        .map_err(|err| {
            DaemonError::with_detail(
                ErrCode::InvalidPayload,
                "ws_client_upgrade",
                err.to_string(),
            )
        })?
        .max_message_size(MAX_WS_FRAME_BYTES)
        .max_frame_size(MAX_WS_FRAME_BYTES);
    Ok(ws.on_upgrade(move |socket| ws::handle_client_socket(socket, state, principal)))
}

#[derive(Debug, Deserialize)]
struct ActionConfirmQuery {
    token: Option<String>,
}

fn wants_json(headers: &HeaderMap) -> bool {
    headers
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("application/json"))
}

fn html_response(status: StatusCode, body: String) -> Response {
    (
        status,
        [(
            axum::http::header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        )],
        body,
    )
        .into_response()
}

fn parse_action_token_from_post_body(body: &[u8]) -> Option<String> {
    if let Ok(v) = serde_json::from_slice::<Value>(body)
        && let Some(tok) = v.get("token").and_then(Value::as_str)
        && !tok.trim().is_empty()
    {
        return Some(tok.trim().to_string());
    }
    let text = std::str::from_utf8(body).ok()?;
    for pair in text.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k.trim() == "token"
        {
            let decoded = url_decode_simple(v.trim());
            if !decoded.is_empty() {
                return Some(decoded);
            }
        }
    }
    None
}

fn url_decode_simple(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
                    && let Ok(val) = u8::from_str_radix(hex_str, 16)
                {
                    out.push(val);
                    i += 3;
                    continue;
                }
                out.push(b'%');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

fn merge_preserved_channel_secrets(
    existing: &webhooks::WebhookConfigDoc,
    next: &mut webhooks::WebhookConfigDoc,
) {
    let existing_by_id: std::collections::HashMap<&str, &webhooks::WebhookEndpoint> = existing
        .webhooks
        .iter()
        .map(|ep| (ep.id.as_str(), ep))
        .collect();
    for ch in &mut next.webhooks {
        let Some(prev) = existing_by_id.get(ch.id.as_str()) else {
            continue;
        };
        if ch.secret.as_deref().map(str::trim).unwrap_or("").is_empty() {
            ch.secret = prev.secret.clone();
        }
        match (&mut ch.bidirectional, &prev.bidirectional) {
            (None, Some(prev_bi)) => {
                // Legacy `/v1/world/webhooks` callers omit `bidirectional`; keep existing config intact.
                ch.bidirectional = Some(prev_bi.clone());
            }
            (Some(next_bi), Some(prev_bi)) => {
                if next_bi.client_secret.trim().is_empty() {
                    next_bi.client_secret = prev_bi.client_secret.clone();
                }
                if next_bi
                    .verification_token
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    next_bi.verification_token = prev_bi.verification_token.clone();
                }
                if next_bi.last_chat_target.is_none() {
                    next_bi.last_chat_target = prev_bi.last_chat_target.clone();
                }
                if next_bi.last_chat_type.is_none() {
                    next_bi.last_chat_type = prev_bi.last_chat_type.clone();
                }
            }
            _ => {}
        }
    }
}

fn redact_channel_secrets(mut doc: webhooks::WebhookConfigDoc) -> webhooks::WebhookConfigDoc {
    for ch in &mut doc.webhooks {
        if let Some(ref mut bi) = ch.bidirectional {
            bi.client_secret.clear();
        }
    }
    doc
}

fn build_channels_snapshot(state: &HubState) -> Value {
    let doc = state.get_webhook_config();
    let statuses = state.channel_statuses();
    let channels_json: Vec<Value> = doc
        .webhooks
        .iter()
        .map(|ch| {
            let has_bi_secret = ch
                .bidirectional
                .as_ref()
                .is_some_and(|b| !b.client_secret.trim().is_empty());
            let mut bi_val = ch
                .bidirectional
                .as_ref()
                .map(|b| {
                    let mut b_redacted = b.clone();
                    b_redacted.client_secret.clear();
                    serde_json::to_value(b_redacted).unwrap_or(Value::Null)
                })
                .unwrap_or(Value::Null);
            if let Some(obj) = bi_val.as_object_mut() {
                obj.insert(
                    "has_client_secret".to_string(),
                    serde_json::json!(has_bi_secret),
                );
            }
            serde_json::json!({
                "id": ch.id,
                "label": ch.label,
                "url": ch.url,
                "format": ch.format,
                "events": ch.events,
                "enabled": ch.enabled,
                "secret": ch.secret,
                "bidirectional": bi_val,
                "status": statuses.get(&ch.id),
            })
        })
        .collect();
    serde_json::json!({
        "providers": channels::builtin_providers(),
        "channels": channels_json,
        "console_url": doc.render.console_url,
        "tz_offset_min": doc.render.tz_offset_min,
        "templates": doc.render.templates,
        "labels": doc.render.labels,
        "statuses": statuses,
    })
}

async fn get_world_channels(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "get_world_channels_auth"))?;
    Ok(Json(build_channels_snapshot(&state)))
}

#[derive(Debug, Deserialize)]
struct PutWorldChannelsBody {
    #[serde(default)]
    channels: Vec<webhooks::WebhookEndpoint>,
    #[serde(default)]
    console_url: Option<String>,
    #[serde(default)]
    tz_offset_min: Option<i32>,
    #[serde(default)]
    templates: Option<std::collections::BTreeMap<String, webhooks::WebhookEventTemplate>>,
    #[serde(default)]
    labels: Option<std::collections::BTreeMap<String, String>>,
}

async fn put_world_channels(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<serde_json::Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "put_world_channels_auth"))?;
    let req: PutWorldChannelsBody = parse_json_body(&body, "put_world_channels_body")?;
    let existing = state.get_webhook_config();
    let mut next = webhooks::WebhookConfigDoc {
        webhooks: req.channels,
        render: webhooks::WebhookRenderConfig {
            console_url: req.console_url.or(existing.render.console_url.clone()),
            tz_offset_min: req.tz_offset_min.or(existing.render.tz_offset_min),
            templates: req
                .templates
                .unwrap_or_else(|| existing.render.templates.clone()),
            labels: req.labels.unwrap_or_else(|| existing.render.labels.clone()),
        },
    };
    merge_preserved_channel_secrets(&existing, &mut next);
    let val = serde_json::to_value(&next)
        .map_err(|_| DaemonError::new(ErrCode::InternalError, "serialize_world_channels"))?;
    state
        .engine()
        .put_ext_doc(
            khora_core::WORLD_WEBHOOKS_EXT_NS,
            "default",
            val,
            state.now_ts(),
        )
        .map_err(|code| DaemonError::new(code, "save_world_channels"))?;
    state.trigger_channels_reload();
    Ok(Json(build_channels_snapshot(&state)))
}

#[derive(Debug, Deserialize)]
struct ChannelInlineAttachment {
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    mime_type: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    content_base64: String,
}

#[derive(Debug, Deserialize)]
struct ChannelInboundBody {
    #[serde(default)]
    channel_id: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    sender_id: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    space_id: Option<String>,
    #[serde(default)]
    target_node_id: Option<String>,
    /// Optional IDs of files previously uploaded via `POST /v1/files`.
    #[serde(default)]
    file_ids: Vec<String>,
    /// Optional inline Base64 attachments (images, stickers, files) auto-persisted into `/v1/files`.
    #[serde(default)]
    attachments: Vec<ChannelInlineAttachment>,
    /// When `true` (or `Accept: text/event-stream`), streams real-time SSE `accepted`/`phase`/`delta`/`done` events.
    #[serde(default)]
    stream: bool,
    #[serde(default)]
    conversation_id: Option<String>,
    #[serde(default)]
    message_id: Option<String>,
    #[serde(default)]
    reply_to_message_id: Option<String>,
    #[serde(default)]
    quoted_text: Option<String>,
    #[serde(default)]
    quoted_sender: Option<String>,
}

fn resolve_inbound_attachments(
    state: &HubState,
    file_ids: &[String],
    inline: &[ChannelInlineAttachment],
    uploaded_by: &str,
    channel_id: &str,
) -> Result<Vec<media::MediaRecord>, DaemonError> {
    let mut out = Vec::with_capacity(file_ids.len() + inline.len());
    for fid in file_ids {
        let trimmed = fid.trim();
        if trimmed.is_empty() {
            continue;
        }
        let rec = media::get_media_record(state, trimmed)
            .map_err(|code| DaemonError::new(code, "channel_inbound_file_id"))?;
        out.push(rec);
    }
    for att in inline {
        let raw_b64 = att
            .content_base64
            .split_once("base64,")
            .map_or(att.content_base64.as_str(), |(_, rest)| rest);
        let bytes = media::decode_base64(raw_b64).map_err(|code| {
            DaemonError::with_detail(code, "channel_inbound_att_b64", "invalid base64")
        })?;
        let rec = media::save_media_bytes(
            state,
            &bytes,
            att.filename.as_deref(),
            att.mime_type.as_deref(),
            att.kind.as_deref(),
            uploaded_by,
            Some(channel_id),
        )
        .map_err(|code| DaemonError::new(code, "channel_inbound_att_save"))?;
        out.push(rec);
    }
    Ok(out)
}

async fn post_world_channels_inbound(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "channel_inbound_auth"))?;
    let req: ChannelInboundBody = parse_json_body(&body, "channel_inbound_body")?;
    let channel_id = req
        .channel_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("external")
        .to_string();
    let matched_ch = state
        .get_webhook_config()
        .webhooks
        .into_iter()
        .find(|c| c.id == channel_id);
    let bi = matched_ch.as_ref().and_then(|c| c.bidirectional.as_ref());
    let provider = req
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| matched_ch.as_ref().map(|c| c.format.as_str()))
        .unwrap_or("generic")
        .to_string();
    let sender_id = if req.sender_id.trim().is_empty() {
        principal.id
    } else {
        req.sender_id.trim().to_string()
    };
    let attachments = resolve_inbound_attachments(
        &state,
        &req.file_ids,
        &req.attachments,
        &sender_id,
        &channel_id,
    )?;
    let wants_sse = req.stream
        || headers
            .get(axum::http::header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains("text/event-stream"));

    let inbound_msg = channels::InboundMessage {
        channel_id: channel_id.clone(),
        provider,
        sender_id,
        text: req.text,
        explicit_space_id: req.space_id,
        explicit_node_id: req.target_node_id,
        allowed_sender_ids: bi.map(|b| b.allowed_sender_ids.clone()).unwrap_or_default(),
        attachments,
        conversation_id: req.conversation_id,
        message_id: req.message_id,
        reply_to_message_id: req.reply_to_message_id,
        quoted_text: req.quoted_text,
        quoted_sender: req.quoted_sender,
    };

    if matched_ch.is_some() {
        state.set_channel_status(&channel_id, |st| {
            st.messages_handled = st.messages_handled.saturating_add(1);
        });
    }

    if wants_sse {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<(String, Value)>();
        let state_bg = Arc::clone(&state);
        tokio::spawn(async move {
            let (ptx, mut prx) = tokio::sync::mpsc::unbounded_channel();
            let state_exec = Arc::clone(&state_bg);
            let exec_handle = tokio::spawn(async move {
                channels::execute_inbound_message_with_progress(&state_exec, inbound_msg, Some(ptx))
                    .await
            });
            while let Some(ev) = prx.recv().await {
                let kind = match &ev {
                    channels::InboundProgress::Accepted { .. } => "accepted",
                    channels::InboundProgress::Phase { .. } => "phase",
                    channels::InboundProgress::Delta { .. } => "delta",
                    channels::InboundProgress::InteractionHandoff { .. } => "interaction_handoff",
                };
                if let Ok(val) = serde_json::to_value(&ev) {
                    let _ = tx.send((kind.to_string(), val));
                }
            }
            if let Ok(reply) = exec_handle.await {
                let _ = tx.send((
                    "done".to_string(),
                    serde_json::json!({
                        "ok": reply.authorized,
                        "title": reply.title,
                        "reply": reply.markdown,
                        "command_kind": reply.command_kind,
                    }),
                ));
            }
        });
        let stream = futures_util::stream::unfold(rx, |mut rx| async move {
            let (ev_name, data) = rx.recv().await?;
            let ev = SseEvent::default().event(ev_name).data(data.to_string());
            Some((Ok::<SseEvent, std::convert::Infallible>(ev), rx))
        });
        return Ok(Sse::new(stream)
            .keep_alive(KeepAlive::default())
            .into_response());
    }

    let reply = channels::execute_inbound_message(&state, inbound_msg).await;
    Ok(Json(serde_json::json!({
        "ok": reply.authorized,
        "title": reply.title,
        "reply": reply.markdown,
        "command_kind": reply.command_kind,
    }))
    .into_response())
}

async fn post_world_channel_webhook(
    State(state): State<Arc<HubState>>,
    Path(channel_id): Path<String>,
    body: Bytes,
) -> Response {
    let Some(ch) = state
        .get_webhook_config()
        .webhooks
        .into_iter()
        .find(|c| c.id == channel_id && c.enabled)
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "channel_not_found" })),
        )
            .into_response();
    };
    let Some(bi) = ch.bidirectional.filter(|b| b.enabled) else {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "ok": false, "error": "channel_bidirectional_disabled" })),
        )
            .into_response();
    };
    let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "invalid_json" })),
        )
            .into_response();
    };

    match ch.format.trim().to_ascii_lowercase().as_str() {
        "feishu" => match channels::drivers::feishu::handle_feishu_event_webhook(
            Arc::clone(&state),
            channel_id,
            bi,
            payload,
        ) {
            Ok(resp_val) => (StatusCode::OK, Json(resp_val)).into_response(),
            Err(err) => (
                StatusCode::UNAUTHORIZED,
                Json(serde_json::json!({ "ok": false, "error": err })),
            )
                .into_response(),
        },
        "generic" => {
            if let Some(expected) = bi
                .verification_token
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let provided = payload
                    .get("token")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if provided != expected {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(serde_json::json!({ "ok": false, "error": "invalid_token" })),
                    )
                        .into_response();
                }
            }
            let text = payload
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let sender_id = payload
                .get("sender_id")
                .and_then(Value::as_str)
                .unwrap_or("generic_webhook")
                .to_string();
            let file_ids: Vec<String> = payload
                .get("file_ids")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let inline_atts: Vec<ChannelInlineAttachment> = payload
                .get("attachments")
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            let attachments = match resolve_inbound_attachments(
                &state,
                &file_ids,
                &inline_atts,
                &sender_id,
                &channel_id,
            ) {
                Ok(a) => a,
                Err(_) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(serde_json::json!({ "ok": false, "error": "invalid_attachments" })),
                    )
                        .into_response();
                }
            };
            let reply = channels::execute_inbound_message(
                &state,
                channels::InboundMessage {
                    channel_id: channel_id.clone(),
                    provider: "generic".to_string(),
                    sender_id,
                    text,
                    explicit_space_id: None,
                    explicit_node_id: None,
                    allowed_sender_ids: bi.allowed_sender_ids,
                    attachments,
                    conversation_id: payload.get("conversation_id").or_else(|| payload.get("thread_id")).and_then(Value::as_str).map(str::to_string),
                    message_id: payload.get("message_id").and_then(Value::as_str).map(str::to_string),
                    reply_to_message_id: payload.get("reply_to_message_id").and_then(Value::as_str).map(str::to_string),
                    quoted_text: payload.get("quoted_text").and_then(Value::as_str).map(str::to_string),
                    quoted_sender: payload.get("quoted_sender").and_then(Value::as_str).map(str::to_string),
                },
            )
            .await;
            state.set_channel_status(&channel_id, |st| {
                st.messages_handled = st.messages_handled.saturating_add(1);
            });
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": reply.authorized,
                    "title": reply.title,
                    "reply": reply.markdown,
                    "command_kind": reply.command_kind,
                })),
            )
                .into_response()
        }
        other => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "ok": false,
                "error": format!("provider_{other}_uses_outbound_or_no_webhook"),
            })),
        )
            .into_response(),
    }
}

async fn get_action_confirm(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Query(query): Query<ActionConfirmQuery>,
) -> Response {
    let now = state.now_ts();
    let Some(token) = query
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        if wants_json(&headers) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": "missing_token" })),
            )
                .into_response();
        }
        return html_response(
            StatusCode::BAD_REQUEST,
            action_links::render_result_html(
                false,
                "Missing Token",
                "No action token was provided.",
            ),
        );
    };
    match state.action_links().verify_token(token, now) {
        Ok(payload) => {
            if wants_json(&headers) {
                return (
                    StatusCode::OK,
                    Json(json!({
                        "ok": true,
                        "action": payload.action,
                        "target_id": payload.target_id,
                        "label": payload.label,
                        "detail": payload.detail,
                        "exp": payload.exp,
                    })),
                )
                    .into_response();
            }
            html_response(
                StatusCode::OK,
                action_links::render_confirm_html(token, &payload, now),
            )
        }
        Err(err) => {
            let status = match err {
                action_links::ActionLinkError::Expired
                | action_links::ActionLinkError::AlreadyConsumed => StatusCode::GONE,
                _ => StatusCode::BAD_REQUEST,
            };
            if wants_json(&headers) {
                return (
                    status,
                    Json(json!({ "ok": false, "error": err.code(), "message": err.message() })),
                )
                    .into_response();
            }
            html_response(
                status,
                action_links::render_result_html(false, "Action Link Unavailable", err.message()),
            )
        }
    }
}

async fn post_action_confirm(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = state.now_ts();
    let Some(token) = parse_action_token_from_post_body(&body) else {
        if wants_json(&headers) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": "missing_token" })),
            )
                .into_response();
        }
        return html_response(
            StatusCode::BAD_REQUEST,
            action_links::render_result_html(
                false,
                "Missing Token",
                "No action token was submitted.",
            ),
        );
    };
    let payload = match state.action_links().consume_token(&token, now) {
        Ok(p) => p,
        Err(err) => {
            let status = match err {
                action_links::ActionLinkError::Expired
                | action_links::ActionLinkError::AlreadyConsumed => StatusCode::GONE,
                _ => StatusCode::BAD_REQUEST,
            };
            if wants_json(&headers) {
                return (
                    status,
                    Json(json!({ "ok": false, "error": err.code(), "message": err.message() })),
                )
                    .into_response();
            }
            return html_response(
                status,
                action_links::render_result_html(false, "Action Link Unavailable", err.message()),
            );
        }
    };

    let exec_result: Result<String, String> = match payload.action.as_str() {
        "approve_allow" => state
            .resolve_approval(
                "external_action_link",
                ApprovalDecisionPayload {
                    approval_id: payload.target_id.clone(),
                    decision: khora_proto::ApprovalDecision::AllowOnce,
                },
            )
            .map(|o| format!("Approved once for node {} (turn {}).", o.node_id, o.turn_id))
            .map_err(|e| format!("Approval resolution failed ({e:?}).")),
        "approve_allow_space" => state
            .resolve_approval(
                "external_action_link",
                ApprovalDecisionPayload {
                    approval_id: payload.target_id.clone(),
                    decision: khora_proto::ApprovalDecision::AllowSpace,
                },
            )
            .map(|o| {
                format!(
                    "Approved in space for node {} (turn {}).",
                    o.node_id, o.turn_id
                )
            })
            .map_err(|e| format!("Approval resolution failed ({e:?}).")),
        "approve_deny" => state
            .resolve_approval(
                "external_action_link",
                ApprovalDecisionPayload {
                    approval_id: payload.target_id.clone(),
                    decision: khora_proto::ApprovalDecision::Reject,
                },
            )
            .map(|o| format!("Denied request for node {} (turn {}).", o.node_id, o.turn_id))
            .map_err(|e| format!("Approval resolution failed ({e:?}).")),
        "recover_node" => state
            .engine()
            .recover_blocked_node(&payload.target_id, now)
            .map(|(meta, sweep)| {
                state.forward_handoffs(&sweep.dispatches);
                format!(
                    "Recovered {} to Idle (state={}); dispatched {} ready subtask(s).",
                    meta.node_id,
                    meta.lifecycle_state as u8,
                    sweep.dispatches.len()
                )
            })
            .map_err(|e| format!("Recover node failed ({e:?}).")),
        "unbreak_budget" => state
            .engine()
            .set_node_budget_override(&payload.target_id, true, now)
            .map(|_| {
                let dispatched = state
                    .sweep_goal_boards(now)
                    .map(|s| s.dispatches.len())
                    .unwrap_or(0);
                format!(
                    "Daily budget circuit breaker bypassed for {} (counters preserved); dispatched {} subtask(s).",
                    payload.target_id, dispatched
                )
            })
            .map_err(|e| format!("Budget override failed ({e:?}).")),
        "pause_autonomy" => state
            .engine()
            .set_autonomy_paused(true, now)
            .map(|_| "Global autonomy paused (Kill-Switch ON). Idle pulses and auto-dispatches stopped.".to_string())
            .map_err(|e| format!("Pause autonomy failed ({e:?}).")),
        "resume_autonomy" => state
            .engine()
            .set_autonomy_paused(false, now)
            .map(|_| {
                let dispatched = state
                    .sweep_goal_boards(now)
                    .map(|s| s.dispatches.len())
                    .unwrap_or(0);
                format!(
                    "Global autonomy resumed; dispatched {} ready subtask(s).",
                    dispatched
                )
            })
            .map_err(|e| format!("Resume autonomy failed ({e:?}).")),
        "advance_goal" => state
            .sweep_goal_boards(now)
            .map(|s| {
                format!(
                    "Advanced goal boards; dispatched {} subtask(s).",
                    s.dispatches.len()
                )
            })
            .map_err(|e| format!("Advance goal failed ({e:?}).")),
        "upgrade_node" => releases::dispatch_node_upgrade(&state, &payload.target_id, true, now)
            .map(|out| {
                if out.dispatched {
                    format!(
                        "Dispatched self-upgrade ({}) for {} -> {}.",
                        out.method,
                        out.node_id,
                        out.target_version.as_deref().unwrap_or("latest")
                    )
                } else {
                    format!(
                        "Upgrade skipped for {}: {}",
                        out.node_id, out.reason
                    )
                }
            })
            .map_err(|e| format!("Upgrade node failed ({e:?}).")),
        "ack_human_notice" => {
            if payload.target_id != "all" {
                let _ = state.engine().wake_sleeping_node(&payload.target_id, now);
                let _ = state.engine().recover_blocked_node(&payload.target_id, now);
            }
            let dispatched = state
                .sweep_goal_boards(now)
                .map(|s| s.dispatches.len())
                .unwrap_or(0);
            Ok(format!(
                "Operator acknowledgement recorded for {}; woke target and swept active boards ({} dispatch(es)).",
                payload.target_id, dispatched
            ))
        }
        "cancel_and_requeue_node" => state
            .cancel_node_turns(
                &payload.target_id,
                Some("operator_stall_recovery"),
                false,
                now,
            )
            .map(|(cancelled, dispatched)| {
                let extra = state
                    .sweep_goal_boards(now)
                    .map(|s| s.dispatches.len())
                    .unwrap_or(0);
                format!(
                    "Cancelled {} stuck turn(s) on {} and re-dispatched {} turn(s).",
                    cancelled.len(),
                    payload.target_id,
                    dispatched + extra
                )
            })
            .map_err(|e| format!("Cancel & retry failed ({e:?}).")),
        other => Err(format!("Unsupported action: {other}")),
    };

    match exec_result {
        Ok(msg) => {
            if wants_json(&headers) {
                return (
                    StatusCode::OK,
                    Json(json!({
                        "ok": true,
                        "action": payload.action,
                        "target_id": payload.target_id,
                        "message": msg,
                    })),
                )
                    .into_response();
            }
            html_response(
                StatusCode::OK,
                action_links::render_result_html(true, &payload.label, &msg),
            )
        }
        Err(err_msg) => {
            if wants_json(&headers) {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "ok": false,
                        "action": payload.action,
                        "target_id": payload.target_id,
                        "error": err_msg,
                    })),
                )
                    .into_response();
            }
            html_response(
                StatusCode::CONFLICT,
                action_links::render_result_html(false, &payload.label, &err_msg),
            )
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct MediaUploadQuery {
    filename: Option<String>,
    kind: Option<String>,
    source_channel: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MediaUploadJsonBody {
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    mime_type: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    source_channel: Option<String>,
    content_base64: String,
}

#[derive(Debug, Default, Deserialize)]
struct MediaListQuery {
    kind: Option<String>,
    limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
struct MediaDownloadQuery {
    token: Option<String>,
}

async fn upload_media_file(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Query(query): Query<MediaUploadQuery>,
    body: Bytes,
) -> Result<Json<media::MediaRecord>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(
            &headers,
            &[TokenRole::Admin, TokenRole::Client, TokenRole::Node],
        )
        .map_err(|code| DaemonError::new(code, "upload_media_auth"))?;

    let content_type = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    let rec = if content_type.starts_with("application/json") {
        let req: MediaUploadJsonBody = parse_json_body(&body, "upload_media_json")?;
        let raw_b64 = req
            .content_base64
            .split_once("base64,")
            .map_or(req.content_base64.as_str(), |(_, rest)| rest);
        let bytes = media::decode_base64(raw_b64)
            .map_err(|code| DaemonError::with_detail(code, "upload_media_b64", "invalid base64"))?;
        media::save_media_bytes(
            &state,
            &bytes,
            req.filename.as_deref().or(query.filename.as_deref()),
            req.mime_type.as_deref(),
            req.kind.as_deref().or(query.kind.as_deref()),
            &principal.id,
            req.source_channel
                .as_deref()
                .or(query.source_channel.as_deref()),
        )
        .map_err(|code| DaemonError::new(code, "upload_media_save"))?
    } else {
        let header_name = headers
            .get("x-file-name")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let header_kind = headers
            .get("x-media-kind")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let header_source = headers
            .get("x-source-channel")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let mime_hint = if content_type.is_empty() {
            None
        } else {
            Some(content_type.as_str())
        };
        media::save_media_bytes(
            &state,
            &body,
            query.filename.as_deref().or(header_name),
            mime_hint,
            query.kind.as_deref().or(header_kind),
            &principal.id,
            query.source_channel.as_deref().or(header_source),
        )
        .map_err(|code| DaemonError::new(code, "upload_media_save"))?
    };

    Ok(Json(rec))
}

async fn list_media_files(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Query(query): Query<MediaListQuery>,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(
            &headers,
            &[TokenRole::Admin, TokenRole::Client, TokenRole::Node],
        )
        .map_err(|code| DaemonError::new(code, "list_media_auth"))?;

    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let files = media::list_media_records(&state, query.kind.as_deref(), limit)
        .map_err(|code| DaemonError::new(code, "list_media"))?;
    Ok(Json(json!({ "files": files })))
}

async fn get_media_file_meta(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(file_id): Path<String>,
) -> Result<Json<media::MediaRecord>, DaemonError> {
    state
        .tokens()
        .authorize(
            &headers,
            &[TokenRole::Admin, TokenRole::Client, TokenRole::Node],
        )
        .map_err(|code| DaemonError::new(code, "get_media_meta_auth"))?;

    let rec = media::get_media_record(&state, &file_id)
        .map_err(|code| DaemonError::new(code, "get_media_meta"))?;
    Ok(Json(rec))
}

async fn download_media_file(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(file_id): Path<String>,
    Query(query): Query<MediaDownloadQuery>,
) -> Result<Response, DaemonError> {
    let roles = [TokenRole::Admin, TokenRole::Client, TokenRole::Node];
    let auth_res = if let Some(tok) = query.token.as_deref().filter(|t| !t.trim().is_empty()) {
        state.tokens().authorize_raw_token(tok, &roles)
    } else {
        state.tokens().authorize(&headers, &roles)
    };
    auth_res.map_err(|code| DaemonError::new(code, "download_media_auth"))?;

    let (rec, bytes) = media::read_media_bytes(&state, &file_id)
        .map_err(|code| DaemonError::new(code, "download_media_read"))?;
    let mut resp = Response::new(axum::body::Body::from(bytes));
    *resp.status_mut() = StatusCode::OK;
    if let Ok(ct) = HeaderValue::from_str(&rec.mime_type) {
        resp.headers_mut()
            .insert(axum::http::header::CONTENT_TYPE, ct);
    }
    let safe_disp = rec.filename.replace(['"', '\\', '\r', '\n'], "_");
    if let Ok(cd) = HeaderValue::from_str(&format!("inline; filename=\"{safe_disp}\"")) {
        resp.headers_mut()
            .insert(axum::http::header::CONTENT_DISPOSITION, cd);
    }
    resp.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    Ok(resp)
}

async fn delete_media_file_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(file_id): Path<String>,
) -> Result<Json<AckPayload>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "delete_media_auth"))?;
    media::delete_media_file(&state, &file_id)
        .map_err(|code| DaemonError::new(code, "delete_media"))?;
    Ok(Json(AckPayload {
        turn_id: None,
        node_id: None,
        space_id: None,
        status_code: 0,
    }))
}

#[derive(Debug, Default, Deserialize)]
struct UploadReleaseQuery {
    version: String,
    target: String,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    source_commit: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    auto_dispatch: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct AnnounceSourceReleaseBody {
    version: String,
    #[serde(default)]
    source_commit: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    auto_dispatch: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct UpgradeTriggerBody {
    #[serde(default)]
    force: bool,
}

async fn get_adapter_release_manifest(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<releases::AdapterManifestView>, DaemonError> {
    state
        .tokens()
        .authorize(
            &headers,
            &[TokenRole::Admin, TokenRole::Client, TokenRole::Node],
        )
        .map_err(|code| DaemonError::new(code, "release_manifest_auth"))?;
    Ok(Json(releases::build_manifest_view(&state)))
}

async fn upload_adapter_release_binary(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Query(query): Query<UploadReleaseQuery>,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "release_upload_auth"))?;
    let now_ts = state.now_ts();
    let record = releases::save_binary_release(
        &state,
        &query.target,
        &query.version,
        query.filename.as_deref(),
        &body,
        query.source_commit,
        query.notes,
        &principal.id,
        now_ts,
    )
    .map_err(|code| DaemonError::new(code, "release_upload_save"))?;
    let dispatches = if query.auto_dispatch.unwrap_or(true) {
        releases::dispatch_fleet_upgrade(&state, false, now_ts)
    } else {
        Vec::new()
    };
    Ok(Json(json!({
        "ok": true,
        "release": record,
        "dispatches": dispatches,
    })))
}

async fn post_announce_source_release(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "release_announce_auth"))?;
    let parsed: AnnounceSourceReleaseBody = parse_json_body(&body, "release_announce_body")?;
    let now_ts = state.now_ts();
    let rec = releases::announce_source_release(
        &state,
        &parsed.version,
        parsed.source_commit,
        parsed.notes,
        &principal.id,
        now_ts,
    )
    .map_err(|code| DaemonError::new(code, "release_announce_save"))?;
    let dispatches = if parsed.auto_dispatch.unwrap_or(true) {
        releases::dispatch_fleet_upgrade(&state, false, now_ts)
    } else {
        Vec::new()
    };
    Ok(Json(json!({
        "ok": true,
        "source_release": rec,
        "dispatches": dispatches,
    })))
}

async fn download_adapter_release_binary(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path((target, version)): Path<(String, String)>,
) -> Result<Response, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Node, TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "release_download_auth"))?;
    let (record, bytes) = releases::read_release_binary(&state, &target, &version)
        .map_err(|code| DaemonError::new(code, "release_download_read"))?;
    let mut resp = Response::new(axum::body::Body::from(bytes));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(sha) = HeaderValue::from_str(&record.sha256) {
        resp.headers_mut().insert(
            axum::http::header::HeaderName::from_static("x-khora-sha256"),
            sha,
        );
    }
    if let Ok(cd) = HeaderValue::from_str(&format!(
        "attachment; filename=\"{}\"",
        record.filename.replace('"', "_")
    )) {
        resp.headers_mut()
            .insert(axum::http::header::CONTENT_DISPOSITION, cd);
    }
    Ok(resp)
}

async fn get_node_policy_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<AdapterPolicy>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(
            &headers,
            &[TokenRole::Admin, TokenRole::Client, TokenRole::Node],
        )
        .map_err(|code| DaemonError::new(code, "node_policy_get_auth"))?;
    if principal.role == TokenRole::Node && principal.id != node_id {
        return Err(DaemonError::new(
            ErrCode::PermissionDenied,
            "node_policy_get_scope",
        ));
    }
    Ok(Json(releases::get_node_policy(&state, &node_id)))
}

async fn put_node_policy_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "node_policy_put_auth"))?;
    let incoming: AdapterPolicy = parse_json_body(&body, "node_policy_put_body")?;
    let now_ts = state.now_ts();
    let saved = releases::put_node_policy(&state, &node_id, incoming, now_ts)
        .map_err(|code| DaemonError::new(code, "node_policy_put_save"))?;
    let pushed = releases::push_node_policy(&state, &node_id, saved.clone(), now_ts);
    Ok(Json(json!({
        "ok": true,
        "node_id": node_id,
        "policy": saved,
        "pushed_live": pushed,
    })))
}

async fn post_node_upgrade(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<releases::UpgradeDispatchOutcome>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "node_upgrade_auth"))?;
    let parsed: UpgradeTriggerBody = if body.is_empty() {
        UpgradeTriggerBody { force: true }
    } else {
        serde_json::from_slice(&body).unwrap_or(UpgradeTriggerBody { force: true })
    };
    let out = releases::dispatch_node_upgrade(&state, &node_id, parsed.force, state.now_ts())
        .map_err(|code| DaemonError::new(code, "node_upgrade_dispatch"))?;
    Ok(Json(out))
}

async fn post_fleet_upgrade(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "fleet_upgrade_auth"))?;
    let parsed: UpgradeTriggerBody = if body.is_empty() {
        UpgradeTriggerBody { force: true }
    } else {
        serde_json::from_slice(&body).unwrap_or(UpgradeTriggerBody { force: true })
    };
    let outcomes = releases::dispatch_fleet_upgrade(&state, parsed.force, state.now_ts());
    Ok(Json(json!({
        "ok": true,
        "dispatches": outcomes,
    })))
}

async fn post_node_upgrade_status(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<releases::NodeUpgradeRecord>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Node, TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "node_upgrade_status_auth"))?;
    if principal.role == TokenRole::Node && principal.id != node_id {
        return Err(DaemonError::new(
            ErrCode::PermissionDenied,
            "node_upgrade_status_scope",
        ));
    }
    let report: releases::NodeUpgradeStatusReport =
        parse_json_body(&body, "node_upgrade_status_body")?;
    let rec = releases::record_node_upgrade_status(&state, &node_id, report, state.now_ts())
        .map_err(|code| DaemonError::new(code, "node_upgrade_status_save"))?;
    Ok(Json(rec))
}

async fn post_node_sync_now(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "node_sync_now_auth"))?;
    let cmd_id = releases::push_node_sync_now(&state, &node_id, state.now_ts())
        .map_err(|code| DaemonError::new(code, "node_sync_now_push"))?;
    Ok(Json(json!({
        "ok": true,
        "node_id": node_id,
        "command_id": cmd_id,
    })))
}

async fn get_world_decision(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<decision::DecisionConfigView>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "world_decision_get_auth"))?;
    let cfg = decision::get_decision_config(&state);
    Ok(Json(decision::DecisionConfigView::from(&cfg)))
}

async fn put_world_decision(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "world_decision_put_auth"))?;
    let patch: decision::DecisionConfigPatch = parse_json_body(&body, "world_decision_put_body")?;
    let saved = decision::put_decision_config(&state, patch, state.now_ts())
        .map_err(|code| DaemonError::new(code, "world_decision_put_save"))?;
    Ok(Json(json!({
        "ok": true,
        "config": decision::DecisionConfigView::from(&saved),
    })))
}

async fn post_world_decision_test(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<decision::DecisionTestOutcome>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "world_decision_test_auth"))?;
    let override_patch: Option<decision::DecisionConfigPatch> = if body.is_empty() {
        None
    } else {
        serde_json::from_slice(&body).ok()
    };
    let outcome = decision::test_decision_engine(&state, override_patch).await;
    Ok(Json(outcome))
}

async fn get_world_decision_audit(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize_write(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "world_decision_audit_auth"))?;
    let entries = decision::list_decision_audit(&state);
    Ok(Json(json!({
        "entries": entries,
    })))
}

async fn get_auth_me(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let p = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client, TokenRole::Node])
        .map_err(ApiError)?;
    let guest_policy = if p.is_guest {
        state.engine().get_guest_policy(&p.id)
    } else {
        None
    };
    Ok(Json(json!({
        "id": p.id,
        "role": p.role as u8,
        "read_only_observer": p.read_only_observer,
        "is_guest": p.is_guest,
        "pass_id": p.pass_id,
        "expires_at": p.expires_at,
        "guest_policy": guest_policy,
    })))
}

async fn list_access_passes_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "access_passes_list_auth"))?;
    let passes = access::list_access_passes(&state);
    Ok(Json(json!({ "passes": passes })))
}

async fn create_access_pass_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "access_passes_create_auth"))?;
    let req: access::CreateAccessPassBody = parse_json_body(&body, "access_passes_create_body")?;
    let (view, raw_token, raw_invite) = access::create_access_pass(&state, req)
        .map_err(|code| DaemonError::new(code, "access_passes_create"))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "pass": view,
            "token": raw_token,
            "invite_code": raw_invite,
        })),
    ))
}

async fn revoke_access_pass_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(pass_id): Path<String>,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "access_passes_revoke_auth"))?;
    let view = access::revoke_access_pass(&state, &pass_id)
        .map_err(|code| DaemonError::new(code, "access_passes_revoke"))?;
    Ok(Json(json!({ "ok": true, "pass": view })))
}

async fn delete_access_pass_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(pass_id): Path<String>,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "access_passes_delete_auth"))?;
    let view = access::delete_access_pass(&state, &pass_id)
        .map_err(|code| DaemonError::new(code, "access_passes_delete"))?;
    Ok(Json(json!({ "ok": true, "deleted": true, "pass": view })))
}

async fn purge_access_passes_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "access_passes_purge_auth"))?;
    let now_ts = state.now_ts();
    let report = access::purge_inactive_access_passes(&state, None, now_ts)
        .map_err(|code| DaemonError::new(code, "access_passes_purge"))?;
    Ok(Json(json!({ "ok": true, "report": report })))
}

#[derive(Debug, Default, Deserialize)]
struct DeleteGoalQuery {
    #[serde(default)]
    force: bool,
}

async fn delete_goal_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(goal_id): Path<String>,
    Query(query): Query<DeleteGoalQuery>,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "goal_delete_auth"))?;
    let deleted = state
        .engine()
        .delete_goal(&goal_id, query.force)
        .map_err(|code| DaemonError::new(code, "goal_delete"))?;
    Ok(Json(json!({ "ok": true, "goal_id": goal_id, "deleted": deleted })))
}

async fn get_goal_budget_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(goal_id): Path<String>,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "goal_budget_get_auth"))?;
    let budget = state.engine().get_goal_budget(&goal_id);
    Ok(Json(json!({ "ok": true, "budget": budget })))
}

async fn get_goal_followups_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(goal_id): Path<String>,
) -> Result<Json<Value>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "goal_followups_get_auth"))?;
    let mut items = state.engine().list_goal_followups(&goal_id);
    if principal.read_only_observer {
        for item in &mut items {
            item.summary = access::redact_text_for_observer(&item.summary);
        }
    }
    Ok(Json(json!({ "ok": true, "goal_id": goal_id, "followups": items })))
}

#[derive(Debug, Default, Deserialize)]
struct PutGoalBudgetBody {
    #[serde(default)]
    soft_usd: f64,
    #[serde(default)]
    hard_usd: f64,
}

async fn put_goal_budget_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(goal_id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "goal_budget_put_auth"))?;
    let req: PutGoalBudgetBody = parse_json_body(&body, "goal_budget_put_body")?;
    let saved = state
        .engine()
        .set_goal_budget(&goal_id, req.soft_usd, req.hard_usd, state.now_ts())
        .map_err(|code| DaemonError::new(code, "goal_budget_put"))?;
    Ok(Json(json!({ "ok": true, "budget": saved })))
}

#[derive(Debug, Default, Deserialize)]
struct RetrySubtaskBody {
    #[serde(default)]
    extra_retries: Option<u32>,
    #[serde(default)]
    note: Option<String>,
}

async fn retry_subtask_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(subtask_id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "subtask_retry_auth"))?;
    let req: RetrySubtaskBody = if body.is_empty() {
        RetrySubtaskBody::default()
    } else {
        parse_json_body(&body, "subtask_retry_body")?
    };
    let (subtask, dispatches) = state
        .engine()
        .retry_failed_subtask(
            &subtask_id,
            req.extra_retries.unwrap_or(1),
            req.note,
            state.now_ts(),
        )
        .map_err(|code| DaemonError::new(code, "subtask_retry"))?;
    let dispatched = dispatches.len();
    for inst in dispatches {
        let _ = state.send_dispatch(&inst);
    }
    Ok(Json(json!({
        "ok": true,
        "subtask": subtask,
        "dispatched": dispatched,
    })))
}

#[derive(Debug, Default, Deserialize)]
struct AcceptSubtaskBody {
    #[serde(default)]
    note: Option<String>,
}

async fn accept_subtask_override_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(subtask_id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "subtask_accept_auth"))?;
    let req: AcceptSubtaskBody = if body.is_empty() {
        AcceptSubtaskBody::default()
    } else {
        parse_json_body(&body, "subtask_accept_body")?
    };
    let (subtask, dispatches) = state
        .engine()
        .accept_subtask_override(&subtask_id, req.note, state.now_ts())
        .map_err(|code| DaemonError::new(code, "subtask_accept"))?;
    let dispatched = dispatches.len();
    for inst in dispatches {
        let _ = state.send_dispatch(&inst);
    }
    Ok(Json(json!({
        "ok": true,
        "subtask": subtask,
        "dispatched": dispatched,
    })))
}

#[derive(Debug, Default, Deserialize)]
struct ContinueSubtaskBody {
    #[serde(default)]
    extra_rounds: Option<u8>,
    #[serde(default)]
    directive: Option<String>,
}

async fn continue_subtask_decision_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(subtask_id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "subtask_continue_auth"))?;
    let req: ContinueSubtaskBody = if body.is_empty() {
        ContinueSubtaskBody::default()
    } else {
        parse_json_body(&body, "subtask_continue_body")?
    };
    let (subtask, dispatches) = state
        .engine()
        .continue_subtask_decision(
            &subtask_id,
            req.extra_rounds.unwrap_or(2),
            req.directive,
            state.now_ts(),
        )
        .map_err(|code| DaemonError::new(code, "subtask_continue"))?;
    let dispatched = dispatches.len();
    for inst in dispatches {
        let _ = state.send_dispatch(&inst);
    }
    Ok(Json(json!({
        "ok": true,
        "subtask": subtask,
        "dispatched": dispatched,
    })))
}

#[derive(Debug, Default, Deserialize)]
struct DropSubtaskBody {
    #[serde(default)]
    reason: Option<String>,
}

async fn drop_subtask_decision_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(subtask_id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "subtask_drop_auth"))?;
    let req: DropSubtaskBody = if body.is_empty() {
        DropSubtaskBody::default()
    } else {
        parse_json_body(&body, "subtask_drop_body")?
    };
    let (subtask, dispatches) = state
        .engine()
        .drop_subtask_decision(&subtask_id, req.reason, state.now_ts())
        .map_err(|code| DaemonError::new(code, "subtask_drop"))?;
    let dispatched = dispatches.len();
    for inst in dispatches {
        let _ = state.send_dispatch(&inst);
    }
    Ok(Json(json!({
        "ok": true,
        "subtask": subtask,
        "dispatched": dispatched,
    })))
}

async fn get_world_storage_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "world_storage_auth"))?;
    let stats = state
        .engine()
        .storage_stats()
        .map_err(|code| DaemonError::new(code, "world_storage_stats"))?;
    let policy = state.engine().get_retention_policy();
    let last_report = state
        .engine()
        .get_ext_doc(khora_core::WORLD_RETENTION_EXT_NS, "last_report")
        .ok()
        .map(|d| d.data);
    Ok(Json(json!({
        "ok": true,
        "stats": stats,
        "policy": policy,
        "last_report": last_report,
    })))
}

async fn get_world_retention_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "world_retention_get_auth"))?;
    Ok(Json(json!({
        "ok": true,
        "policy": state.engine().get_retention_policy(),
    })))
}

async fn put_world_retention_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "world_retention_put_auth"))?;
    let policy: khora_core::StorageRetentionPolicy =
        parse_json_body(&body, "world_retention_put_body")?;
    let saved = state
        .engine()
        .set_retention_policy(policy, state.now_ts())
        .map_err(|code| DaemonError::new(code, "world_retention_put"))?;
    Ok(Json(json!({ "ok": true, "policy": saved })))
}

#[derive(Debug, Default, Deserialize)]
struct PruneStorageBody {
    #[serde(default)]
    vacuum: bool,
    #[serde(default)]
    purge_inactive_passes: bool,
}

async fn post_world_storage_prune_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "world_storage_prune_auth"))?;
    let req: PruneStorageBody = if body.is_empty() {
        PruneStorageBody::default()
    } else {
        parse_json_body(&body, "world_storage_prune_body")?
    };
    let now_ts = state.now_ts();
    let pass_report = if req.purge_inactive_passes {
        Some(
            access::purge_inactive_access_passes(&state, None, now_ts)
                .map_err(|code| DaemonError::new(code, "world_storage_prune_passes"))?,
        )
    } else {
        None
    };
    let mut report = state
        .engine()
        .prune_storage(now_ts, req.vacuum)
        .map_err(|code| DaemonError::new(code, "world_storage_prune"))?;
    if let Some(pp) = pass_report {
        report.pruned_passes = pp.deleted_passes;
        report.pruned_renewals = pp.deleted_renewals;
        report.purged_guest_nodes = pp.purged_guest_nodes;
    }
    let stats = state
        .engine()
        .storage_stats()
        .map_err(|code| DaemonError::new(code, "world_storage_stats_after"))?;
    Ok(Json(json!({
        "ok": true,
        "report": report,
        "stats": stats,
    })))
}

/// Public one-time guest invite claim endpoint (`POST /v1/access/claim`).
async fn claim_guest_invite_handler(
    State(state): State<Arc<HubState>>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), DaemonError> {
    let req: access::ClaimGuestInviteBody = parse_json_body(&body, "access_claim_body")?;
    let (view, raw_token) = access::claim_guest_invite(&state, req)
        .map_err(|code| DaemonError::new(code, "access_claim"))?;
    state.emit_webhook_event(
        "guest_pass_claimed",
        format!("Guest pass claimed: {} ({})", view.label, view.principal_id),
        format!(
            "pass_id={} | node_id={} | space={} | rate_limit={}/hr",
            view.pass_id, view.principal_id, view.allowed_space_id, view.max_turns_per_hour
        ),
        json!({
            "pass_id": view.pass_id,
            "node_id": view.principal_id,
            "label": view.label,
            "allowed_space_id": view.allowed_space_id,
            "expires_at": view.expires_at,
        }),
    );
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "pass": view,
            "token": raw_token,
            "ws_node_path": "/v1/ws/node",
            "mcp_path": "/v1/mcp",
        })),
    ))
}

/// Guest pass self-renewal request (`POST /v1/access/renew`).
/// Accepts either `Authorization: Bearer khg_*` or `body.token`, even if recently expired.
async fn submit_renewal_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), DaemonError> {
    let req: access::SubmitRenewalBody = parse_json_body(&body, "access_renew_body")?;
    let principal = if let Some(raw_tok) = req
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        state
            .tokens()
            .resolve_allow_expired(raw_tok)
            .map_err(|code| DaemonError::new(code, "access_renew_auth"))?
    } else {
        state
            .tokens()
            .authorize_allow_expired(&headers)
            .map_err(|code| DaemonError::new(code, "access_renew_auth"))?
    };
    let record = access::submit_renewal_request(&state, &principal, req)
        .map_err(|code| DaemonError::new(code, "access_renew"))?;
    state.emit_webhook_event(
        "guest_renewal_requested",
        format!(
            "Guest renewal request: {} (+{}h)",
            record.label, record.requested_extend_hours
        ),
        format!(
            "renewal_id={} | pass_id={} | node={} | reason={}",
            record.renewal_id, record.pass_id, record.principal_id, record.reason
        ),
        json!({
            "renewal_id": record.renewal_id,
            "pass_id": record.pass_id,
            "node_id": record.principal_id,
            "requested_extend_hours": record.requested_extend_hours,
            "reason": record.reason,
            "contact": record.contact,
        }),
    );
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "renewal": record,
        })),
    ))
}

async fn list_renewals_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "access_renewals_list_auth"))?;
    let renewals = access::load_renewals(&state);
    Ok(Json(json!({ "renewals": renewals })))
}

async fn resolve_renewal_handler(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(renewal_id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    let admin = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "access_renewals_resolve_auth"))?;
    let req: access::ResolveRenewalBody = parse_json_body(&body, "access_renewals_resolve_body")?;
    let (resolved, updated_pass) =
        access::resolve_renewal_request(&state, &renewal_id, &admin.id, req)
            .map_err(|code| DaemonError::new(code, "access_renewals_resolve"))?;
    Ok(Json(json!({
        "ok": true,
        "renewal": resolved,
        "pass": updated_pass,
    })))
}

// =========================================================================
// P0-1 / P0-2 / P0-3 HTTP Handlers: Execution Diagnostics, Stuck-Turn
// Recovery, Reconciliation, Cross-Node Side-Effect Ledger & Security Audit
// =========================================================================

async fn get_world_execution(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "world_execution_auth"))?;
    let nodes = state
        .engine()
        .describe_world_execution(state.now_ts())
        .map_err(|code| DaemonError::new(code, "world_execution_query"))?;
    Ok(Json(json!({
        "nodes": nodes,
        "policy": state.engine().stall_policy(),
    })))
}

async fn get_node_execution(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<khora_core::NodeExecutionView>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(
            &headers,
            &[TokenRole::Admin, TokenRole::Client, TokenRole::Node],
        )
        .map_err(|code| DaemonError::new(code, "node_execution_auth"))?;
    if principal.role == TokenRole::Node && principal.id != node_id {
        return Err(DaemonError::new(
            ErrCode::PermissionDenied,
            "node_execution_self_only",
        ));
    }
    let view = state
        .engine()
        .describe_node_execution(&node_id, state.now_ts())
        .map_err(|code| DaemonError::new(code, "node_execution_query"))?;
    Ok(Json(view))
}

async fn post_node_telemetry(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<khora_core::NodeExecutionView>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Node, TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "node_telemetry_auth"))?;
    if principal.role == TokenRole::Node && principal.id != node_id {
        return Err(DaemonError::new(
            ErrCode::PermissionDenied,
            "node_telemetry_self_only",
        ));
    }
    let tel: khora_core::ExecutionTelemetry = parse_json_body(&body, "node_telemetry_body")?;
    let view = state
        .engine()
        .ingest_execution_telemetry(&node_id, &tel, state.now_ts())
        .map_err(|code| DaemonError::new(code, "node_telemetry_ingest"))?;
    Ok(Json(view))
}

#[derive(Debug, Default, Deserialize)]
struct RecoverTurnBody {
    #[serde(default)]
    expected_progress_seq: Option<u64>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default = "default_cancel_reset_subtask")]
    reset_subtask: bool,
}

async fn post_recover_stalled_turn(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path((node_id, turn_id)): Path<(String, String)>,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "recover_turn_auth"))?;
    let req: RecoverTurnBody = if body.is_empty() {
        RecoverTurnBody {
            expected_progress_seq: None,
            note: None,
            reset_subtask: true,
        }
    } else {
        parse_json_body(&body, "recover_turn_body")?
    };
    let (result, dispatched_count) = state
        .recover_stalled_turn(
            &principal.id,
            &node_id,
            &turn_id,
            req.expected_progress_seq,
            req.note.as_deref(),
            req.reset_subtask,
            state.now_ts(),
        )
        .map_err(|code| DaemonError::new(code, "recover_turn_exec"))?;
    Ok(Json(json!({
        "result": result,
        "dispatched_count": dispatched_count,
    })))
}

async fn post_confirm_stalled_turn_recovery(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path((node_id, turn_id)): Path<(String, String)>,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Node, TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "confirm_recovery_auth"))?;
    if principal.role == TokenRole::Node && principal.id != node_id {
        return Err(DaemonError::new(
            ErrCode::PermissionDenied,
            "confirm_recovery_self_only",
        ));
    }
    let mut conf: khora_core::TurnRecoveryConfirmation =
        parse_json_body(&body, "confirm_recovery_body")?;
    if conf.target_turn_id.trim().is_empty() {
        conf.target_turn_id = turn_id.clone();
    } else if conf.target_turn_id.trim() != turn_id {
        return Err(DaemonError::new(
            ErrCode::InvalidPayload,
            "confirm_recovery_turn_mismatch",
        ));
    }
    let (result, dispatched_count) = state
        .confirm_stalled_turn_recovery(&principal.id, &node_id, &conf, state.now_ts())
        .map_err(|code| DaemonError::new(code, "confirm_recovery_exec"))?;
    Ok(Json(json!({
        "result": result,
        "dispatched_count": dispatched_count,
    })))
}

async fn get_reliability_recovery_audit(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin, TokenRole::Client])
        .map_err(|code| DaemonError::new(code, "recovery_audit_auth"))?;
    let entries = state.engine().list_recovery_audit();
    Ok(Json(json!({ "entries": entries })))
}

async fn post_node_reconcile(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<khora_core::NodeReconcileReport>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Node, TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "node_reconcile_auth"))?;
    if principal.role == TokenRole::Node && principal.id != node_id {
        return Err(DaemonError::new(
            ErrCode::PermissionDenied,
            "node_reconcile_self_only",
        ));
    }
    let req: khora_core::NodeReconcileRequest = if body.is_empty() {
        khora_core::NodeReconcileRequest::default()
    } else {
        parse_json_body(&body, "node_reconcile_body")?
    };
    let (report, dispatches) = state
        .engine()
        .reconcile_node_state(&node_id, req, state.now_ts())
        .map_err(|code| DaemonError::new(code, "node_reconcile_exec"))?;
    state.forward_handoffs(&dispatches);
    Ok(Json(report))
}

#[derive(Debug, Deserialize)]
struct EffectExecuteBody {
    idempotency_key: String,
    operation: String,
    #[serde(default)]
    node_id: Option<String>,
    #[serde(default)]
    turn_id: Option<String>,
    #[serde(default)]
    space_id: Option<String>,
    #[serde(default)]
    payload: Value,
    #[serde(default)]
    safety: khora_core::RetrySafety,
    /// Optional outcome simulation mode for isolated testing: `"commit"` (default) | `"unknown_freeze"`.
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    external_ref: Option<String>,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    freeze_reason: Option<String>,
}

async fn post_effect_execute(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Node, TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "effect_execute_auth"))?;
    let req: EffectExecuteBody = parse_json_body(&body, "effect_execute_body")?;
    let node_id = if principal.role == TokenRole::Admin {
        req.node_id.unwrap_or_else(|| principal.id.clone())
    } else {
        principal.id.clone()
    };
    let now_ts = state.now_ts();
    let reserve_req = khora_core::SideEffectReserveRequest {
        idempotency_key: req.idempotency_key.clone(),
        operation: req.operation,
        node_id,
        turn_id: req.turn_id,
        space_id: req.space_id,
        payload: req.payload,
        safety: req.safety,
    };
    let outcome = state
        .engine()
        .reserve_side_effect(&reserve_req, now_ts)
        .map_err(|code| DaemonError::new(code, "effect_reserve"))?;

    let disposition_code = outcome.disposition_code();
    match outcome {
        khora_core::SideEffectReserveOutcome::ProceedExecute { .. } => {
            if req.mode.as_deref() == Some("unknown_freeze") {
                let reason = req
                    .freeze_reason
                    .as_deref()
                    .unwrap_or("downstream_outcome_unknown");
                let frozen = state
                    .engine()
                    .mark_side_effect_unknown(&req.idempotency_key, reason, now_ts)
                    .map_err(|code| DaemonError::new(code, "effect_unknown_freeze"))?;
                Ok(Json(json!({
                    "executed": false,
                    "disposition_code": khora_core::SideEffectDispositionCode::FrozenPendingHumanVerification,
                    "record": frozen,
                })))
            } else {
                let committed = state
                    .engine()
                    .commit_side_effect(
                        &req.idempotency_key,
                        req.external_ref,
                        req.result.unwrap_or_else(|| json!({ "ok": true })),
                        now_ts,
                    )
                    .map_err(|code| DaemonError::new(code, "effect_commit"))?;
                Ok(Json(json!({
                    "executed": true,
                    "disposition_code": disposition_code,
                    "record": committed,
                })))
            }
        }
        khora_core::SideEffectReserveOutcome::ReplayedCommitted { record } => Ok(Json(json!({
            "executed": false,
            "disposition_code": disposition_code,
            "record": record,
        }))),
        khora_core::SideEffectReserveOutcome::FrozenPendingHumanVerification { record } => {
            Ok(Json(json!({
                "executed": false,
                "disposition_code": disposition_code,
                "record": record,
            })))
        }
        khora_core::SideEffectReserveOutcome::InFlightConflict { record } => Ok(Json(json!({
            "executed": false,
            "disposition_code": disposition_code,
            "record": record,
        }))),
    }
}

async fn get_effect_record(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(idempotency_key): Path<String>,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(
            &headers,
            &[TokenRole::Admin, TokenRole::Client, TokenRole::Node],
        )
        .map_err(|code| DaemonError::new(code, "effect_get_auth"))?;
    let record = state
        .engine()
        .get_side_effect(&idempotency_key)
        .ok_or_else(|| DaemonError::new(ErrCode::ExtDocNotFound, "effect_not_found"))?;
    Ok(Json(json!({ "record": record })))
}

#[derive(Debug, Deserialize)]
struct EffectResolveBody {
    resolution: khora_core::SideEffectHumanResolution,
    #[serde(default)]
    external_ref: Option<String>,
    #[serde(default)]
    result: Option<Value>,
}

async fn post_effect_resolve(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(idempotency_key): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "effect_resolve_auth"))?;
    let req: EffectResolveBody = parse_json_body(&body, "effect_resolve_body")?;
    let record = state
        .engine()
        .resolve_frozen_side_effect(
            &idempotency_key,
            &principal.id,
            req.resolution,
            req.external_ref,
            req.result,
            state.now_ts(),
        )
        .map_err(|code| DaemonError::new(code, "effect_resolve_exec"))?;
    Ok(Json(json!({ "ok": true, "record": record })))
}

#[derive(Debug, Deserialize)]
struct DispatchKeysQuery {
    #[serde(default)]
    status: Option<String>,
}

async fn list_reliability_dispatch_keys(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Query(query): Query<DispatchKeysQuery>,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "dispatch_keys_list_auth"))?;
    let filter = match query
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some("0" | "reserved") => Some(khora_core::DispatchDeliveryStatus::Reserved),
        Some("1" | "dispatched") => Some(khora_core::DispatchDeliveryStatus::Dispatched),
        Some("2" | "delivery_failed") => Some(khora_core::DispatchDeliveryStatus::DeliveryFailed),
        Some("3" | "completed") => Some(khora_core::DispatchDeliveryStatus::Completed),
        Some("4" | "unknown_frozen") => Some(khora_core::DispatchDeliveryStatus::UnknownFrozen),
        Some(_) => {
            return Err(DaemonError::new(
                ErrCode::InvalidPayload,
                "dispatch_keys_status_filter",
            ));
        }
    };
    let items: Vec<Value> = state
        .engine()
        .list_dispatch_records(filter)
        .into_iter()
        .map(|(idempotency_key, record)| {
            json!({
                "idempotency_key": idempotency_key,
                "record": record,
            })
        })
        .collect();
    Ok(Json(json!({ "items": items, "count": items.len() })))
}

async fn get_reliability_dispatch_key(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(idempotency_key): Path<String>,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(
            &headers,
            &[TokenRole::Admin, TokenRole::Client, TokenRole::Node],
        )
        .map_err(|code| DaemonError::new(code, "dispatch_key_get_auth"))?;
    let record = state
        .engine()
        .get_dispatch_record(&idempotency_key)
        .ok_or_else(|| DaemonError::new(ErrCode::ExtDocNotFound, "dispatch_key_not_found"))?;
    Ok(Json(json!({
        "idempotency_key": idempotency_key,
        "record": record,
    })))
}

#[derive(Debug, Deserialize)]
struct DispatchKeyResolveBody {
    resolution: khora_core::SideEffectHumanResolution,
}

async fn post_dispatch_key_resolve(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(idempotency_key): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, DaemonError> {
    let principal = state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "dispatch_key_resolve_auth"))?;
    let req: DispatchKeyResolveBody = parse_json_body(&body, "dispatch_key_resolve_body")?;
    let record = state
        .engine()
        .resolve_frozen_dispatch(
            &idempotency_key,
            &principal.id,
            req.resolution,
            state.now_ts(),
        )
        .map_err(|code| DaemonError::new(code, "dispatch_key_resolve_exec"))?;
    Ok(Json(json!({ "ok": true, "record": record })))
}

async fn get_node_security_boundary(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<khora_core::SecurityBoundaryPolicy>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "security_boundary_get_auth"))?;
    Ok(Json(state.engine().get_security_boundary(&node_id)))
}

async fn put_node_security_boundary(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<khora_core::SecurityBoundaryPolicy>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "security_boundary_put_auth"))?;
    let policy: khora_core::SecurityBoundaryPolicy =
        parse_json_body(&body, "security_boundary_put_body")?;
    let saved = state
        .engine()
        .set_security_boundary(&node_id, policy, state.now_ts())
        .map_err(|code| DaemonError::new(code, "security_boundary_put_save"))?;
    Ok(Json(saved))
}

#[derive(Debug, Default, Deserialize)]
struct SecurityAuditQuery {
    #[serde(default)]
    actor_id: Option<String>,
    #[serde(default)]
    decision_code: Option<u8>,
    #[serde(default)]
    limit: Option<usize>,
}

async fn get_security_audit(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Query(query): Query<SecurityAuditQuery>,
) -> Result<Json<Value>, DaemonError> {
    state
        .tokens()
        .authorize(&headers, &[TokenRole::Admin])
        .map_err(|code| DaemonError::new(code, "security_audit_auth"))?;
    let dec_filter = match query.decision_code {
        Some(raw) => Some(
            khora_core::SecurityDecisionCode::try_from(raw)
                .map_err(|code| DaemonError::new(code, "security_audit_decision_code"))?,
        ),
        None => None,
    };
    let entries = state.engine().list_security_audit(
        query.actor_id.as_deref(),
        dec_filter,
        query.limit.unwrap_or(100),
    );
    Ok(Json(json!({ "entries": entries })))
}
