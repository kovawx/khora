//! Pluggable Feishu / Lark channel driver (Event Callback inbound + streaming interactive card
//! reply + inbound image/sticker/file/post media download into `/v1/files`).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::channels::ChannelBidirectionalConfig;
use crate::channels::inbound::{
    ChannelReplySink, InboundMessage, InboundReply, StreamProgressSnapshot,
    deliver_inbound_with_sink,
};
use crate::media::{MediaRecord, save_media_bytes};
use crate::state::HubState;

const FEISHU_TOKEN_URL: &str =
    "https://open.feishu.cn/open-apis/auth/v3/tenant_access_token/internal";

/// Handles a Feishu/Lark Event Subscription HTTP webhook (`url_verification` + `im.message.receive_v1`).
///
/// Always returns an immediate JSON response so Feishu's 3-second webhook deadline never times out;
/// media download, agent execution, streaming card updates & final reply run asynchronously.
pub fn handle_feishu_event_webhook(
    state: Arc<HubState>,
    channel_id: String,
    cfg: ChannelBidirectionalConfig,
    payload: Value,
) -> Result<Value, String> {
    let expected_tok = cfg
        .verification_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(expected) = expected_tok {
        let provided = payload
            .get("token")
            .or_else(|| payload.get("header").and_then(|h| h.get("token")))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if provided != expected {
            return Err("invalid_verification_token".to_string());
        }
    }

    if payload.get("type").and_then(Value::as_str) == Some("url_verification")
        && let Some(challenge) = payload.get("challenge").and_then(Value::as_str)
    {
        return Ok(json!({ "challenge": challenge }));
    }

    let event_type = payload
        .get("header")
        .and_then(|h| h.get("event_type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if event_type != "im.message.receive_v1" {
        return Ok(json!({ "ok": true, "ignored": true }));
    }

    let event = payload.get("event").cloned().unwrap_or(Value::Null);
    let message = event.get("message").cloned().unwrap_or(Value::Null);
    let chat_id = message
        .get("chat_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let parent_id = message
        .get("parent_id")
        .or_else(|| message.get("root_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let message_id = message
        .get("message_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let message_type = message
        .get("message_type")
        .and_then(Value::as_str)
        .unwrap_or("text")
        .trim()
        .to_ascii_lowercase();
    let sender_id = event
        .get("sender")
        .and_then(|s| s.get("sender_id"))
        .and_then(|ids| ids.get("open_id").or_else(|| ids.get("user_id")))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let raw_content = message
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("");
    let extracted = extract_feishu_inbound(&message_type, raw_content);
    if extracted.text.is_empty() && extracted.media_items.is_empty() {
        return Ok(json!({ "ok": true, "ignored": true }));
    }

    state.set_channel_status(&channel_id, |st| {
        st.provider = "feishu".to_string();
        st.enabled = true;
        st.connected = true;
        st.state = "ready_webhook".to_string();
        st.messages_handled = st.messages_handled.saturating_add(1);
    });

    tokio::spawn(async move {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let has_creds =
            !cfg.client_id.trim().is_empty() && !cfg.client_secret.trim().is_empty();
        let mut tenant_token = if has_creds {
            fetch_feishu_tenant_token(&http, &cfg.client_id, &cfg.client_secret)
                .await
                .ok()
        } else {
            None
        };

        let mut attachments: Vec<MediaRecord> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        if !extracted.media_items.is_empty() && !message_id.is_empty() {
            if let Some(ref tok) = tenant_token {
                for item in &extracted.media_items {
                    match download_feishu_media_resource(
                        &http,
                        tok,
                        &message_id,
                        item,
                        &state,
                        &sender_id,
                        &channel_id,
                    )
                    .await
                    {
                        Ok(rec) => attachments.push(rec),
                        Err(err) => {
                            tracing::warn!(
                                channel_id = %channel_id,
                                kind = %item.kind,
                                error = %err,
                                "feishu_media_download_failed"
                            );
                            notes.push(format!(
                                "[attachment download failed ({}): {err}]",
                                item.kind
                            ));
                        }
                    }
                }
            } else {
                notes.push("[attachment download skipped: missing Feishu app credentials]".to_string());
            }
        }

        let mut text = extracted.text;
        if !notes.is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&notes.join("\n"));
        }

        let inbound_msg = InboundMessage {
            channel_id: channel_id.clone(),
            provider: "feishu".to_string(),
            sender_id: sender_id.clone(),
            text,
            explicit_space_id: None,
            explicit_node_id: None,
            allowed_sender_ids: cfg.allowed_sender_ids.clone(),
            attachments,
            conversation_id: chat_id.or_else(|| {
                if sender_id.is_empty() {
                    None
                } else {
                    Some(format!("dm:{sender_id}"))
                }
            }),
            message_id: if message_id.is_empty() {
                None
            } else {
                Some(message_id.clone())
            },
            reply_to_message_id: parent_id,
            quoted_text: None,
            quoted_sender: None,
        };

        if tenant_token.is_none() && has_creds {
            tenant_token = fetch_feishu_tenant_token(&http, &cfg.client_id, &cfg.client_secret)
                .await
                .ok();
        }

        let sink = FeishuReplySink {
            state: Arc::clone(&state),
            http,
            channel_id,
            cfg,
            reply_to_message_id: message_id,
            tenant_token,
            live_card_message_id: None,
            live_card_title: "Khora".to_string(),
            last_snapshot: None,
            card_sealed: false,
        };
        let _ = deliver_inbound_with_sink(state, inbound_msg, sink).await;
    });

    Ok(json!({ "ok": true }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FeishuInboundMedia {
    file_key: String,
    resource_type: String,
    kind: String,
    filename: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct FeishuExtractedInbound {
    text: String,
    media_items: Vec<FeishuInboundMedia>,
}

fn extract_feishu_inbound(message_type: &str, raw_content: &str) -> FeishuExtractedInbound {
    let parsed = serde_json::from_str::<Value>(raw_content).ok();
    let mut text_parts: Vec<String> = Vec::new();
    let mut media_items: Vec<FeishuInboundMedia> = Vec::new();

    match message_type {
        "text" => {
            let clean = extract_feishu_text(raw_content);
            if !clean.is_empty() {
                text_parts.push(clean);
            }
        }
        "image" => {
            if let Some(key) = parsed
                .as_ref()
                .and_then(|v| v.get("image_key"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                media_items.push(FeishuInboundMedia {
                    file_key: key.to_string(),
                    resource_type: "image".to_string(),
                    kind: "image".to_string(),
                    filename: None,
                });
            }
        }
        "sticker" => {
            if let Some(key) = parsed
                .as_ref()
                .and_then(|v| v.get("file_key").or_else(|| v.get("image_key")))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                media_items.push(FeishuInboundMedia {
                    file_key: key.to_string(),
                    resource_type: "image".to_string(),
                    kind: "sticker".to_string(),
                    filename: Some("sticker.png".to_string()),
                });
            }
        }
        "file" | "audio" | "media" => {
            if let Some(key) = parsed
                .as_ref()
                .and_then(|v| v.get("file_key"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let kind = match message_type {
                    "audio" => "audio",
                    "media" => "video",
                    _ => "file",
                };
                media_items.push(FeishuInboundMedia {
                    file_key: key.to_string(),
                    resource_type: "file".to_string(),
                    kind: kind.to_string(),
                    filename: parsed
                        .as_ref()
                        .and_then(|v| v.get("file_name"))
                        .and_then(Value::as_str)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty()),
                });
            }
        }
        "post" => {
            if let Some(obj) = parsed.as_ref() {
                if let Some(title) = obj
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    text_parts.push(title.to_string());
                }
                if let Some(rows) = obj.get("content").and_then(Value::as_array) {
                    for row in rows {
                        if let Some(elems) = row.as_array() {
                            for el in elems {
                                let tag = el.get("tag").and_then(Value::as_str).unwrap_or("");
                                if tag == "text"
                                    && let Some(t) = el
                                        .get("text")
                                        .and_then(Value::as_str)
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                {
                                    text_parts.push(t.to_string());
                                } else if tag == "img"
                                    && let Some(key) = el
                                        .get("image_key")
                                        .and_then(Value::as_str)
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                {
                                    media_items.push(FeishuInboundMedia {
                                        file_key: key.to_string(),
                                        resource_type: "image".to_string(),
                                        kind: "image".to_string(),
                                        filename: None,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        _ => {
            let clean = extract_feishu_text(raw_content);
            if !clean.is_empty() {
                text_parts.push(clean);
            }
        }
    }

    FeishuExtractedInbound {
        text: text_parts.join(" ").trim().to_string(),
        media_items,
    }
}

/// Extracts clean text from a Feishu `im.message.receive_v1` JSON content string,
/// stripping `@_user_*` mention placeholders.
#[must_use]
pub fn extract_feishu_text(raw_content: &str) -> String {
    let raw_text = serde_json::from_str::<Value>(raw_content)
        .ok()
        .and_then(|v| v.get("text").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| raw_content.to_string());
    let cleaned: Vec<&str> = raw_text
        .split_whitespace()
        .filter(|tok| !tok.starts_with("@_user_"))
        .collect();
    cleaned.join(" ")
}

struct FeishuReplySink {
    state: Arc<HubState>,
    http: reqwest::Client,
    channel_id: String,
    cfg: ChannelBidirectionalConfig,
    reply_to_message_id: String,
    tenant_token: Option<String>,
    live_card_message_id: Option<String>,
    live_card_title: String,
    last_snapshot: Option<StreamProgressSnapshot>,
    card_sealed: bool,
}

impl ChannelReplySink for FeishuReplySink {
    fn on_accepted<'a>(
        &'a mut self,
        node_id: &'a str,
        _turn_id: &'a str,
        initial_md: &'a str,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move {
            if self.reply_to_message_id.is_empty() {
                return false;
            }
            let Some(ref token) = self.tenant_token else {
                return false;
            };
            let title = format!("Khora - {node_id}");
            self.live_card_title = title.clone();
            if self.cfg.streaming_enabled {
                let card_json = build_feishu_process_card_json(
                    &title,
                    FeishuCardMode::Running,
                    None,
                    initial_md,
                );
                match reply_feishu_card_raw(&self.http, token, &self.reply_to_message_id, &card_json)
                    .await
                {
                    Ok(card_msg_id) if !card_msg_id.is_empty() => {
                        self.live_card_message_id = Some(card_msg_id);
                        return true;
                    }
                    Ok(_) => return false,
                    Err(err) => {
                        tracing::info!(
                            channel_id = %self.channel_id,
                            error = %err,
                            "feishu_card_reply_unavailable_falling_back_to_text_ack"
                        );
                    }
                }
            }
            let _ = reply_feishu_text(&self.http, token, &self.reply_to_message_id, initial_md).await;
            false
        })
    }

    fn on_stream_update<'a>(
        &'a mut self,
        _seq: u64,
        markdown: &'a str,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move {
            if self.card_sealed {
                return false;
            }
            let (Some(token), Some(card_id)) = (
                self.tenant_token.as_deref(),
                self.live_card_message_id.as_deref(),
            ) else {
                return false;
            };
            let card_json = build_feishu_process_card_json(
                &self.live_card_title,
                FeishuCardMode::Running,
                None,
                markdown,
            );
            patch_feishu_card_raw(&self.http, token, card_id, &card_json)
                .await
                .is_ok()
        })
    }

    fn on_process_update<'a>(
        &'a mut self,
        _seq: u64,
        snapshot: &'a StreamProgressSnapshot,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move {
            self.last_snapshot = Some(snapshot.clone());
            if self.card_sealed {
                return false;
            }
            let (Some(token), Some(card_id)) = (
                self.tenant_token.as_deref(),
                self.live_card_message_id.as_deref(),
            ) else {
                return false;
            };
            let body_md = if snapshot.accumulated.trim().is_empty() {
                snapshot
                    .phase_label
                    .as_deref()
                    .map(|p| format!("> {p}"))
                    .unwrap_or_else(|| "> Thinking...".to_string())
            } else {
                snapshot.accumulated.trim().to_string()
            };
            let card_json = build_feishu_process_card_json(
                &self.live_card_title,
                FeishuCardMode::Running,
                Some(snapshot),
                &body_md,
            );
            patch_feishu_card_raw(&self.http, token, card_id, &card_json)
                .await
                .is_ok()
        })
    }

    fn on_interaction_handoff<'a>(
        &'a mut self,
        notice: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            self.card_sealed = true;
            if let (Some(token), Some(card_id)) = (
                self.tenant_token.as_deref(),
                self.live_card_message_id.take(),
            ) {
                let seal_md = if notice.trim().is_empty() {
                    "Interaction pending below; final answer will arrive in a follow-up message."
                        .to_string()
                } else {
                    notice.trim().to_string()
                };
                let card_json = build_feishu_process_card_json(
                    &self.live_card_title,
                    FeishuCardMode::Completed,
                    self.last_snapshot.as_ref(),
                    &seal_md,
                );
                let _ = patch_feishu_card_raw(&self.http, token, &card_id, &card_json).await;
            }
        })
    }

    fn on_final<'a>(
        &'a mut self,
        _seq: u64,
        reply: &'a InboundReply,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>> {
        Box::pin(async move {
            if self.reply_to_message_id.is_empty() {
                return None;
            }
            if self.tenant_token.is_none()
                && !self.cfg.client_id.trim().is_empty()
                && !self.cfg.client_secret.trim().is_empty()
            {
                self.tenant_token = fetch_feishu_tenant_token(
                    &self.http,
                    &self.cfg.client_id,
                    &self.cfg.client_secret,
                )
                .await
                .ok();
            }
            let Some(mut token) = self.tenant_token.clone() else {
                return None;
            };
            let mode = if reply.is_error() {
                FeishuCardMode::Failed
            } else {
                FeishuCardMode::Completed
            };
            let final_card_json = build_feishu_process_card_json(
                &reply.title,
                mode,
                self.last_snapshot.as_ref(),
                &reply.markdown,
            );
            if !self.card_sealed
                && let Some(card_id) = self.live_card_message_id.take()
            {
                if patch_feishu_card_raw(&self.http, &token, &card_id, &final_card_json)
                    .await
                    .is_ok()
                {
                    return Some(card_id);
                }
                if let Ok(fresh) = fetch_feishu_tenant_token(
                    &self.http,
                    &self.cfg.client_id,
                    &self.cfg.client_secret,
                )
                .await
                {
                    token = fresh.clone();
                    self.tenant_token = Some(fresh);
                    if patch_feishu_card_raw(&self.http, &token, &card_id, &final_card_json)
                        .await
                        .is_ok()
                    {
                        return Some(card_id);
                    }
                }
            }
            match reply_feishu_card_raw(
                &self.http,
                &token,
                &self.reply_to_message_id,
                &final_card_json,
            )
            .await
            {
                Ok(mid) => return Some(mid),
                Err(_) => {
                    if let Err(err) = reply_feishu_text(
                        &self.http,
                        &token,
                        &self.reply_to_message_id,
                        &reply.markdown,
                    )
                    .await
                    {
                        tracing::warn!(channel_id = %self.channel_id, error = %err, "channel_feishu_reply_failed");
                        self.state.set_channel_status(&self.channel_id, |st| {
                            st.last_error = Some(err);
                        });
                    }
                }
            }
            None
        })
    }
}

async fn fetch_feishu_tenant_token(
    http: &reqwest::Client,
    app_id: &str,
    app_secret: &str,
) -> Result<String, String> {
    let tok_resp = http
        .post(FEISHU_TOKEN_URL)
        .json(&json!({
            "app_id": app_id.trim(),
            "app_secret": app_secret.trim(),
        }))
        .send()
        .await
        .map_err(|e| format!("feishu_token_http_error: {e}"))?;
    let tok_json: Value = tok_resp
        .json()
        .await
        .map_err(|e| format!("feishu_token_parse_error: {e}"))?;
    tok_json
        .get("tenant_access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("feishu_token_missing: {tok_json}"))
}

async fn download_feishu_media_resource(
    http: &reqwest::Client,
    tenant_token: &str,
    message_id: &str,
    item: &FeishuInboundMedia,
    state: &HubState,
    sender_id: &str,
    channel_id: &str,
) -> Result<MediaRecord, String> {
    let url = format!(
        "https://open.feishu.cn/open-apis/im/v1/messages/{}/resources/{}?type={}",
        message_id.trim(),
        item.file_key.trim(),
        item.resource_type
    );
    let resp = http
        .get(&url)
        .bearer_auth(tenant_token)
        .send()
        .await
        .map_err(|e| format!("feishu_resource_http_error: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("feishu_resource_http_{}", resp.status().as_u16()));
    }
    let hint_mime = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("feishu_resource_read_error: {e}"))?;
    save_media_bytes(
        state,
        &bytes,
        item.filename.as_deref(),
        hint_mime.as_deref(),
        Some(&item.kind),
        if sender_id.trim().is_empty() {
            "feishu_user"
        } else {
            sender_id
        },
        Some(channel_id),
    )
    .map_err(|e| format!("media_store_error: {e:?}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FeishuCardMode {
    Running,
    Completed,
    Failed,
}

fn build_collapsible_panel(title: &str, body_md: &str, expanded: bool) -> Value {
    json!({
        "tag": "collapsible_panel",
        "expanded": expanded,
        "header": {
            "title": {
                "tag": "plain_text",
                "content": title
            }
        },
        "elements": [
            {
                "tag": "markdown",
                "content": body_md
            }
        ]
    })
}

/// Builds a Feishu Card Schema 2.0 payload separating live process traces (Thinking collapsed,
/// Tools expanded while running; unified collapsed Process Details on completion) from the
/// clean final answer Markdown (modeled on dsh-im Issue #326).
fn build_feishu_process_card_json(
    title: &str,
    mode: FeishuCardMode,
    snapshot: Option<&StreamProgressSnapshot>,
    body_markdown: &str,
) -> String {
    let template = match mode {
        FeishuCardMode::Running => "blue",
        FeishuCardMode::Completed => "green",
        FeishuCardMode::Failed => "red",
    };
    let mut elements: Vec<Value> = Vec::new();

    match mode {
        FeishuCardMode::Running => {
            if let Some(snap) = snapshot {
                if !snap.thinking_lines.is_empty() {
                    let md = snap
                        .thinking_lines
                        .iter()
                        .map(|s| format!("- {s}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    elements.push(build_collapsible_panel("Thinking", &md, false));
                }
                if !snap.tool_steps.is_empty() {
                    let md = snap
                        .tool_steps
                        .iter()
                        .map(|s| format!("- {s}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    elements.push(build_collapsible_panel("Tools", &md, true));
                }
            }
            elements.push(json!({ "tag": "markdown", "content": body_markdown }));
        }
        FeishuCardMode::Completed | FeishuCardMode::Failed => {
            elements.push(json!({ "tag": "markdown", "content": body_markdown }));
            if let Some(snap) = snapshot {
                let mut detail_sections: Vec<String> = Vec::new();
                if !snap.thinking_lines.is_empty() {
                    detail_sections.push(format!(
                        "**Thinking**\n{}",
                        snap.thinking_lines
                            .iter()
                            .map(|s| format!("- {s}"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    ));
                }
                if !snap.tool_steps.is_empty() {
                    detail_sections.push(format!(
                        "**Tools**\n{}",
                        snap.tool_steps
                            .iter()
                            .map(|s| format!("- {s}"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    ));
                }
                if !detail_sections.is_empty() {
                    elements.push(build_collapsible_panel(
                        "Process Details",
                        &detail_sections.join("\n\n"),
                        false,
                    ));
                }
            }
        }
    }

    json!({
        "schema": "2.0",
        "config": { "wide_screen_mode": true, "update_multi": true },
        "header": {
            "template": template,
            "title": { "tag": "plain_text", "content": title }
        },
        "body": {
            "elements": elements
        }
    })
    .to_string()
}

async fn reply_feishu_card_raw(
    http: &reqwest::Client,
    tenant_token: &str,
    message_id: &str,
    card_json: &str,
) -> Result<String, String> {
    let reply_url = format!(
        "https://open.feishu.cn/open-apis/im/v1/messages/{}/reply",
        message_id.trim()
    );
    let resp = http
        .post(&reply_url)
        .bearer_auth(tenant_token)
        .json(&json!({
            "msg_type": "interactive",
            "content": card_json,
        }))
        .send()
        .await
        .map_err(|e| format!("feishu_card_reply_http_error: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("feishu_card_reply_http_{}", status.as_u16()));
    }
    let val = serde_json::from_str::<Value>(&text).unwrap_or(Value::Null);
    if val.get("code").and_then(Value::as_i64).unwrap_or(0) != 0 {
        return Err(format!(
            "feishu_card_reply_api: {}",
            text.chars().take(160).collect::<String>()
        ));
    }
    Ok(val
        .get("data")
        .and_then(|d| d.get("message_id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string())
}

async fn patch_feishu_card_raw(
    http: &reqwest::Client,
    tenant_token: &str,
    card_message_id: &str,
    card_json: &str,
) -> Result<(), String> {
    let url = format!(
        "https://open.feishu.cn/open-apis/im/v1/messages/{}",
        card_message_id.trim()
    );
    let resp = http
        .patch(&url)
        .bearer_auth(tenant_token)
        .json(&json!({
            "content": card_json,
        }))
        .send()
        .await
        .map_err(|e| format!("feishu_card_patch_http_error: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("feishu_card_patch_http_{}", status.as_u16()));
    }
    if let Ok(val) = serde_json::from_str::<Value>(&text)
        && val.get("code").and_then(Value::as_i64).unwrap_or(0) != 0
    {
        return Err(format!(
            "feishu_card_patch_api: {}",
            text.chars().take(160).collect::<String>()
        ));
    }
    Ok(())
}

async fn reply_feishu_text(
    http: &reqwest::Client,
    tenant_token: &str,
    message_id: &str,
    markdown: &str,
) -> Result<(), String> {
    let reply_url = format!(
        "https://open.feishu.cn/open-apis/im/v1/messages/{}/reply",
        message_id.trim()
    );
    let content_str = json!({ "text": markdown }).to_string();
    let resp = http
        .post(&reply_url)
        .bearer_auth(tenant_token)
        .json(&json!({
            "msg_type": "text",
            "content": content_str,
        }))
        .send()
        .await
        .map_err(|e| format!("feishu_reply_http_error: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("feishu_reply_http_{}", resp.status().as_u16()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_feishu_text_strips_mention_tokens() {
        let raw = r#"{"text":"@_user_1 /status"}"#;
        assert_eq!(extract_feishu_text(raw), "/status");
        assert_eq!(
            extract_feishu_text(r#"{"text":"@_user_1 /goal ship v2"}"#),
            "/goal ship v2"
        );
    }

    #[test]
    fn extract_feishu_inbound_handles_image_sticker_file_and_post() {
        let img = extract_feishu_inbound("image", r#"{"image_key":"img_v2_abc"}"#);
        assert_eq!(img.media_items.len(), 1);
        assert_eq!(img.media_items[0].kind, "image");
        assert_eq!(img.media_items[0].file_key, "img_v2_abc");

        let sticker = extract_feishu_inbound("sticker", r#"{"file_key":"stk_01"}"#);
        assert_eq!(sticker.media_items.len(), 1);
        assert_eq!(sticker.media_items[0].kind, "sticker");

        let file = extract_feishu_inbound(
            "file",
            r#"{"file_key":"file_01","file_name":"report.pdf"}"#,
        );
        assert_eq!(file.media_items.len(), 1);
        assert_eq!(file.media_items[0].kind, "file");
        assert_eq!(file.media_items[0].filename.as_deref(), Some("report.pdf"));

        let post = extract_feishu_inbound(
            "post",
            r#"{"title":"Bug","content":[[{"tag":"text","text":"see screenshot"},{"tag":"img","image_key":"img_post_1"}]]}"#,
        );
        assert_eq!(post.text, "Bug see screenshot");
        assert_eq!(post.media_items.len(), 1);
        assert_eq!(post.media_items[0].file_key, "img_post_1");
    }

    #[test]
    fn feishu_process_card_separates_running_and_completed_collapsible_panels() {
        let snap = StreamProgressSnapshot {
            node_id: "n_gemini".to_string(),
            turn_id: "t_99".to_string(),
            phase_label: Some("Tool: cargo test".to_string()),
            thinking_lines: vec!["Analyzing build output".to_string()],
            tool_steps: vec!["cargo test".to_string()],
            accumulated: "Working on it".to_string(),
        };

        let running_raw = build_feishu_process_card_json(
            "Khora - n_gemini",
            FeishuCardMode::Running,
            Some(&snap),
            "Working on it",
        );
        let running: Value = serde_json::from_str(&running_raw).unwrap_or(Value::Null);
        assert_eq!(running["schema"], "2.0");
        assert_eq!(running["header"]["template"], "blue");
        let r_elems = running["body"]["elements"].as_array().cloned().unwrap_or_default();
        assert_eq!(r_elems.len(), 3);
        assert_eq!(r_elems[0]["header"]["title"]["content"], "Thinking");
        assert_eq!(r_elems[0]["expanded"], false);
        assert_eq!(r_elems[1]["header"]["title"]["content"], "Tools");
        assert_eq!(r_elems[1]["expanded"], true);

        let done_raw = build_feishu_process_card_json(
            "Khora - n_gemini",
            FeishuCardMode::Completed,
            Some(&snap),
            "All 25 tests passed.",
        );
        let done: Value = serde_json::from_str(&done_raw).unwrap_or(Value::Null);
        assert_eq!(done["header"]["template"], "green");
        let d_elems = done["body"]["elements"].as_array().cloned().unwrap_or_default();
        assert_eq!(d_elems.len(), 2);
        assert_eq!(d_elems[0]["tag"], "markdown");
        assert_eq!(d_elems[0]["content"], "All 25 tests passed.");
        assert_eq!(d_elems[1]["header"]["title"]["content"], "Process Details");
        assert_eq!(d_elems[1]["expanded"], false);
    }
}
