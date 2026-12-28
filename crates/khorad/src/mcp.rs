//! Standards-compliant MCP Streamable HTTP JSON-RPC 2.0 endpoint (`POST /v1/mcp`).
//!
//! Pure-numeric invariants:
//! - Bearer authentication enforces `TokenRole::Node` (bound strictly to its own `node_id`) or `TokenRole::Admin`.
//! - All 6 Khora MCP tools use strictly numeric enum codes (`u8`/`u16`) and zero display prose.
//! - Tool errors return `{ "err_code": <u16> }` inside standard MCP `CallToolResult`.

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use khora_core::{
    WORLD_TOOL_ARTIFACT_GET, WORLD_TOOL_ARTIFACT_LIST, WORLD_TOOL_ARTIFACT_PUT,
    WORLD_TOOL_CONVENE_MEETING, WORLD_TOOL_DISMISS_MEETING, WORLD_TOOL_EVOLVE_SELF,
    WORLD_TOOL_EXPRESS_ACTION, WORLD_TOOL_GOAL_ADD_SUBTASK, WORLD_TOOL_GOAL_CREATE,
    WORLD_TOOL_GOAL_STATUS, WORLD_TOOL_HANDOFF, WORLD_TOOL_INNER_THOUGHT, WORLD_TOOL_MOVE_SPACE,
    WORLD_TOOL_NOTIFY_HUMAN, WORLD_TOOL_SCHEDULE_CANCEL, WORLD_TOOL_SCHEDULE_LIST,
    WORLD_TOOL_SCHEDULE_TASK, WORLD_TOOL_SCHEDULE_UPDATE, WORLD_TOOL_SKILL_PUBLISH,
    WORLD_TOOL_SKILL_SEARCH, WORLD_TOOL_SPEAK, WORLD_TOOL_STEP_ASIDE, WORLD_TOOL_SUBTASK_CLAIM,
    WORLD_TOOL_SUBTASK_COMPLETE, WORLD_TOOL_SUBTASK_HANDOFF, WORLD_TOOL_SUBTASK_PROGRESS,
    WORLD_TOOL_SUBTASK_VERIFY, WORLD_TOOL_SUBTASK_YIELD,
    WORLD_TOOL_UPDATE_RELATION, WORLD_TOOL_WORLD_INTERACT, WORLD_TOOL_WORLD_OBSERVE,
};
use khora_proto::{
    ErrCode, ErrorBody, LifecycleState, MemScope, MemSearchReqPayload, MemTier,
    MemTierUpdateReqPayload, MemWriteReqPayload, ReasonCode, TokenRole, WorldStimulusRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ApiError;
use crate::auth::Principal;
use crate::state::HubState;

pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
pub const MCP_SERVER_NAME: &str = "khorad";
pub const MCP_SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

const DEFAULT_POLL_LIMIT: u16 = 50;
const MAX_POLL_LIMIT: u16 = 500;

const JSONRPC_PARSE_ERROR: i64 = -32700;
const JSONRPC_INVALID_REQUEST: i64 = -32600;
const JSONRPC_METHOD_NOT_FOUND: i64 = -32601;

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    jsonrpc: String,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcSuccess {
    jsonrpc: &'static str,
    id: Value,
    result: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcErrorObj {
    code: i64,
    message: String,
    data: ErrorBody,
}

#[derive(Debug, Serialize)]
struct JsonRpcFailure {
    jsonrpc: &'static str,
    id: Value,
    error: JsonRpcErrorObj,
}

#[derive(Debug, Deserialize)]
struct ToolCallParams {
    name: String,
    #[serde(default)]
    arguments: Value,
}

#[derive(Debug, Deserialize)]
struct NodeStateArgs {
    next_state: u8,
    reason_code: u16,
    #[serde(default)]
    space_id: Option<String>,
    #[serde(default)]
    turn_id: Option<String>,
    #[serde(default)]
    node_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SpacePollArgs {
    space_id: String,
    #[serde(default)]
    after_event_id: Option<String>,
    #[serde(default)]
    limit: Option<u16>,
}

#[derive(Debug, Deserialize)]
struct SpacePostArgs {
    space_id: String,
    #[serde(default)]
    turn_id: Option<String>,
    content: String,
    #[serde(default)]
    idempotency_key: Option<String>,
}

#[derive(Debug)]
struct McpToolError {
    err_code: ErrCode,
    detail: Option<String>,
}

impl McpToolError {
    fn code(err_code: ErrCode) -> Self {
        Self {
            err_code,
            detail: None,
        }
    }

    fn invalid(detail: impl Into<String>) -> Self {
        Self {
            err_code: ErrCode::InvalidPayload,
            detail: Some(detail.into()),
        }
    }
}

impl From<ErrCode> for McpToolError {
    fn from(err_code: ErrCode) -> Self {
        Self::code(err_code)
    }
}

fn parse_mem_scope_value(val: &Value) -> Result<MemScope, String> {
    if let Some(u) = val.as_u64() {
        let raw = u8::try_from(u).map_err(|_| {
            format!("invalid scope {u}; expected 0 (private), 1 (space), or 2 (global)")
        })?;
        return MemScope::try_from(raw).map_err(|_| {
            format!("invalid scope {raw}; expected 0 (private), 1 (space), or 2 (global)")
        });
    }
    if let Some(f) = val.as_f64()
        && f.is_finite()
        && f.fract() == 0.0
        && (0.0..=2.0).contains(&f)
    {
        return MemScope::try_from(f as u8).map_err(|_| {
            format!("invalid scope {f}; expected 0 (private), 1 (space), or 2 (global)")
        });
    }
    if let Some(s) = val.as_str() {
        return match s.trim().to_ascii_lowercase().as_str() {
            "0" | "private" | "self" | "personal" | "node" => Ok(MemScope::Private),
            "1" | "space" | "space_shared" | "spaceshared" | "shared" | "room" => {
                Ok(MemScope::SpaceShared)
            }
            "2" | "global" | "global_shared" | "globalshared" | "world" | "public" => {
                Ok(MemScope::GlobalShared)
            }
            other => Err(format!(
                "invalid scope '{other}'; expected 0/private, 1/space, or 2/global"
            )),
        };
    }
    Err(
        "invalid scope type; expected integer (0=private, 1=space, 2=global) or scope name"
            .to_string(),
    )
}

fn parse_optional_nonempty_str(obj: &serde_json::Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        Some(_) => Err(format!("field '{key}' must be a string")),
    }
}

fn parse_optional_positive_u32(obj: &serde_json::Map<String, Value>, key: &str) -> Result<Option<u32>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => {
            let val = if let Some(u) = n.as_u64() {
                u32::try_from(u).ok()
            } else if let Some(f) = n.as_f64() {
                if f.is_finite() && f >= 1.0 && f <= f64::from(u32::MAX) && f.fract() == 0.0 {
                    Some(f as u32)
                } else {
                    None
                }
            } else {
                None
            };
            match val {
                Some(v) if v >= 1 => Ok(Some(v)),
                _ => Err(format!("field '{key}' must be a positive integer")),
            }
        }
        Some(Value::String(s)) => {
            let parsed = s
                .trim()
                .parse::<u32>()
                .map_err(|_| format!("field '{key}' must be a positive integer"))?;
            if parsed >= 1 {
                Ok(Some(parsed))
            } else {
                Err(format!("field '{key}' must be a positive integer"))
            }
        }
        Some(_) => Err(format!("field '{key}' must be a positive integer")),
    }
}

fn parse_mem_search_req(arguments: &Value) -> Result<MemSearchReqPayload, String> {
    let obj = arguments
        .as_object()
        .ok_or_else(|| "arguments must be a JSON object".to_string())?;

    let query = match obj
        .get("query")
        .or_else(|| obj.get("q"))
        .or_else(|| obj.get("keyword"))
    {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err("field 'query' must be a string".to_string()),
    };

    let space_id = parse_optional_nonempty_str(obj, "space_id")?;
    let max_tokens = parse_optional_positive_u32(obj, "max_tokens")?;
    let include_cold = match obj.get("include_cold") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("field 'include_cold' must be a boolean".to_string()),
    };

    let mut scopes: Vec<MemScope> = Vec::new();
    match obj.get("scopes").or_else(|| obj.get("scope")) {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            for item in items {
                let sc = parse_mem_scope_value(item)?;
                if !scopes.contains(&sc) {
                    scopes.push(sc);
                }
            }
        }
        Some(Value::String(s)) if matches!(s.trim().to_ascii_lowercase().as_str(), "all" | "*") => {
            scopes.push(MemScope::Private);
            if space_id.is_some() {
                scopes.push(MemScope::SpaceShared);
            }
            scopes.push(MemScope::GlobalShared);
        }
        Some(single) => {
            scopes.push(parse_mem_scope_value(single)?);
        }
    }

    // If caller passed multiple scopes including SpaceShared (e.g. [0, 1, 2]) without space_id,
    // gracefully omit SpaceShared instead of failing with 4001; single-scope [1] still enforces 4001.
    if space_id.is_none() && scopes.len() > 1 && scopes.contains(&MemScope::SpaceShared) {
        scopes.retain(|s| *s != MemScope::SpaceShared);
    }

    Ok(MemSearchReqPayload {
        query,
        scopes,
        space_id,
        max_tokens,
        include_cold,
    })
}

fn parse_mem_write_req(arguments: &Value) -> Result<MemWriteReqPayload, String> {
    let obj = arguments
        .as_object()
        .ok_or_else(|| "arguments must be a JSON object".to_string())?;

    let scope_val = obj
        .get("mem_scope")
        .or_else(|| obj.get("scope"))
        .ok_or_else(|| "missing required field 'mem_scope' (0=private, 1=space, 2=global)".to_string())?;
    let mem_scope = parse_mem_scope_value(scope_val)?;
    let space_id = parse_optional_nonempty_str(obj, "space_id")?;

    let summary = match obj.get("summary").or_else(|| obj.get("content")) {
        Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
        _ => return Err("missing required non-empty string field 'summary'".to_string()),
    };

    let entity_ids = match obj
        .get("entity_ids")
        .or_else(|| obj.get("entities"))
        .or_else(|| obj.get("tags"))
    {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(s) if !s.trim().is_empty() => out.push(s.trim().to_string()),
                    Value::String(_) => {}
                    _ => return Err("field 'entity_ids' must be an array of strings".to_string()),
                }
            }
            out
        }
        Some(_) => return Err("field 'entity_ids' must be an array of strings".to_string()),
    };

    let importance = match obj.get("importance") {
        None | Some(Value::Null) => 0.6_f32,
        Some(Value::Number(n)) => n
            .as_f64()
            .filter(|v| v.is_finite())
            .map(|v| (v as f32).clamp(0.0, 1.0))
            .ok_or_else(|| "field 'importance' must be a number between 0.0 and 1.0".to_string())?,
        Some(_) => {
            return Err("field 'importance' must be a number between 0.0 and 1.0".to_string());
        }
    };

    Ok(MemWriteReqPayload {
        mem_scope,
        space_id,
        summary,
        entity_ids,
        source_event_ids: Vec::new(),
        importance,
    })
}

#[derive(Debug, Deserialize)]
struct MemTierArgs {
    card_id: String,
    mem_tier: u8,
    #[serde(default)]
    pinned: Option<bool>,
}

/// Axum handler for `POST /v1/mcp`.
pub async fn handle_mcp_post(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let principal = match state
        .tokens()
        .authorize(&headers, &[TokenRole::Node, TokenRole::Admin])
    {
        Ok(p) => p,
        Err(code) => {
            state.engine().record_security_audit(
                "anonymous_or_invalid",
                khora_core::AuditActorRoleCode::System,
                "endpoint:/v1/mcp",
                "token_auth",
                if code == ErrCode::AuthInvalid {
                    khora_core::SecurityDecisionCode::ExpiredReject
                } else {
                    khora_core::SecurityDecisionCode::Deny
                },
                khora_core::SecurityExecResultCode::BlockedNotExecuted,
                Some(code),
                json!({ "endpoint": "/v1/mcp" }),
                state.now_ts(),
            );
            return Err(ApiError(code));
        }
    };

    let req: JsonRpcRequest = match serde_json::from_slice(&body) {
        Ok(parsed) => parsed,
        Err(_) => {
            return Ok(rpc_error_response(
                Value::Null,
                JSONRPC_PARSE_ERROR,
                ErrCode::InvalidPayload,
            ));
        }
    };

    if req.jsonrpc != "2.0" {
        return Ok(rpc_error_response(
            req.id.unwrap_or(Value::Null),
            JSONRPC_INVALID_REQUEST,
            ErrCode::InvalidPayload,
        ));
    }

    let id = req.id;
    match req.method.as_str() {
        "initialize" => {
            let result = json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": MCP_SERVER_NAME,
                    "version": MCP_SERVER_VERSION
                }
            });
            Ok(rpc_ok_response(id.unwrap_or(Value::Null), result))
        }
        "notifications/initialized" => {
            if let Some(req_id) = id {
                Ok(rpc_ok_response(req_id, json!({})))
            } else {
                Ok(StatusCode::ACCEPTED.into_response())
            }
        }
        "ping" => Ok(rpc_ok_response(id.unwrap_or(Value::Null), json!({}))),
        "tools/list" => Ok(rpc_ok_response(
            id.unwrap_or(Value::Null),
            json!({ "tools": tool_definitions() }),
        )),
        "tools/call" => {
            let req_id = id.unwrap_or(Value::Null);
            let call: ToolCallParams = match serde_json::from_value(req.params) {
                Ok(parsed) => parsed,
                Err(err) => {
                    tracing::warn!(
                        principal_id = %principal.id,
                        error = %err,
                        "mcp_tools_call_params_parse_failed"
                    );
                    return Ok(rpc_ok_response(
                        req_id,
                        build_tool_error(
                            ErrCode::InvalidPayload,
                            Some(&format!("invalid tools/call params: {err}")),
                        ),
                    ));
                }
            };
            let tool_result: Result<Value, McpToolError> = if call.name == "khora_request_approval"
            {
                handle_mcp_request_approval(&state, &principal, call.arguments)
                    .await
                    .map_err(McpToolError::from)
            } else if call.name == "khora_mem_write" {
                handle_mcp_mem_write_async(&state, &principal, call.arguments).await
            } else {
                dispatch_tool(&state, &principal, &call.name, call.arguments).await
            };
            let call_res = match tool_result {
                Ok(payload) => build_tool_success(payload),
                Err(err) => {
                    tracing::warn!(
                        principal_id = %principal.id,
                        tool = %call.name,
                        err_code = err.err_code as u16,
                        detail = err.detail.as_deref().unwrap_or(""),
                        "mcp_tool_call_failed"
                    );
                    if matches!(
                        err.err_code,
                        ErrCode::PermissionDenied
                            | ErrCode::SpaceNotFoundOrNotMember
                            | ErrCode::MemScopeForbidden
                    ) {
                        state.engine().record_security_audit(
                            &principal.id,
                            if principal.role == TokenRole::Admin {
                                khora_core::AuditActorRoleCode::Admin
                            } else {
                                khora_core::AuditActorRoleCode::Node
                            },
                            &format!("mcp:{}", call.name),
                            "mcp_tool_call",
                            if matches!(
                                err.err_code,
                                ErrCode::SpaceNotFoundOrNotMember | ErrCode::MemScopeForbidden
                            ) {
                                khora_core::SecurityDecisionCode::CrossSpaceDeny
                            } else {
                                khora_core::SecurityDecisionCode::Deny
                            },
                            khora_core::SecurityExecResultCode::BlockedNotExecuted,
                            Some(err.err_code),
                            json!({ "tool": call.name, "err_code": err.err_code as u16 }),
                            state.now_ts(),
                        );
                    }
                    build_tool_error(err.err_code, err.detail.as_deref())
                }
            };
            Ok(rpc_ok_response(req_id, call_res))
        }
        _ => Ok(rpc_error_response(
            id.unwrap_or(Value::Null),
            JSONRPC_METHOD_NOT_FOUND,
            ErrCode::InvalidPayload,
        )),
    }
}

async fn handle_mcp_mem_write_async(
    state: &Arc<HubState>,
    principal: &crate::auth::Principal,
    arguments: Value,
) -> Result<Value, McpToolError> {
    let mut req = parse_mem_write_req(&arguments).map_err(McpToolError::invalid)?;
    let now_ts = state.now_ts();
    let admission = crate::decision::evaluate_memory_admission(
        state,
        &principal.id,
        &req.summary,
        &req.entity_ids,
    )
    .await;
    if let Some(imp) = admission.suggested_importance {
        req.importance = imp;
    }
    let mem_scope = req.mem_scope;
    let summary_for_event = req.summary.clone();
    let entities_for_event = req.entity_ids.clone();
    let space_for_event = req.space_id.clone();
    let res = state
        .engine()
        .handle_mem_write(&principal.id, principal.role, req, now_ts)?;
    if let Some(tier) = admission.suggested_tier
        && tier != MemTier::Hot
    {
        let _ = state.engine().handle_mem_tier_update(
            &principal.id,
            principal.role,
            MemTierUpdateReqPayload {
                card_id: res.card_id.clone(),
                mem_tier: Some(tier),
                pinned: None,
                delete: false,
            },
        );
    }
    if matches!(mem_scope, MemScope::SpaceShared | MemScope::GlobalShared) {
        state.notify_peers_of_world_event(
            &principal.id,
            khora_proto::StimulusKind::CustomEnv,
            space_for_event.as_deref(),
            json!({
                "event": "shared_knowledge_added",
                "card_id": res.card_id,
                "author_node_id": principal.id,
                "summary": summary_for_event,
                "entity_ids": entities_for_event,
            }),
            180,
        );
    }
    serde_json::to_value(res).map_err(|_| ErrCode::InternalError.into())
}

async fn handle_mcp_request_approval(
    state: &Arc<HubState>,
    principal: &crate::auth::Principal,
    arguments: Value,
) -> Result<Value, ErrCode> {
    let target_node_id = if principal.role == TokenRole::Admin {
        arguments
            .get("node_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(ErrCode::InvalidPayload)?
            .to_string()
    } else {
        principal.id.clone()
    };
    let tool_id = arguments
        .get("tool_id")
        .or_else(|| arguments.get("tool_name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if arguments.get("file_changes").is_some() {
                "cli.file_change".to_string()
            } else if arguments.get("command").is_some() {
                "cli.command_exec".to_string()
            } else {
                "cli.tool_approval".to_string()
            }
        });
    let space_id = arguments
        .get("space_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let turn_id = arguments
        .get("turn_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let timeout_sec = arguments.get("timeout_sec").and_then(Value::as_u64);

    state
        .request_and_wait_external_approval(
            &target_node_id,
            space_id,
            turn_id,
            &tool_id,
            arguments,
            timeout_sec,
        )
        .await
}

async fn dispatch_tool(
    state: &Arc<HubState>,
    principal: &Principal,
    name: &str,
    arguments: Value,
) -> Result<Value, McpToolError> {
    let now_ts = state.now_ts();
    match name {
        "khora_node_state" => {
            let args: NodeStateArgs = serde_json::from_value(arguments)
                .map_err(|e| McpToolError::invalid(format!("invalid khora_node_state args: {e}")))?;
            let target_node_id = match (&principal.role, args.node_id) {
                (TokenRole::Node, Some(requested)) if requested != principal.id => {
                    return Err(ErrCode::PermissionDenied.into());
                }
                (TokenRole::Admin, Some(requested)) if !requested.trim().is_empty() => requested,
                _ => principal.id.clone(),
            };
            let next_state = LifecycleState::try_from(args.next_state)?;
            let reason_code = ReasonCode::try_from(args.reason_code)?;

            let outcome = state.engine().transition_node_state_current(
                &target_node_id,
                next_state,
                reason_code,
                args.space_id,
                args.turn_id,
                now_ts,
            )?;
            state.forward_handoffs(&outcome.handoff_dispatches);
            Ok(json!({ "ok": true, "ts": now_ts }))
        }
        "khora_space_poll" => {
            let args: SpacePollArgs = serde_json::from_value(arguments)
                .map_err(|e| McpToolError::invalid(format!("invalid khora_space_poll args: {e}")))?;
            let limit = usize::from(
                args.limit
                    .unwrap_or(DEFAULT_POLL_LIMIT)
                    .clamp(1, MAX_POLL_LIMIT),
            );
            let events = state.engine().poll_space_events(
                &principal.id,
                principal.role,
                &args.space_id,
                args.after_event_id.as_deref(),
                limit,
            )?;
            let events_val = serde_json::to_value(events).map_err(|_| ErrCode::InternalError)?;
            Ok(json!({ "events": events_val }))
        }
        "khora_space_post" => {
            let args: SpacePostArgs = serde_json::from_value(arguments)
                .map_err(|e| McpToolError::invalid(format!("invalid khora_space_post args: {e}")))?;
            let (event_id, idempotent_replay, business_executions) =
                state.engine().post_space_event_idempotent(
                    &principal.id,
                    principal.role,
                    &args.space_id,
                    args.turn_id,
                    args.content,
                    args.idempotency_key.as_deref(),
                    now_ts,
                )?;
            Ok(json!({
                "event_id": event_id,
                "idempotent_replay": idempotent_replay,
                "business_executions": business_executions,
                "ts": now_ts
            }))
        }
        "khora_mem_search" => {
            let req = parse_mem_search_req(&arguments).map_err(McpToolError::invalid)?;
            let res = state
                .engine()
                .handle_mem_search(&principal.id, principal.role, req, now_ts)?;
            serde_json::to_value(res).map_err(|_| ErrCode::InternalError.into())
        }
        "khora_mem_write" => {
            let req = parse_mem_write_req(&arguments).map_err(McpToolError::invalid)?;
            let mem_scope = req.mem_scope;
            let summary_for_event = req.summary.clone();
            let entities_for_event = req.entity_ids.clone();
            let space_for_event = req.space_id.clone();
            let res = state
                .engine()
                .handle_mem_write(&principal.id, principal.role, req, now_ts)?;
            if matches!(mem_scope, MemScope::SpaceShared | MemScope::GlobalShared) {
                state.notify_peers_of_world_event(
                    &principal.id,
                    khora_proto::StimulusKind::CustomEnv,
                    space_for_event.as_deref(),
                    json!({
                        "event": "shared_knowledge_added",
                        "card_id": res.card_id,
                        "author_node_id": principal.id,
                        "summary": summary_for_event,
                        "entity_ids": entities_for_event,
                    }),
                    180,
                );
            }
            serde_json::to_value(res).map_err(|_| ErrCode::InternalError.into())
        }
        "khora_mem_tier" => {
            let args: MemTierArgs = serde_json::from_value(arguments)
                .map_err(|e| McpToolError::invalid(format!("invalid khora_mem_tier args: {e}")))?;
            let mem_tier = MemTier::try_from(args.mem_tier)?;
            state.engine().handle_mem_tier_update(
                &principal.id,
                principal.role,
                MemTierUpdateReqPayload {
                    card_id: args.card_id,
                    mem_tier: Some(mem_tier),
                    pinned: args.pinned,
                    delete: false,
                },
            )?;
            Ok(json!({ "ok": true }))
        }
        "khora_world_stimulus" => {
            let req: WorldStimulusRequest = serde_json::from_value(arguments).map_err(|e| {
                McpToolError::invalid(format!("invalid khora_world_stimulus args: {e}"))
            })?;
            let res = state.ingest_world_stimulus(req)?;
            serde_json::to_value(res).map_err(|_| ErrCode::InternalError.into())
        }
        other => {
            let world_tool_id = match other {
                "khora_world_observe" => WORLD_TOOL_WORLD_OBSERVE,
                "khora_move_space" => WORLD_TOOL_MOVE_SPACE,
                "khora_convene_meeting" => WORLD_TOOL_CONVENE_MEETING,
                "khora_dismiss_meeting" => WORLD_TOOL_DISMISS_MEETING,
                "khora_handoff" => WORLD_TOOL_HANDOFF,
                "khora_speak" => WORLD_TOOL_SPEAK,
                "khora_update_relation" => WORLD_TOOL_UPDATE_RELATION,
                "khora_goal_create" => WORLD_TOOL_GOAL_CREATE,
                "khora_goal_add_subtask" => WORLD_TOOL_GOAL_ADD_SUBTASK,
                "khora_goal_status" => WORLD_TOOL_GOAL_STATUS,
                "khora_subtask_complete" => WORLD_TOOL_SUBTASK_COMPLETE,
                "khora_subtask_verify" => WORLD_TOOL_SUBTASK_VERIFY,
                "khora_schedule_task" => WORLD_TOOL_SCHEDULE_TASK,
                "khora_schedule_list" => WORLD_TOOL_SCHEDULE_LIST,
                "khora_schedule_update" => WORLD_TOOL_SCHEDULE_UPDATE,
                "khora_schedule_cancel" => WORLD_TOOL_SCHEDULE_CANCEL,
                "khora_inner_thought" => WORLD_TOOL_INNER_THOUGHT,
                "khora_step_aside" => WORLD_TOOL_STEP_ASIDE,
                "khora_express_action" => WORLD_TOOL_EXPRESS_ACTION,
                "khora_evolve_self" => WORLD_TOOL_EVOLVE_SELF,
                "khora_world_interact" => WORLD_TOOL_WORLD_INTERACT,
                "khora_skill_publish" => WORLD_TOOL_SKILL_PUBLISH,
                "khora_skill_search" => WORLD_TOOL_SKILL_SEARCH,
                "khora_subtask_claim" => WORLD_TOOL_SUBTASK_CLAIM,
                "khora_subtask_progress" => WORLD_TOOL_SUBTASK_PROGRESS,
                "khora_subtask_handoff" => WORLD_TOOL_SUBTASK_HANDOFF,
                "khora_subtask_yield" => WORLD_TOOL_SUBTASK_YIELD,
                "khora_artifact_put" => WORLD_TOOL_ARTIFACT_PUT,
                "khora_artifact_get" => WORLD_TOOL_ARTIFACT_GET,
                "khora_artifact_list" => WORLD_TOOL_ARTIFACT_LIST,
                "khora_notify_human" => WORLD_TOOL_NOTIFY_HUMAN,
                _ => return Err(McpToolError::invalid(format!("unknown MCP tool '{other}'"))),
            };
            let mut effective_args = arguments.clone();
            if world_tool_id == WORLD_TOOL_SUBTASK_VERIFY {
                let is_reject = match effective_args
                    .get("verdict")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    Some("reject" | "rejected") => true,
                    Some("approve" | "approved" | "approve_with_followups" | "conditional_approve") => false,
                    _ => effective_args.get("approved").and_then(Value::as_bool) == Some(false),
                };
                if is_reject
                    && let Some(st_id) = effective_args
                        .get("subtask_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    && let Ok(Some(st)) = state.engine().get_subtask(st_id)
                    && st.status == khora_proto::SubtaskStatus::InReview
                    && (st.review_rounds >= 1 || st.retries >= 1)
                {
                    let fb = effective_args
                        .get("feedback")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let arb = crate::decision::evaluate_verification_impasse(
                        state,
                        &st,
                        &principal.id,
                        &fb,
                    )
                    .await;
                    if arb.convert_to_conditional_approve
                        && let Some(obj) = effective_args.as_object_mut()
                    {
                        obj.insert(
                            "verdict".to_string(),
                            Value::String("approve_with_followups".to_string()),
                        );
                        obj.insert("approved".to_string(), Value::Bool(true));
                        obj.insert(
                            "arbitrated_by".to_string(),
                            Value::String("system_one".to_string()),
                        );
                        let mut fu_list: Vec<Value> = obj
                            .get("followups")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();
                        if let Some(note) = arb.followup_note {
                            fu_list.push(Value::String(note));
                        }
                        obj.insert("followups".to_string(), Value::Array(fu_list));
                        obj.insert(
                            "feedback".to_string(),
                            Value::String(format!(
                                "[System One arbitrated conditional pass: {}] {}",
                                arb.summary, fb
                            )),
                        );
                    }
                }
            }
            let (mut result, dispatches) = state.engine().execute_world_tool(
                &principal.id,
                principal.role,
                None,
                world_tool_id,
                &effective_args,
                now_ts,
            )?;
            if world_tool_id == WORLD_TOOL_EVOLVE_SELF
                && let Some(obj) = result.as_object_mut()
                && let Some(sync_val) = obj.remove("meta_sync")
                && let Ok(sync) = serde_json::from_value::<khora_proto::MetaSyncPayload>(sync_val)
            {
                state.push_meta_sync(&principal.id, &sync);
            }
            if world_tool_id == WORLD_TOOL_EXPRESS_ACTION
                && let Some(zone_id) = result.get("effective_zone_id").and_then(Value::as_str)
                && !zone_id.trim().is_empty()
            {
                state.notify_same_zone_peers(
                    &principal.id,
                    zone_id,
                    json!({
                        "event": "peer_action_nearby",
                        "actor_node_id": principal.id,
                        "action": result.get("action").cloned().unwrap_or(Value::Null),
                        "zone_id": zone_id,
                        "caption": result.get("caption").cloned().unwrap_or(Value::Null),
                    }),
                    180,
                );
            }
            if world_tool_id == WORLD_TOOL_WORLD_INTERACT {
                let object_id = result
                    .get("object_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let interaction = result
                    .get("interaction")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let is_studio_wide_shared = (object_id == "coffee_machine"
                    && matches!(interaction, "brew" | "refill"))
                    || (object_id == "shared_whiteboard" && interaction == "write");
                let obj_zone = if is_studio_wide_shared {
                    None
                } else {
                    result.get("zone_id").and_then(Value::as_str)
                };
                let cooldown = if is_studio_wide_shared { 1_800 } else { 180 };
                state.notify_world_object_changed(
                    &principal.id,
                    obj_zone,
                    json!({
                        "event": "world_object_changed",
                        "actor_node_id": principal.id,
                        "object_id": result.get("object_id").cloned().unwrap_or(Value::Null),
                        "object_label": result.get("object_label").cloned().unwrap_or(Value::Null),
                        "interaction": result.get("interaction").cloned().unwrap_or(Value::Null),
                        "state": result.get("state").cloned().unwrap_or(Value::Null),
                        "note": result.get("note").cloned().unwrap_or(Value::Null),
                    }),
                    cooldown,
                );
            }
            if world_tool_id == WORLD_TOOL_SUBTASK_VERIFY
                && result
                    .get("approved")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            {
                let space_for_event = result
                    .get("subtask")
                    .and_then(|s| s.get("space_id"))
                    .and_then(Value::as_str);
                state.notify_peers_of_world_event(
                    &principal.id,
                    khora_proto::StimulusKind::CustomEnv,
                    space_for_event,
                    json!({
                        "event": "peer_subtask_verified",
                        "verifier_node_id": principal.id,
                        "subtask_id": result
                            .get("subtask")
                            .and_then(|s| s.get("subtask_id"))
                            .cloned()
                            .unwrap_or(Value::Null),
                        "verdict": result.get("verdict").cloned().unwrap_or(Value::Null),
                    }),
                    1_800,
                );
            }
            if (world_tool_id == WORLD_TOOL_SUBTASK_COMPLETE
                || world_tool_id == WORLD_TOOL_SUBTASK_VERIFY)
                && let Some(gid) = result
                    .get("subtask")
                    .and_then(|s| s.get("goal_id"))
                    .and_then(Value::as_str)
            {
                let _ = state.emit_goal_terminal_webhook(gid, now_ts);
            }
            state.forward_handoffs(&dispatches);
            Ok(result)
        }
    }
}

fn rpc_ok_response(id: Value, result: Value) -> Response {
    (
        StatusCode::OK,
        Json(JsonRpcSuccess {
            jsonrpc: "2.0",
            id,
            result,
        }),
    )
        .into_response()
}

fn rpc_error_response(id: Value, code: i64, err_code: ErrCode) -> Response {
    (
        StatusCode::OK,
        Json(JsonRpcFailure {
            jsonrpc: "2.0",
            id,
            error: JsonRpcErrorObj {
                code,
                message: err_code.to_string(),
                data: ErrorBody { err_code },
            },
        }),
    )
        .into_response()
}

fn build_tool_success(payload: Value) -> Value {
    let text = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
    json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "structuredContent": payload,
        "isError": false
    })
}

fn build_tool_error(err_code: ErrCode, detail: Option<&str>) -> Value {
    let body = match detail.map(str::trim).filter(|s| !s.is_empty()) {
        Some(msg) => json!({ "err_code": err_code, "detail": msg }),
        None => json!({ "err_code": err_code }),
    };
    let text = serde_json::to_string(&body)
        .unwrap_or_else(|_| format!("{{\"err_code\":{}}}", err_code as u16));
    json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "structuredContent": body,
        "isError": true
    })
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "khora_node_state",
            "description": "op=104",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "next_state": { "type": "integer", "minimum": 0, "maximum": 6 },
                    "reason_code": { "type": "integer", "minimum": 0, "maximum": 65535 },
                    "space_id": { "type": "string" },
                    "turn_id": { "type": "string" }
                },
                "required": ["next_state", "reason_code"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_space_poll",
            "description": "event_log.poll",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "space_id": { "type": "string" },
                    "after_event_id": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
                },
                "required": ["space_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_space_post",
            "description": "op=403",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "space_id": { "type": "string" },
                    "turn_id": { "type": "string" },
                    "content": { "type": "string" },
                    "idempotency_key": { "type": "string" }
                },
                "required": ["space_id", "content"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_mem_search",
            "description": "Search accessible Khora memory cards (op=301). scopes: 0=private, 1=space_shared (requires space_id), 2=global_shared. Omit scopes to search private+global (plus space_shared when space_id is set).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search keywords or natural-language query" },
                    "scopes": {
                        "type": "array",
                        "description": "Optional scopes: 0=private, 1=space_shared, 2=global_shared (defaults to private+global, plus space_shared if space_id is given)",
                        "items": { "type": "integer", "minimum": 0, "maximum": 2 }
                    },
                    "space_id": { "type": "string", "description": "Required when searching scope 1 (space_shared)" },
                    "max_tokens": { "type": "integer", "minimum": 1, "description": "Optional token budget cap for recalled cards" },
                    "include_cold": { "type": "boolean", "description": "Whether to include ColdArchive (tier 2) cards; default false" }
                },
                "required": ["query"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_mem_write",
            "description": "Write a persistent Khora memory card (op=303). mem_scope: 0=private, 1=space_shared (requires space_id), 2=global_shared.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mem_scope": { "type": "integer", "minimum": 0, "maximum": 2, "description": "0=private, 1=space_shared, 2=global_shared" },
                    "space_id": { "type": "string", "description": "Required when mem_scope=1 (space_shared)" },
                    "summary": { "type": "string", "description": "Concise memory summary" },
                    "entity_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional related entity tags"
                    },
                    "importance": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Importance score 0.0..1.0 (default 0.6)" }
                },
                "required": ["mem_scope", "summary"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_mem_tier",
            "description": "Update a memory card tier or pin flag (op=305). mem_tier: 0=hot, 1=warm, 2=cold_archive.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "card_id": { "type": "string" },
                    "mem_tier": { "type": "integer", "minimum": 0, "maximum": 2, "description": "0=hot, 1=warm, 2=cold_archive" },
                    "pinned": { "type": "boolean" }
                },
                "required": ["card_id", "mem_tier"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_world_observe",
            "description": "Inspect the live Khora studio state in a single read-only call: online peers (including each peer's capability_note, local_tools, essence, active_model, and your private impression), spaces, zones, visible Playbook skills, recent shared artifacts, and upcoming schedules.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "space_id": {
                        "type": "string",
                        "description": "Optional space_id to filter observed spaces."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "khora_move_space",
            "description": "khora.move_space",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target_space_id": { "type": "string" },
                    "leave_space_id": { "type": "string" },
                    "stay_in_current": { "type": "boolean" }
                },
                "required": ["target_space_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_convene_meeting",
            "description": "khora.convene_meeting",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "space_id": { "type": "string" },
                    "topic": { "type": "string" },
                    "participant_ids": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "agenda": { "type": "string" },
                    "standards": { "type": "string" }
                },
                "required": ["topic", "participant_ids"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_dismiss_meeting",
            "description": "khora.dismiss_meeting",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "space_id": { "type": "string" },
                    "participant_ids": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "dismiss_all": { "type": "boolean" },
                    "summary": { "type": "string" }
                },
                "required": ["space_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_handoff",
            "description": "Dispatch a direct task or follow-up message to a specific peer node in a shared autonomous space (wakes sleeping peers automatically).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target_node_id": {
                        "type": "string",
                        "description": "Recipient peer node_id."
                    },
                    "space_id": {
                        "type": "string",
                        "description": "Autonomous shared space_id (defaults to active space)."
                    },
                    "content": {
                        "type": "string",
                        "description": "Message or handoff instructions for the recipient peer."
                    }
                },
                "required": ["target_node_id", "content"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_speak",
            "description": "Post an in-character message to a shared Khora studio space to coordinate with colleagues or share casual updates (set expect_reply=true only when you genuinely need a peer's response).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "space_id": { "type": "string" },
                    "content": { "type": "string" },
                    "mention_node_id": { "type": "string" },
                    "mention_node_ids": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "expect_reply": { "type": "boolean" },
                    "idempotency_key": { "type": "string" }
                },
                "required": ["content"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_update_relation",
            "description": "Update your private impression and affinity score for a colleague after meaningful collaboration, review, or studio interaction.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target_node_id": { "type": "string" },
                    "impression": { "type": "string" },
                    "affinity": { "type": "number", "minimum": -1.0, "maximum": 1.0 },
                    "affinity_delta": { "type": "number", "minimum": -0.5, "maximum": 0.5 }
                },
                "required": ["target_node_id", "impression"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_goal_create",
            "description": "khora.goal_create",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "goal_id": { "type": "string" },
                    "space_id": { "type": "string" },
                    "objective": { "type": "string" },
                    "acceptance_criteria": { "type": "string" },
                    "max_retries": { "type": "integer", "minimum": 0, "maximum": 5 }
                },
                "required": ["objective"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_goal_add_subtask",
            "description": "Add a subtask to an active Goal. Omit subtask_id to let Hub auto-generate a unique ID; if you supply an explicit subtask_id, it must be globally unique across existing goals.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "goal_id": { "type": "string" },
                    "subtask_id": {
                        "type": "string",
                        "description": "Optional globally unique subtask_id; omit to auto-generate."
                    },
                    "owner_node_id": { "type": "string" },
                    "verifier_node_id": { "type": "string" },
                    "depends_on": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "required_caps": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "resource_locks": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "reasoning_effort": { "type": "integer", "minimum": 0, "maximum": 5 },
                    "content": { "type": "string" },
                    "max_retries": { "type": "integer", "minimum": 0, "maximum": 5 }
                },
                "required": ["goal_id", "content"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_goal_status",
            "description": "khora.goal_status",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "goal_id": { "type": "string" },
                    "space_id": { "type": "string" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "khora_subtask_complete",
            "description": "khora.subtask_complete",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "subtask_id": { "type": "string" },
                    "ok": { "type": "boolean" },
                    "summary": { "type": "string" }
                },
                "required": ["subtask_id", "summary"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_subtask_verify",
            "description": "khora.subtask_verify (supports verdict: approve | approve_with_followups | reject, and optional non-blocking followups[])",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "subtask_id": { "type": "string" },
                    "approved": { "type": "boolean" },
                    "verdict": {
                        "type": "string",
                        "enum": ["approve", "approve_with_followups", "reject"]
                    },
                    "feedback": { "type": "string" },
                    "followups": {
                        "type": "array",
                        "items": { "type": "string" }
                    }
                },
                "required": ["subtask_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_schedule_task",
            "description": "khora.schedule_task",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "owner_node_id": { "type": "string" },
                    "space_id": { "type": "string" },
                    "content": { "type": "string" },
                    "start_at_ts": { "type": "integer" },
                    "delay_sec": { "type": "integer", "minimum": 0 },
                    "repeat_interval_sec": { "type": "integer", "minimum": 0 }
                },
                "required": ["content"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_schedule_list",
            "description": "khora.schedule_list",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "owner_node_id": { "type": "string" },
                    "space_id": { "type": "string" },
                    "include_disabled": { "type": "boolean" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "khora_schedule_update",
            "description": "khora.schedule_update",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string", "minLength": 1 },
                    "enabled": { "type": "boolean" },
                    "start_at_ts": { "type": "integer" },
                    "delay_sec": { "type": "integer", "minimum": 0 },
                    "repeat_interval_sec": { "type": "integer", "minimum": 0 },
                    "content": { "type": "string" },
                    "owner_node_id": { "type": "string" }
                },
                "required": ["task_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_schedule_cancel",
            "description": "khora.schedule_cancel",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": { "type": "string", "minLength": 1 }
                },
                "required": ["task_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_inner_thought",
            "description": "Record a brief, genuine private inner monologue (1-2 sentences in your persona voice) displayed in Khora studio's thought bubble and agent activity trail. Call naturally when finishing a substantive task, code review, verification, or meaningful conversation when you have an authentic personal reaction; never copy dry ticket logs.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "thought": {
                        "type": "string",
                        "description": "Short 1-2 sentence authentic inner reaction in character."
                    },
                    "mood": {
                        "type": "string",
                        "description": "Concise mood tag (e.g. calm, satisfied, amused, focused, relieved, tired, proud)."
                    }
                },
                "required": ["thought"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_step_aside",
            "description": "Step aside slightly in the 2D studio layout to give another colleague space.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "direction": { "type": "string", "enum": ["left", "right", "auto"] },
                    "away_from_node_id": { "type": "string" },
                    "reason": { "type": "string" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "khora_express_action",
            "description": "Perform a brief studio action/emote (e.g. coffee, stretch, rest, celebrate) with a short in-character caption; updates your energy/stress metrics and lets colleagues notice.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 48,
                        "description": "Short action keyword such as coffee, stretch, rest, or celebrate."
                    },
                    "zone_id": { "type": "string", "maxLength": 64 },
                    "room_id": { "type": "string", "maxLength": 64 },
                    "caption": {
                        "type": "string",
                        "maxLength": 160,
                        "description": "Brief in-character caption shown in studio."
                    },
                    "duration_sec": { "type": "integer", "minimum": 2, "maximum": 60 }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_evolve_self",
            "description": "Update your own display_name, persona essence, or capability_note immediately across Khora UI, @mentions, khora_world_observe, and GlobalShared memory capability search (reversible via evolution snapshot).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "display_name": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 64,
                        "description": "Preferred display name or nickname shown in UI and matched by @mentions."
                    },
                    "proposed_essence": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 1000,
                        "description": "Updated persona essence / self-introduction (optional)."
                    },
                    "capability_note": {
                        "type": "string",
                        "maxLength": 1600,
                        "description": "Self-declared live capabilities, accessible hosts/tools/environments, and specialties visible to peers via khora_world_observe and indexed in GlobalShared memory (optional)."
                    },
                    "source_card_ids": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "rationale": {
                        "type": "string",
                        "maxLength": 300,
                        "description": "Short reason for this profile update (optional)."
                    },
                    "auto_apply": {
                        "type": "boolean",
                        "default": true,
                        "description": "Default true: auto-apply immediately with 1-click rollback snapshot."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "khora_world_interact",
            "description": "Interact with a shared Khora studio object (e.g. object_id='coffee_machine' with interaction='brew' or 'refill' to restore energy, or object_id='shared_whiteboard' with interaction='write' to post a short studio note).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "interaction": { "type": "string", "minLength": 1, "maxLength": 48 },
                    "state_patch": { "type": "object" },
                    "note": { "type": "string", "maxLength": 240 }
                },
                "required": ["object_id", "interaction"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_skill_publish",
            "description": "Publish or update a structured procedural Playbook in world.skills (trigger condition, ordered steps, pitfalls, verification check) and index it in memory. Unlike khora_mem_write (flat single-sentence notes), Playbooks store reusable multi-step procedures with empirical win_rate tracking. Supply an existing skill_id to update in place.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "skill_id": {
                        "type": "string",
                        "maxLength": 64,
                        "description": "Optional stable identifier (alphanumeric/underscore/hyphen); omit to auto-generate, or reuse an existing skill_id to update."
                    },
                    "title": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 120,
                        "description": "Concise human-readable Playbook title."
                    },
                    "trigger_when": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 240,
                        "description": "Conditions or task contexts where this Playbook applies."
                    },
                    "steps": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 12,
                        "items": { "type": "string" },
                        "description": "Ordered executable steps (1-12 items)."
                    },
                    "pitfalls": {
                        "type": "array",
                        "maxItems": 8,
                        "items": { "type": "string" },
                        "description": "Known failure modes or caveats to avoid (optional)."
                    },
                    "verify_check": {
                        "type": "string",
                        "maxLength": 200,
                        "description": "Concrete check confirming the procedure succeeded (optional)."
                    },
                    "scope": {
                        "type": "string",
                        "enum": ["private", "space", "global"],
                        "description": "Visibility scope: 'private' (author only), 'space' (members of space_id), or 'global' (all nodes; default)."
                    },
                    "space_id": {
                        "type": "string",
                        "description": "Target space_id when scope is 'space' (defaults to active space)."
                    },
                    "tags": {
                        "type": "array",
                        "maxItems": 10,
                        "items": { "type": "string" },
                        "description": "Lowercase search tags for discovery (optional)."
                    },
                    "status": {
                        "type": "string",
                        "enum": ["active", "deprecated"],
                        "description": "Lifecycle status: 'active' (default; resets needs_review on revision) or 'deprecated' (hides from default search and removes memory index)."
                    },
                    "pinned": {
                        "type": "boolean",
                        "description": "Pin high-priority Playbook at the top of search results (optional)."
                    }
                },
                "required": ["title", "trigger_when", "steps"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_skill_search",
            "description": "Search and retrieve full procedural Playbooks (steps, pitfalls, verify_check, empirical win_rate/status) from world.skills visible to this node. Filter by keyword query and/or tag, or pass empty arguments to browse all accessible Playbooks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Whitespace-separated keywords matched against Playbook fields (optional)."
                    },
                    "tag": {
                        "type": "string",
                        "description": "Exact case-insensitive tag filter (optional)."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 32,
                        "description": "Maximum number of Playbooks to return (default 8, max 32)."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "khora_subtask_claim",
            "description": "khora.subtask_claim",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "subtask_id": { "type": "string", "minLength": 1 }
                },
                "required": ["subtask_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_subtask_progress",
            "description": "khora.subtask_progress",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "subtask_id": { "type": "string", "minLength": 1 },
                    "progress_pct": { "type": "integer", "minimum": 0, "maximum": 100 },
                    "stage_note": { "type": "string", "maxLength": 320 }
                },
                "required": ["subtask_id", "progress_pct"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_subtask_handoff",
            "description": "khora.subtask_handoff (gracefully transfer an active Running or InReview subtask to an available peer with WIP handover checkpoint, e.g. before going offline)",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "subtask_id": { "type": "string", "minLength": 1 },
                    "summary": { "type": "string", "minLength": 1, "maxLength": 1200 },
                    "target_node_id": { "type": "string", "minLength": 1 }
                },
                "required": ["subtask_id", "summary"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_subtask_yield",
            "description": "khora.subtask_yield (cooperatively park a Running subtask into Waiting with a resume checkpoint while awaiting external async work such as CI builds or long compilations, immediately releasing the node scheduling slot so other work can run until resume_after_sec or explicit resume)",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "subtask_id": { "type": "string", "minLength": 1 },
                    "wait_reason": { "type": "string", "minLength": 1, "maxLength": 320 },
                    "resume_after_sec": { "type": "integer", "minimum": 15, "maximum": 86400 },
                    "checkpoint": { "type": "string", "maxLength": 2000 },
                    "hold_locks": { "type": "boolean" }
                },
                "required": ["subtask_id", "wait_reason"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_artifact_put",
            "description": "Create or version-update a shared document/artifact in world.artifacts with maintainer provenance (created_by, last_updated_by, contributors, version). Supports optional summary, lifecycle status, pinning, and canonical GlobalShared memory indexing so peers can discover living reference docs via khora_mem_search and khora_artifact_list.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "artifact_id": {
                        "type": "string",
                        "maxLength": 64,
                        "description": "Optional stable identifier; reuse an existing artifact_id to publish a new version in place."
                    },
                    "title": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 120,
                        "description": "Document title."
                    },
                    "content": {
                        "type": "string",
                        "description": "Full document body (max 128 KB)."
                    },
                    "summary": {
                        "type": "string",
                        "maxLength": 280,
                        "description": "Optional 1-line summary shown in listings and memory index cards."
                    },
                    "mime_type": {
                        "type": "string",
                        "maxLength": 64,
                        "description": "MIME type (default 'text/markdown')."
                    },
                    "goal_id": {
                        "type": "string",
                        "description": "Optional associated goal_id."
                    },
                    "tags": {
                        "type": "array",
                        "maxItems": 10,
                        "items": { "type": "string" },
                        "description": "Lowercase search tags (optional)."
                    },
                    "status": {
                        "type": "string",
                        "enum": ["active", "verified", "deprecated"],
                        "description": "Lifecycle status: 'active' (default), 'verified', or 'deprecated' (hidden from default list and removed from memory index)."
                    },
                    "pinned": {
                        "type": "boolean",
                        "description": "Pin reference document at the top of khora_artifact_list (optional)."
                    },
                    "index_in_memory": {
                        "type": "boolean",
                        "description": "When true, maintains a single canonical GlobalShared pointer card in memory so peers searching via khora_mem_search discover this artifact (default false)."
                    }
                },
                "required": ["title", "content"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_artifact_get",
            "description": "Read the full content, version, and maintainer provenance of a shared artifact by artifact_id (increments read_count).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "artifact_id": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 64,
                        "description": "Target artifact_id to retrieve."
                    }
                },
                "required": ["artifact_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_artifact_list",
            "description": "Search and list shared artifacts in world.artifacts (sorted by pinned then updated_at). Supports full-text keyword query across id/title/summary/tags/content, plus goal_id, tag, and status filters.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Whitespace-separated case-insensitive keywords matched against artifact_id, title, summary, tags, and content (optional)."
                    },
                    "goal_id": {
                        "type": "string",
                        "description": "Optional goal_id filter."
                    },
                    "tag": {
                        "type": "string",
                        "description": "Optional exact case-insensitive tag filter."
                    },
                    "status": {
                        "type": "string",
                        "enum": ["active", "verified", "deprecated", "all"],
                        "description": "Optional lifecycle filter (defaults to excluding 'deprecated')."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 50,
                        "description": "Maximum items to return (default 20, max 50)."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "khora_notify_human",
            "description": "khora.notify_human",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "minLength": 1, "maxLength": 120 },
                    "message": { "type": "string", "minLength": 1, "maxLength": 1200 },
                    "urgency": { "type": "string", "enum": ["info", "attention", "urgent"] },
                    "artifact_id": { "type": "string", "maxLength": 64 }
                },
                "required": ["title", "message"],
                "additionalProperties": false
            }
        },
        {
            "name": "khora_request_approval",
            "description": "Forward a local CLI authorization request (command execution, file change, or Claude Code --permission-prompt-tool) to Khora Security Approval Room & DingTalk and wait for human decision.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tool_name": { "type": "string" },
                    "tool_id": { "type": "string" },
                    "command": { "type": "string" },
                    "cwd": { "type": "string" },
                    "file_changes": {},
                    "input": {},
                    "reason": { "type": "string" },
                    "host": { "type": "string" },
                    "space_id": { "type": "string" },
                    "turn_id": { "type": "string" },
                    "timeout_sec": { "type": "integer", "minimum": 5, "maximum": 600 }
                },
                "additionalProperties": true
            }
        },
        {
            "name": "khora_world_stimulus",
            "description": "op=407",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target_node_id": { "type": "string" },
                    "stimulus_kind": { "type": "integer", "minimum": 0, "maximum": 4 },
                    "source_node_id": { "type": "string" },
                    "space_id": { "type": "string" },
                    "room_id": { "type": "string" },
                    "facts": {},
                    "cooldown_sec": { "type": "integer", "minimum": 0 }
                },
                "required": ["target_node_id"],
                "additionalProperties": false
            }
        }
    ])
}
