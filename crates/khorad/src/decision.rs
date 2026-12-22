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

use khora_core::{PatchSubtaskRequest, SYSTEM_DECISION_ENGINE_ACTOR_ID};
use khora_proto::{
    ErrCode, GoalStatus, LifecycleState, MemTier, OpCode, ReasoningEffort, SubtaskStatus,
    UsageStats,
};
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
    #[serde(default = "default_true")]
    pub enable_subtask_matching: bool,
    #[serde(default = "default_true")]
    pub enable_memory_admission: bool,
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
            enable_subtask_matching: true,
            enable_memory_admission: true,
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
    pub enable_subtask_matching: bool,
    pub enable_memory_admission: bool,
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
            enable_subtask_matching: cfg.enable_subtask_matching,
            enable_memory_admission: cfg.enable_memory_admission,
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
    pub enable_subtask_matching: Option<bool>,
    pub enable_memory_admission: Option<bool>,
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
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub answer_type: Option<String>,
    #[serde(
        default,
        alias = "probability",
        skip_serializing_if = "Option::is_none"
    )]
    pub noul: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probabilities: Option<Value>,
    /// Accepts either a JSON array (`["a", "b"]`) or an indexed object (`{"0": "a", "1": "b"}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legend: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SystemOneResponse {
    #[serde(default, alias = "request_id")]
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
    if let Some(v) = patch.enable_subtask_matching {
        cfg.enable_subtask_matching = v;
    }
    if let Some(v) = patch.enable_memory_admission {
        cfg.enable_memory_admission = v;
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

/// Extracts normalized [`UsageStats`] from any Generic System One provider's `usage` object
/// (supporting Bailian `input_tokens`, OpenAI `prompt_tokens`/`completion_tokens`, and cached fields).
#[must_use]
pub fn extract_systemone_usage(usage_val: Option<&Value>, latency_ms: u64) -> UsageStats {
    let mut in_tokens = 0u64;
    let mut cached_in_tokens = 0u64;
    let mut out_tokens = 0u64;
    if let Some(obj) = usage_val.and_then(Value::as_object) {
        in_tokens = obj
            .get("input_tokens")
            .or_else(|| obj.get("prompt_tokens"))
            .or_else(|| obj.get("in_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        out_tokens = obj
            .get("output_tokens")
            .or_else(|| obj.get("completion_tokens"))
            .or_else(|| obj.get("out_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        cached_in_tokens = obj
            .get("cached_tokens")
            .or_else(|| obj.get("cached_input_tokens"))
            .or_else(|| obj.get("cached_in_tokens"))
            .and_then(Value::as_u64)
            .or_else(|| {
                obj.get("prompt_tokens_details")
                    .and_then(Value::as_object)
                    .and_then(|d| d.get("cached_tokens"))
                    .and_then(Value::as_u64)
            })
            .unwrap_or(0);
        if in_tokens == 0
            && out_tokens == 0
            && let Some(total) = obj.get("total_tokens").and_then(Value::as_u64)
        {
            in_tokens = total;
        }
    }
    UsageStats {
        in_tokens,
        cached_in_tokens,
        out_tokens,
        latency_ms,
    }
}

/// Executes a Generic System One call and records its token/latency consumption under the
/// engine infrastructure service actor (`sys_decision_engine`), never as an Agent node.
async fn call_systemone_tracked(
    state: &HubState,
    cfg: &DecisionEngineConfig,
    req: &SystemOneRequest,
    decision_point: &str,
    now_ts: i64,
) -> Result<(SystemOneResponse, u64), String> {
    let (resp, latency_ms) = call_systemone(cfg, req).await?;
    let usage = extract_systemone_usage(resp.usage.as_ref(), latency_ms);
    let effective_model = if resp.model.trim().is_empty() {
        cfg.model.as_str()
    } else {
        resp.model.as_str()
    };
    let call_id = format!("jev_{}_{}", now_ts, state.next_seq());
    let _ = state.engine().record_system_service_usage(
        SYSTEM_DECISION_ENGINE_ACTOR_ID,
        &call_id,
        effective_model,
        "decision_engine",
        decision_point,
        usage,
        now_ts,
    );
    Ok((resp, latency_ms))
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
        state: json!("Please fix the WebSocket reconnect timeout bug in Rust and add a unit test."),
        questions,
    };

    let now_ts = state.now_ts();
    match call_systemone_tracked(state, &cfg, &req, "connectivity_test", now_ts).await {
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

fn compact_dialogue_excerpt(raw: &str, max_chars: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = collapsed.chars().take(max_chars).collect();
    if collapsed.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

/// Collects compact recent dialogue turns and the most recently active agent node in `space_id`
/// so follow-up messages (e.g. "what about the points you raised?") preserve conversational continuity.
fn collect_recent_dialogue_context(
    state: &HubState,
    space_id: Option<&str>,
    now_ts: i64,
) -> (Vec<Value>, Option<String>, Option<i64>) {
    const MAX_CONTEXT_TURNS: usize = 4;
    const CONTINUITY_WINDOW_SEC: i64 = 1_800;
    let events = state
        .engine()
        .recent_dialogue_events(space_id, 24)
        .unwrap_or_default();
    let mut turns: Vec<Value> = Vec::new();
    let mut last_active_node: Option<String> = None;
    let mut last_reply_age_sec: Option<i64> = None;

    for ev in events {
        let age_sec = now_ts.saturating_sub(ev.ts).max(0);
        match ev.op {
            OpCode::ClientInput => {
                let text = ev
                    .payload
                    .get("content")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if text.is_empty()
                    || text.starts_with("[sensory")
                    || text.starts_with("[world_stimulus")
                    || text.contains("\"world_rule\":\"sensory_stimulus\"")
                {
                    continue;
                }
                let target = ev
                    .payload
                    .get("target_node_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                turns.push(json!({
                    "role": "user",
                    "actor_id": ev.actor_id,
                    "target_node": target,
                    "age_sec": age_sec,
                    "text": compact_dialogue_excerpt(text, 220),
                }));
            }
            OpCode::TurnDone => {
                if ev.payload.get("service_kind").is_some() {
                    continue;
                }
                let text = ev
                    .payload
                    .get("output")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if text.is_empty() {
                    continue;
                }
                if age_sec <= CONTINUITY_WINDOW_SEC {
                    last_active_node = Some(ev.actor_id.clone());
                    last_reply_age_sec = Some(age_sec);
                }
                turns.push(json!({
                    "role": "agent",
                    "actor_id": ev.actor_id,
                    "age_sec": age_sec,
                    "text": compact_dialogue_excerpt(text, 260),
                }));
            }
            _ => {}
        }
    }

    if turns.len() > MAX_CONTEXT_TURNS {
        let start = turns.len() - MAX_CONTEXT_TURNS;
        turns = turns.split_off(start);
    }
    (turns, last_active_node, last_reply_age_sec)
}

/// Decision Point 1: Classifies inbound message intent, picks the best online specialist node,
/// and estimates effort level in a single `/v1/systemone` call.
pub async fn decide_inbound_route(
    state: &HubState,
    space_id: Option<&str>,
    user_text: &str,
    attachment_count: usize,
) -> Option<InboundRouteDecision> {
    let cfg = get_decision_config(state);
    if !cfg.enabled || !cfg.enable_inbound_routing {
        return None;
    }
    let now_ts = state.now_ts();
    let (recent_dialogue, last_active_node, last_reply_age_sec) =
        collect_recent_dialogue_context(state, space_id, now_ts);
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
        let display_name = state
            .engine()
            .get_node_display_name(&n.node_id)
            .unwrap_or_else(|| n.node_id.clone());
        let desc = format!(
            "name={display_name}; state={state_label}; model={model}; capabilities={cap_note}; role={essence}"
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
                    "Choose the best online agent node based on role, capabilities, idle availability, and conversation continuity. If user_message is a direct follow-up, continuation, or pronoun reference (e.g. 'what you mentioned', 'those points', 'continue') to last_active_node's recent reply in recent_dialogue and last_active_node is available, strongly prefer last_active_node unless the user clearly switches to another specialist's domain."
                        .to_string(),
                ),
                criteria: node_criteria.clone(),
            },
        );
    }
    questions.insert(
        "effort_level".to_string(),
        SystemOneQuestion::Score {
            instructions: Some(
                "Rate the reasoning effort needed to handle this message.".to_string(),
            ),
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
            "last_active_node": last_active_node,
            "last_reply_age_sec": last_reply_age_sec,
            "recent_dialogue": recent_dialogue,
        }),
        questions,
    };

    match call_systemone_tracked(state, &cfg, &req, "inbound_route", now_ts).await {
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
            instructions: Some(
                "Does this handoff sequence require human intervention?".to_string(),
            ),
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
    match call_systemone_tracked(state, &cfg, &req, "handoff_supervision", now_ts).await {
        Ok((resp, latency_ms)) => {
            let loop_p = resp
                .answers
                .get("is_unproductive_loop")
                .and_then(|a| a.noul);
            let human_p = resp
                .answers
                .get("needs_human_intervention")
                .and_then(|a| a.noul);
            let act_ans = resp.answers.get("recommended_action");
            let act_conf = act_ans.and_then(|a| a.confidence).unwrap_or(0.0);
            let act_str = act_ans.and_then(|a| a.choice.as_deref()).unwrap_or("");

            let action = if act_conf >= cfg.min_confidence {
                match act_str {
                    "allow_continue" if loop_p.unwrap_or(0.0) < 0.55 => {
                        HandoffAction::AllowContinue
                    }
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

        match call_systemone_tracked(state, &cfg, &req, "approval_triage", now_ts).await {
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
                risk_score.map(|s| format!(":{s:.2}")).unwrap_or_default()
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
        ApprovalAutoMode::AdvisoryOnly => (false, format!("advisory_only (risk={risk_label})")),
    };

    // P0-3 hard permission boundary: model suggestions MUST NEVER override an explicit deny,
    // revive an expired authorization grant, cross restricted space boundaries, authorize unlisted
    // tools, expand a SecurityTier::Allowlist scope, or escalate past an explicit node security
    // boundary (`forbid_model_escalation: true`). When no explicit node boundary restricts model
    // escalation and the node is in `RequireApproval`, System One (`AutoAllowLowRisk`) may still
    // triage declared `approval_required_tools`.
    if auto_allow {
        let boundary = state
            .engine()
            .evaluate_model_approval_boundary(node_id, space_id, tool_id, args, now_ts);
        let space_restricted = space_id.is_some_and(|sp| {
            !state
                .engine()
                .security_boundary_manager()
                .is_space_allowed(node_id, sp)
        });
        let has_explicit_boundary = state
            .engine()
            .security_boundary_manager()
            .has_explicit_policy(node_id);
        let node_tier = state
            .engine()
            .get_node_security_policy(node_id)
            .map(|p| p.tier)
            .unwrap_or(khora_proto::SecurityTier::RequireApproval);
        let scope_escalation_blocked = match boundary.authorization_level {
            khora_core::ToolAuthorizationLevel::Unauthorized => true,
            khora_core::ToolAuthorizationLevel::ApprovalRequired => {
                has_explicit_boundary || node_tier == khora_proto::SecurityTier::Allowlist
            }
            _ => !boundary.allowed_to_auto_approve,
        };
        let must_block = boundary.explicitly_denied
            || boundary.grant_expired
            || space_restricted
            || ((used_jev || mode == ApprovalAutoMode::AutoAllowLowRisk)
                && scope_escalation_blocked);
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

#[derive(Debug, Clone)]
pub struct MemoryAdmissionOutcome {
    pub used_jev: bool,
    pub worth_probability: Option<f64>,
    pub importance_score: Option<f64>,
    pub suggested_importance: Option<f32>,
    pub suggested_tier: Option<MemTier>,
}

/// Pre-creation specialist owner & complexity selector used by `POST /v1/goals/{id}/subtasks`
/// when `owner_node_id` is omitted, ensuring JEV matches the right specialist before immediate dispatch.
pub async fn pick_subtask_owner(
    state: &HubState,
    goal_id: &str,
    subtask_content: &str,
    required_caps: &[String],
) -> Option<(String, Option<ReasoningEffort>)> {
    let cfg = get_decision_config(state);
    if !cfg.enabled || !cfg.enable_subtask_matching {
        return None;
    }
    let all_nodes = state.engine().list_nodes().ok()?;
    let mut candidates = BTreeMap::new();
    for n in all_nodes {
        if matches!(
            n.lifecycle_state,
            LifecycleState::Offline | LifecycleState::Blocked | LifecycleState::Offboarded
        ) || !state.is_node_connected(&n.node_id)
        {
            continue;
        }
        let st_lbl = match n.lifecycle_state {
            LifecycleState::Idle => "idle",
            LifecycleState::Busy => "busy",
            LifecycleState::Sleeping => "sleeping",
            _ => "other",
        };
        let cap = n.capability_note.as_deref().unwrap_or("").trim();
        let essence: String = n.core_payload.essence.chars().take(160).collect();
        candidates.insert(
            n.node_id,
            format!("state={st_lbl}; capabilities={cap}; role={essence}"),
        );
    }
    if candidates.len() < 2 {
        return None;
    }

    let mut questions = BTreeMap::new();
    questions.insert(
        "best_node".to_string(),
        SystemOneQuestion::Choice {
            instructions: Some(
                "Select the best online specialist agent to own this new goal subtask.".to_string(),
            ),
            criteria: candidates.clone(),
        },
    );
    questions.insert(
        "complexity".to_string(),
        SystemOneQuestion::Score {
            instructions: Some("Rate the engineering complexity of this subtask.".to_string()),
            criteria: vec![
                "Simple quick check or minor update".to_string(),
                "Standard multi-step implementation or test".to_string(),
                "Complex architecture, kernel change, or deep debugging".to_string(),
            ],
        },
    );
    let req = SystemOneRequest {
        model: cfg.model.clone(),
        state: json!({
            "goal_id": goal_id,
            "role": "owner",
            "subtask_content": subtask_content,
            "required_caps": required_caps,
        }),
        questions,
    };

    let now_ts = state.now_ts();
    match call_systemone_tracked(state, &cfg, &req, "subtask_owner_pick", now_ts).await {
        Ok((resp, latency_ms)) => {
            let best_ans = resp.answers.get("best_node");
            let conf = best_ans.and_then(|a| a.confidence).unwrap_or(0.0);
            let picked = best_ans
                .and_then(|a| a.choice.clone())
                .filter(|nid| candidates.contains_key(nid) && conf >= cfg.min_confidence);
            let eff = resp
                .answers
                .get("complexity")
                .and_then(|a| a.score)
                .map(|s| {
                    if s < 0.6 {
                        ReasoningEffort::Low
                    } else if s < 1.4 {
                        ReasoningEffort::Medium
                    } else {
                        ReasoningEffort::High
                    }
                });
            append_audit_entry(
                state,
                DecisionAuditEntry {
                    id: format!("dec_{}_{}", now_ts, state.next_seq()),
                    ts: now_ts,
                    decision_point: "subtask_matching".to_string(),
                    model: cfg.model,
                    latency_ms,
                    used_jev: true,
                    fallback_reason: if picked.is_none() {
                        Some(format!("confidence_below_{:.2}", cfg.min_confidence))
                    } else {
                        None
                    },
                    summary: format!(
                        "{goal_id} (new subtask owner) -> {}({conf:.2})",
                        picked.as_deref().unwrap_or("fallback")
                    ),
                    answers: serde_json::to_value(&resp.answers).unwrap_or(Value::Null),
                },
                now_ts,
            );
            picked.map(|nid| (nid, eff))
        }
        Err(err) => {
            tracing::warn!(error = %err, goal_id = %goal_id, "jev_pick_subtask_owner_fallback");
            None
        }
    }
}

/// Decision Point 4: Semantically matches unassigned Ready subtasks (owner) and InReview subtasks
/// (independent verifier != owner) to the best online specialist node before Goal board sweeps.
pub async fn suggest_and_assign_goal_subtasks(
    state: &HubState,
    target_goal_id: Option<&str>,
) -> usize {
    let cfg = get_decision_config(state);
    if !cfg.enabled || !cfg.enable_subtask_matching {
        return 0;
    }
    let Ok(all_goals) = state.engine().list_goals(None) else {
        return 0;
    };
    let Ok(all_nodes) = state.engine().list_nodes() else {
        return 0;
    };

    let online_nodes: Vec<(String, String)> = all_nodes
        .into_iter()
        .filter(|n| {
            !matches!(
                n.lifecycle_state,
                LifecycleState::Offline | LifecycleState::Blocked | LifecycleState::Offboarded
            ) && state.is_node_connected(&n.node_id)
        })
        .map(|n| {
            let st_lbl = match n.lifecycle_state {
                LifecycleState::Idle => "idle",
                LifecycleState::Busy => "busy",
                LifecycleState::Sleeping => "sleeping",
                _ => "other",
            };
            let cap = n.capability_note.as_deref().unwrap_or("").trim();
            let essence: String = n.core_payload.essence.chars().take(160).collect();
            let desc = format!("state={st_lbl}; capabilities={cap}; role={essence}");
            (n.node_id, desc)
        })
        .collect();
    if online_nodes.len() < 2 {
        return 0;
    }

    let mut assigned = 0usize;
    let now_ts = state.now_ts();
    for g in all_goals {
        if g.status != GoalStatus::Active {
            continue;
        }
        if let Some(tid) = target_goal_id
            && g.goal_id != tid
        {
            continue;
        }
        let Ok(bundle) = state.engine().get_goal_with_subtasks(&g.goal_id) else {
            continue;
        };
        for st in bundle.subtasks {
            let need_owner = st.status == SubtaskStatus::Ready && st.owner_node_id.is_none();
            let need_verifier = st.status == SubtaskStatus::InReview
                && st.verifier_node_id.is_none()
                && st.owner_node_id.is_some();
            if !need_owner && !need_verifier {
                continue;
            }
            let exclude_owner = if need_verifier {
                st.owner_node_id.as_deref()
            } else {
                None
            };
            let mut candidates = BTreeMap::new();
            for (nid, desc) in &online_nodes {
                if exclude_owner.is_some_and(|ex| ex == nid.as_str()) {
                    continue;
                }
                candidates.insert(nid.clone(), desc.clone());
            }
            if candidates.len() < 2 {
                continue;
            }

            let role_label = if need_owner {
                "owner"
            } else {
                "independent_verifier"
            };
            let mut questions = BTreeMap::new();
            questions.insert(
                "best_node".to_string(),
                SystemOneQuestion::Choice {
                    instructions: Some(format!(
                        "Select the best online specialist agent to act as {role_label} for this subtask."
                    )),
                    criteria: candidates.clone(),
                },
            );
            if need_owner {
                questions.insert(
                    "complexity".to_string(),
                    SystemOneQuestion::Score {
                        instructions: Some(
                            "Rate the engineering complexity of this subtask.".to_string(),
                        ),
                        criteria: vec![
                            "Simple quick check or minor update".to_string(),
                            "Standard multi-step implementation or test".to_string(),
                            "Complex architecture, kernel change, or deep debugging".to_string(),
                        ],
                    },
                );
            }
            let req = SystemOneRequest {
                model: cfg.model.clone(),
                state: json!({
                    "goal_id": g.goal_id,
                    "goal_objective": g.objective,
                    "subtask_id": st.subtask_id,
                    "role": role_label,
                    "subtask_content": st.content,
                    "required_caps": st.required_caps,
                    "owner_node_id": st.owner_node_id,
                }),
                questions,
            };

            match call_systemone_tracked(state, &cfg, &req, "subtask_matching", now_ts).await {
                Ok((resp, latency_ms)) => {
                    let best_ans = resp.answers.get("best_node");
                    let conf = best_ans.and_then(|a| a.confidence).unwrap_or(0.0);
                    let picked = best_ans
                        .and_then(|a| a.choice.clone())
                        .filter(|nid| candidates.contains_key(nid) && conf >= cfg.min_confidence);
                    let comp_score = resp.answers.get("complexity").and_then(|a| a.score);
                    let eff = comp_score.map(|s| {
                        if s < 0.6 {
                            ReasoningEffort::Low
                        } else if s < 1.4 {
                            ReasoningEffort::Medium
                        } else {
                            ReasoningEffort::High
                        }
                    });

                    if let Some(ref nid) = picked {
                        let patch = PatchSubtaskRequest {
                            owner_node_id: if need_owner { Some(nid.clone()) } else { None },
                            verifier_node_id: if need_verifier {
                                Some(nid.clone())
                            } else {
                                None
                            },
                            reasoning_effort: if need_owner { eff } else { None },
                            ..PatchSubtaskRequest::default()
                        };
                        if let Ok((_, sweep)) = state.engine().patch_subtask(
                            "jev_decision",
                            &st.subtask_id,
                            patch,
                            now_ts,
                        ) {
                            state.forward_handoffs(&sweep.dispatches);
                            assigned = assigned.saturating_add(1);
                        }
                    }
                    append_audit_entry(
                        state,
                        DecisionAuditEntry {
                            id: format!("dec_{}_{}", now_ts, state.next_seq()),
                            ts: now_ts,
                            decision_point: "subtask_matching".to_string(),
                            model: cfg.model.clone(),
                            latency_ms,
                            used_jev: true,
                            fallback_reason: if picked.is_none() {
                                Some(format!("confidence_below_{:.2}", cfg.min_confidence))
                            } else {
                                None
                            },
                            summary: format!(
                                "{} ({role_label}) -> {}({conf:.2})",
                                st.subtask_id,
                                picked.as_deref().unwrap_or("fallback")
                            ),
                            answers: serde_json::to_value(&resp.answers).unwrap_or(Value::Null),
                        },
                        now_ts,
                    );
                }
                Err(err) => {
                    tracing::warn!(error = %err, subtask_id = %st.subtask_id, "jev_subtask_matching_fallback");
                    append_audit_entry(
                        state,
                        DecisionAuditEntry {
                            id: format!("dec_{}_{}", now_ts, state.next_seq()),
                            ts: now_ts,
                            decision_point: "subtask_matching".to_string(),
                            model: cfg.model.clone(),
                            latency_ms: 0,
                            used_jev: false,
                            fallback_reason: Some(err.clone()),
                            summary: format!("{} fallback ({err})", st.subtask_id),
                            answers: Value::Null,
                        },
                        now_ts,
                    );
                }
            }
        }
    }
    assigned
}

/// Decision Point 5: Calibrates memory importance and tier (`Hot` / `Warm` / `ColdArchive`)
/// on autonomous memory writes to keep active recall crisp while never silently dropping records.
pub async fn evaluate_memory_admission(
    state: &HubState,
    author_id: &str,
    summary: &str,
    entity_ids: &[String],
) -> MemoryAdmissionOutcome {
    let cfg = get_decision_config(state);
    if !cfg.enabled || !cfg.enable_memory_admission {
        return MemoryAdmissionOutcome {
            used_jev: false,
            worth_probability: None,
            importance_score: None,
            suggested_importance: None,
            suggested_tier: None,
        };
    }

    let mut questions = BTreeMap::new();
    questions.insert(
        "worth_persisting".to_string(),
        SystemOneQuestion::Noul {
            instructions: Some(
                "Is this memory a durable, reusable lesson, preference, or engineering fact worth active recall?"
                    .to_string(),
            ),
        },
    );
    questions.insert(
        "importance_tier".to_string(),
        SystemOneQuestion::Score {
            instructions: Some("Classify the long-term memory tier for this entry.".to_string()),
            criteria: vec![
                "Ephemeral chatter, one-off status log, or low-value noise (ColdArchive)"
                    .to_string(),
                "Useful contextual note or intermediate technical fact (Warm)".to_string(),
                "Core architecture invariant, user rule, or critical lesson (Hot)".to_string(),
            ],
        },
    );

    let req = SystemOneRequest {
        model: cfg.model.clone(),
        state: json!({
            "author_id": author_id,
            "summary": summary,
            "entity_ids": entity_ids,
        }),
        questions,
    };

    let now_ts = state.now_ts();
    match call_systemone_tracked(state, &cfg, &req, "memory_admission", now_ts).await {
        Ok((resp, latency_ms)) => {
            let worth_p = resp.answers.get("worth_persisting").and_then(|a| a.noul);
            let tier_score = resp.answers.get("importance_tier").and_then(|a| a.score);
            let tier_conf = resp
                .answers
                .get("importance_tier")
                .and_then(|a| a.confidence)
                .unwrap_or(0.0);

            let (suggested_tier, suggested_importance) = if tier_conf >= cfg.min_confidence {
                let s = tier_score.unwrap_or(1.0);
                let w = worth_p.unwrap_or(0.5);
                if w < 0.30 || s < 0.55 {
                    (Some(MemTier::ColdArchive), Some(0.25_f32))
                } else if s < 1.35 {
                    (Some(MemTier::Warm), Some(0.62_f32))
                } else {
                    (Some(MemTier::Hot), Some(0.90_f32))
                }
            } else {
                (None, None)
            };

            append_audit_entry(
                state,
                DecisionAuditEntry {
                    id: format!("dec_{}_{}", now_ts, state.next_seq()),
                    ts: now_ts,
                    decision_point: "memory_admission".to_string(),
                    model: cfg.model,
                    latency_ms,
                    used_jev: true,
                    fallback_reason: None,
                    summary: format!(
                        "{author_id}: worth_p={:.2} score={:.2} -> tier={:?}",
                        worth_p.unwrap_or(0.0),
                        tier_score.unwrap_or(0.0),
                        suggested_tier
                    ),
                    answers: serde_json::to_value(&resp.answers).unwrap_or(Value::Null),
                },
                now_ts,
            );
            MemoryAdmissionOutcome {
                used_jev: true,
                worth_probability: worth_p,
                importance_score: tier_score,
                suggested_importance,
                suggested_tier,
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "jev_memory_admission_fallback");
            append_audit_entry(
                state,
                DecisionAuditEntry {
                    id: format!("dec_{}_{}", now_ts, state.next_seq()),
                    ts: now_ts,
                    decision_point: "memory_admission".to_string(),
                    model: cfg.model,
                    latency_ms: 0,
                    used_jev: false,
                    fallback_reason: Some(err.clone()),
                    summary: format!("Fallback to default memory write ({err})"),
                    answers: Value::Null,
                },
                now_ts,
            );
            MemoryAdmissionOutcome {
                used_jev: false,
                worth_probability: None,
                importance_score: None,
                suggested_importance: None,
                suggested_tier: None,
            }
        }
    }
}

/// Outcome of System One (JEV) arbitration on a Round 2+ re-verification rejection impasse.
#[derive(Debug, Clone)]
pub struct VerifyImpasseOutcome {
    pub used_jev: bool,
    pub convert_to_conditional_approve: bool,
    pub summary: String,
    pub followup_note: Option<String>,
}

/// Decision Point 6: Re-Verification Impasse Arbiter.
/// Triggered ONLY when a verifier attempts to reject a subtask on Round 2+ (`st.retries >= 1`).
/// Distinguishes genuine unfixed P0 blockers from moving-goalpost edge-case scope creep so
/// autonomous delivery pipelines never deadlock indefinitely.
pub async fn evaluate_verification_impasse(
    state: &HubState,
    subtask: &khora_proto::SubtaskRecord,
    verifier_id: &str,
    reject_feedback: &str,
) -> VerifyImpasseOutcome {
    let cfg = get_decision_config(state);
    if !cfg.enabled {
        return VerifyImpasseOutcome {
            used_jev: false,
            convert_to_conditional_approve: false,
            summary: "decision_engine_disabled".to_string(),
            followup_note: None,
        };
    }

    let now_ts = state.now_ts();
    let verify_round = subtask.retries.saturating_add(1);
    let mut questions = BTreeMap::new();
    questions.insert(
        "impasse_verdict".to_string(),
        SystemOneQuestion::Choice {
            instructions: Some(
                "A verifier is rejecting a subtask on Round 2+ re-verification. Determine whether the original frozen blockers remain unfixed (must reject) OR whether the original blockers & core regressions passed and the rejection relies on newly invented edge-case probes (should conditionally approve mainline and log follow-ups)."
                    .to_string(),
            ),
            criteria: BTreeMap::from([
                (
                    "genuine_blocker_unfixed".to_string(),
                    "Core acceptance criteria or previous round defects remain broken, or core tests failed; MUST keep rejection".to_string(),
                ),
                (
                    "scope_creep_conditional_approve".to_string(),
                    "Previous round defects are fixed and core regressions pass, while rejection adds new edge-case probes; SHOULD conditionally approve to unblock delivery and record remaining items as non-blocking follow-ups".to_string(),
                ),
            ]),
        },
    );
    questions.insert(
        "should_unblock_mainline".to_string(),
        SystemOneQuestion::Noul {
            instructions: Some(
                "Should the hub unblock downstream delivery now via conditional approval while tracking remaining edge cases as non-blocking follow-ups?"
                    .to_string(),
            ),
        },
    );

    let req = SystemOneRequest {
        model: cfg.model.clone(),
        state: json!({
            "goal_id": subtask.goal_id,
            "subtask_id": subtask.subtask_id,
            "verify_round": verify_round,
            "max_retries": subtask.max_retries,
            "owner_node_id": subtask.owner_node_id,
            "verifier_node_id": verifier_id,
            "previous_feedback": subtask.last_feedback.as_deref().map(|s| compact_dialogue_excerpt(s, 700)),
            "author_result_summary": subtask.result_summary.as_deref().map(|s| compact_dialogue_excerpt(s, 700)),
            "new_rejection_feedback": compact_dialogue_excerpt(reject_feedback, 900),
        }),
        questions,
    };

    match call_systemone_tracked(state, &cfg, &req, "verify_impasse_arbiter", now_ts).await {
        Ok((resp, latency_ms)) => {
            let choice = resp
                .answers
                .get("impasse_verdict")
                .and_then(|a| a.choice.as_deref());
            let conf = resp
                .answers
                .get("impasse_verdict")
                .and_then(|a| a.confidence)
                .unwrap_or(0.0);
            let unblock_prob = resp
                .answers
                .get("should_unblock_mainline")
                .and_then(|a| a.noul)
                .unwrap_or(0.0);

            let is_scope_creep = choice.is_some_and(|c| {
                let low = c.trim().to_ascii_lowercase();
                low == "1" || low.starts_with("scope_creep")
            });
            let convert = is_scope_creep && conf >= cfg.min_confidence && unblock_prob >= 0.72;
            let summary = if convert {
                format!(
                    "round={verify_round} arbitrated -> conditional_approve_with_followups (conf={conf:.2}, unblock_p={unblock_prob:.2})"
                )
            } else {
                format!(
                    "round={verify_round} arbitrated -> confirm_reject (choice={choice:?}, conf={conf:.2}, unblock_p={unblock_prob:.2})"
                )
            };

            append_audit_entry(
                state,
                DecisionAuditEntry {
                    id: format!("dec_{}_{}", now_ts, state.next_seq()),
                    ts: now_ts,
                    decision_point: "verify_impasse_arbiter".to_string(),
                    model: cfg.model,
                    latency_ms,
                    used_jev: true,
                    fallback_reason: None,
                    summary: format!(
                        "{} / {} (by {verifier_id}): {summary}",
                        subtask.goal_id, subtask.subtask_id
                    ),
                    answers: serde_json::to_value(&resp.answers).unwrap_or(Value::Null),
                },
                now_ts,
            );

            VerifyImpasseOutcome {
                used_jev: true,
                convert_to_conditional_approve: convert,
                summary,
                followup_note: if convert {
                    Some(format!(
                        "[Round {verify_round} verifier follow-ups by {verifier_id}] {}",
                        compact_dialogue_excerpt(reject_feedback, 520)
                    ))
                } else {
                    None
                },
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "jev_verify_impasse_arbiter_fallback");
            VerifyImpasseOutcome {
                used_jev: false,
                convert_to_conditional_approve: false,
                summary: format!("arbiter_fallback ({err})"),
                followup_note: None,
            }
        }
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
    fn parses_systemone_response_with_map_or_array_legend() {
        let map_legend_json = r#"{
            "model": "decision-model",
            "request_id": "a57dc1ea-2f0f-9090-82ad-2b9dcd1e440b",
            "answers": {
                "complexity": {
                    "type": "score",
                    "score": 1.0156,
                    "confidence": 0.8547,
                    "legend": {"0": "Simple", "1": "Standard", "2": "Complex"}
                },
                "is_engineering_task": {
                    "type": "noul",
                    "noul": 0.94
                },
                "route_target": {
                    "type": "choice",
                    "choice": "coder_agent",
                    "confidence": 0.97
                }
            }
        }"#;
        let parsed: SystemOneResponse =
            serde_json::from_str(map_legend_json).expect("parse map legend");
        assert_eq!(parsed.id, "a57dc1ea-2f0f-9090-82ad-2b9dcd1e440b");
        assert_eq!(
            parsed.answers["route_target"].choice.as_deref(),
            Some("coder_agent")
        );
        assert!(parsed.answers["complexity"].score.unwrap_or(0.0) > 1.0);
        assert!(parsed.answers["is_engineering_task"].noul.unwrap_or(0.0) > 0.9);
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
