//! Provider-agnostic Generic System One (`POST /v1/systemone`) engine decision layer (JEV).
//!
//! Designed strictly as Khora's System 1 fast reflex/routing cortex:
//! - Speaks the standardized `/v1/systemone` protocol (`noul` | `choice` | `score`, `output_tokens = 0`),
//!   compatible with Alibaba Bailian `decision-model`, TypeSafe Jev, vLLM, SGLang, Ollama, and LiteLLM.
//! - Zero vendor lock-in and 100% fail-safe: timeouts, unreachable endpoints, or low-confidence
//!   responses transparently fall back to deterministic engine rules without blocking work.
//! - Supports three explicit tool-approval autonomy modes (`advisory_only`, `auto_allow_low_risk`,
//!   `auto_allow_all`) to enable true unattended operation with full audit visibility.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use khora_proto::{ErrCode, LifecycleState};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::state::HubState;

pub const DECISION_EXT_NS: &str = "khora.decision";
pub const DECISION_CONFIG_EXT_KEY: &str = "config";
pub const DECISION_AUDIT_EXT_KEY: &str = "audit";
const MAX_AUDIT_ENTRIES: usize = 60;

/// Tool approval automation policy evaluated at the Hub security gate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalAutoMode {
    /// Never auto-approves; attaches JEV risk score/probability as advisory metadata.
    #[default]
    AdvisoryOnly,
    /// Automatically approves strictly low-risk read-only actions when JEV confidence passes.
    AutoAllowLowRisk,
    /// Unattended full-autonomy mode: auto-allows all pending tool approvals while still
    /// recording JEV risk telemetry in the audit ledger.
    AutoAllowAll,
}

/// Persisted Generic System One (`JEV`) engine decision configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionEngineConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_endpoint_url")]
    pub endpoint_url: String,
    #[serde(default = "default_model_id")]
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_min_confidence")]
    pub min_confidence: f64,
    #[serde(default = "default_true")]
    pub enable_inbound_routing: bool,
    #[serde(default = "default_true")]
    pub enable_handoff_supervision: bool,
    #[serde(default = "default_true")]
    pub enable_approval_triage: bool,
    #[serde(default)]
    pub approval_auto_mode: ApprovalAutoMode,
}

fn default_endpoint_url() -> String {
    "https://dashscope.aliyuncs.com/compatible-mode/v1/systemone".to_string()
}

fn default_model_id() -> String {
    "decision-model".to_string()
}

fn default_timeout_ms() -> u64 {
    2_500
}

fn default_min_confidence() -> f64 {
    0.55
}

fn default_true() -> bool {
    true
}

impl Default for DecisionEngineConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint_url: default_endpoint_url(),
            model: default_model_id(),
            api_key: String::new(),
            timeout_ms: default_timeout_ms(),
            min_confidence: default_min_confidence(),
            enable_inbound_routing: true,
            enable_handoff_supervision: true,
            enable_approval_triage: true,
            approval_auto_mode: ApprovalAutoMode::AdvisoryOnly,
        }
    }
}

/// Sanitized API view of [`DecisionEngineConfig`] (never leaks raw API keys).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionConfigView {
    pub enabled: bool,
    pub endpoint_url: String,
    pub model: String,
    pub has_api_key: bool,
    pub timeout_ms: u64,
    pub min_confidence: f64,
    pub enable_inbound_routing: bool,
    pub enable_handoff_supervision: bool,
    pub enable_approval_triage: bool,
    pub approval_auto_mode: ApprovalAutoMode,
}

impl From<&DecisionEngineConfig> for DecisionConfigView {
    fn from(cfg: &DecisionEngineConfig) -> Self {
        Self {
            enabled: cfg.enabled,
            endpoint_url: cfg.endpoint_url.clone(),
            model: cfg.model.clone(),
            has_api_key: !cfg.api_key.trim().is_empty(),
            timeout_ms: cfg.timeout_ms,
            min_confidence: cfg.min_confidence,
            enable_inbound_routing: cfg.enable_inbound_routing,
            enable_handoff_supervision: cfg.enable_handoff_supervision,
            enable_approval_triage: cfg.enable_approval_triage,
            approval_auto_mode: cfg.approval_auto_mode,
        }
    }
}

/// Incoming update payload for `PUT /v1/world/decision`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DecisionConfigPatch {
    pub enabled: Option<bool>,
    pub endpoint_url: Option<String>,
    pub model: Option<String>,
    /// Leave omitted or empty to preserve the existing persisted API key.
    pub api_key: Option<String>,
    pub clear_api_key: Option<bool>,
    pub timeout_ms: Option<u64>,
    pub min_confidence: Option<f64>,
    pub enable_inbound_routing: Option<bool>,
    pub enable_handoff_supervision: Option<bool>,
    pub enable_approval_triage: Option<bool>,
    pub approval_auto_mode: Option<ApprovalAutoMode>,
}

/// Standard `/v1/systemone` question specification (`noul` | `choice` | `score`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SystemOneQuestion {
    Noul {
        #[serde(skip_serializing_if = "Option::is_none")]
        instructions: Option<String>,
    },
    Choice {
        #[serde(skip_serializing_if = "Option::is_none")]
        instructions: Option<String>,
        criteria: BTreeMap<String, String>,
    },
    Score {
        #[serde(skip_serializing_if = "Option::is_none")]
        instructions: Option<String>,
        criteria: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemOneRequest {
    pub model: String,
    pub state: Value,
    pub questions: BTreeMap<String, SystemOneQuestion>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SystemOneAnswer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noul: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probabilities: Option<BTreeMap<String, f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legend: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SystemOneResponse {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub object: String,
    #[serde(default)]
    pub answers: BTreeMap<String, SystemOneAnswer>,
    #[serde(default)]
    pub usage: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionAuditEntry {
    pub id: String,
    pub ts: i64,
    pub decision_point: String,
    pub model: String,
    pub latency_ms: u64,
    pub used_jev: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    pub summary: String,
    #[serde(default)]
    pub answers: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionTestOutcome {
    pub ok: bool,
    pub endpoint_url: String,
    pub model: String,
    pub latency_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answers: Option<BTreeMap<String, SystemOneAnswer>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct InboundRouteDecision {
    pub intent: String,
    pub intent_confidence: f64,
    pub target_node: Option<String>,
    pub target_confidence: f64,
    pub effort_score: Option<f64>,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffAction {
    AllowContinue,
    RemindHuman,
    PauseAutonomy,
}

#[derive(Debug, Clone)]
pub struct HandoffSupervisionOutcome {
    pub action: HandoffAction,
    pub used_jev: bool,
    pub loop_probability: Option<f64>,
    pub needs_human_probability: Option<f64>,
    pub summary: String,
}

#[derive(Debug, Clone)]
pub struct ApprovalTriageOutcome {
    pub auto_allow: bool,
    pub mode: ApprovalAutoMode,
    pub used_jev: bool,
    pub risk_score: Option<f64>,
    pub risk_label: String,
    pub safe_probability: Option<f64>,
    pub reason: String,
}

/// Normalizes a user-supplied base URL into a `/systemone` endpoint URL.
#[must_use]
pub fn normalize_systemone_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return default_endpoint_url();
    }
    if trimmed.to_ascii_lowercase().ends_with("/systemone") {
        trimmed.to_string()
    } else if trimmed.to_ascii_lowercase().ends_with("/v1") {
        format!("{trimmed}/systemone")
    } else {
        format!("{trimmed}/v1/systemone")
    }
}

/// Reads the persisted [`DecisionEngineConfig`] (with optional env-var bootstrap defaults).
#[must_use]
pub fn get_decision_config(state: &HubState) -> DecisionEngineConfig {
    if let Ok(doc) = state
        .engine()
        .get_ext_doc(DECISION_EXT_NS, DECISION_CONFIG_EXT_KEY)
        && let Ok(cfg) = serde_json::from_value::<DecisionEngineConfig>(doc.data)
    {
        return cfg;
    }
    let mut cfg = DecisionEngineConfig::default();
    if let Ok(url) = std::env::var("KHORA_DECISION_ENDPOINT")
        && !url.trim().is_empty()
    {
        cfg.endpoint_url = normalize_systemone_url(&url);
    }
    if let Ok(model) = std::env::var("KHORA_DECISION_MODEL")
        && !model.trim().is_empty()
    {
        cfg.model = model.trim().to_string();
    }
    if let Ok(key) = std::env::var("KHORA_DECISION_API_KEY")
        && !key.trim().is_empty()
    {
        cfg.api_key = key.trim().to_string();
        cfg.enabled = true;
    }
    cfg
}

/// Merges and persists an operator [`DecisionConfigPatch`] without restarting `khorad`.
pub fn put_decision_config(
    state: &HubState,
    patch: DecisionConfigPatch,
    now_ts: i64,
) -> Result<DecisionEngineConfig, ErrCode> {
    let mut cfg = get_decision_config(state);
    if let Some(enabled) = patch.enabled {
        cfg.enabled = enabled;
    }
    if let Some(url) = patch.endpoint_url {
        let cleaned = url.trim();
        if !cleaned.is_empty() {
            cfg.endpoint_url = normalize_systemone_url(cleaned);
        }
    }
    if let Some(model) = patch.model {
        let cleaned = model.trim();
        if !cleaned.is_empty() {
            cfg.model = cleaned.to_string();
        }
    }
    if patch.clear_api_key == Some(true) {
        cfg.api_key.clear();
    } else if let Some(key) = patch.api_key {
        let cleaned = key.trim();
        if !cleaned.is_empty() {
            cfg.api_key = cleaned.to_string();
        }
    }
    if let Some(ms) = patch.timeout_ms {
        cfg.timeout_ms = ms.clamp(300, 15_000);
    }
    if let Some(conf) = patch.min_confidence
        && conf.is_finite()
    {
        cfg.min_confidence = conf.clamp(0.1, 0.99);
    }
    if let Some(v) = patch.enable_inbound_routing {
        cfg.enable_inbound_routing = v;
    }
    if let Some(v) = patch.enable_handoff_supervision {
        cfg.enable_handoff_supervision = v;
    }
    if let Some(v) = patch.enable_approval_triage {
        cfg.enable_approval_triage = v;
    }
    if let Some(mode) = patch.approval_auto_mode {
        cfg.approval_auto_mode = mode;
    }

    let val = serde_json::to_value(&cfg).map_err(|_| ErrCode::InternalError)?;
    let _ = state
        .engine()
        .put_ext_doc(DECISION_EXT_NS, DECISION_CONFIG_EXT_KEY, val, now_ts)?;
    Ok(cfg)
}

#[must_use]
pub fn list_decision_audit(state: &HubState) -> Vec<DecisionAuditEntry> {
    state
        .engine()
        .get_ext_doc(DECISION_EXT_NS, DECISION_AUDIT_EXT_KEY)
        .ok()
        .and_then(|d| {
            d.data
                .get("entries")
                .cloned()
                .and_then(|v| serde_json::from_value::<Vec<DecisionAuditEntry>>(v).ok())
        })
        .unwrap_or_default()
}

fn append_audit_entry(state: &HubState, entry: DecisionAuditEntry, now_ts: i64) {
    let mut entries = list_decision_audit(state);
    entries.insert(0, entry);
    entries.truncate(MAX_AUDIT_ENTRIES);
    let _ = state.engine().put_ext_doc(
        DECISION_EXT_NS,
        DECISION_AUDIT_EXT_KEY,
        json!({ "entries": entries, "updated_at": now_ts }),
        now_ts,
    );
}

/// Calls any Generic System One (`POST /v1/systemone`) endpoint with strict bounded timeout.
pub async fn call_systemone(
    cfg: &DecisionEngineConfig,
    req: &SystemOneRequest,
) -> Result<(SystemOneResponse, u64), String> {
    let url = normalize_systemone_url(&cfg.endpoint_url);
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("invalid_endpoint_url".to_string());
    }
    let started = Instant::now();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(cfg.timeout_ms.clamp(300, 15_000)))
        .build()
        .map_err(|e| format!("http_client_error: {e}"))?;
    let mut builder = client.post(&url).json(req);
    if !cfg.api_key.trim().is_empty() {
        builder = builder.bearer_auth(cfg.api_key.trim());
    }
    let resp = builder
        .send()
        .await
        .map_err(|e| format!("request_failed: {e}"))?;
    let status = resp.status();
    let body_text = resp
        .text()
        .await
        .map_err(|e| format!("read_body_failed: {e}"))?;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if !status.is_success() {
        let short: String = body_text.chars().take(240).collect();
        return Err(format!("http_{}: {}", status.as_u16(), short.trim()));
    }
    let parsed: SystemOneResponse = serde_json::from_str(&body_text).map_err(|e| {
        let short: String = body_text.chars().take(200).collect();
        format!("json_parse_error: {e} (body={short})")
    })?;
    Ok((parsed, latency_ms))
}

/// Live connectivity & schema probe exercising all 3 System One question types (`noul`, `choice`, `score`).
pub async fn test_decision_engine(
    state: &HubState,
    override_patch: Option<DecisionConfigPatch>,
) -> DecisionTestOutcome {
    let mut cfg = get_decision_config(state);
    if let Some(p) = override_patch {
        if let Some(url) = p.endpoint_url
            && !url.trim().is_empty()
        {
            cfg.endpoint_url = normalize_systemone_url(&url);
        }
        if let Some(model) = p.model
            && !model.trim().is_empty()
        {
            cfg.model = model.trim().to_string();
        }
        if let Some(key) = p.api_key
            && !key.trim().is_empty()
        {
            cfg.api_key = key.trim().to_string();
        }
        if let Some(ms) = p.timeout_ms {
            cfg.timeout_ms = ms.clamp(300, 15_000);
        }
    }

    let mut questions = BTreeMap::new();
    questions.insert(
        "is_engineering_task".to_string(),
        SystemOneQuestion::Noul {
            instructions: Some(
                "Is the user asking for an engineering build or bug-fix action?".to_string(),
            ),
        },
    );
    let mut route_criteria = BTreeMap::new();
    route_criteria.insert(
        "coder_agent".to_string(),
        "Writes code, fixes bugs, builds binaries, and runs tests".to_string(),
    );
    route_criteria.insert(
        "ops_agent".to_string(),
        "Handles server deployments, health checks, and log diagnostics".to_string(),
    );
    questions.insert(
        "route_target".to_string(),
        SystemOneQuestion::Choice {
            instructions: Some("Select the best agent for this request.".to_string()),
            criteria: route_criteria,
        },
    );
    questions.insert(
        "complexity".to_string(),
        SystemOneQuestion::Score {
            instructions: Some("Rate the task complexity.".to_string()),
            criteria: vec![
                "Simple quick reply".to_string(),
                "Standard engineering task".to_string(),
                "Deep architecture or critical production fix".to_string(),
            ],
        },
    );

    let req = SystemOneRequest {
        model: cfg.model.clone(),
        state: json!(
            "Please fix the WebSocket reconnect timeout bug in Rust and add a unit test."
        ),
        questions,
    };

    let now_ts = state.now_ts();
    match call_systemone(&cfg, &req).await {
        Ok((resp, latency_ms)) => {
            append_audit_entry(
                state,
                DecisionAuditEntry {
                    id: format!("dec_{}_{}", now_ts, state.next_seq()),
                    ts: now_ts,
                    decision_point: "connectivity_test".to_string(),
                    model: cfg.model.clone(),
                    latency_ms,
                    used_jev: true,
                    fallback_reason: None,
                    summary: "System One live probe succeeded.".to_string(),
                    answers: serde_json::to_value(&resp.answers).unwrap_or(Value::Null),
                },
                now_ts,
            );
            DecisionTestOutcome {
                ok: true,
                endpoint_url: normalize_systemone_url(&cfg.endpoint_url),
                model: cfg.model,
                latency_ms,
                answers: Some(resp.answers),
                usage: resp.usage,
                error: None,
            }
        }
        Err(err) => {
            append_audit_entry(
                state,
                DecisionAuditEntry {
                    id: format!("dec_{}_{}", now_ts, state.next_seq()),
                    ts: now_ts,
                    decision_point: "connectivity_test".to_string(),
                    model: cfg.model.clone(),
                    latency_ms: 0,
                    used_jev: false,
                    fallback_reason: Some(err.clone()),
                    summary: format!("System One live probe failed: {err}"),
                    answers: Value::Null,
                },
                now_ts,
            );
            DecisionTestOutcome {
                ok: false,
                endpoint_url: normalize_systemone_url(&cfg.endpoint_url),
                model: cfg.model,
                latency_ms: 0,
                answers: None,
                usage: None,
                error: Some(err),
            }
        }
    }
}

/// Decision Point 1: Classifies inbound message intent, picks the best online specialist node,
/// and estimates effort level in a single `/v1/systemone` call.
pub async fn decide_inbound_route(
    state: &HubState,
    user_text: &str,
    attachment_count: usize,
) -> Option<InboundRouteDecision> {
    let cfg = get_decision_config(state);
    if !cfg.enabled || !cfg.enable_inbound_routing {
        return None;
    }
    let nodes = state.engine().list_nodes().ok()?;
    let mut node_criteria = BTreeMap::new();
    for n in nodes {
        if matches!(
            n.lifecycle_state,
            LifecycleState::Offline | LifecycleState::Blocked | LifecycleState::Offboarded
        ) {
            continue;
        }
        if !state.is_node_connected(&n.node_id) {
            continue;
        }
        let state_label = match n.lifecycle_state {
            LifecycleState::Idle => "idle",
            LifecycleState::Busy => "busy",
            LifecycleState::Sleeping => "sleeping",
            _ => "other",
        };
        let cap_note = n
            .capability_note
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        let essence: String = n.core_payload.essence.chars().take(180).collect();
        let model = n
            .runtime_control
            .as_ref()
            .and_then(|r| r.active_model.as_deref().or(r.model_override.as_deref()))
            .unwrap_or("unknown");
        let desc = format!(
            "state={state_label}; model={model}; capabilities={cap_note}; role={essence}"
        );
        node_criteria.insert(n.node_id, desc);
    }
    if node_criteria.is_empty() {
        return None;
    }

    let mut intent_criteria = BTreeMap::new();
    intent_criteria.insert(
        "direct_chat".to_string(),
        "Direct question, coding request, debugging, or single-agent conversation".to_string(),
    );
    intent_criteria.insert(
        "create_goal".to_string(),
        "Explicit request to launch a multi-step unattended project goal or multi-agent mission"
            .to_string(),
    );
    intent_criteria.insert(
        "world_status".to_string(),
        "Strictly asking for current fleet status, online agents, active goals, or daily spend"
            .to_string(),
    );

    let mut questions = BTreeMap::new();
    questions.insert(
        "intent".to_string(),
        SystemOneQuestion::Choice {
            instructions: Some(
                "Classify the user's primary intent. Prefer direct_chat unless clearly asking for status or a multi-agent goal."
                    .to_string(),
            ),
            criteria: intent_criteria,
        },
    );
    if node_criteria.len() >= 2 {
        questions.insert(
            "target_node".to_string(),
            SystemOneQuestion::Choice {
                instructions: Some(
                    "Choose the best online agent node based on role, capabilities, and idle availability."
                        .to_string(),
                ),
                criteria: node_criteria.clone(),
            },
        );
    }
    questions.insert(
        "effort_level".to_string(),
        SystemOneQuestion::Score {
            instructions: Some("Rate the reasoning effort needed to handle this message.".to_string()),
            criteria: vec![
                "Quick casual reply or simple status lookup".to_string(),
                "Standard coding, review, or tool-assisted task".to_string(),
                "Complex architecture, multi-file debugging, or production verification"
                    .to_string(),
            ],
        },
    );

    let req = SystemOneRequest {
        model: cfg.model.clone(),
        state: json!({
            "user_message": user_text,
            "attachment_count": attachment_count,
            "available_nodes": node_criteria.keys().collect::<Vec<_>>(),
        }),
        questions,
    };

    let now_ts = state.now_ts();
    match call_systemone(&cfg, &req).await {
        Ok((resp, latency_ms)) => {
            let intent_ans = resp.answers.get("intent");
            let intent = intent_ans
                .and_then(|a| a.choice.clone())
                .unwrap_or_else(|| "direct_chat".to_string());
            let intent_conf = intent_ans.and_then(|a| a.confidence).unwrap_or(0.0);

            let (target_node, target_conf) = if node_criteria.len() == 1 {
                (node_criteria.keys().next().cloned(), 1.0)
            } else {
                let target_ans = resp.answers.get("target_node");
                let conf = target_ans.and_then(|a| a.confidence).unwrap_or(0.0);
                let picked = target_ans
                    .and_then(|a| a.choice.clone())
                    .filter(|nid| node_criteria.contains_key(nid) && conf >= cfg.min_confidence);
                (picked, conf)
            };
            let effort_score = resp.answers.get("effort_level").and_then(|a| a.score);

            let summary = format!(
                "intent={intent}({intent_conf:.2}) target={}({target_conf:.2}) effort={}",
                target_node.as_deref().unwrap_or("fallback"),
                effort_score
                    .map(|s| format!("{s:.2}"))
                    .unwrap_or_else(|| "-".to_string())
            );
            append_audit_entry(
                state,
                DecisionAuditEntry {
                    id: format!("dec_{}_{}", now_ts, state.next_seq()),
                    ts: now_ts,
                    decision_point: "inbound_route".to_string(),
                    model: cfg.model,
                    latency_ms,
                    used_jev: true,
                    fallback_reason: if target_node.is_none() {
                        Some(format!("confidence_below_{:.2}", cfg.min_confidence))
                    } else {
                        None
                    },
                    summary,
                    answers: serde_json::to_value(&resp.answers).unwrap_or(Value::Null),
                },
                now_ts,
            );
            Some(InboundRouteDecision {
                intent,
                intent_confidence: intent_conf,
                target_node,
                target_confidence: target_conf,
                effort_score,
                latency_ms,
            })
        }
        Err(err) => {
            tracing::warn!(error = %err, "jev_inbound_route_fallback");
            append_audit_entry(
                state,
                DecisionAuditEntry {
                    id: format!("dec_{}_{}", now_ts, state.next_seq()),
                    ts: now_ts,
                    decision_point: "inbound_route".to_string(),
                    model: cfg.model,
                    latency_ms: 0,
                    used_jev: false,
                    fallback_reason: Some(err.clone()),
                    summary: format!("Fallback to deterministic router ({err})"),
                    answers: Value::Null,
                },
                now_ts,
            );
            None
        }
    }
}

/// Decision Point 2: Semantic supervision of high-frequency peer handoffs / potential loops.
pub async fn evaluate_handoff_loop(
    state: &HubState,
    space_id: &str,
    from_node: &str,
    to_node: &str,
    pair_bounces: u64,
    recent_space_hops: u64,
) -> HandoffSupervisionOutcome {
    let cfg = get_decision_config(state);
    if !cfg.enabled || !cfg.enable_handoff_supervision {
        return HandoffSupervisionOutcome {
            action: HandoffAction::RemindHuman,
            used_jev: false,
            loop_probability: None,
            needs_human_probability: None,
            summary: "Deterministic threshold reminder (JEV disabled).".to_string(),
        };
    }

    let mut recent_msgs: Vec<Value> = state
        .engine()
        .poll_events(Some(space_id), None, 24)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|ev| {
            let text = ev
                .payload
                .get("content")
                .or_else(|| ev.payload.get("output"))
                .or_else(|| ev.payload.get("message"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            let preview: String = text.chars().take(280).collect();
            Some(json!({ "from": ev.actor_id, "content": preview }))
        })
        .collect();
    if recent_msgs.len() > 6 {
        let drop_n = recent_msgs.len() - 6;
        recent_msgs.drain(0..drop_n);
    }

    let mut action_criteria = BTreeMap::new();
    action_criteria.insert(
        "allow_continue".to_string(),
        "Agents are making real iterative progress (e.g., code review and fixes); do not interrupt"
            .to_string(),
    );
    action_criteria.insert(
        "remind_human".to_string(),
        "Agents appear stuck, repeating arguments, or waiting on unclear requirements; notify human"
            .to_string(),
    );
    action_criteria.insert(
        "pause_autonomy".to_string(),
        "Severe unproductive infinite loop burning tokens with zero forward progress; pause autonomy"
            .to_string(),
    );

    let mut questions = BTreeMap::new();
    questions.insert(
        "is_unproductive_loop".to_string(),
        SystemOneQuestion::Noul {
            instructions: Some(
                "Are these agents stuck in an unproductive ping-pong loop without concrete progress?"
                    .to_string(),
            ),
        },
    );
    questions.insert(
        "needs_human_intervention".to_string(),
        SystemOneQuestion::Noul {
            instructions: Some("Does this handoff sequence require human intervention?".to_string()),
        },
    );
    questions.insert(
        "recommended_action".to_string(),
        SystemOneQuestion::Choice {
            instructions: Some("Choose the best supervisory action.".to_string()),
            criteria: action_criteria,
        },
    );

    let req = SystemOneRequest {
        model: cfg.model.clone(),
        state: json!({
            "space_id": space_id,
            "from_node": from_node,
            "to_node": to_node,
            "pair_bounces": pair_bounces,
            "recent_space_hops": recent_space_hops,
            "recent_messages": recent_msgs,
        }),
        questions,
    };

    let now_ts = state.now_ts();
    match call_systemone(&cfg, &req).await {
        Ok((resp, latency_ms)) => {
            let loop_p = resp.answers.get("is_unproductive_loop").and_then(|a| a.noul);
            let human_p = resp
                .answers
                .get("needs_human_intervention")
                .and_then(|a| a.noul);
            let act_ans = resp.answers.get("recommended_action");
            let act_conf = act_ans.and_then(|a| a.confidence).unwrap_or(0.0);
            let act_str = act_ans.and_then(|a| a.choice.as_deref()).unwrap_or("");

            let action = if act_conf >= cfg.min_confidence {
                match act_str {
                    "allow_continue" if loop_p.unwrap_or(0.0) < 0.55 => HandoffAction::AllowContinue,
                    "pause_autonomy"
                        if loop_p.unwrap_or(0.0) >= 0.88 && human_p.unwrap_or(0.0) >= 0.80 =>
                    {
                        HandoffAction::PauseAutonomy
                    }
                    _ => HandoffAction::RemindHuman,
                }
            } else {
                HandoffAction::RemindHuman
            };

            let summary = format!(
                "action={action:?} loop_p={:.2} human_p={:.2} conf={act_conf:.2}",
                loop_p.unwrap_or(0.0),
                human_p.unwrap_or(0.0)
            );
            append_audit_entry(
                state,
                DecisionAuditEntry {
                    id: format!("dec_{}_{}", now_ts, state.next_seq()),
                    ts: now_ts,
                    decision_point: "handoff_supervision".to_string(),
                    model: cfg.model,
                    latency_ms,
                    used_jev: true,
                    fallback_reason: None,
                    summary: summary.clone(),
                    answers: serde_json::to_value(&resp.answers).unwrap_or(Value::Null),
                },
                now_ts,
            );
            HandoffSupervisionOutcome {
                action,
                used_jev: true,
                loop_probability: loop_p,
                needs_human_probability: human_p,
                summary,
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "jev_handoff_supervision_fallback");
            append_audit_entry(
                state,
                DecisionAuditEntry {
                    id: format!("dec_{}_{}", now_ts, state.next_seq()),
                    ts: now_ts,
                    decision_point: "handoff_supervision".to_string(),
                    model: cfg.model,
                    latency_ms: 0,
                    used_jev: false,
                    fallback_reason: Some(err.clone()),
                    summary: format!("Fallback to deterministic reminder ({err})"),
                    answers: Value::Null,
                },
                now_ts,
            );
            HandoffSupervisionOutcome {
                action: HandoffAction::RemindHuman,
                used_jev: false,
                loop_probability: None,
                needs_human_probability: None,
                summary: format!("Deterministic fallback ({err})"),
            }
        }
    }
}

/// Decision Point 3: Evaluates tool approval risk and enforces the configured
/// [`ApprovalAutoMode`] (`advisory_only` | `auto_allow_low_risk` | `auto_allow_all`).
pub async fn evaluate_approval_risk(
    state: &HubState,
    node_id: &str,
    space_id: Option<&str>,
    tool_id: &str,
    args: &Value,
) -> ApprovalTriageOutcome {
    let cfg = get_decision_config(state);
    let mode = cfg.approval_auto_mode;
    let now_ts = state.now_ts();

    let mut used_jev = false;
    let mut risk_score: Option<f64> = None;
    let mut safe_prob: Option<f64> = None;
    let mut risk_conf: f64 = 0.0;
    let mut latency_ms: u64 = 0;
    let mut answers_val = Value::Null;
    let mut fallback_reason: Option<String> = None;

    if cfg.enabled && cfg.enable_approval_triage {
        let mut questions = BTreeMap::new();
        questions.insert(
            "risk_level".to_string(),
            SystemOneQuestion::Score {
                instructions: Some(
                    "Assess the operational risk level of this agent tool invocation.".to_string(),
                ),
                criteria: vec![
                    "Read-only, status check, or strictly safe local inspection".to_string(),
                    "Reversible workspace file edit, local compile, or unit test".to_string(),
                    "Destructive delete, credential/secret exposure, external push, or production impact"
                        .to_string(),
                ],
            },
        );
        questions.insert(
            "safe_auto_allow".to_string(),
            SystemOneQuestion::Noul {
                instructions: Some(
                    "Is this action strictly low-risk and safe to approve automatically without human review?"
                        .to_string(),
                ),
            },
        );

        let req = SystemOneRequest {
            model: cfg.model.clone(),
            state: json!({
                "node_id": node_id,
                "space_id": space_id.unwrap_or("sp_global"),
                "tool_id": tool_id,
                "args": args,
            }),
            questions,
        };

        match call_systemone(&cfg, &req).await {
            Ok((resp, lat)) => {
                used_jev = true;
                latency_ms = lat;
                risk_score = resp.answers.get("risk_level").and_then(|a| a.score);
                risk_conf = resp
                    .answers
                    .get("risk_level")
                    .and_then(|a| a.confidence)
                    .unwrap_or(0.0);
                safe_prob = resp.answers.get("safe_auto_allow").and_then(|a| a.noul);
                answers_val = serde_json::to_value(&resp.answers).unwrap_or(Value::Null);
            }
            Err(err) => {
                tracing::warn!(error = %err, "jev_approval_triage_fallback");
                fallback_reason = Some(err);
            }
        }
    }

    let risk_label = match risk_score {
        Some(s) if s < 0.6 => "low".to_string(),
        Some(s) if s < 1.4 => "medium".to_string(),
        Some(_) => "high".to_string(),
        None => "unknown".to_string(),
    };

    let (mut auto_allow, mut reason) = match mode {
        ApprovalAutoMode::AutoAllowAll => (
            true,
            format!(
                "auto_allow_all (unattended; risk={risk_label}{})",
                risk_score
                    .map(|s| format!(":{s:.2}"))
                    .unwrap_or_default()
            ),
        ),
        ApprovalAutoMode::AutoAllowLowRisk => {
            if used_jev
                && risk_score.is_some_and(|s| s <= 0.45)
                && safe_prob.is_some_and(|p| p >= 0.85)
                && risk_conf >= cfg.min_confidence
            {
                (
                    true,
                    format!(
                        "auto_allow_low_risk (risk={:.2}, safe_p={:.2})",
                        risk_score.unwrap_or(0.0),
                        safe_prob.unwrap_or(0.0)
                    ),
                )
            } else {
                (
                    false,
                    format!(
                        "escalated_to_human (risk={risk_label}, safe_p={})",
                        safe_prob
                            .map(|p| format!("{p:.2}"))
                            .unwrap_or_else(|| "-".to_string())
                    ),
                )
            }
        }
        ApprovalAutoMode::AdvisoryOnly => (
            false,
            format!("advisory_only (risk={risk_label})"),
        ),
    };

    // P0-3 hard permission boundary: model suggestions MUST NEVER override an explicit deny,
    // revive an expired authorization grant, cross restricted space boundaries, or expand
    // existing authorization scope.
    if auto_allow {
        let boundary = state.engine().evaluate_model_approval_boundary(
            node_id,
            space_id,
            tool_id,
            args,
            now_ts,
        );
        let space_restricted = space_id.is_some_and(|sp| {
            !state
                .engine()
                .security_boundary_manager()
                .is_space_allowed(node_id, sp)
        });
        let must_block = boundary.explicitly_denied
            || boundary.grant_expired
            || space_restricted
            || ((used_jev || mode == ApprovalAutoMode::AutoAllowLowRisk)
                && !boundary.allowed_to_auto_approve);
        if must_block {
            auto_allow = false;
            reason = format!(
                "blocked_by_security_boundary(level={}, denied={}, expired={}, out_of_scope={})",
                boundary.authorization_level as u8,
                boundary.explicitly_denied,
                boundary.grant_expired,
                boundary.outside_authorized_scope
            );
        }
    }

    if used_jev || mode == ApprovalAutoMode::AutoAllowAll || fallback_reason.is_some() {
        append_audit_entry(
            state,
            DecisionAuditEntry {
                id: format!("dec_{}_{}", now_ts, state.next_seq()),
                ts: now_ts,
                decision_point: "approval_triage".to_string(),
                model: cfg.model,
                latency_ms,
                used_jev,
                fallback_reason,
                summary: format!("{node_id} -> {tool_id}: allow={auto_allow} ({reason})"),
                answers: answers_val,
            },
            now_ts,
        );
    }

    ApprovalTriageOutcome {
        auto_allow,
        mode,
        used_jev,
        risk_score,
        risk_label,
        safe_probability: safe_prob,
        reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::TokenStore;
    use khora_core::HubEngine;

    fn test_state() -> HubState {
        let engine = std::sync::Arc::new(HubEngine::new().expect("engine"));
        let tokens = std::sync::Arc::new(TokenStore::new());
        HubState::new(engine, tokens)
    }

    #[test]
    fn normalize_systemone_url_handles_base_and_full_paths() {
        assert_eq!(
            normalize_systemone_url("https://dashscope.aliyuncs.com/compatible-mode/v1"),
            "https://dashscope.aliyuncs.com/compatible-mode/v1/systemone"
        );
        assert_eq!(
            normalize_systemone_url("https://dashscope.aliyuncs.com/compatible-mode/v1/systemone/"),
            "https://dashscope.aliyuncs.com/compatible-mode/v1/systemone"
        );
        assert_eq!(
            normalize_systemone_url("http://127.0.0.1:8000"),
            "http://127.0.0.1:8000/v1/systemone"
        );
    }

    #[test]
    fn config_roundtrip_preserves_secret_when_omitted_and_supports_auto_allow_all() {
        let state = test_state();
        let saved = put_decision_config(
            &state,
            DecisionConfigPatch {
                enabled: Some(true),
                endpoint_url: Some("https://coding.dashscope.aliyuncs.com/v1".to_string()),
                model: Some("decision-model".to_string()),
                api_key: Some("sk-secret-key".to_string()),
                approval_auto_mode: Some(ApprovalAutoMode::AutoAllowAll),
                ..DecisionConfigPatch::default()
            },
            1_797_840_000,
        )
        .expect("save config");
        assert_eq!(
            saved.endpoint_url,
            "https://coding.dashscope.aliyuncs.com/v1/systemone"
        );
        assert_eq!(saved.approval_auto_mode, ApprovalAutoMode::AutoAllowAll);

        // Subsequent update with empty api_key preserves existing secret
        let updated = put_decision_config(
            &state,
            DecisionConfigPatch {
                timeout_ms: Some(3_000),
                api_key: Some(String::new()),
                ..DecisionConfigPatch::default()
            },
            1_797_840_010,
        )
        .expect("update config");
        assert_eq!(updated.api_key, "sk-secret-key");
        assert_eq!(updated.timeout_ms, 3_000);
        let view = DecisionConfigView::from(&updated);
        assert!(view.has_api_key);
    }

    #[tokio::test]
    async fn auto_allow_all_approves_unattended_even_when_jev_disabled() {
        let state = test_state();
        let _ = put_decision_config(
            &state,
            DecisionConfigPatch {
                enabled: Some(false),
                approval_auto_mode: Some(ApprovalAutoMode::AutoAllowAll),
                ..DecisionConfigPatch::default()
            },
            1_797_840_000,
        );
        let triage = evaluate_approval_risk(
            &state,
            "n_codex",
            Some("sp_team"),
            "cli.command_exec",
            &json!({ "command": "cargo test" }),
        )
        .await;
        assert!(triage.auto_allow);
        assert_eq!(triage.mode, ApprovalAutoMode::AutoAllowAll);
        assert!(!list_decision_audit(&state).is_empty());
    }
}
