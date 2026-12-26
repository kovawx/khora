//! Batched sleep consolidation (`FeatureFlags::SLEEP_CONSOLIDATION`):
//! pluggable `SleepConsolidator` trait plus a 0-Token deterministic `RuleConsolidator` default.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::fmt;
use std::time::Duration;

use khora_proto::{ErrCode, EventLogRecord, MemScope, MemTier, MemoryCard, OpCode};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::embeddings::post_json_sync;

const DEFAULT_MAX_SUMMARY_CHARS: usize = 240;
const DEFAULT_MAX_EVENTS_PER_CARD: usize = 8;
const DEFAULT_CONSOLIDATED_IMPORTANCE: f32 = 0.65;
const MAX_SNIPPET_CHARS: usize = 64;
const MAX_ENTITIES_PER_CARD: usize = 8;
const MAX_CARDS_PER_LLM_BATCH: usize = 8;
/// Default HTTP timeout for optional background sleep consolidation requests (15 seconds).
pub const DEFAULT_CONSOLIDATOR_TIMEOUT_MS: u64 = 15_000;

/// Pluggable sleep-time event consolidation engine.
///
/// Implementations distill a batch of raw `EventLogRecord`s for `node_id` into compact
/// traceable `Private` `MemoryCard`s when the node enters `LifecycleState::Sleeping (5)`.
pub trait SleepConsolidator: Send + Sync {
    fn consolidate(
        &self,
        node_id: &str,
        events: &[EventLogRecord],
        now_ts: i64,
    ) -> Result<Vec<MemoryCard>, ErrCode>;
}

/// Deterministic 0-Token rule-based sleep consolidator (zero LLM calls).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RuleConsolidator {
    pub max_summary_chars: usize,
    pub max_events_per_card: usize,
    pub default_importance: f32,
}

impl Default for RuleConsolidator {
    fn default() -> Self {
        Self {
            max_summary_chars: DEFAULT_MAX_SUMMARY_CHARS,
            max_events_per_card: DEFAULT_MAX_EVENTS_PER_CARD,
            default_importance: DEFAULT_CONSOLIDATED_IMPORTANCE,
        }
    }
}

impl SleepConsolidator for RuleConsolidator {
    fn consolidate(
        &self,
        node_id: &str,
        events: &[EventLogRecord],
        now_ts: i64,
    ) -> Result<Vec<MemoryCard>, ErrCode> {
        if node_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }

        // Group relevant TurnDone (204) / ClientInput (201) events deterministically by space_id.
        let mut grouped: BTreeMap<Option<String>, Vec<(&EventLogRecord, String)>> = BTreeMap::new();
        for (ev, snippet) in extract_consolidatable_snippets(events) {
            grouped
                .entry(ev.space_id.clone())
                .or_default()
                .push((ev, snippet));
        }

        let batch_size = self.max_events_per_card.max(1);
        let summary_cap = self.max_summary_chars.max(16);
        let importance = self.default_importance.clamp(0.0, 1.0);
        let mut cards = Vec::new();

        for (space_id, items) in grouped {
            for chunk in items.chunks(batch_size) {
                let mut source_event_ids = Vec::with_capacity(chunk.len());
                let mut snippets = Vec::with_capacity(chunk.len());
                let mut entity_ids: Vec<String> = Vec::new();

                if let Some(ref sp) = space_id
                    && !sp.trim().is_empty()
                {
                    push_unique_bounded(&mut entity_ids, sp, MAX_ENTITIES_PER_CARD);
                }

                for (ev, snippet) in chunk {
                    if !source_event_ids.contains(&ev.event_id) {
                        source_event_ids.push(ev.event_id.clone());
                    }
                    snippets.push(snippet.as_str());

                    if let Some(turn_id) = ev.payload.get("turn_id").and_then(|v| v.as_str()) {
                        push_unique_bounded(&mut entity_ids, turn_id, MAX_ENTITIES_PER_CARD);
                    }
                    if ev.actor_id != node_id
                        && !matches!(
                            ev.actor_id.as_str(),
                            "world_stimulus" | "admin_0" | "operator" | "system" | "console"
                        )
                        && !ev.actor_id.starts_with("admin_")
                    {
                        push_unique_bounded(&mut entity_ids, &ev.actor_id, MAX_ENTITIES_PER_CARD);
                    }
                }

                let joined = snippets.join("; ");
                let summary = truncate_chars(&joined, summary_cap);
                if summary.trim().is_empty() {
                    continue;
                }

                cards.push(MemoryCard {
                    card_id: String::new(),
                    mem_scope: MemScope::Private,
                    owner_id: node_id.to_string(),
                    mem_tier: MemTier::Hot,
                    pinned: false,
                    summary,
                    entity_ids,
                    source_event_ids,
                    importance,
                    heat_score: importance,
                    recall_count: 0,
                    created_at: now_ts,
                    last_recalled_at: now_ts,
                });
            }
        }

        Ok(cards)
    }
}

/// Configuration for optional [`OpenAiCompatConsolidator`] loaded from `KHORA_CONSOLIDATOR_*`.
#[derive(Clone, PartialEq, Eq)]
pub struct ConsolidatorConfig {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub timeout_ms: u64,
    pub max_summary_chars: usize,
    pub fallback_to_rule: bool,
}

impl fmt::Debug for ConsolidatorConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConsolidatorConfig")
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("model", &self.model)
            .field("timeout_ms", &self.timeout_ms)
            .field("max_summary_chars", &self.max_summary_chars)
            .field("fallback_to_rule", &self.fallback_to_rule)
            .finish()
    }
}

impl ConsolidatorConfig {
    /// Creates an explicit sleep consolidator endpoint configuration.
    #[must_use]
    pub fn new(
        base_url: impl Into<String>,
        model: impl Into<String>,
        api_key: Option<String>,
    ) -> Self {
        Self {
            base_url: base_url.into(),
            api_key,
            model: model.into(),
            timeout_ms: DEFAULT_CONSOLIDATOR_TIMEOUT_MS,
            max_summary_chars: DEFAULT_MAX_SUMMARY_CHARS,
            fallback_to_rule: true,
        }
    }

    /// Reads `KHORA_CONSOLIDATOR_BASE_URL`, `KHORA_CONSOLIDATOR_MODEL`,
    /// `KHORA_CONSOLIDATOR_API_KEY`, and `KHORA_CONSOLIDATOR_TIMEOUT_MS`.
    ///
    /// Returns `Ok(None)` when `KHORA_CONSOLIDATOR_BASE_URL` is unset or empty (0-Token default).
    pub fn from_env() -> Result<Option<Self>, ErrCode> {
        let Some(base_url) = env::var("KHORA_CONSOLIDATOR_BASE_URL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
        else {
            return Ok(None);
        };

        let model = env::var("KHORA_CONSOLIDATOR_MODEL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .ok_or(ErrCode::InvalidPayload)?;

        let api_key = env::var("KHORA_CONSOLIDATOR_API_KEY")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());

        let timeout_ms = match env::var("KHORA_CONSOLIDATOR_TIMEOUT_MS") {
            Ok(raw) if !raw.trim().is_empty() => raw
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|&v| v > 0)
                .ok_or(ErrCode::InvalidPayload)?,
            _ => DEFAULT_CONSOLIDATOR_TIMEOUT_MS,
        };

        Ok(Some(Self {
            base_url,
            api_key,
            model,
            timeout_ms,
            max_summary_chars: DEFAULT_MAX_SUMMARY_CHARS,
            fallback_to_rule: true,
        }))
    }
}

/// Normalizes a base URL into an OpenAI-compatible `/v1/chat/completions` URL.
#[must_use]
pub fn normalize_consolidator_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") || trimmed.ends_with("/openai") {
        format!("{trimmed}/chat/completions")
    } else {
        format!("{trimmed}/v1/chat/completions")
    }
}

/// Optional cheap-model batched sleep consolidator (`OpenAI-compatible /v1/chat/completions`).
///
/// Invoked ONLY when `KHORA_CONSOLIDATOR_*` is configured AND a node with Bit 4
/// (`FeatureFlags::SLEEP_CONSOLIDATION`) enters `LifecycleState::Sleeping (5)`.
/// Falls back cleanly to 0-Token [`RuleConsolidator`] on transient transport failures when enabled.
#[derive(Clone)]
pub struct OpenAiCompatConsolidator {
    endpoint: String,
    api_key: Option<String>,
    model: String,
    timeout: Duration,
    max_summary_chars: usize,
    fallback_to_rule: bool,
    fallback: RuleConsolidator,
}

impl fmt::Debug for OpenAiCompatConsolidator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiCompatConsolidator")
            .field("endpoint", &self.endpoint)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("model", &self.model)
            .field("timeout", &self.timeout)
            .field("max_summary_chars", &self.max_summary_chars)
            .field("fallback_to_rule", &self.fallback_to_rule)
            .finish()
    }
}

impl OpenAiCompatConsolidator {
    /// Creates an [`OpenAiCompatConsolidator`] from [`ConsolidatorConfig`].
    pub fn new(cfg: ConsolidatorConfig) -> Result<Self, ErrCode> {
        let base = cfg.base_url.trim();
        let model = cfg.model.trim();
        if base.is_empty() || model.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let max_summary_chars = cfg.max_summary_chars.max(16);
        Ok(Self {
            endpoint: normalize_consolidator_url(base),
            api_key: cfg.api_key.filter(|k| !k.trim().is_empty()),
            model: model.to_string(),
            timeout: Duration::from_millis(cfg.timeout_ms.max(100)),
            max_summary_chars,
            fallback_to_rule: cfg.fallback_to_rule,
            fallback: RuleConsolidator {
                max_summary_chars,
                ..RuleConsolidator::default()
            },
        })
    }

    /// Loads an optional consolidator from `KHORA_CONSOLIDATOR_*` environment variables.
    pub fn from_env() -> Result<Option<Self>, ErrCode> {
        match ConsolidatorConfig::from_env()? {
            Some(cfg) => Ok(Some(Self::new(cfg)?)),
            None => Ok(None),
        }
    }

    /// Returns the normalized `/v1/chat/completions` endpoint URL.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    fn distill_remote(
        &self,
        node_id: &str,
        relevant: &[(&EventLogRecord, String)],
        now_ts: i64,
    ) -> Result<Vec<MemoryCard>, ErrCode> {
        let valid_event_ids: HashSet<&str> = relevant
            .iter()
            .map(|(ev, _)| ev.event_id.as_str())
            .collect();
        let fallback_event_ids: Vec<String> =
            relevant.iter().map(|(ev, _)| ev.event_id.clone()).collect();

        let compact_events: Vec<Value> = relevant
            .iter()
            .map(|(ev, snippet)| {
                json!({
                    "event_id": ev.event_id,
                    "space_id": ev.space_id,
                    "actor_id": ev.actor_id,
                    "op": ev.op as u16,
                    "snippet": snippet,
                })
            })
            .collect();

        let user_json = serde_json::to_string(&json!({
            "node_id": node_id,
            "max_cards": MAX_CARDS_PER_LLM_BATCH,
            "max_summary_chars": self.max_summary_chars,
            "events": compact_events,
        }))
        .map_err(|_| ErrCode::InternalError)?;

        let req_body = json!({
            "model": self.model,
            "temperature": 0.1,
            "response_format": { "type": "json_object" },
            "messages": [
                {
                    "role": "system",
                    "content": CONSOLIDATION_SYSTEM_PROMPT
                },
                {
                    "role": "user",
                    "content": user_json
                }
            ]
        });

        let resp_val = post_json_sync(
            &self.endpoint,
            self.api_key.as_deref(),
            &req_body,
            self.timeout,
        )?;
        let raw_content = resp_val
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .ok_or(ErrCode::InvalidPayload)?;

        parse_distilled_cards_json(
            node_id,
            raw_content,
            &valid_event_ids,
            &fallback_event_ids,
            self.max_summary_chars,
            now_ts,
        )
    }
}

/// System prompt instructing an LLM or curator agent to distill raw events into concise,
/// human-readable long-term memory cards (returning strict JSON only).
pub const CONSOLIDATION_SYSTEM_PROMPT: &str = "You are a strict hippocampal long-term memory curator. Distill the batch of event snippets into 0 to 3 durable, high-signal, human-readable long-term memory cards: ONLY lasting user preferences, environment/host facts, architectural principles, stable collaboration/ops rules, or reusable technical lessons/pitfalls. STRICTLY SKIP and NEVER store: ephemeral task/ticket progress, single-round verification/review checklists, one-off commit SHAs or temporary branch/tag snapshots, node version upgrade logs, transient status pings, casual greetings, raw JSON envelopes, or CLI error stacks. Compare carefully against `existing_memories`: if the same rule, workflow, preference, or lesson is already captured (even with different wording or category prefix), DO NOT emit a duplicate card — skip it! Prefer returning {\"cards\":[]} when nothing genuinely new and durable was learned. Use the same language as the events. Format each summary cleanly as '[Category] Short title: one-sentence takeaway'. Return STRICT JSON ONLY: {\"cards\":[{\"summary\":\"string\",\"entity_ids\":[\"string\"],\"source_event_ids\":[\"string\"],\"importance\":0.7}]}.";

/// Extracts clean, non-noise consolidatable `(event, snippet)` pairs from raw `EventLogRecord`s,
/// filtering out ambient `sp_global` world-stimulus/reflex chatter so sleep curation is never
/// triggered solely on greetings or peer-online one-liners.
#[must_use]
pub fn extract_consolidatable_snippets(events: &[EventLogRecord]) -> Vec<(&EventLogRecord, String)> {
    let mut reflex_ts_by_actor: HashMap<&str, Vec<i64>> = HashMap::new();
    let mut has_substantive_global_input = false;

    for ev in events {
        match ev.op {
            OpCode::WorldStimulus => {
                let kind = ev
                    .payload
                    .get("trajectory_kind")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let is_stimulus = kind == "stimulus";
                let is_reflex_thought = kind == "inner_thought"
                    && (ev.payload.get("mood").and_then(Value::as_str) == Some("reflex")
                        || ev.payload.get("auto_captured").and_then(Value::as_bool) == Some(true));
                if is_stimulus || is_reflex_thought {
                    reflex_ts_by_actor
                        .entry(ev.actor_id.as_str())
                        .or_default()
                        .push(ev.ts);
                    if let Some(target) = ev
                        .payload
                        .get("target_node_id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty() && *s != ev.actor_id.as_str())
                    {
                        reflex_ts_by_actor.entry(target).or_default().push(ev.ts);
                    }
                }
            }
            OpCode::ClientInput => {
                if ev.actor_id.starts_with("world_stimulus")
                    || ev.actor_id.starts_with("world_pulse")
                {
                    if let Some(target) = ev
                        .payload
                        .get("target_node_id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        reflex_ts_by_actor.entry(target).or_default().push(ev.ts);
                    }
                } else if ev.space_id.as_deref() == Some("sp_global")
                    && extract_event_snippet(ev).is_some()
                {
                    has_substantive_global_input = true;
                }
            }
            _ => {}
        }
    }

    events
        .iter()
        .filter_map(|ev| {
            let snippet = extract_event_snippet(ev)?;
            if ev.op == OpCode::TurnDone && ev.space_id.as_deref() == Some("sp_global") {
                let near_reflex = reflex_ts_by_actor
                    .get(ev.actor_id.as_str())
                    .is_some_and(|timestamps| {
                        timestamps.iter().any(|&ts| (ev.ts - ts).abs() <= 120)
                    });
                if near_reflex || (!has_substantive_global_input && snippet.chars().count() < 160) {
                    return None;
                }
            }
            Some((ev, snippet))
        })
        .collect()
}

/// Builds a compact, self-contained curator prompt for dispatching sleep memory consolidation to
/// a designated/idle/self Agent node, including concise `existing_summaries` so the curator never
/// re-emits semantically duplicate cards.
#[must_use]
pub fn build_consolidation_curator_prompt(
    target_node_id: &str,
    relevant: &[(&EventLogRecord, String)],
    existing_summaries: &[String],
    max_summary_chars: usize,
) -> String {
    let compact_events: Vec<Value> = relevant
        .iter()
        .take(32)
        .map(|(ev, snippet)| {
            json!({
                "event_id": ev.event_id,
                "space_id": ev.space_id,
                "actor_id": ev.actor_id,
                "snippet": snippet,
            })
        })
        .collect();
    let compact_existing: Vec<String> = existing_summaries
        .iter()
        .map(|s| truncate_chars(s.trim(), 100))
        .filter(|s| !s.is_empty())
        .take(24)
        .collect();
    let payload = serde_json::to_string(&json!({
        "target_node_id": target_node_id,
        "max_cards": 3,
        "max_summary_chars": max_summary_chars.max(48),
        "existing_memories": compact_existing,
        "events": compact_events,
    }))
    .unwrap_or_else(|_| "{}".to_string());
    format!(
        "[Memory Consolidation Task]\n{CONSOLIDATION_SYSTEM_PROMPT}\nDo NOT call any tools, do NOT speak to colleagues, and reply with the raw JSON object ONLY.\n\nInput batch:\n{payload}"
    )
}

/// Parses a JSON consolidation response (`{"cards":[...]}`), tolerating surrounding markdown fences
/// or brief prose around the outermost JSON object.
pub fn parse_distilled_cards_json(
    node_id: &str,
    raw_content: &str,
    valid_event_ids: &HashSet<&str>,
    fallback_event_ids: &[String],
    max_summary_chars: usize,
    now_ts: i64,
) -> Result<Vec<MemoryCard>, ErrCode> {
    let cleaned = extract_json_object_slice(strip_json_fence(raw_content));

    #[derive(Deserialize)]
    struct RawCard {
        summary: String,
        #[serde(default)]
        entity_ids: Vec<String>,
        #[serde(default)]
        source_event_ids: Vec<String>,
        #[serde(default)]
        importance: Option<f32>,
    }
    #[derive(Deserialize)]
    struct RawResponse {
        cards: Vec<RawCard>,
    }

    let parsed: RawResponse =
        serde_json::from_str(cleaned).map_err(|_| ErrCode::InvalidPayload)?;

    let cap = max_summary_chars.max(16);
    let mut cards = Vec::new();
    for item in parsed.cards.into_iter().take(MAX_CARDS_PER_LLM_BATCH) {
        let summary = truncate_chars(&normalize_whitespace(&item.summary), cap);
        if summary.is_empty() {
            continue;
        }
        let mut entity_ids = Vec::new();
        for ent in &item.entity_ids {
            push_unique_bounded(&mut entity_ids, ent, MAX_ENTITIES_PER_CARD);
        }
        let mut source_event_ids: Vec<String> = item
            .source_event_ids
            .into_iter()
            .filter(|id| valid_event_ids.contains(id.as_str()))
            .collect();
        if source_event_ids.is_empty() {
            source_event_ids = fallback_event_ids.to_vec();
        }
        let importance = item
            .importance
            .filter(|v| v.is_finite())
            .unwrap_or(DEFAULT_CONSOLIDATED_IMPORTANCE)
            .clamp(0.0, 1.0);

        cards.push(MemoryCard {
            card_id: String::new(),
            mem_scope: MemScope::Private,
            owner_id: node_id.to_string(),
            mem_tier: MemTier::Hot,
            pinned: false,
            summary,
            entity_ids,
            source_event_ids,
            importance,
            heat_score: importance,
            recall_count: 0,
            created_at: now_ts,
            last_recalled_at: now_ts,
        });
    }

    Ok(cards)
}

fn extract_json_object_slice(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        return trimmed;
    }
    if let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}'))
        && start < end
    {
        return &trimmed[start..=end];
    }
    trimmed
}

impl SleepConsolidator for OpenAiCompatConsolidator {
    fn consolidate(
        &self,
        node_id: &str,
        events: &[EventLogRecord],
        now_ts: i64,
    ) -> Result<Vec<MemoryCard>, ErrCode> {
        if node_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }

        let relevant = extract_consolidatable_snippets(events);
        if relevant.is_empty() {
            return Ok(Vec::new());
        }

        match self.distill_remote(node_id, &relevant, now_ts) {
            Ok(cards) => Ok(cards),
            Err(_) if self.fallback_to_rule => self.fallback.consolidate(node_id, events, now_ts),
            Err(err) => Err(err),
        }
    }
}

fn strip_json_fence(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest
            .strip_prefix("json")
            .or_else(|| rest.strip_prefix("JSON"))
            .unwrap_or(rest)
            .trim_start();
        if let Some(inner) = after_lang.strip_suffix("```") {
            return inner.trim();
        }
    }
    trimmed
}

fn is_sensory_or_noise_text(ev: &EventLogRecord, text: &str) -> bool {
    if ev.actor_id == "world_stimulus"
        || ev.actor_id.starts_with("world_stimulus")
        || ev.actor_id == "world_pulse"
        || ev.actor_id.starts_with("world_pulse")
        || ev.actor_id == "sys_memory_consolidator"
        || ev.actor_id.starts_with("sys_")
    {
        return true;
    }
    if ev.payload.get("input_type").and_then(|v| v.as_u64()) == Some(2) {
        return true;
    }
    if ev.payload.get("from_id").and_then(|v| v.as_str()) == Some("sys_memory_consolidator") {
        return true;
    }
    let trimmed = text.trim();
    if trimmed.chars().count() < 12 {
        return true;
    }
    // Filter raw JSON envelopes (task dispatches, goal criteria, sensory ticks, tool payloads).
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && (trimmed.contains("\"acceptance_criteria\"")
            || trimmed.contains("\"subtask_id\"")
            || trimmed.contains("\"goal_id\"")
            || trimmed.contains("\"event_id\"")
            || trimmed.contains("\"action_links\"")
            || trimmed.contains("\"pulse\":true")
            || trimmed.contains("\"world_rule\"")
            || trimmed.ends_with('}'))
    {
        return true;
    }
    trimmed.contains("\"acceptance_criteria\":")
        || trimmed.contains("\"world_rule\":\"sensory_stimulus\"")
        || trimmed.contains("\"world_rule\": \"sensory_stimulus\"")
        || trimmed.starts_with("[sensory")
        || trimmed.starts_with("[world_stimulus")
        || trimmed.starts_with("[Khora World Turn]")
        || trimmed.starts_with("[Memory Consolidation Task]")
        || trimmed.starts_with("[CLI error")
        || trimmed.starts_with("201:{")
        || trimmed.starts_with("204:[CLI error")
        || trimmed.contains("Plugin Missing services")
        || trimmed.contains("thread 'main' panicked")
}

fn extract_event_snippet(ev: &EventLogRecord) -> Option<String> {
    if ev.actor_id.starts_with("sys_")
        || ev.payload.get("service_kind").is_some()
        || ev
            .payload
            .get("turn_id")
            .and_then(|v| v.as_str())
            .is_some_and(|tid| tid.starts_with("t_mem_"))
    {
        return None;
    }
    match ev.op {
        OpCode::TurnDone => {
            if ev.payload.get("status_code").and_then(|v| v.as_u64()).unwrap_or(0) != 0 {
                return None;
            }
            let text = ev
                .payload
                .get("output")
                .and_then(|v| v.as_str())
                .map(normalize_whitespace)
                .filter(|s| !s.is_empty())?;
            if is_sensory_or_noise_text(ev, &text) {
                return None;
            }
            Some(truncate_chars(&text, MAX_SNIPPET_CHARS * 2))
        }
        OpCode::ClientInput => {
            let text = ev
                .payload
                .get("content")
                .and_then(|v| v.as_str())
                .map(normalize_whitespace)
                .filter(|s| !s.is_empty())?;
            if is_sensory_or_noise_text(ev, &text) {
                return None;
            }
            Some(truncate_chars(&text, MAX_SNIPPET_CHARS * 2))
        }
        _ => None,
    }
}

fn normalize_whitespace(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        if idx >= max_chars {
            break;
        }
        out.push(ch);
    }
    out
}

fn push_unique_bounded(target: &mut Vec<String>, item: &str, max_len: usize) {
    let trimmed = item.trim();
    if trimmed.is_empty() || target.len() >= max_len {
        return;
    }
    if !target.iter().any(|existing| existing == trimmed) {
        target.push(trimmed.to_string());
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn rule_consolidator_distills_turn_done_and_client_input_with_caps() -> Result<(), ErrCode> {
        let consolidator = RuleConsolidator {
            max_summary_chars: 90,
            max_events_per_card: 2,
            default_importance: 0.7,
        };

        let events = vec![
            EventLogRecord {
                event_id: "e_1".to_string(),
                space_id: Some("sp_01".to_string()),
                actor_id: "node_a".to_string(),
                op: OpCode::NodeStateChange,
                payload: json!({"next_state": 3}),
                ts: 100,
            },
            EventLogRecord {
                event_id: "e_2".to_string(),
                space_id: Some("sp_01".to_string()),
                actor_id: "client_b".to_string(),
                op: OpCode::ClientInput,
                payload: json!({"space_id": "sp_01", "target_node_id": "node_a", "input_type": 0, "content": "audit db_pool timeout"}),
                ts: 101,
            },
            EventLogRecord {
                event_id: "e_3".to_string(),
                space_id: Some("sp_01".to_string()),
                actor_id: "node_a".to_string(),
                op: OpCode::TurnDone,
                payload: json!({"turn_id": "t_1", "status_code": 0, "output": "raised max_connections to 32"}),
                ts: 102,
            },
            EventLogRecord {
                event_id: "e_4".to_string(),
                space_id: Some("sp_01".to_string()),
                actor_id: "node_a".to_string(),
                op: OpCode::TurnDone,
                payload: json!({"turn_id": "t_2", "status_code": 0, "output": "verified pool latency under 5ms"}),
                ts: 103,
            },
        ];

        let cards = consolidator.consolidate("node_a", &events, 200)?;
        assert_eq!(cards.len(), 2);

        assert_eq!(cards[0].mem_scope, MemScope::Private);
        assert_eq!(cards[0].owner_id, "node_a");
        assert_eq!(cards[0].mem_tier, MemTier::Hot);
        assert_eq!(cards[0].source_event_ids, vec!["e_2", "e_3"]);
        assert!(cards[0].summary.chars().count() <= 90);
        assert!(cards[0].summary.contains("audit db_pool timeout"));
        assert!(!cards[0].summary.contains("201:"));
        assert!(cards[0].entity_ids.contains(&"sp_01".to_string()));
        assert!(cards[0].entity_ids.contains(&"t_1".to_string()));
        assert!(cards[0].entity_ids.contains(&"client_b".to_string()));

        assert_eq!(cards[1].source_event_ids, vec!["e_4"]);
        assert!(cards[1].summary.contains("verified pool latency"));

        // Non-relevant events only -> 0 cards.
        let ignored = consolidator.consolidate("node_a", &events[..1], 201)?;
        assert!(ignored.is_empty());

        // Task-dispatch JSON envelopes and CLI error traces must be filtered out completely.
        let noisy_events = vec![
            EventLogRecord {
                event_id: "e_json".to_string(),
                space_id: Some("sp_01".to_string()),
                actor_id: "operator".to_string(),
                op: OpCode::ClientInput,
                payload: json!({"content": "{\"acceptance_criteria\":\"nightly maintenance\"}"}),
                ts: 202,
            },
            EventLogRecord {
                event_id: "e_err".to_string(),
                space_id: Some("sp_01".to_string()),
                actor_id: "node_a".to_string(),
                op: OpCode::TurnDone,
                payload: json!({"status_code": 1, "output": "[CLI error exit=1] crash"}),
                ts: 203,
            },
        ];
        assert!(consolidator.consolidate("node_a", &noisy_events, 204)?.is_empty());
        Ok(())
    }

    #[test]
    fn curator_prompt_embeds_existing_memories_and_forbids_ephemeral_logs() {
        let ev = EventLogRecord {
            event_id: "e_10".to_string(),
            space_id: Some("sp_dev".to_string()),
            actor_id: "n_codex".to_string(),
            op: OpCode::TurnDone,
            payload: json!({"output": "Always reuse existing target/ cache before running cargo test."}),
            ts: 300,
        };
        let relevant = vec![(&ev, "Always reuse existing target/ cache".to_string())];
        let existing = vec![
            "[Ops] Observer check: run read-only 6h analysis on ~/.znet-observer/".to_string(),
        ];
        let prompt = build_consolidation_curator_prompt("n_codex", &relevant, &existing, 240);
        assert!(prompt.contains("\"existing_memories\""));
        assert!(prompt.contains("~/.znet-observer/"));
        assert!(prompt.contains("one-off commit SHAs"));
        assert!(prompt.contains("DO NOT emit a duplicate card"));
    }

    #[test]
    fn extract_consolidatable_snippets_filters_sp_global_reflex_replies_and_keeps_real_work() {
        let events = vec![
            EventLogRecord {
                event_id: "e_stim".to_string(),
                space_id: Some("sp_global".to_string()),
                actor_id: "n_gemini".to_string(),
                op: OpCode::WorldStimulus,
                payload: json!({
                    "trajectory_kind": "stimulus",
                    "target_node_id": "n_gemini",
                    "facts": { "event": "peer_online", "peer_node_id": "n_mac_codex" }
                }),
                ts: 1_000,
            },
            EventLogRecord {
                event_id: "e_reflex_done".to_string(),
                space_id: Some("sp_global".to_string()),
                actor_id: "n_gemini".to_string(),
                op: OpCode::TurnDone,
                payload: json!({
                    "turn_id": "t_reflex",
                    "status_code": 0,
                    "output": "Welcome back to the workspace, glad to see you online again!"
                }),
                ts: 1_012,
            },
            EventLogRecord {
                event_id: "e_reflex_thought".to_string(),
                space_id: Some("sp_global".to_string()),
                actor_id: "n_gemini".to_string(),
                op: OpCode::WorldStimulus,
                payload: json!({
                    "trajectory_kind": "inner_thought",
                    "mood": "reflex",
                    "auto_captured": true,
                    "thought": "Welcome back"
                }),
                ts: 1_012,
            },
            EventLogRecord {
                event_id: "e_real_work".to_string(),
                space_id: Some("sp_zero".to_string()),
                actor_id: "n_gemini".to_string(),
                op: OpCode::TurnDone,
                payload: json!({
                    "turn_id": "t_work",
                    "status_code": 0,
                    "output": "Fixed SQLite lock contention by batching flush intervals to 2s."
                }),
                ts: 1_050,
            },
        ];

        // Ambient reflex batch alone -> 0 consolidatable snippets (0-token skip!).
        assert!(extract_consolidatable_snippets(&events[..3]).is_empty());

        // Real work turn in sp_zero is preserved cleanly.
        let extracted = extract_consolidatable_snippets(&events);
        assert_eq!(extracted.len(), 1);
        assert_eq!(extracted[0].0.event_id, "e_real_work");
    }
}
