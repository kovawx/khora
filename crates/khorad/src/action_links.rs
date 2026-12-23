//! Signed, single-use, short-lived operator action links for external IM cards
//! (DingTalk ActionCard, Feishu, Slack, Generic webhooks).
//!
//! Security properties:
//! - HMAC-SHA256 authenticated against a persisted Hub secret (`khora.auth/action_link_secret`).
//! - Bounded TTL (default 30 minutes) and single-use anti-replay nonce consumption.
//! - Safe against IM link-preview crawlers: `GET /v1/actions/confirm?token=...` only renders
//!   a mobile-friendly confirmation card; state mutation ONLY occurs on `POST /v1/actions/confirm`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::webhooks::{WebhookActionButton, WebhookRenderConfig, hmac_sha256};

/// Default TTL (30 minutes) for signed one-time action links.
pub const DEFAULT_ACTION_LINK_TTL_SECS: i64 = 1_800;

/// Neutral internal ext-store key storing the HMAC signing key for action links.
pub const ACTION_LINK_SECRET_EXT_NS: &str = "khora.auth";
pub const ACTION_LINK_SECRET_EXT_KEY: &str = "action_link_secret";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionTokenPayload {
    pub nonce: String,
    pub action: String,
    pub target_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub detail: String,
    pub exp: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionLinkError {
    Malformed,
    InvalidSignature,
    Expired,
    AlreadyConsumed,
}

impl ActionLinkError {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Malformed => "malformed_token",
            Self::InvalidSignature => "invalid_signature",
            Self::Expired => "token_expired",
            Self::AlreadyConsumed => "already_consumed",
        }
    }

    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::Malformed => "Invalid action link format.",
            Self::InvalidSignature => "Action link signature verification failed.",
            Self::Expired => "This action link has expired. Open Khora Console to perform the action.",
            Self::AlreadyConsumed => "This one-time action link has already been executed.",
        }
    }
}

/// Manages HMAC-SHA256 signing and single-use verification of operator action links.
#[derive(Debug)]
pub struct ActionLinkManager {
    secret: [u8; 32],
    consumed_nonces: Mutex<HashMap<String, i64>>,
    nonce_seq: AtomicU64,
}

impl ActionLinkManager {
    /// Creates a new manager from a 32-byte secret key.
    #[must_use]
    pub fn from_secret(secret: [u8; 32]) -> Self {
        Self {
            secret,
            consumed_nonces: Mutex::new(HashMap::new()),
            nonce_seq: AtomicU64::new(1),
        }
    }

    /// Generates a fresh 32-byte secret derived from high-resolution time, PID, and stack entropy.
    #[must_use]
    pub fn generate_secret() -> [u8; 32] {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let pid = std::process::id();
        let mut hasher = Sha256::new();
        hasher.update(b"khora-action-link-secret-v1:");
        hasher.update(nanos.to_le_bytes());
        hasher.update(pid.to_le_bytes());
        let ptr_entropy = (&nanos as *const u128) as usize;
        hasher.update(ptr_entropy.to_le_bytes());
        let digest = hasher.finalize();
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    }

    /// Encodes the secret key as lowercase hex for persistence in SQLite `ext_docs`.
    #[must_use]
    pub fn secret_hex(secret: &[u8; 32]) -> String {
        let mut out = String::with_capacity(64);
        for b in secret {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }

    /// Parses a 64-char hex secret string back into a 32-byte array.
    #[must_use]
    pub fn parse_secret_hex(raw: &str) -> Option<[u8; 32]> {
        let trimmed = raw.trim();
        if trimmed.len() != 64 {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, slot) in out.iter_mut().enumerate() {
            let byte = u8::from_str_radix(&trimmed[i * 2..i * 2 + 2], 16).ok()?;
            *slot = byte;
        }
        Some(out)
    }

    fn next_nonce(&self, now_ts: i64) -> String {
        let seq = self.nonce_seq.fetch_add(1, Ordering::Relaxed);
        let mut hasher = Sha256::new();
        hasher.update(self.secret);
        hasher.update(now_ts.to_le_bytes());
        hasher.update(seq.to_le_bytes());
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(16);
        for b in &digest[..8] {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{b:02x}");
        }
        hex
    }

    /// Signs a single-use action payload into a URL-safe `<payload>.<sig>` token.
    #[must_use]
    pub fn sign_token(
        &self,
        action: &str,
        target_id: &str,
        label: &str,
        detail: &str,
        now_ts: i64,
        ttl_secs: i64,
    ) -> String {
        let payload = ActionTokenPayload {
            nonce: self.next_nonce(now_ts),
            action: action.trim().to_string(),
            target_id: target_id.trim().to_string(),
            label: truncate_chars(label.trim(), 80),
            detail: truncate_chars(detail.trim(), 240),
            exp: now_ts.saturating_add(ttl_secs.max(60)),
        };
        let payload_bytes = serde_json::to_vec(&payload).unwrap_or_default();
        let sig = hmac_sha256(&self.secret, &payload_bytes);
        format!(
            "{}.{}",
            base64url_encode(&payload_bytes),
            base64url_encode(&sig)
        )
    }

    /// Signs a full clickable confirmation URL anchored at `console_url`.
    #[must_use]
    pub fn sign_action_url(
        &self,
        console_url: &str,
        action: &str,
        target_id: &str,
        label: &str,
        detail: &str,
        now_ts: i64,
    ) -> String {
        let stripped = console_url
            .trim()
            .split('#')
            .next()
            .unwrap_or("")
            .split('?')
            .next()
            .unwrap_or("")
            .trim_end_matches('/');
        let token = self.sign_token(
            action,
            target_id,
            label,
            detail,
            now_ts,
            DEFAULT_ACTION_LINK_TTL_SECS,
        );
        format!("{stripped}/v1/actions/confirm?token={token}")
    }

    fn verify_inner(&self, token: &str, now_ts: i64) -> Result<ActionTokenPayload, ActionLinkError> {
        let (p_b64, s_b64) = token.trim().split_once('.').ok_or(ActionLinkError::Malformed)?;
        if p_b64.is_empty() || s_b64.is_empty() || s_b64.contains('.') {
            return Err(ActionLinkError::Malformed);
        }
        let payload_bytes = base64url_decode(p_b64).ok_or(ActionLinkError::Malformed)?;
        let provided_sig = base64url_decode(s_b64).ok_or(ActionLinkError::Malformed)?;
        if provided_sig.len() != 32 {
            return Err(ActionLinkError::InvalidSignature);
        }
        let expected_sig = hmac_sha256(&self.secret, &payload_bytes);
        if !constant_time_eq(&provided_sig, &expected_sig) {
            return Err(ActionLinkError::InvalidSignature);
        }
        let payload: ActionTokenPayload =
            serde_json::from_slice(&payload_bytes).map_err(|_| ActionLinkError::Malformed)?;
        if payload.exp < now_ts {
            return Err(ActionLinkError::Expired);
        }
        Ok(payload)
    }

    /// Verifies a signed token WITHOUT consuming it (safe for `GET` preview pages).
    pub fn verify_token(
        &self,
        token: &str,
        now_ts: i64,
    ) -> Result<ActionTokenPayload, ActionLinkError> {
        let payload = self.verify_inner(token, now_ts)?;
        if let Ok(mut guard) = self.consumed_nonces.lock() {
            guard.retain(|_, &mut exp| exp >= now_ts);
            if guard.contains_key(&payload.nonce) {
                return Err(ActionLinkError::AlreadyConsumed);
            }
        }
        Ok(payload)
    }

    /// Verifies AND atomically marks a signed token as consumed (for `POST` execution).
    pub fn consume_token(
        &self,
        token: &str,
        now_ts: i64,
    ) -> Result<ActionTokenPayload, ActionLinkError> {
        let payload = self.verify_inner(token, now_ts)?;
        let mut guard = self
            .consumed_nonces
            .lock()
            .map_err(|_| ActionLinkError::Malformed)?;
        guard.retain(|_, &mut exp| exp >= now_ts);
        if guard.contains_key(&payload.nonce) {
            return Err(ActionLinkError::AlreadyConsumed);
        }
        guard.insert(payload.nonce.clone(), payload.exp);
        Ok(payload)
    }

    /// Builds signed one-time action buttons for interactive outbound webhook events.
    #[must_use]
    pub fn build_buttons_for_event(
        &self,
        render: &WebhookRenderConfig,
        event: &str,
        data: &Value,
        now_ts: i64,
    ) -> Vec<WebhookActionButton> {
        let Some(console_url) = render
            .console_url
            .as_deref()
            .map(str::trim)
            .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        else {
            return Vec::new();
        };

        let lbl = |key: &str, fallback: &str| -> String {
            render
                .labels
                .get(key)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or(fallback)
                .to_string()
        };

        let mut btns = Vec::new();
        match event {
            "approval_pending" | "approval_requested" => {
                if let Some(approval_id) = data
                    .get("approval_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let node_id = data
                        .get("node_id")
                        .and_then(Value::as_str)
                        .unwrap_or("agent");
                    let tool_id = data
                        .get("tool_id")
                        .and_then(Value::as_str)
                        .unwrap_or("tool");
                    let detail = format!("node={node_id} | tool={tool_id} | id={approval_id}");
                    let allow_lbl = lbl("action.approve_allow", "Allow Once");
                    let space_lbl = lbl("action.approve_allow_space", "Allow Space");
                    let deny_lbl = lbl("action.approve_deny", "Deny");
                    btns.push(WebhookActionButton {
                        title: allow_lbl.clone(),
                        url: self.sign_action_url(
                            console_url,
                            "approve_allow",
                            approval_id,
                            &allow_lbl,
                            &detail,
                            now_ts,
                        ),
                    });
                    btns.push(WebhookActionButton {
                        title: space_lbl.clone(),
                        url: self.sign_action_url(
                            console_url,
                            "approve_allow_space",
                            approval_id,
                            &space_lbl,
                            &detail,
                            now_ts,
                        ),
                    });
                    btns.push(WebhookActionButton {
                        title: deny_lbl.clone(),
                        url: self.sign_action_url(
                            console_url,
                            "approve_deny",
                            approval_id,
                            &deny_lbl,
                            &detail,
                            now_ts,
                        ),
                    });
                }
            }
            "node_alert" => {
                if let Some(node_id) = data
                    .get("node_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let reason_code = data.get("reason_code").and_then(Value::as_u64).unwrap_or(0);
                    let next_state = data.get("next_state").and_then(Value::as_u64).unwrap_or(0);
                    let reason = data
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("alert");
                    let detail = format!("node={node_id} | reason={reason} ({reason_code})");
                    if reason_code == 201 || reason == "quota_exhausted" || next_state == 4 {
                        let rec_lbl = lbl("action.recover_node", "Recover Node");
                        btns.push(WebhookActionButton {
                            title: rec_lbl.clone(),
                            url: self.sign_action_url(
                                console_url,
                                "recover_node",
                                node_id,
                                &rec_lbl,
                                &detail,
                                now_ts,
                            ),
                        });
                    }
                    if reason == "budget_exhausted" {
                        let unbreak_lbl = lbl("action.unbreak_budget", "Unbreak Budget");
                        btns.push(WebhookActionButton {
                            title: unbreak_lbl.clone(),
                            url: self.sign_action_url(
                                console_url,
                                "unbreak_budget",
                                node_id,
                                &unbreak_lbl,
                                &detail,
                                now_ts,
                            ),
                        });
                    }
                    if !btns.is_empty() {
                        let pause_lbl = lbl("action.pause_autonomy", "Pause Autonomy");
                        btns.push(WebhookActionButton {
                            title: pause_lbl.clone(),
                            url: self.sign_action_url(
                                console_url,
                                "pause_autonomy",
                                "world",
                                &pause_lbl,
                                &detail,
                                now_ts,
                            ),
                        });
                    }
                }
            }
            "human_notice" => {
                let from_node = data
                    .get("from_node_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("all");
                let notice_title = data
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("Operator attention");
                let detail = format!("from={from_node} | {notice_title}");
                let ack_lbl = lbl("action.ack_human_notice", "Handled & Continue");
                let pause_lbl = lbl("action.pause_autonomy", "Pause Autonomy");
                btns.push(WebhookActionButton {
                    title: ack_lbl.clone(),
                    url: self.sign_action_url(
                        console_url,
                        "ack_human_notice",
                        from_node,
                        &ack_lbl,
                        &detail,
                        now_ts,
                    ),
                });
                btns.push(WebhookActionButton {
                    title: pause_lbl.clone(),
                    url: self.sign_action_url(
                        console_url,
                        "pause_autonomy",
                        "world",
                        &pause_lbl,
                        &detail,
                        now_ts,
                    ),
                });
            }
            "agent_notify_human"
                if data.get("kind").and_then(Value::as_str) == Some("execution_stall_alert") =>
            {
                if let Some(node_id) = data
                    .get("node_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let turn_id = data
                        .get("turn_id")
                        .and_then(Value::as_str)
                        .unwrap_or("turn");
                    let silent_sec = data
                        .get("silent_sec")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    let detail = format!("node={node_id} | turn={turn_id} | silent={}m", (silent_sec / 60).max(1));
                    let retry_lbl = lbl("action.cancel_and_requeue_node", "Cancel Stuck Turn & Retry");
                    let pause_lbl = lbl("action.pause_autonomy", "Pause Autonomy");
                    btns.push(WebhookActionButton {
                        title: retry_lbl.clone(),
                        url: self.sign_action_url(
                            console_url,
                            "cancel_and_requeue_node",
                            node_id,
                            &retry_lbl,
                            &detail,
                            now_ts,
                        ),
                    });
                    btns.push(WebhookActionButton {
                        title: pause_lbl.clone(),
                        url: self.sign_action_url(
                            console_url,
                            "pause_autonomy",
                            "world",
                            &pause_lbl,
                            &detail,
                            now_ts,
                        ),
                    });
                }
            }
            "node_upgrade_available" | "node_upgrade_failed" => {
                if let Some(node_id) = data
                    .get("node_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let to_ver = data
                        .get("to_version")
                        .and_then(Value::as_str)
                        .unwrap_or("latest");
                    let detail = format!("node={node_id} | target={to_ver}");
                    let upg_lbl = lbl("action.upgrade_node", "Upgrade Node");
                    btns.push(WebhookActionButton {
                        title: upg_lbl.clone(),
                        url: self.sign_action_url(
                            console_url,
                            "upgrade_node",
                            node_id,
                            &upg_lbl,
                            &detail,
                            now_ts,
                        ),
                    });
                }
            }
            "budget_hard_cap" => {
                let spent = data
                    .get("spent_usd")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let threshold = data
                    .get("threshold_usd")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let detail = format!("spent=${spent:.2} / hard_cap=${threshold:.2}");
                let resume_lbl = lbl("action.resume_autonomy", "Resume Autonomy");
                btns.push(WebhookActionButton {
                    title: resume_lbl.clone(),
                    url: self.sign_action_url(
                        console_url,
                        "resume_autonomy",
                        "world",
                        &resume_lbl,
                        &detail,
                        now_ts,
                    ),
                });
            }
            "budget_warning" => {
                let spent = data
                    .get("spent_usd")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let threshold = data
                    .get("threshold_usd")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let detail = format!("spent=${spent:.2} / soft_warn=${threshold:.2}");
                let pause_lbl = lbl("action.pause_autonomy", "Pause Autonomy");
                btns.push(WebhookActionButton {
                    title: pause_lbl.clone(),
                    url: self.sign_action_url(
                        console_url,
                        "pause_autonomy",
                        "world",
                        &pause_lbl,
                        &detail,
                        now_ts,
                    ),
                });
            }
            _ => {}
        }
        btns
    }
}

/// Renders a mobile-first HTML confirmation card for `GET /v1/actions/confirm?token=...`.
#[must_use]
pub fn render_confirm_html(token: &str, payload: &ActionTokenPayload, now_ts: i64) -> String {
    let remaining_min = ((payload.exp - now_ts).max(0) + 59) / 60;
    let is_danger = matches!(
        payload.action.as_str(),
        "approve_deny" | "pause_autonomy"
    );
    let accent = if is_danger { "#e11d48" } else { "#0284c7" };
    let label_esc = html_escape(&payload.label);
    let action_esc = html_escape(&payload.action);
    let target_esc = html_escape(&payload.target_id);
    let detail_esc = html_escape(&payload.detail);
    let token_esc = html_escape(token);

    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>Khora Quick Action</title>\
<style>\
body{{margin:0;padding:20px;font-family:-apple-system,BlinkMacSystemFont,Segoe UI,Roboto,sans-serif;\
background:#0f172a;color:#f8fafc;display:flex;justify-content:center;align-items:center;min-height:100vh;box-sizing:border-box;}}\
.card{{width:100%;max-width:420px;background:#1e293b;border:1px solid #334155;border-radius:16px;\
padding:22px;box-shadow:0 20px 50px rgba(0,0,0,0.45);}}\
.eyebrow{{font-size:11px;letter-spacing:.08em;text-transform:uppercase;color:#94a3b8;margin-bottom:8px;}}\
h1{{margin:0 0 12px;font-size:20px;line-height:1.35;}}\
.meta{{background:#0f172a;border:1px solid #334155;border-radius:10px;padding:12px;font-size:13px;\
line-height:1.6;color:#cbd5e1;word-break:break-word;margin-bottom:18px;}}\
.meta b{{color:#f8fafc;}}\
.btn{{width:100%;padding:14px 18px;border:none;border-radius:12px;background:{accent};color:#fff;\
font-size:16px;font-weight:700;cursor:pointer;}}\
.btn:active{{opacity:.88;}}\
.foot{{margin-top:12px;font-size:12px;color:#94a3b8;text-align:center;}}\
</style></head><body><div class=\"card\">\
<div class=\"eyebrow\">KHORA ONE-TIME OPERATOR ACTION</div>\
<h1>{label_esc}</h1>\
<div class=\"meta\"><div><b>Action:</b> {action_esc}</div>\
<div><b>Target:</b> {target_esc}</div>\
<div><b>Context:</b> {detail_esc}</div>\
<div><b>Expires in:</b> ~{remaining_min} min (single-use)</div></div>\
<form method=\"POST\" action=\"/v1/actions/confirm\">\
<input type=\"hidden\" name=\"token\" value=\"{token_esc}\">\
<button class=\"btn\" type=\"submit\">Confirm: {label_esc}</button>\
</form>\
<div class=\"foot\">Verified by HMAC-SHA256. Safe against link previews.</div>\
</div></body></html>"
    )
}

/// Renders a mobile-first HTML result card for `POST /v1/actions/confirm` or errors.
#[must_use]
pub fn render_result_html(ok: bool, title: &str, detail: &str) -> String {
    let badge_bg = if ok { "#059669" } else { "#e11d48" };
    let badge_txt = if ok { "COMPLETED" } else { "FAILED" };
    let title_esc = html_escape(title);
    let detail_esc = html_escape(detail);
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>Khora Action Result</title>\
<style>\
body{{margin:0;padding:20px;font-family:-apple-system,BlinkMacSystemFont,Segoe UI,Roboto,sans-serif;\
background:#0f172a;color:#f8fafc;display:flex;justify-content:center;align-items:center;min-height:100vh;box-sizing:border-box;}}\
.card{{width:100%;max-width:420px;background:#1e293b;border:1px solid #334155;border-radius:16px;\
padding:22px;box-shadow:0 20px 50px rgba(0,0,0,0.45);}}\
.pill{{display:inline-block;padding:4px 10px;border-radius:999px;background:{badge_bg};color:#fff;\
font-size:11px;font-weight:700;letter-spacing:.06em;margin-bottom:10px;}}\
h1{{margin:0 0 10px;font-size:19px;line-height:1.35;}}\
.detail{{background:#0f172a;border:1px solid #334155;border-radius:10px;padding:12px;font-size:13px;\
line-height:1.6;color:#cbd5e1;word-break:break-word;margin-bottom:14px;}}\
a.back{{display:block;text-align:center;color:#38bdf8;text-decoration:none;font-size:13px;font-weight:600;}}\
</style></head><body><div class=\"card\">\
<div class=\"pill\">{badge_txt}</div>\
<h1>{title_esc}</h1>\
<div class=\"detail\">{detail_esc}</div>\
<a class=\"back\" href=\"/\">Open Khora Console</a>\
</div></body></html>"
    )
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        format!(
            "{}...",
            s.chars().take(max_chars.saturating_sub(3)).collect::<String>()
        )
    }
}

fn html_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn base64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        }
    }
    out
}

fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'-' => Some(62),
            b'_' => Some(63),
            _ => None,
        }
    }
    let bytes = input.as_bytes();
    if bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let mut i = 0;
    while i < bytes.len() {
        let v0 = val(bytes[i])?;
        let v1 = val(*bytes.get(i + 1)?)?;
        out.push((v0 << 2) | (v1 >> 4));
        if let Some(&b2) = bytes.get(i + 2) {
            let v2 = val(b2)?;
            out.push((v1 << 4) | (v2 >> 2));
            if let Some(&b3) = bytes.get(i + 3) {
                let v3 = val(b3)?;
                out.push((v2 << 6) | v3);
            }
        }
        i += 4;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_verify_consume_and_anti_replay_work() {
        let mgr = ActionLinkManager::from_secret([7u8; 32]);
        let tok = mgr.sign_token("approve_allow", "apr_1", "Allow Once", "tool=cmd.exec", 1_000, 600);

        // GET preview verifies without consuming.
        let p1 = mgr.verify_token(&tok, 1_100).expect("verify ok");
        assert_eq!(p1.action, "approve_allow");
        assert_eq!(p1.target_id, "apr_1");
        assert!(mgr.verify_token(&tok, 1_200).is_ok());

        // POST execution consumes once and blocks replay.
        let p2 = mgr.consume_token(&tok, 1_250).expect("consume ok");
        assert_eq!(p2.nonce, p1.nonce);
        assert_eq!(mgr.consume_token(&tok, 1_251), Err(ActionLinkError::AlreadyConsumed));
        assert_eq!(mgr.verify_token(&tok, 1_252), Err(ActionLinkError::AlreadyConsumed));
    }

    #[test]
    fn tampered_and_expired_tokens_are_rejected() {
        let mgr = ActionLinkManager::from_secret([9u8; 32]);
        let tok = mgr.sign_token("pause_autonomy", "world", "Pause", "detail", 1_000, 120);
        let mut tampered = tok.clone();
        let last = tampered.pop().unwrap_or('A');
        tampered.push(if last == 'A' { 'B' } else { 'A' });
        assert_eq!(mgr.verify_token(&tampered, 1_010), Err(ActionLinkError::InvalidSignature));
        assert_eq!(mgr.verify_token(&tok, 1_200), Err(ActionLinkError::Expired));
    }

    #[test]
    fn builds_dingtalk_buttons_for_approval_and_human_notice() {
        let mgr = ActionLinkManager::from_secret([3u8; 32]);
        let render = WebhookRenderConfig {
            console_url: Some("https://console.example.com".to_string()),
            ..Default::default()
        };
        let apr_btns = mgr.build_buttons_for_event(
            &render,
            "approval_requested",
            &serde_json::json!({ "approval_id": "apr_9", "node_id": "n_mac_codex", "tool_id": "cli.command_exec" }),
            2_000,
        );
        assert_eq!(apr_btns.len(), 3);
        assert!(apr_btns[0].url.starts_with("https://console.example.com/v1/actions/confirm?token="));

        let notice_btns = mgr.build_buttons_for_event(
            &render,
            "human_notice",
            &serde_json::json!({ "from_node_id": "n_gemini", "title": "Unlock phone" }),
            2_000,
        );
        assert_eq!(notice_btns.len(), 2);
    }
}
