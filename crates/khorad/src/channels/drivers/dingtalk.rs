//! Pluggable DingTalk channel driver (outbound Stream WSS bidirectional bridge).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::channels::ChannelBidirectionalConfig;
use crate::channels::inbound::{
    ChannelReplySink, InboundMessage, InboundReply, deliver_inbound_with_sink,
};
use crate::media::{MediaRecord, save_media_bytes};
use crate::state::HubState;

const DINGTALK_OPEN_URL: &str = "https://api.dingtalk.com/v1.0/gateway/connections/open";
const DINGTALK_OAUTH_URL: &str = "https://api.dingtalk.com/v1.0/oauth2/accessToken";
const DINGTALK_OTO_SEND_URL: &str = "https://api.dingtalk.com/v1.0/robot/oToMessages/batchSend";
const DINGTALK_GROUP_SEND_URL: &str = "https://api.dingtalk.com/v1.0/robot/groupMessages/send";
const DINGTALK_FILE_DOWNLOAD_URL: &str = "https://api.dingtalk.com/v1.0/robot/messageFiles/download";
const DINGTALK_CARD_CREATE_DELIVER_URL: &str =
    "https://api.dingtalk.com/v1.0/card/instances/createAndDeliver";
const DINGTALK_CARD_STREAMING_URL: &str = "https://api.dingtalk.com/v1.0/card/streaming";
const DINGTALK_CARD_UPDATE_URL: &str = "https://api.dingtalk.com/v1.0/card/instances";
const DINGTALK_EMOTION_REPLY_URL: &str = "https://api.dingtalk.com/v1.0/robot/emotion/reply";
const DINGTALK_EMOTION_RECALL_URL: &str = "https://api.dingtalk.com/v1.0/robot/emotion/recall";
const DINGTALK_BOT_TOPIC: &str = "/v1.0/im/bot/messages/get";
const DEFAULT_DINGTALK_AI_CARD_TEMPLATE_ID: &str = "02fcf2f4-5e02-4a85-b672-46d1f715543e.schema";
const DINGTALK_TEXT_REACTION_ID: &str = "2659900";
const DINGTALK_TEXT_REACTION_BG: &str = "im_bg_1";
const DINGTALK_REACTION_THINKING: &str = "\u{1f914} Thinking";
const DINGTALK_REACTION_DONE: &str = "\u{2705} Done";
const DINGTALK_REACTION_ERROR: &str = "\u{274c} Failed";
const DINGTALK_CARD_SEALED_TEXT: &str = "Card closed; see follow-up message below.";

#[derive(Debug, Deserialize)]
struct OpenConnectionResponse {
    endpoint: String,
    ticket: String,
}

/// Builds a DingTalk Stream protocol ACK JSON response frame.
#[must_use]
pub fn build_stream_ack(message_id: &str, data: String) -> String {
    json!({
        "code": 200,
        "headers": {
            "contentType": "application/json",
            "messageId": message_id,
        },
        "message": "OK",
        "data": data,
    })
    .to_string()
}

/// Runs a single DingTalk Stream WSS worker loop for `channel_id` until aborted by `ChannelManager`.
pub async fn run_dingtalk_stream_channel(
    state: Arc<HubState>,
    channel_id: String,
    cfg: ChannelBidirectionalConfig,
) {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    if cfg.client_id.trim().is_empty() || cfg.client_secret.trim().is_empty() {
        state.set_channel_status(&channel_id, |st| {
            st.provider = "dingtalk".to_string();
            st.enabled = true;
            st.connected = false;
            st.state = "missing_credentials".to_string();
        });
        return;
    }

    loop {
        state.set_channel_status(&channel_id, |st| {
            st.provider = "dingtalk".to_string();
            st.enabled = true;
            st.connected = false;
            st.state = "connecting".to_string();
        });

        match open_stream_ticket(&http, &cfg).await {
            Ok(open) => {
                let ws_url = format!(
                    "{}?ticket={}",
                    open.endpoint.trim_end_matches('/'),
                    open.ticket.trim()
                );
                match tokio_tungstenite::connect_async(&ws_url).await {
                    Ok((ws_stream, _)) => {
                        let now_ts = state.now_ts();
                        state.set_channel_status(&channel_id, |st| {
                            st.provider = "dingtalk".to_string();
                            st.enabled = true;
                            st.connected = true;
                            st.state = "connected".to_string();
                            st.last_error = None;
                            st.last_connected_ts = now_ts;
                        });
                        tracing::info!(
                            channel_id = %channel_id,
                            client_id = %cfg.client_id,
                            "channel_dingtalk_stream_connected"
                        );
                        run_ws_session(
                            Arc::clone(&state),
                            http.clone(),
                            channel_id.clone(),
                            cfg.clone(),
                            ws_stream,
                        )
                        .await;
                        state.set_channel_status(&channel_id, |st| {
                            st.connected = false;
                            st.state = "reconnecting".to_string();
                        });
                    }
                    Err(err) => {
                        let msg = format!("ws_connect_failed: {err}");
                        tracing::warn!(channel_id = %channel_id, error = %msg, "channel_dingtalk_ws_failed");
                        state.set_channel_status(&channel_id, |st| {
                            st.connected = false;
                            st.state = "error".to_string();
                            st.last_error = Some(msg);
                        });
                    }
                }
            }
            Err(err) => {
                tracing::warn!(channel_id = %channel_id, error = %err, "channel_dingtalk_open_failed");
                state.set_channel_status(&channel_id, |st| {
                    st.connected = false;
                    st.state = "error".to_string();
                    st.last_error = Some(err);
                });
            }
        }

        tokio::time::sleep(Duration::from_secs(10)).await;
    }
}

async fn open_stream_ticket(
    http: &reqwest::Client,
    cfg: &ChannelBidirectionalConfig,
) -> Result<OpenConnectionResponse, String> {
    let body = json!({
        "clientId": cfg.client_id.trim(),
        "clientSecret": cfg.client_secret.trim(),
        "subscriptions": [
            { "type": "CALLBACK", "topic": DINGTALK_BOT_TOPIC }
        ],
        "ua": "khora-hub/0.1",
    });
    let resp = http
        .post(DINGTALK_OPEN_URL)
        .header("Accept", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("open_http_error: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let snippet: String = text.trim().chars().take(180).collect();
        return Err(format!("open_http_{}: {snippet}", status.as_u16()));
    }
    serde_json::from_str::<OpenConnectionResponse>(&text)
        .map_err(|e| format!("open_parse_error: {e}"))
}

async fn run_ws_session<S>(
    state: Arc<HubState>,
    http: reqwest::Client,
    channel_id: String,
    cfg: ChannelBidirectionalConfig,
    ws_stream: S,
) where
    S: StreamExt<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>>
        + SinkExt<WsMessage, Error = tokio_tungstenite::tungstenite::Error>
        + Unpin,
{
    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let mut ping_interval = tokio::time::interval(Duration::from_secs(25));
    ping_interval.tick().await;

    loop {
        tokio::select! {
            _ = ping_interval.tick() => {
                if ws_tx.send(WsMessage::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
            maybe_msg = ws_rx.next() => {
                let Some(frame_res) = maybe_msg else {
                    break;
                };
                let Ok(frame) = frame_res else {
                    break;
                };
                match frame {
                    WsMessage::Text(txt) => {
                        let Ok(val) = serde_json::from_str::<Value>(&txt) else {
                            continue;
                        };
                        let frame_type = val.get("type").and_then(Value::as_str).unwrap_or("");
                        let headers = val.get("headers");
                        let topic = headers
                            .and_then(|h| h.get("topic"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let message_id = headers
                            .and_then(|h| h.get("messageId"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let raw_data = val
                            .get("data")
                            .and_then(Value::as_str)
                            .unwrap_or("{}");

                        if frame_type == "SYSTEM" && topic == "ping" {
                            let ack = build_stream_ack(message_id, raw_data.to_string());
                            if ws_tx.send(WsMessage::Text(ack.into())).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        if frame_type == "SYSTEM" && topic == "disconnect" {
                            break;
                        }
                        if frame_type == "CALLBACK" {
                            let ack = build_stream_ack(message_id, "{}".to_string());
                            if ws_tx.send(WsMessage::Text(ack.into())).await.is_err() {
                                break;
                            }
                            if topic == DINGTALK_BOT_TOPIC {
                                let state_c = Arc::clone(&state);
                                let http_c = http.clone();
                                let ch_c = channel_id.clone();
                                let cfg_c = cfg.clone();
                                let data_owned = raw_data.to_string();
                                tokio::spawn(async move {
                                    handle_callback(state_c, http_c, ch_c, cfg_c, &data_owned).await;
                                });
                            }
                        }
                    }
                    WsMessage::Ping(payload) => {
                        if ws_tx.send(WsMessage::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    WsMessage::Close(_) => break,
                    _ => {}
                }
            }
        }
    }
}

async fn handle_callback(
    state: Arc<HubState>,
    http: reqwest::Client,
    channel_id: String,
    cfg: ChannelBidirectionalConfig,
    raw_data: &str,
) {
    let Ok(payload) = serde_json::from_str::<Value>(raw_data) else {
        return;
    };
    let Some(session_webhook) = payload
        .get("sessionWebhook")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
    else {
        return;
    };
    let sender_id = payload
        .get("senderStaffId")
        .or_else(|| payload.get("senderId"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let conv_type = payload
        .get("conversationType")
        .and_then(Value::as_str)
        .unwrap_or("1")
        .trim();
    let conv_id = payload
        .get("conversationId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let (learned_type, learned_target) = if conv_type == "2" && !conv_id.is_empty() {
        (Some("group".to_string()), Some(conv_id.clone()))
    } else if !sender_id.is_empty() {
        (Some("dm".to_string()), Some(sender_id.clone()))
    } else {
        (None, None)
    };
    if let (Some(lt), Some(ltarget)) = (learned_type.as_deref(), learned_target.as_deref()) {
        remember_dingtalk_chat_target(&state, &channel_id, lt, ltarget);
    }

    let extracted = extract_dingtalk_inbound(&payload);
    let mut cached_token: Option<String> = None;
    let mut attachments: Vec<MediaRecord> = Vec::new();
    let mut download_notes: Vec<String> = Vec::new();

    if !extracted.media_items.is_empty() {
        match fetch_dingtalk_access_token(&http, &cfg.client_id, &cfg.client_secret).await {
            Ok(tok) => {
                for item in &extracted.media_items {
                    match download_dingtalk_media_item(
                        &http,
                        &tok,
                        &cfg.client_id,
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
                                "dingtalk_media_download_failed"
                            );
                            download_notes.push(format!(
                                "[attachment download failed ({}): {err}]",
                                item.kind
                            ));
                        }
                    }
                }
                cached_token = Some(tok);
            }
            Err(err) => {
                tracing::warn!(
                    channel_id = %channel_id,
                    error = %err,
                    "dingtalk_media_oauth_failed"
                );
                download_notes.push(format!("[attachment oauth failed: {err}]"));
            }
        }
    }

    let mut content = extracted.text;
    if !download_notes.is_empty() {
        if !content.is_empty() {
            content.push('\n');
        }
        content.push_str(&download_notes.join("\n"));
    }

    state.set_channel_status(&channel_id, |st| {
        st.messages_handled = st.messages_handled.saturating_add(1);
    });

    let inbound_conversation_id = if conv_type == "2" && !conv_id.is_empty() {
        Some(conv_id.clone())
    } else if !sender_id.is_empty() {
        Some(format!("dm:{sender_id}"))
    } else {
        None
    };

    let open_msg_id = extracted.message_id.clone();
    let open_conv_id = if conv_id.is_empty() {
        None
    } else {
        Some(conv_id.clone())
    };
    let inbound_msg = InboundMessage {
        channel_id: channel_id.clone(),
        provider: "dingtalk".to_string(),
        sender_id: sender_id.clone(),
        text: content,
        explicit_space_id: None,
        explicit_node_id: None,
        allowed_sender_ids: cfg.allowed_sender_ids.clone(),
        attachments,
        conversation_id: inbound_conversation_id,
        message_id: extracted.message_id,
        reply_to_message_id: extracted.reply_to_message_id,
        quoted_text: extracted.quoted_text,
        quoted_sender: extracted.quoted_sender,
    };

    let sink = DingTalkReplySink {
        state: Arc::clone(&state),
        http,
        channel_id,
        cfg,
        session_webhook: session_webhook.to_string(),
        chat_type: learned_type,
        chat_target: learned_target,
        open_msg_id,
        open_conversation_id: open_conv_id,
        cached_token,
        reaction_active: false,
        card_session: None,
    };
    let _ = deliver_inbound_with_sink(state, inbound_msg, sink).await;
}

struct DingTalkReplySink {
    state: Arc<HubState>,
    http: reqwest::Client,
    channel_id: String,
    cfg: ChannelBidirectionalConfig,
    session_webhook: String,
    chat_type: Option<String>,
    chat_target: Option<String>,
    open_msg_id: Option<String>,
    open_conversation_id: Option<String>,
    cached_token: Option<String>,
    reaction_active: bool,
    card_session: Option<DingTalkAiCardSession>,
}

impl DingTalkReplySink {
    async fn ensure_token(&mut self) -> Option<String> {
        if let Some(ref tok) = self.cached_token {
            return Some(tok.clone());
        }
        let tok = fetch_dingtalk_access_token(
            &self.http,
            &self.cfg.client_id,
            &self.cfg.client_secret,
        )
        .await
        .ok()?;
        self.cached_token = Some(tok.clone());
        Some(tok)
    }

    async fn finish_reaction(&mut self, failed: bool) {
        let (Some(msg_id), Some(conv_id)) = (
            self.open_msg_id.clone(),
            self.open_conversation_id.clone(),
        ) else {
            return;
        };
        let Some(token) = self.ensure_token().await else {
            return;
        };
        if self.reaction_active {
            let _ = change_dingtalk_reaction(
                &self.http,
                &token,
                &self.cfg.client_id,
                &msg_id,
                &conv_id,
                DINGTALK_REACTION_THINKING,
                true,
            )
            .await;
            self.reaction_active = false;
        }
        let final_label = if failed {
            DINGTALK_REACTION_ERROR
        } else {
            DINGTALK_REACTION_DONE
        };
        let _ = change_dingtalk_reaction(
            &self.http,
            &token,
            &self.cfg.client_id,
            &msg_id,
            &conv_id,
            final_label,
            false,
        )
        .await;
    }
}

impl ChannelReplySink for DingTalkReplySink {
    fn on_received<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let (Some(msg_id), Some(conv_id)) = (
                self.open_msg_id.clone(),
                self.open_conversation_id.clone(),
            ) else {
                return;
            };
            let Some(token) = self.ensure_token().await else {
                return;
            };
            if change_dingtalk_reaction(
                &self.http,
                &token,
                &self.cfg.client_id,
                &msg_id,
                &conv_id,
                DINGTALK_REACTION_THINKING,
                false,
            )
            .await
            .is_ok()
            {
                self.reaction_active = true;
            }
        })
    }

    fn on_accepted<'a>(
        &'a mut self,
        node_id: &'a str,
        turn_id: &'a str,
        initial_md: &'a str,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move {
            if self.cfg.streaming_enabled
                && let (Some(ct), Some(target)) =
                    (self.chat_type.clone(), self.chat_target.clone())
            {
                let token_opt = self.ensure_token().await;
                if let Some(ref token) = token_opt {
                    let template_id = self
                        .cfg
                        .card_template_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(DEFAULT_DINGTALK_AI_CARD_TEMPLATE_ID);
                    let out_track_id = format!(
                        "kh_{}_{}_{}",
                        self.state.now_ts(),
                        turn_id,
                        self.state.next_media_seq()
                    );
                    match create_and_deliver_ai_card(
                        &self.http,
                        token,
                        &self.cfg.client_id,
                        template_id,
                        &out_track_id,
                        &ct,
                        &target,
                        initial_md,
                    )
                    .await
                    {
                        Ok(sess) => {
                            self.card_session = Some(sess);
                            return true;
                        }
                        Err(err) => {
                            tracing::info!(
                                channel_id = %self.channel_id,
                                error = %err,
                                "dingtalk_ai_card_unavailable_falling_back_to_session_ack"
                            );
                        }
                    }
                }
            }
            let ack_title = format!("Khora - {node_id}");
            let _ = reply_session_webhook(&self.http, &self.session_webhook, &ack_title, initial_md)
                .await;
            false
        })
    }

    fn on_stream_update<'a>(
        &'a mut self,
        seq: u64,
        markdown: &'a str,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move {
            let Some(ref mut sess) = self.card_session else {
                return false;
            };
            if sess.phase != AiCardPhase::Active {
                return false;
            }
            if stream_update_ai_card(&self.http, sess, seq, markdown, false)
                .await
                .is_ok()
            {
                return true;
            }
            // Stream update rejected or errored: seal card cleanly so on_final falls back to
            // standalone text delivery instead of leaving a hanging card.
            sess.phase = AiCardPhase::Failed;
            let _ = fail_ai_card(&self.http, sess, DINGTALK_CARD_SEALED_TEXT).await;
            false
        })
    }

    fn on_interaction_handoff<'a>(
        &'a mut self,
        notice: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            if let Some(mut sess) = self.card_session.take()
                && sess.phase == AiCardPhase::Active
            {
                sess.phase = AiCardPhase::Sealed;
                let seal_md = if notice.trim().is_empty() {
                    DINGTALK_CARD_SEALED_TEXT.to_string()
                } else {
                    format!("{}\n\n{DINGTALK_CARD_SEALED_TEXT}", notice.trim())
                };
                let _ = fail_ai_card(&self.http, &sess, &seal_md).await;
            }
        })
    }

    fn on_final<'a>(
        &'a mut self,
        seq: u64,
        reply: &'a InboundReply,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>> {
        Box::pin(async move {
            let mut delivered_id: Option<String> = None;
            let mut delivered = false;

            if let Some(mut sess) = self.card_session.take()
                && sess.phase == AiCardPhase::Active
            {
                if finalize_ai_card(&self.http, &mut sess, seq, &reply.markdown)
                    .await
                    .is_ok()
                {
                    sess.phase = AiCardPhase::Finished;
                    delivered_id = Some(sess.out_track_id.clone());
                    delivered = true;
                } else if let Ok(fresh_tok) = fetch_dingtalk_access_token(
                    &self.http,
                    &self.cfg.client_id,
                    &self.cfg.client_secret,
                )
                .await
                {
                    // Long-running turns may outlive the initial OAuth token; refresh once and retry.
                    self.cached_token = Some(fresh_tok.clone());
                    sess.access_token = fresh_tok;
                    if finalize_ai_card(&self.http, &mut sess, seq.saturating_add(1), &reply.markdown)
                        .await
                        .is_ok()
                    {
                        sess.phase = AiCardPhase::Finished;
                        delivered_id = Some(sess.out_track_id.clone());
                        delivered = true;
                    }
                }
                if !delivered {
                    sess.phase = AiCardPhase::Failed;
                    let _ = fail_ai_card(&self.http, &sess, DINGTALK_CARD_SEALED_TEXT).await;
                    tracing::warn!(
                        channel_id = %self.channel_id,
                        out_track_id = %sess.out_track_id,
                        "dingtalk_ai_card_finalize_failed_falling_back_to_standalone_text"
                    );
                }
            }

            if !delivered
                && reply_session_webhook(
                    &self.http,
                    &self.session_webhook,
                    &reply.title,
                    &reply.markdown,
                )
                .await
                .is_ok()
            {
                delivered = true;
            }

            // Tier-3 guaranteed delivery: if sessionWebhook expired during a long engineering turn,
            // fall back to DingTalk Enterprise Bot OpenAPI proactive send (`oToMessages` / `groupMessages`).
            if !delivered
                && let (Some(ct), Some(target)) =
                    (self.chat_type.as_deref(), self.chat_target.as_deref())
            {
                match send_dingtalk_openapi_markdown(
                    &self.http,
                    &self.cfg.client_id,
                    &self.cfg.client_secret,
                    ct,
                    target,
                    &reply.title,
                    &reply.markdown,
                )
                .await
                {
                    Ok(msg_key) => {
                        delivered_id = msg_key;
                        delivered = true;
                    }
                    Err(err) => {
                        tracing::warn!(
                            channel_id = %self.channel_id,
                            error = %err,
                            "dingtalk_tier3_openapi_fallback_failed"
                        );
                    }
                }
            }

            self.finish_reaction(reply.is_error() || !delivered).await;
            delivered_id
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DingTalkInboundMedia {
    download_code: String,
    kind: String,
    filename: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct DingTalkExtractedInbound {
    text: String,
    media_items: Vec<DingTalkInboundMedia>,
    message_id: Option<String>,
    reply_to_message_id: Option<String>,
    quoted_text: Option<String>,
    quoted_sender: Option<String>,
}

fn extract_dingtalk_inbound(payload: &Value) -> DingTalkExtractedInbound {
    let msgtype = payload
        .get("msgtype")
        .and_then(Value::as_str)
        .unwrap_or("text")
        .trim()
        .to_ascii_lowercase();
    let mut text_parts: Vec<String> = Vec::new();
    let mut media_items: Vec<DingTalkInboundMedia> = Vec::new();

    if let Some(t) = payload
        .get("text")
        .and_then(|v| v.get("content"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        text_parts.push(t.to_string());
    }

    let content_obj = payload.get("content");
    match msgtype.as_str() {
        "picture" | "sticker" | "emoji" => {
            if let Some(code) = content_obj
                .and_then(|c| c.get("downloadCode").or_else(|| c.get("pictureDownloadCode")))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let is_sticker = msgtype == "sticker"
                    || msgtype == "emoji"
                    || content_obj
                        .and_then(|c| c.get("type"))
                        .and_then(Value::as_str)
                        .is_some_and(|t| {
                            t.eq_ignore_ascii_case("sticker") || t.eq_ignore_ascii_case("emoji")
                        });
                media_items.push(DingTalkInboundMedia {
                    download_code: code.to_string(),
                    kind: if is_sticker {
                        "sticker".to_string()
                    } else {
                        "image".to_string()
                    },
                    filename: content_obj
                        .and_then(|c| c.get("fileName"))
                        .and_then(Value::as_str)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty()),
                });
            }
        }
        "file" => {
            if let Some(code) = content_obj
                .and_then(|c| c.get("downloadCode"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                media_items.push(DingTalkInboundMedia {
                    download_code: code.to_string(),
                    kind: "file".to_string(),
                    filename: content_obj
                        .and_then(|c| c.get("fileName"))
                        .and_then(Value::as_str)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty()),
                });
            }
        }
        "audio" => {
            if let Some(recog) = content_obj
                .and_then(|c| c.get("recognition"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                text_parts.push(recog.to_string());
            }
            if let Some(code) = content_obj
                .and_then(|c| c.get("downloadCode"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                media_items.push(DingTalkInboundMedia {
                    download_code: code.to_string(),
                    kind: "audio".to_string(),
                    filename: Some("voice.amr".to_string()),
                });
            }
        }
        "video" => {
            if let Some(code) = content_obj
                .and_then(|c| c.get("downloadCode"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                media_items.push(DingTalkInboundMedia {
                    download_code: code.to_string(),
                    kind: "video".to_string(),
                    filename: Some("video.mp4".to_string()),
                });
            }
        }
        "richtext" => {
            if let Some(items) = content_obj
                .and_then(|c| c.get("richText"))
                .and_then(Value::as_array)
            {
                for item in items {
                    if let Some(seg) = item
                        .get("text")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        text_parts.push(seg.to_string());
                    }
                    if let Some(code) = item
                        .get("downloadCode")
                        .or_else(|| item.get("pictureDownloadCode"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let item_type = item
                            .get("type")
                            .and_then(Value::as_str)
                            .unwrap_or("picture")
                            .to_ascii_lowercase();
                        let kind = if item_type == "sticker" || item_type == "emoji" {
                            "sticker"
                        } else if item_type == "file" {
                            "file"
                        } else {
                            "image"
                        };
                        media_items.push(DingTalkInboundMedia {
                            download_code: code.to_string(),
                            kind: kind.to_string(),
                            filename: item
                                .get("fileName")
                                .and_then(Value::as_str)
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty()),
                        });
                    }
                }
            }
        }
        _ => {}
    }

    let message_id = payload
        .get("msgId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    // Extract native DingTalk quote/reply metadata (supports top-level, `text.*`, and `content.*` shapes).
    let text_obj = payload.get("text");
    let replied_obj = payload
        .get("repliedMsg")
        .or_else(|| text_obj.and_then(|t| t.get("repliedMsg")))
        .or_else(|| content_obj.and_then(|c| c.get("repliedMsg")))
        .or_else(|| content_obj.and_then(|c| c.get("quoteMessage")));
    let is_reply_flag = payload
        .get("isReplyMsg")
        .or_else(|| text_obj.and_then(|t| t.get("isReplyMsg")))
        .or_else(|| content_obj.and_then(|c| c.get("isReplyMsg")))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let reply_to_message_id = payload
        .get("originalMsgId")
        .or_else(|| text_obj.and_then(|t| t.get("originalMsgId")))
        .or_else(|| content_obj.and_then(|c| c.get("originalMsgId")))
        .or_else(|| replied_obj.and_then(|r| r.get("msgId")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            if is_reply_flag {
                Some("reply_unknown".to_string())
            } else {
                None
            }
        });
    let quoted_sender = replied_obj
        .and_then(|r| {
            r.get("senderNick")
                .or_else(|| r.get("senderStaffId"))
                .or_else(|| r.get("senderId"))
        })
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut quoted_parts: Vec<String> = Vec::new();
    if let Some(robj) = replied_obj {
        let rcontent = robj.get("content");
        for candidate in [
            rcontent.and_then(|c| c.get("text")),
            rcontent.and_then(|c| c.get("title")),
            rcontent.and_then(|c| c.get("content")),
            robj.get("text").and_then(|t| t.get("content")),
            robj.get("content").filter(|v| v.is_string()),
        ] {
            if let Some(s) = candidate
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                quoted_parts.push(s.to_string());
                break;
            }
        }
        if let Some(rich) = rcontent
            .and_then(|c| c.get("richText"))
            .and_then(Value::as_array)
        {
            for item in rich {
                if let Some(seg) = item
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    quoted_parts.push(seg.to_string());
                }
                if let Some(code) = item
                    .get("downloadCode")
                    .or_else(|| item.get("pictureDownloadCode"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    media_items.push(DingTalkInboundMedia {
                        download_code: code.to_string(),
                        kind: "image".to_string(),
                        filename: None,
                    });
                }
            }
        }
        if let Some(code) = rcontent
            .and_then(|c| c.get("downloadCode").or_else(|| c.get("pictureDownloadCode")))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let rtype = robj
                .get("msgType")
                .or_else(|| robj.get("msgtype"))
                .and_then(Value::as_str)
                .unwrap_or("picture")
                .to_ascii_lowercase();
            media_items.push(DingTalkInboundMedia {
                download_code: code.to_string(),
                kind: if rtype == "file" {
                    "file".to_string()
                } else {
                    "image".to_string()
                },
                filename: rcontent
                    .and_then(|c| c.get("fileName"))
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
            });
        }
    }
    let quoted_text = if quoted_parts.is_empty() {
        None
    } else {
        Some(quoted_parts.join(" ").trim().to_string())
    };

    DingTalkExtractedInbound {
        text: text_parts.join(" ").trim().to_string(),
        media_items,
        message_id,
        reply_to_message_id,
        quoted_text,
        quoted_sender,
    }
}

async fn fetch_dingtalk_access_token(
    http: &reqwest::Client,
    app_key: &str,
    app_secret: &str,
) -> Result<String, String> {
    let resp = http
        .post(DINGTALK_OAUTH_URL)
        .json(&json!({
            "appKey": app_key.trim(),
            "appSecret": app_secret.trim(),
        }))
        .send()
        .await
        .map_err(|e| format!("dingtalk_oauth_error: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    let token = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| {
            v.get("accessToken")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .filter(|s| !s.trim().is_empty());
    token.ok_or_else(|| {
        let snippet: String = text.trim().chars().take(160).collect();
        format!("dingtalk_oauth_failed({status}): {snippet}")
    })
}

async fn download_dingtalk_media_item(
    http: &reqwest::Client,
    access_token: &str,
    robot_code: &str,
    item: &DingTalkInboundMedia,
    state: &HubState,
    sender_id: &str,
    channel_id: &str,
) -> Result<MediaRecord, String> {
    let dl_meta_resp = http
        .post(DINGTALK_FILE_DOWNLOAD_URL)
        .header("x-acs-dingtalk-access-token", access_token)
        .json(&json!({
            "downloadCode": item.download_code,
            "robotCode": robot_code.trim(),
        }))
        .send()
        .await
        .map_err(|e| format!("download_code_http_error: {e}"))?;
    let meta_status = dl_meta_resp.status();
    let meta_text = dl_meta_resp.text().await.unwrap_or_default();
    if !meta_status.is_success() {
        let snippet: String = meta_text.trim().chars().take(160).collect();
        return Err(format!("download_code_api_{}: {snippet}", meta_status.as_u16()));
    }
    let download_url = serde_json::from_str::<Value>(&meta_text)
        .ok()
        .and_then(|v| {
            v.get("downloadUrl")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        .ok_or_else(|| "missing_download_url".to_string())?;

    let bin_resp = http
        .get(&download_url)
        .send()
        .await
        .map_err(|e| format!("download_blob_http_error: {e}"))?;
    if !bin_resp.status().is_success() {
        return Err(format!("download_blob_http_{}", bin_resp.status().as_u16()));
    }
    let hint_mime = bin_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let bytes = bin_resp
        .bytes()
        .await
        .map_err(|e| format!("download_blob_read_error: {e}"))?;

    save_media_bytes(
        state,
        &bytes,
        item.filename.as_deref(),
        hint_mime.as_deref(),
        Some(&item.kind),
        if sender_id.trim().is_empty() {
            "dingtalk_user"
        } else {
            sender_id
        },
        Some(channel_id),
    )
    .map_err(|e| format!("media_store_error: {e:?}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AiCardPhase {
    Active,
    Sealed,
    Finished,
    Failed,
}

#[derive(Debug, Clone)]
struct DingTalkAiCardSession {
    access_token: String,
    out_track_id: String,
    uses_flow_status: bool,
    input_started: bool,
    phase: AiCardPhase,
}

/// Checks whether a DingTalk HTTP 200 JSON body actually carries a business-level rejection
/// (`success: false`, non-zero `errcode` / `code`, or failed `deliverResults`).
fn check_dingtalk_api_rejection(body: &str) -> Option<String> {
    let val = serde_json::from_str::<Value>(body).ok()?;
    if val.get("success").and_then(Value::as_bool) == Some(false) {
        return Some(
            val.get("message")
                .or_else(|| val.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("success=false")
                .to_string(),
        );
    }
    for key in ["errcode", "code"] {
        if let Some(v) = val.get(key) {
            let is_zero = v.as_i64() == Some(0)
                || v.as_str().is_some_and(|s| s.trim() == "0" || s.trim().is_empty());
            if !is_zero && !v.is_null() {
                return Some(format!("{key}={v}"));
            }
        }
    }
    if let Some(results) = val
        .get("result")
        .and_then(|r| r.get("deliverResults"))
        .and_then(Value::as_array)
    {
        for dr in results {
            if dr.get("success").and_then(Value::as_bool) == Some(false) {
                let err_msg = dr
                    .get("errorMsg")
                    .and_then(Value::as_str)
                    .unwrap_or("deliver_failed");
                return Some(format!("deliver_rejected:{err_msg}"));
            }
        }
    }
    None
}

async fn change_dingtalk_reaction(
    http: &reqwest::Client,
    access_token: &str,
    robot_code: &str,
    open_msg_id: &str,
    open_conversation_id: &str,
    emotion_name: &str,
    recall: bool,
) -> Result<(), String> {
    let url = if recall {
        DINGTALK_EMOTION_RECALL_URL
    } else {
        DINGTALK_EMOTION_REPLY_URL
    };
    let resp = http
        .post(url)
        .timeout(Duration::from_secs(5))
        .header("x-acs-dingtalk-access-token", access_token)
        .json(&json!({
            "robotCode": robot_code.trim(),
            "openMsgId": open_msg_id.trim(),
            "openConversationId": open_conversation_id.trim(),
            "emotionType": 2,
            "emotionName": emotion_name,
            "textEmotion": {
                "emotionId": DINGTALK_TEXT_REACTION_ID,
                "emotionName": emotion_name,
                "text": emotion_name,
                "backgroundId": DINGTALK_TEXT_REACTION_BG,
            },
        }))
        .send()
        .await
        .map_err(|e| format!("reaction_http_error: {e}"))?;
    let code = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    if code != 200 {
        return Err(format!("reaction_api_{code}"));
    }
    if let Some(rej) = check_dingtalk_api_rejection(&text) {
        return Err(format!("reaction_rejected: {rej}"));
    }
    Ok(())
}

async fn fail_ai_card(
    http: &reqwest::Client,
    sess: &DingTalkAiCardSession,
    seal_md: &str,
) -> Result<(), String> {
    let status = if sess.uses_flow_status { "5" } else { "3" };
    if update_ai_card_flow(http, sess, status, seal_md).await.is_ok() {
        return Ok(());
    }
    update_ai_card_flow(http, sess, "3", seal_md).await
}

fn build_ai_flow_params(status: &str, content: &str) -> Value {
    json!({
        "flowStatus": status,
        "msgContent": content,
        "staticMsgContent": "",
        "sys_full_json_obj": "{\"order\":[\"msgContent\"]}",
        "config": "{\"autoLayout\":true,\"enableForward\":true}",
    })
}

async fn update_ai_card_flow(
    http: &reqwest::Client,
    sess: &DingTalkAiCardSession,
    status: &str,
    content: &str,
) -> Result<(), String> {
    let params = if sess.uses_flow_status {
        build_ai_flow_params(status, content)
    } else {
        json!({
            "config": "{\"autoLayout\":true,\"enableForward\":true}",
            "msgContent": content,
            "content": content,
        })
    };
    let resp = http
        .put(DINGTALK_CARD_UPDATE_URL)
        .header("x-acs-dingtalk-access-token", &sess.access_token)
        .json(&json!({
            "outTrackId": sess.out_track_id,
            "cardData": {
                "cardParamMap": params,
            },
            "cardUpdateOptions": {
                "updateCardDataByKey": true,
            }
        }))
        .send()
        .await
        .map_err(|e| format!("card_flow_http_error: {e}"))?;
    let code = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    if code != 200 {
        let snippet: String = text.trim().chars().take(160).collect();
        return Err(format!("card_flow_api_{code}: {snippet}"));
    }
    if let Some(rej) = check_dingtalk_api_rejection(&text) {
        return Err(format!("card_flow_rejected: {rej}"));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn create_and_deliver_ai_card(
    http: &reqwest::Client,
    access_token: &str,
    robot_code: &str,
    card_template_id: &str,
    out_track_id: &str,
    chat_type: &str,
    chat_target: &str,
    initial_md: &str,
) -> Result<DingTalkAiCardSession, String> {
    let open_space_id = if chat_type == "group" {
        format!("dtv1.card//IM_GROUP.{chat_target}")
    } else {
        format!("dtv1.card//IM_ROBOT.{chat_target}")
    };
    let uses_flow_status = card_template_id.trim() == DEFAULT_DINGTALK_AI_CARD_TEMPLATE_ID;
    let card_param_map = if uses_flow_status {
        build_ai_flow_params("1", "")
    } else {
        json!({
            "config": "{\"autoLayout\":true,\"enableForward\":true}",
            "msgContent": initial_md,
            "content": initial_md,
        })
    };
    let mut body = json!({
        "cardTemplateId": card_template_id,
        "outTrackId": out_track_id,
        "callbackType": "STREAM",
        "cardData": {
            "cardParamMap": card_param_map,
        },
        "imGroupOpenSpaceModel": { "supportForward": true },
        "imRobotOpenSpaceModel": { "supportForward": true },
        "openSpaceId": open_space_id,
        "userIdType": 1,
    });
    if let Some(obj) = body.as_object_mut() {
        if chat_type == "group" {
            obj.insert(
                "imGroupOpenDeliverModel".to_string(),
                json!({ "robotCode": robot_code.trim() }),
            );
        } else {
            obj.insert(
                "imRobotOpenDeliverModel".to_string(),
                json!({
                    "spaceType": "IM_ROBOT",
                    "robotCode": robot_code.trim(),
                    "extension": { "dynamicSummary": "true" },
                }),
            );
        }
    }

    let resp = http
        .post(DINGTALK_CARD_CREATE_DELIVER_URL)
        .header("x-acs-dingtalk-access-token", access_token)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("card_create_http_error: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let snippet: String = text.trim().chars().take(180).collect();
        return Err(format!("card_create_api_{}: {snippet}", status.as_u16()));
    }
    if let Some(rej) = check_dingtalk_api_rejection(&text) {
        return Err(format!("card_create_rejected: {rej}"));
    }

    let mut sess = DingTalkAiCardSession {
        access_token: access_token.to_string(),
        out_track_id: out_track_id.to_string(),
        uses_flow_status,
        input_started: false,
        phase: AiCardPhase::Active,
    };
    if uses_flow_status {
        if update_ai_card_flow(http, &sess, "2", initial_md).await.is_ok() {
            sess.input_started = true;
        }
    }
    tracing::info!(
        out_track_id = %out_track_id,
        template = %card_template_id,
        chat_type = %chat_type,
        input_started = sess.input_started,
        "dingtalk_ai_card_delivered"
    );
    Ok(sess)
}

async fn stream_update_ai_card(
    http: &reqwest::Client,
    sess: &mut DingTalkAiCardSession,
    seq: u64,
    content: &str,
    is_finalize: bool,
) -> Result<(), String> {
    if sess.uses_flow_status && !is_finalize && !sess.input_started {
        update_ai_card_flow(http, sess, "2", content).await?;
        sess.input_started = true;
    }
    let guid = format!("{}_{seq}", sess.out_track_id);
    let body = json!({
        "outTrackId": sess.out_track_id,
        "guid": guid,
        "key": "msgContent",
        "content": content,
        "isFull": true,
        "isFinalize": is_finalize,
        "isError": false,
    });
    let resp = http
        .put(DINGTALK_CARD_STREAMING_URL)
        .header("x-acs-dingtalk-access-token", &sess.access_token)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("card_stream_http_error: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let code = status.as_u16();
        let snippet: String = text.trim().chars().take(160).collect();
        tracing::warn!(
            out_track_id = %sess.out_track_id,
            status = code,
            body = %snippet,
            "dingtalk_ai_card_stream_update_failed"
        );
        return Err(format!("card_stream_api_{code}: {snippet}"));
    }
    if let Some(rej) = check_dingtalk_api_rejection(&text) {
        tracing::warn!(
            out_track_id = %sess.out_track_id,
            rejection = %rej,
            "dingtalk_ai_card_stream_update_rejected"
        );
        return Err(format!("card_stream_rejected: {rej}"));
    }
    Ok(())
}

async fn finalize_ai_card(
    http: &reqwest::Client,
    sess: &mut DingTalkAiCardSession,
    seq: u64,
    final_md: &str,
) -> Result<(), String> {
    let _ = stream_update_ai_card(http, sess, seq, final_md, true).await;
    if let Err(err) = update_ai_card_flow(http, sess, "3", final_md).await {
        tracing::warn!(
            out_track_id = %sess.out_track_id,
            error = %err,
            "dingtalk_ai_card_finalize_update_failed"
        );
        return Err(err);
    }
    tracing::info!(
        out_track_id = %sess.out_track_id,
        bytes = final_md.len(),
        "dingtalk_ai_card_finalized"
    );
    Ok(())
}

fn remember_dingtalk_chat_target(
    state: &HubState,
    channel_id: &str,
    chat_type: &str,
    chat_target: &str,
) {
    let mut doc = state.get_webhook_config();
    let mut changed = false;
    for ch in &mut doc.webhooks {
        if ch.id == channel_id
            && let Some(ref mut bi) = ch.bidirectional
        {
            if bi.last_chat_target.as_deref() != Some(chat_target)
                || bi.last_chat_type.as_deref() != Some(chat_type)
            {
                bi.last_chat_target = Some(chat_target.to_string());
                bi.last_chat_type = Some(chat_type.to_string());
                changed = true;
            }
        }
    }
    if changed && let Ok(val) = serde_json::to_value(&doc) {
        let _ = state.engine().put_ext_doc(
            khora_core::WORLD_WEBHOOKS_EXT_NS,
            "default",
            val,
            state.now_ts(),
        );
    }
}

/// Sends a proactive outbound Markdown notification via DingTalk Enterprise Bot OpenAPI
/// (`oToMessages/batchSend` for DM or `groupMessages/send` for group) using the channel's
/// `AppKey` + `AppSecret` and auto-learned chat target (zero custom group Webhook URL needed).
#[allow(clippy::too_many_arguments)]
pub async fn send_dingtalk_proactive_markdown(
    endpoint: &crate::webhooks::WebhookEndpoint,
    render: &crate::webhooks::WebhookRenderConfig,
    event: &str,
    title: &str,
    summary: &str,
    data: &Value,
    ts: i64,
    actions: &[crate::webhooks::WebhookActionButton],
) -> crate::webhooks::WebhookDeliveryResult {
    let started = std::time::Instant::now();
    let make_err = |status: Option<u16>, msg: String| crate::webhooks::WebhookDeliveryResult {
        id: endpoint.id.clone(),
        label: endpoint.label.clone(),
        ok: false,
        status,
        latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(0),
        error: Some(msg),
    };

    let Some(bi) = endpoint.bidirectional.as_ref().filter(|b| b.enabled) else {
        return make_err(None, "bidirectional_disabled".to_string());
    };
    let app_key = bi.client_id.trim();
    let app_secret = bi.client_secret.trim();
    if app_key.is_empty() || app_secret.is_empty() {
        return make_err(None, "dingtalk_missing_credentials".to_string());
    }
    let Some(chat_target) = bi
        .last_chat_target
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return make_err(
            None,
            "no_chat_target_yet: send /status to this bot in DingTalk once so it learns your chat, or configure an outbound Webhook URL".to_string(),
        );
    };
    let chat_type = bi.last_chat_type.as_deref().unwrap_or("dm");

    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    // 1. Exchange AppKey + AppSecret for DingTalk OpenAPI accessToken.
    let token_resp = match http
        .post(DINGTALK_OAUTH_URL)
        .json(&json!({ "appKey": app_key, "appSecret": app_secret }))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return make_err(None, format!("dingtalk_oauth_error: {e}")),
    };
    let token_status = token_resp.status().as_u16();
    let token_text = token_resp.text().await.unwrap_or_default();
    let access_token = serde_json::from_str::<Value>(&token_text)
        .ok()
        .and_then(|v| {
            v.get("accessToken")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
    let Some(access_token) = access_token.filter(|s| !s.trim().is_empty()) else {
        let snippet: String = token_text.trim().chars().take(160).collect();
        return make_err(
            Some(token_status),
            format!("dingtalk_oauth_failed({token_status}): {snippet}"),
        );
    };

    // 2. Render Markdown message (append any signed quick-action links cleanly).
    let (rendered_title, mut rendered_body) =
        crate::webhooks::render_webhook_message(render, event, title, summary, data, ts);
    if !actions.is_empty() {
        rendered_body.push_str("\n\n");
        for btn in actions {
            rendered_body.push_str(&format!("- [{}]({})\n", btn.title, btn.url));
        }
    }
    let msg_param = json!({
        "title": rendered_title,
        "text": format!("### {rendered_title}\n\n{rendered_body}"),
    })
    .to_string();

    let (send_url, body) = if chat_type == "group" {
        (
            DINGTALK_GROUP_SEND_URL,
            json!({
                "robotCode": app_key,
                "openConversationId": chat_target,
                "msgKey": "sampleMarkdown",
                "msgParam": msg_param,
            }),
        )
    } else {
        (
            DINGTALK_OTO_SEND_URL,
            json!({
                "robotCode": app_key,
                "userIds": [chat_target],
                "msgKey": "sampleMarkdown",
                "msgParam": msg_param,
            }),
        )
    };

    let resp = match http
        .post(send_url)
        .header("x-acs-dingtalk-access-token", &access_token)
        .json(&body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return make_err(None, format!("dingtalk_send_error: {e}")),
    };
    let code = resp.status().as_u16();
    let ok_http = resp.status().is_success();
    let resp_text = resp.text().await.unwrap_or_default();
    if !ok_http {
        let snippet: String = resp_text.trim().chars().take(180).collect();
        return make_err(Some(code), format!("dingtalk_api_{code}: {snippet}"));
    }
    if let Err(err) = check_dingtalk_send_response_body(&resp_text) {
        return make_err(Some(code), err);
    }
    crate::webhooks::WebhookDeliveryResult {
        id: endpoint.id.clone(),
        label: endpoint.label.clone(),
        ok: true,
        status: Some(code),
        latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(0),
        error: None,
    }
}

/// Inspects DingTalk OpenAPI send response bodies (which return HTTP 200 even when
/// recipients are rate-limited, invalid, or filtered) so silent drops surface as errors.
fn check_dingtalk_send_response_body(resp_text: &str) -> Result<(), String> {
    let trimmed = resp_text.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return Ok(());
    };
    if let Some(errcode) = val.get("errcode").and_then(Value::as_i64)
        && errcode != 0
    {
        let errmsg = val
            .get("errmsg")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        return Err(format!("dingtalk_errcode_{errcode}: {errmsg}"));
    }
    let collect_ids = |field: &str| -> Vec<String> {
        val.get(field)
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        item.as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let flow_controlled = collect_ids("flowControlledStaffIdList");
    let invalid_staff = collect_ids("invalidStaffIdList");
    let filtered_staff = collect_ids("filteredStaffIdList");
    if !flow_controlled.is_empty() || !invalid_staff.is_empty() || !filtered_staff.is_empty() {
        let mut reasons = Vec::new();
        if !flow_controlled.is_empty() {
            reasons.push(format!("flowControlled=[{}]", flow_controlled.join(",")));
        }
        if !invalid_staff.is_empty() {
            reasons.push(format!("invalid=[{}]", invalid_staff.join(",")));
        }
        if !filtered_staff.is_empty() {
            reasons.push(format!("filtered=[{}]", filtered_staff.join(",")));
        }
        return Err(format!("dingtalk_delivery_rejected: {}", reasons.join("; ")));
    }
    Ok(())
}

async fn send_dingtalk_openapi_markdown(
    http: &reqwest::Client,
    app_key: &str,
    app_secret: &str,
    chat_type: &str,
    chat_target: &str,
    title: &str,
    markdown: &str,
) -> Result<Option<String>, String> {
    let token = fetch_dingtalk_access_token(http, app_key, app_secret).await?;
    let msg_param = json!({
        "title": title,
        "text": markdown,
    })
    .to_string();
    let (send_url, body) = if chat_type == "group" {
        (
            DINGTALK_GROUP_SEND_URL,
            json!({
                "robotCode": app_key.trim(),
                "openConversationId": chat_target.trim(),
                "msgKey": "sampleMarkdown",
                "msgParam": msg_param,
            }),
        )
    } else {
        (
            DINGTALK_OTO_SEND_URL,
            json!({
                "robotCode": app_key.trim(),
                "userIds": [chat_target.trim()],
                "msgKey": "sampleMarkdown",
                "msgParam": msg_param,
            }),
        )
    };
    let resp = http
        .post(send_url)
        .header("x-acs-dingtalk-access-token", &token)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("openapi_send_error: {e}"))?;
    let code = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    if !(200..300).contains(&code) {
        let snippet: String = text.trim().chars().take(160).collect();
        return Err(format!("openapi_send_http_{code}: {snippet}"));
    }
    check_dingtalk_send_response_body(&text)?;
    let key = serde_json::from_str::<Value>(&text).ok().and_then(|v| {
        v.get("processQueryKey")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    });
    Ok(key)
}

async fn reply_session_webhook(
    http: &reqwest::Client,
    session_webhook: &str,
    title: &str,
    markdown: &str,
) -> Result<(), String> {
    let body = json!({
        "msgtype": "markdown",
        "markdown": {
            "title": title,
            "text": markdown,
        }
    });
    let resp = http
        .post(session_webhook)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("reply_http_error: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("reply_http_{}", resp.status().as_u16()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_stream_ack_formats_valid_json() {
        let ack = build_stream_ack("m_123", r#"{"opaque":"abc"}"#.to_string());
        let val: Value = serde_json::from_str(&ack).expect("valid json");
        assert_eq!(val["code"], json!(200));
        assert_eq!(val["headers"]["messageId"], json!("m_123"));
        assert_eq!(val["message"], json!("OK"));
    }

    #[test]
    fn extract_dingtalk_inbound_handles_picture_file_and_richtext() {
        let pic = json!({
            "msgtype": "picture",
            "content": { "downloadCode": "dl_pic_1" }
        });
        let e1 = extract_dingtalk_inbound(&pic);
        assert!(e1.text.is_empty());
        assert_eq!(e1.media_items.len(), 1);
        assert_eq!(e1.media_items[0].kind, "image");
        assert_eq!(e1.media_items[0].download_code, "dl_pic_1");

        let rich = json!({
            "msgtype": "richText",
            "content": {
                "richText": [
                    { "text": "check this screenshot" },
                    { "type": "picture", "downloadCode": "dl_rich_2" }
                ]
            }
        });
        let e2 = extract_dingtalk_inbound(&rich);
        assert_eq!(e2.text, "check this screenshot");
        assert_eq!(e2.media_items.len(), 1);
        assert_eq!(e2.media_items[0].download_code, "dl_rich_2");

        let file = json!({
            "msgtype": "file",
            "content": { "downloadCode": "dl_file_3", "fileName": "debug.log" }
        });
        let e3 = extract_dingtalk_inbound(&file);
        assert_eq!(e3.media_items.len(), 1);
        assert_eq!(e3.media_items[0].kind, "file");
        assert_eq!(e3.media_items[0].filename.as_deref(), Some("debug.log"));
    }

    #[test]
    fn extract_dingtalk_inbound_handles_quote_reply_payload() {
        let quoted = json!({
            "msgId": "msg_cur_99",
            "msgtype": "text",
            "text": {
                "content": "please check nginx too",
                "isReplyMsg": true,
                "originalMsgId": "msg_orig_42",
                "repliedMsg": {
                    "msgId": "msg_orig_42",
                    "msgType": "text",
                    "senderNick": "Bot",
                    "content": {
                        "text": "Service upgraded to v0.2.0 on host-a"
                    }
                }
            }
        });
        let ex = extract_dingtalk_inbound(&quoted);
        assert_eq!(ex.message_id.as_deref(), Some("msg_cur_99"));
        assert_eq!(ex.reply_to_message_id.as_deref(), Some("msg_orig_42"));
        assert_eq!(ex.quoted_sender.as_deref(), Some("Bot"));
        assert_eq!(
            ex.quoted_text.as_deref(),
            Some("Service upgraded to v0.2.0 on host-a")
        );
        assert_eq!(ex.text, "please check nginx too");
    }

    #[test]
    fn check_dingtalk_send_response_body_flags_flow_control_and_invalid_staff() {
        assert!(
            check_dingtalk_send_response_body(
                r#"{"processQueryKey":"pqk_123","invalidStaffIdList":[],"flowControlledStaffIdList":[]}"#
            )
            .is_ok()
        );
        let flow_err = check_dingtalk_send_response_body(
            r#"{"processQueryKey":"pqk_124","flowControlledStaffIdList":["staff_1"]}"#,
        );
        assert!(flow_err.is_err());
        assert!(
            flow_err
                .err()
                .unwrap_or_default()
                .contains("flowControlled=[staff_1]")
        );
        let invalid_err = check_dingtalk_send_response_body(
            r#"{"invalidStaffIdList":["bad_u"],"filteredStaffIdList":["muted_u"]}"#,
        );
        assert!(invalid_err.is_err());
        let msg = invalid_err.err().unwrap_or_default();
        assert!(msg.contains("invalid=[bad_u]"));
        assert!(msg.contains("filtered=[muted_u]"));
    }

    #[test]
    fn check_dingtalk_api_rejection_catches_business_errors_on_http_200() {
        assert_eq!(check_dingtalk_api_rejection(r#"{"success":true,"errcode":0}"#), None);
        assert!(check_dingtalk_api_rejection(r#"{"success":false,"message":"denied"}"#).is_some());
        assert!(check_dingtalk_api_rejection(r#"{"errcode":40035,"errmsg":"bad param"}"#).is_some());
        assert!(
            check_dingtalk_api_rejection(
                r#"{"result":{"deliverResults":[{"success":false,"errorMsg":"quota"}]}}"#
            )
            .is_some()
        );
    }
}
