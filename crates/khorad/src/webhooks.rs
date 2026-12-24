//! Outbound multi-format Webhook / IM notification dispatcher for `khorad`.
//!
//! Supports `generic` JSON, `feishu` (Lark), `dingtalk`, and `slack` webhook payloads
//! with native HMAC-SHA256 signing for DingTalk (`timestamp` + `sign` query params) and
//! Feishu (`timestamp` + `sign` body fields), declarative UI-authored presentation templates
//! (`WebhookConfigDoc.templates` / `labels` / `console_url` / `tz_offset_min`), and IM
//! business-error response inspection.

use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const WEBHOOK_TIMEOUT_SECS: u64 = 8;

/// Interactive one-time action button attached to outbound IM cards (DingTalk ActionCard, Feishu, Slack, Generic).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookActionButton {
    pub title: String,
    pub url: String,
}

/// Declarative outbound webhook subscription persisted in `world.webhooks/default`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebhookEndpoint {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub url: String,
    #[serde(default = "default_webhook_format")]
    pub format: String,
    #[serde(default)]
    pub events: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    /// Optional pluggable bidirectional bot/inbound configuration for channels whose driver supports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bidirectional: Option<crate::channels::ChannelBidirectionalConfig>,
}

/// Declarative per-event presentation template (authored by Console UI or operator).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebhookEventTemplate {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
}

/// Shared rendering metadata stored alongside webhook endpoints.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebhookRenderConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tz_offset_min: Option<i32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub templates: BTreeMap<String, WebhookEventTemplate>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
}

fn default_webhook_format() -> String {
    "generic".to_string()
}

fn default_true() -> bool {
    true
}

/// Top-level document persisted under `world.webhooks/default`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebhookConfigDoc {
    #[serde(default)]
    pub webhooks: Vec<WebhookEndpoint>,
    #[serde(flatten, default)]
    pub render: WebhookRenderConfig,
}

/// Result of a single webhook HTTP delivery attempt (used by `/v1/world/webhooks/test`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookDeliveryResult {
    pub id: String,
    pub label: String,
    pub ok: bool,
    pub status: Option<u16>,
    pub latency_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Pure-Rust RFC 2104 HMAC-SHA256 using `sha2::Sha256`.
#[must_use]
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;
    let mut key_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let hashed = Sha256::digest(key);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let out = outer.finalize();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    arr
}

/// Standard Base64 encoder (RFC 4648 with `=` padding).
#[must_use]
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        let triple = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if i + 1 < input.len() {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

/// RFC 3986 percent-encoder for URL query parameters.
#[must_use]
pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

/// Formats a Unix epoch timestamp (seconds) into `YYYY-MM-DD HH:MM:SS` at `tz_offset_min`.
#[must_use]
pub fn format_unix_ts_local(ts_sec: i64, tz_offset_min: i32) -> String {
    let shifted = ts_sec.saturating_add(i64::from(tz_offset_min).saturating_mul(60));
    let days = shifted.div_euclid(86_400);
    let secs_of_day = shifted.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant's civil-from-days algorithm (proleptic Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
}

/// Computes DingTalk robot signature (`URL-encoded Base64(HMAC-SHA256(secret, "{ms}\n{secret}"))`).
#[must_use]
pub fn compute_dingtalk_sign(secret: &str, timestamp_ms: i64) -> String {
    let string_to_sign = format!("{timestamp_ms}\n{secret}");
    let mac = hmac_sha256(secret.as_bytes(), string_to_sign.as_bytes());
    percent_encode(&base64_encode(&mac))
}

/// Computes Feishu / Lark robot signature (`Base64(HMAC-SHA256("{sec}\n{secret}", ""))`).
#[must_use]
pub fn compute_feishu_sign(secret: &str, timestamp_sec: i64) -> String {
    let key = format!("{timestamp_sec}\n{secret}");
    let mac = hmac_sha256(key.as_bytes(), b"");
    base64_encode(&mac)
}

fn value_as_clean_string(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::String(s) => s.trim().to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn format_args_preview(val: &Value) -> String {
    match val {
        Value::Null => "-".to_string(),
        Value::Object(map) if map.is_empty() => "-".to_string(),
        Value::Object(map) => {
            let mut parts = Vec::new();
            for (k, v) in map.iter().take(6) {
                let mut vs = value_as_clean_string(v);
                if vs.chars().count() > 80 {
                    vs = format!("{}...", vs.chars().take(77).collect::<String>());
                }
                parts.push(format!("{k}: {vs}"));
            }
            let joined = parts.join(", ");
            if joined.chars().count() > 220 {
                format!("{}...", joined.chars().take(217).collect::<String>())
            } else {
                joined
            }
        }
        other => {
            let s = value_as_clean_string(other);
            if s.chars().count() > 220 {
                format!("{}...", s.chars().take(217).collect::<String>())
            } else {
                s
            }
        }
    }
}

fn apply_placeholders(tpl: &str, vars: &BTreeMap<String, String>) -> String {
    let mut out = tpl.to_string();
    for (k, v) in vars {
        let token = format!("{{{k}}}");
        if out.contains(&token) {
            out = out.replace(&token, v);
        }
    }
    out.trim().to_string()
}

/// Renders human-readable `(title, body)` for a webhook notification using optional
/// declarative UI templates, local timestamp formatting, and label lookup.
#[must_use]
pub fn render_webhook_message(
    render: &WebhookRenderConfig,
    event: &str,
    fallback_title: &str,
    fallback_summary: &str,
    data: &Value,
    ts: i64,
) -> (String, String) {
    let tz_offset_min = render.tz_offset_min.unwrap_or(480);
    let time_str = format_unix_ts_local(ts, tz_offset_min);
    let console_url = render
        .console_url
        .as_deref()
        .map(str::trim)
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .unwrap_or("");

    let mut vars = BTreeMap::new();
    vars.insert("event".to_string(), event.to_string());
    vars.insert("title".to_string(), fallback_title.to_string());
    vars.insert("summary".to_string(), fallback_summary.to_string());
    vars.insert("time".to_string(), time_str.clone());
    vars.insert("console_url".to_string(), console_url.to_string());

    if let Some(obj) = data.as_object() {
        for (k, v) in obj {
            let clean = value_as_clean_string(v);
            if !clean.is_empty() {
                vars.insert(k.clone(), clean);
            }
        }
        if let Some(args_val) = obj.get("args") {
            vars.insert("args_preview".to_string(), format_args_preview(args_val));
        }
        if let Some(notice_title) = obj.get("title").and_then(Value::as_str) {
            vars.insert("notice_title".to_string(), notice_title.trim().to_string());
        }
        if let Some(urgency) = obj.get("urgency").and_then(Value::as_str) {
            let label_key = format!("urgency.{}", urgency.trim().to_ascii_lowercase());
            let mapped = render
                .labels
                .get(&label_key)
                .cloned()
                .unwrap_or_else(|| urgency.to_string());
            vars.insert("urgency_label".to_string(), mapped);
        }
        if let Some(reason_code) = obj.get("reason_code").and_then(Value::as_u64) {
            let label_key = format!("reason.{reason_code}");
            let fallback_reason = obj
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("offline")
                .to_string();
            let mut mapped = render
                .labels
                .get(&label_key)
                .cloned()
                .unwrap_or(fallback_reason);
            if obj.get("flapping").and_then(Value::as_bool) == Some(true) {
                let count = obj.get("flap_count").and_then(Value::as_u64).unwrap_or(0);
                let win = obj.get("window_sec").and_then(Value::as_u64).unwrap_or(0);
                let flap_lbl = render
                    .labels
                    .get("reason.flapping")
                    .map(String::as_str)
                    .unwrap_or("flapping");
                if count > 0 && win > 0 {
                    mapped = format!("{mapped} ({flap_lbl}: {count}x/{win}s, muted)");
                } else {
                    mapped = format!("{mapped} ({flap_lbl}, muted)");
                }
            }
            vars.insert("reason_label".to_string(), mapped);
        }
        if let Some(c) = obj.get("daily_cost_usd").and_then(Value::as_f64) {
            vars.insert("daily_cost_usd".to_string(), format!("{c:.4}"));
        }
        if let Some(turns) = obj
            .get("turns")
            .or_else(|| obj.get("consumption").and_then(|c| c.get("total_turns")))
            .and_then(Value::as_u64)
        {
            vars.insert("turns".to_string(), turns.to_string());
        }
        if !vars.contains_key("daily_cost_usd")
            && let Some(c) = obj
                .get("consumption")
                .and_then(|c| c.get("total_cost_usd"))
                .and_then(Value::as_f64)
        {
            vars.insert("daily_cost_usd".to_string(), format!("{c:.4}"));
        }
    }

    vars.entry("space_id".to_string())
        .or_insert_with(|| "sp_global".to_string());
    if !vars.contains_key("from_node_id") {
        let fallback_actor = vars
            .get("node_id")
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Khora Engine".to_string());
        vars.insert("from_node_id".to_string(), fallback_actor);
    }
    if !vars.contains_key("node_id") {
        let fallback_node = vars
            .get("from_node_id")
            .cloned()
            .unwrap_or_else(|| "system".to_string());
        vars.insert("node_id".to_string(), fallback_node);
    }
    vars.entry("notice_title".to_string())
        .or_insert_with(|| fallback_title.trim().to_string());
    vars.entry("message".to_string())
        .or_insert_with(|| fallback_summary.trim().to_string());
    vars.entry("args_preview".to_string())
        .or_insert_with(|| "-".to_string());
    vars.entry("turns".to_string())
        .or_insert_with(|| "0".to_string());
    vars.entry("daily_cost_usd".to_string())
        .or_insert_with(|| "0.0000".to_string());
    vars.entry("urgency_label".to_string())
        .or_insert_with(|| "info".to_string());
    vars.entry("reason_label".to_string())
        .or_insert_with(|| "offline".to_string());

    if let Some(tpl) = render.templates.get(event)
        && (!tpl.title.trim().is_empty() || !tpl.body.trim().is_empty())
    {
        let rendered_title = if tpl.title.trim().is_empty() {
            fallback_title.to_string()
        } else {
            apply_placeholders(&tpl.title, &vars)
        };
        let mut rendered_body = if tpl.body.trim().is_empty() {
            fallback_summary.to_string()
        } else {
            apply_placeholders(&tpl.body, &vars)
        };
        if !console_url.is_empty() && !rendered_body.contains(console_url) {
            let link_label = render
                .labels
                .get("console_link")
                .map(String::as_str)
                .unwrap_or("Open Khora Console");
            rendered_body.push_str(&format!("\n\n[{link_label}]({console_url})"));
        }
        return (rendered_title, rendered_body);
    }

    let mut body = format!("{fallback_summary}\n\n- Time: {time_str}");
    if !console_url.is_empty() {
        body.push_str(&format!("\n- Console: [{console_url}]({console_url})"));
    }
    (fallback_title.to_string(), body)
}

/// Formats an outbound notification payload according to `endpoint.format` using default render config.
#[must_use]
pub fn format_webhook_payload(
    endpoint: &WebhookEndpoint,
    event: &str,
    title: &str,
    summary: &str,
    data: &Value,
    ts: i64,
) -> Value {
    format_webhook_payload_with_render(
        endpoint,
        &WebhookRenderConfig::default(),
        event,
        title,
        summary,
        data,
        ts,
    )
}

/// Formats an outbound notification payload according to `endpoint.format` and `render`.
#[must_use]
pub fn format_webhook_payload_with_render(
    endpoint: &WebhookEndpoint,
    render: &WebhookRenderConfig,
    event: &str,
    title: &str,
    summary: &str,
    data: &Value,
    ts: i64,
) -> Value {
    format_webhook_payload_with_render_and_actions(
        endpoint,
        render,
        event,
        title,
        summary,
        data,
        ts,
        &[],
    )
}

/// Formats an outbound notification payload according to `endpoint.format`, `render`, and optional
/// interactive one-time action buttons (renders native DingTalk `actionCard` when buttons are present).
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn format_webhook_payload_with_render_and_actions(
    endpoint: &WebhookEndpoint,
    render: &WebhookRenderConfig,
    event: &str,
    title: &str,
    summary: &str,
    data: &Value,
    ts: i64,
    actions: &[WebhookActionButton],
) -> Value {
    let (rendered_title, rendered_body) =
        render_webhook_message(render, event, title, summary, data, ts);
    match endpoint.format.trim().to_ascii_lowercase().as_str() {
        "feishu" | "lark" => {
            let mut plain_body = rendered_body.replace("**", "");
            if !actions.is_empty() {
                plain_body.push_str("\n\nQuick Actions:");
                for btn in actions {
                    plain_body.push_str(&format!("\n- {}: {}", btn.title, btn.url));
                }
            }
            json!({
                "msg_type": "text",
                "content": {
                    "text": format!("{rendered_title}\n\n{plain_body}"),
                },
            })
        }
        "dingtalk" => {
            if !actions.is_empty() {
                let btns: Vec<Value> = actions
                    .iter()
                    .map(|b| json!({ "title": b.title, "actionURL": b.url }))
                    .collect();
                json!({
                    "msgtype": "actionCard",
                    "actionCard": {
                        "title": rendered_title,
                        "text": format!("### {rendered_title}\n\n{rendered_body}"),
                        "btnOrientation": "1",
                        "btns": btns,
                    },
                })
            } else {
                json!({
                    "msgtype": "markdown",
                    "markdown": {
                        "title": rendered_title,
                        "text": format!("### {rendered_title}\n\n{rendered_body}"),
                    },
                })
            }
        }
        "slack" => {
            let mut body = format!("*{rendered_title}*\n{rendered_body}");
            if !actions.is_empty() {
                let links: Vec<String> = actions
                    .iter()
                    .map(|b| format!("<{}|{}>", b.url, b.title))
                    .collect();
                body.push_str(&format!("\n\n{}", links.join("  |  ")));
            }
            json!({ "text": body })
        }
        "telegram" => {
            let mut payload = json!({
                "text": format!("*{rendered_title}*\n\n{rendered_body}"),
                "parse_mode": "Markdown",
                "disable_web_page_preview": true,
            });
            if let Some(chat_id) = endpoint
                .secret
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && let Some(obj) = payload.as_object_mut()
            {
                obj.insert("chat_id".to_string(), Value::String(chat_id.to_string()));
            }
            if !actions.is_empty()
                && let Some(obj) = payload.as_object_mut()
            {
                let row: Vec<Value> = actions
                    .iter()
                    .map(|b| json!({ "text": b.title, "url": b.url }))
                    .collect();
                obj.insert(
                    "reply_markup".to_string(),
                    json!({ "inline_keyboard": [row] }),
                );
            }
            payload
        }
        _ => json!({
            "source": "khora",
            "event": event,
            "title": rendered_title,
            "summary": rendered_body,
            "time": format_unix_ts_local(ts, render.tz_offset_min.unwrap_or(480)),
            "ts": ts,
            "data": data,
            "actions": actions,
        }),
    }
}

/// Computes an optional deterministic SHA-256 signature header (`sha256=<hex>`).
#[must_use]
pub fn compute_signature_header(secret: &str, body_bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(secret.as_bytes());
    hasher.update(b".");
    hasher.update(body_bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2 + 7);
    hex.push_str("sha256=");
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Inspects an HTTP 2xx webhook response body for IM platform business errors
/// (e.g. DingTalk `{"errcode": 310000, "errmsg": "sign not match"}` or
/// Feishu `{"code": 19021, "msg": "sign match fail"}`).
#[must_use]
pub fn inspect_webhook_response_body(body_text: &str) -> Option<String> {
    let trimmed = body_text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed: Value = serde_json::from_str(trimmed).ok()?;
    let obj = parsed.as_object()?;
    if let Some(errcode) = obj.get("errcode").and_then(Value::as_i64)
        && errcode != 0
    {
        let msg = obj
            .get("errmsg")
            .and_then(Value::as_str)
            .unwrap_or("dingtalk_error");
        let short: String = msg.chars().take(180).collect();
        return Some(format!("errcode={errcode}: {short}"));
    }
    if let Some(code) = obj.get("code").and_then(Value::as_i64)
        && code != 0
    {
        let msg = obj
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or("webhook_error");
        let short: String = msg.chars().take(180).collect();
        return Some(format!("code={code}: {short}"));
    }
    if let Some(status_code) = obj.get("StatusCode").and_then(Value::as_i64)
        && status_code != 0
    {
        let msg = obj
            .get("StatusMessage")
            .and_then(Value::as_str)
            .unwrap_or("feishu_error");
        let short: String = msg.chars().take(180).collect();
        return Some(format!("status={status_code}: {short}"));
    }
    if obj.get("ok").and_then(Value::as_bool) == Some(false) {
        let desc = obj
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("telegram_error");
        let short: String = desc.chars().take(180).collect();
        return Some(format!("ok=false: {short}"));
    }
    None
}

/// Returns whether `endpoint` subscribes to `event`.
#[must_use]
pub fn endpoint_matches_event(endpoint: &WebhookEndpoint, event: &str) -> bool {
    if !endpoint.enabled {
        return false;
    }
    let has_webhook_url = !endpoint.url.trim().is_empty();
    let has_proactive_bot = endpoint.format.trim().eq_ignore_ascii_case("dingtalk")
        && endpoint.bidirectional.as_ref().is_some_and(|b| {
            b.enabled
                && b.last_chat_target
                    .as_deref()
                    .is_some_and(|t| !t.trim().is_empty())
        });
    if !has_webhook_url && !has_proactive_bot {
        return false;
    }
    if endpoint.events.is_empty() {
        return true;
    }
    endpoint
        .events
        .iter()
        .any(|e| e == "*" || e.eq_ignore_ascii_case(event))
}

/// Performs one bounded-timeout HTTP POST delivery using default render config.
pub async fn deliver_webhook_once(
    endpoint: &WebhookEndpoint,
    event: &str,
    title: &str,
    summary: &str,
    data: &Value,
    ts: i64,
) -> WebhookDeliveryResult {
    deliver_webhook_once_with_render(
        endpoint,
        &WebhookRenderConfig::default(),
        event,
        title,
        summary,
        data,
        ts,
    )
    .await
}

/// Performs one bounded-timeout HTTP POST delivery using `render` templates/timezone.
pub async fn deliver_webhook_once_with_render(
    endpoint: &WebhookEndpoint,
    render: &WebhookRenderConfig,
    event: &str,
    title: &str,
    summary: &str,
    data: &Value,
    ts: i64,
) -> WebhookDeliveryResult {
    deliver_webhook_once_with_render_and_actions(
        endpoint,
        render,
        event,
        title,
        summary,
        data,
        ts,
        &[],
    )
    .await
}

/// Performs one bounded-timeout HTTP POST delivery with optional signed one-time action buttons.
#[allow(clippy::too_many_arguments)]
pub async fn deliver_webhook_once_with_render_and_actions(
    endpoint: &WebhookEndpoint,
    render: &WebhookRenderConfig,
    event: &str,
    title: &str,
    summary: &str,
    data: &Value,
    ts: i64,
    actions: &[WebhookActionButton],
) -> WebhookDeliveryResult {
    let started = Instant::now();
    let base_url = endpoint.url.trim();
    if base_url.is_empty()
        && endpoint.format.trim().eq_ignore_ascii_case("dingtalk")
        && endpoint.bidirectional.as_ref().is_some_and(|b| b.enabled)
    {
        return crate::channels::drivers::dingtalk::send_dingtalk_proactive_markdown(
            endpoint, render, event, title, summary, data, ts, actions,
        )
        .await;
    }
    if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        return WebhookDeliveryResult {
            id: endpoint.id.clone(),
            label: endpoint.label.clone(),
            ok: false,
            status: None,
            latency_ms: 0,
            error: Some("no_outbound_webhook_url".to_string()),
        };
    }

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(WEBHOOK_TIMEOUT_SECS))
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            return WebhookDeliveryResult {
                id: endpoint.id.clone(),
                label: endpoint.label.clone(),
                ok: false,
                status: None,
                latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(0),
                error: Some(err.to_string()),
            };
        }
    };

    let format_lower = endpoint.format.trim().to_ascii_lowercase();
    let secret_opt = endpoint
        .secret
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut payload = format_webhook_payload_with_render_and_actions(
        endpoint, render, event, title, summary, data, ts, actions,
    );
    let mut target_url = base_url.to_string();

    if let Some(secret) = secret_opt {
        let now_dur = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        if format_lower == "dingtalk"
            && !target_url.contains("&sign=")
            && !target_url.contains("?sign=")
        {
            let ts_ms = i64::try_from(now_dur.as_millis()).unwrap_or(ts.saturating_mul(1000));
            let sign = compute_dingtalk_sign(secret, ts_ms);
            let sep = if target_url.contains('?') { '&' } else { '?' };
            target_url = format!("{target_url}{sep}timestamp={ts_ms}&sign={sign}");
        } else if (format_lower == "feishu" || format_lower == "lark")
            && let Some(obj) = payload.as_object_mut()
        {
            let ts_sec = i64::try_from(now_dur.as_secs()).unwrap_or(ts);
            obj.insert("timestamp".to_string(), Value::String(ts_sec.to_string()));
            obj.insert(
                "sign".to_string(),
                Value::String(compute_feishu_sign(secret, ts_sec)),
            );
        }
    }

    let body_bytes = serde_json::to_vec(&payload).unwrap_or_default();
    let mut req = client
        .post(&target_url)
        .header("Content-Type", "application/json")
        .header("User-Agent", "Khora-Webhook/1.0")
        .header("X-Khora-Event", event);

    if let Some(secret) = secret_opt {
        req = req.header(
            "X-Khora-Signature",
            compute_signature_header(secret, &body_bytes),
        );
    }

    match req.body(body_bytes).send().await {
        Ok(resp) => {
            let code = resp.status().as_u16();
            let http_ok = resp.status().is_success();
            let resp_text = resp.text().await.unwrap_or_default();
            let (ok, err_msg) = if !http_ok {
                let snippet: String = resp_text.trim().chars().take(160).collect();
                let detail = if snippet.is_empty() {
                    format!("http_{code}")
                } else {
                    format!("http_{code}: {snippet}")
                };
                (false, Some(detail))
            } else if let Some(biz_err) = inspect_webhook_response_body(&resp_text) {
                (false, Some(biz_err))
            } else {
                (true, None)
            };
            WebhookDeliveryResult {
                id: endpoint.id.clone(),
                label: endpoint.label.clone(),
                ok,
                status: Some(code),
                latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(0),
                error: err_msg,
            }
        }
        Err(err) => WebhookDeliveryResult {
            id: endpoint.id.clone(),
            label: endpoint.label.clone(),
            ok: false,
            status: None,
            latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(0),
            error: Some(err.to_string()),
        },
    }
}

/// Spawns non-blocking background deliveries for every matching enabled webhook endpoint.
pub fn spawn_webhook_fanout(
    endpoints: Vec<WebhookEndpoint>,
    event: String,
    title: String,
    summary: String,
    data: Value,
    ts: i64,
) {
    spawn_webhook_fanout_with_render(
        endpoints,
        WebhookRenderConfig::default(),
        event,
        title,
        summary,
        data,
        ts,
    );
}

/// Spawns non-blocking background deliveries with declarative render config.
pub fn spawn_webhook_fanout_with_render(
    endpoints: Vec<WebhookEndpoint>,
    render: WebhookRenderConfig,
    event: String,
    title: String,
    summary: String,
    data: Value,
    ts: i64,
) {
    spawn_webhook_fanout_with_actions(
        endpoints,
        render,
        event,
        title,
        summary,
        data,
        ts,
        Vec::new(),
    );
}

/// Spawns non-blocking background deliveries with declarative render config and signed action buttons.
#[allow(clippy::too_many_arguments)]
pub fn spawn_webhook_fanout_with_actions(
    endpoints: Vec<WebhookEndpoint>,
    render: WebhookRenderConfig,
    event: String,
    title: String,
    summary: String,
    data: Value,
    ts: i64,
    actions: Vec<WebhookActionButton>,
) {
    let matching: Vec<WebhookEndpoint> = endpoints
        .into_iter()
        .filter(|ep| endpoint_matches_event(ep, &event))
        .collect();
    if matching.is_empty() {
        return;
    }
    if tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    tokio::spawn(async move {
        for ep in matching {
            let res = deliver_webhook_once_with_render_and_actions(
                &ep, &render, &event, &title, &summary, &data, ts, &actions,
            )
            .await;
            if res.ok {
                tracing::info!(
                    webhook_id = %res.id,
                    event = %event,
                    status = ?res.status,
                    latency_ms = res.latency_ms,
                    "webhook_delivered"
                );
            } else {
                tracing::warn!(
                    webhook_id = %res.id,
                    event = %event,
                    status = ?res.status,
                    error = ?res.error,
                    latency_ms = res.latency_ms,
                    "webhook_delivery_failed"
                );
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_sha256_matches_rfc4231_test_vector_2() {
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        let mut hex = String::with_capacity(64);
        for b in mac {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{b:02x}");
        }
        assert_eq!(
            hex,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn base64_and_dingtalk_sign_format_cleanly() {
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        let sign = compute_dingtalk_sign("SECtest123", 1700000000000);
        assert!(!sign.is_empty());
        assert!(!sign.contains('+'));
        assert!(!sign.contains('/'));
        assert!(!sign.contains('='));
    }

    #[test]
    fn format_unix_ts_local_renders_utc8_cleanly() {
        // 2024-01-01 00:00:00 UTC == 2024-01-01 08:00:00 UTC+8
        assert_eq!(
            format_unix_ts_local(1_704_067_200, 480),
            "2024-01-01 08:00:00"
        );
    }

    #[test]
    fn render_webhook_message_applies_template_and_console_link() {
        let mut render = WebhookRenderConfig {
            console_url: Some("https://console.example.com".to_string()),
            tz_offset_min: Some(480),
            templates: BTreeMap::new(),
            labels: BTreeMap::new(),
        };
        render
            .labels
            .insert("reason.302".to_string(), "heartbeat_lost".to_string());
        render.templates.insert(
            "node_alert".to_string(),
            WebhookEventTemplate {
                title: "Node Offline: {node_id}".to_string(),
                body: "Reason: {reason_label}\nTime: {time}".to_string(),
            },
        );
        let (t, b) = render_webhook_message(
            &render,
            "node_alert",
            "raw",
            "raw",
            &json!({ "node_id": "n_deepseek", "reason_code": 302 }),
            1_704_067_200,
        );
        assert_eq!(t, "Node Offline: n_deepseek");
        assert!(b.contains("Reason: heartbeat_lost"));
        assert!(b.contains("Time: 2024-01-01 08:00:00"));
        assert!(b.contains("https://console.example.com"));
    }

    #[test]
    fn inspect_response_catches_dingtalk_and_feishu_business_errors() {
        assert_eq!(
            inspect_webhook_response_body(r#"{"errcode":0,"errmsg":"ok"}"#),
            None
        );
        let dt_err = inspect_webhook_response_body(
            r#"{"errcode":310000,"errmsg":"sign not match, more: [https://open.dingtalk.com]"}"#,
        );
        assert!(dt_err.as_deref().unwrap_or("").contains("errcode=310000"));
        assert!(dt_err.as_deref().unwrap_or("").contains("sign not match"));

        let fs_err = inspect_webhook_response_body(r#"{"code":19021,"msg":"sign match fail"}"#);
        assert!(fs_err.as_deref().unwrap_or("").contains("code=19021"));
    }

    #[test]
    fn render_webhook_message_populates_agent_notify_human_fallbacks_for_stall_alerts() {
        let mut render = WebhookRenderConfig {
            console_url: Some("https://console.example.com".to_string()),
            tz_offset_min: Some(480),
            templates: BTreeMap::new(),
            labels: BTreeMap::new(),
        };
        render.templates.insert(
            "agent_notify_human".to_string(),
            WebhookEventTemplate {
                title: "{from_node_id} notice: {notice_title}".to_string(),
                body: "{message}\n- urgency: {urgency_label}".to_string(),
            },
        );
        let (t, b) = render_webhook_message(
            &render,
            "agent_notify_human",
            "Execution alert: worker_a turn t_31 (silent 18m)",
            "node=worker_a | turn=t_31 | silent=1080s",
            &json!({ "kind": "execution_stall_alert", "node_id": "worker_a", "turn_id": "t_31" }),
            1_704_067_200,
        );
        assert!(!t.contains('{'));
        assert!(!b.contains('{'));
        assert!(t.contains("worker_a"));
        assert!(t.contains("Execution alert: worker_a turn t_31"));
        assert!(b.contains("silent=1080s"));
    }

    #[test]
    fn render_webhook_message_annotates_flapping_reason_label() {
        let mut render = WebhookRenderConfig {
            console_url: None,
            tz_offset_min: Some(480),
            templates: BTreeMap::new(),
            labels: BTreeMap::new(),
        };
        render
            .labels
            .insert("reason.301".to_string(), "graceful_disconnect".to_string());
        render.templates.insert(
            "node_alert".to_string(),
            WebhookEventTemplate {
                title: "Node Alert: {node_id}".to_string(),
                body: "Reason: {reason_label}".to_string(),
            },
        );
        let (t, b) = render_webhook_message(
            &render,
            "node_alert",
            "fallback",
            "fallback",
            &json!({
                "node_id": "n_deepseek",
                "reason_code": 301,
                "flapping": true,
                "flap_count": 3,
                "window_sec": 120,
            }),
            1_704_067_200,
        );
        assert_eq!(t, "Node Alert: n_deepseek");
        assert!(b.contains("graceful_disconnect (flapping: 3x/120s, muted)"));
    }
}
