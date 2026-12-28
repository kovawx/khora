//! Unified pluggable notification & bidirectional IM channel subsystem (`channels`).
//!
//! Replaces single-vendor special cases with one provider-agnostic `ChannelManager` and
//! shared `inbound` command router. Outbound webhooks and optional bidirectional bridges
//! (e.g. DingTalk Stream WSS, Feishu Event Webhook, Generic HTTP Inbound) live on the exact
//! same `Channel` record.

pub mod drivers;
pub mod inbound;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use crate::state::HubState;

pub use drivers::{ChannelProviderDescriptor, builtin_providers};
pub use inbound::{
    BotCommand, ChannelReplySink, InboundMessage, InboundProgress, InboundReply,
    StreamProgressSnapshot, deliver_inbound_with_sink, execute_inbound_message,
    execute_inbound_message_with_progress, parse_bot_command,
};

fn default_true() -> bool {
    true
}

fn default_busy_message_mode() -> String {
    "queue".to_string()
}

/// Optional bidirectional bot transport configuration attached to any channel whose driver supports it.
///
/// Pure transport & sender-auth metadata only: space and agent routing belong strictly to the
/// world engine / supervisor layer, never to individual IM channel adapters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelBidirectionalConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Provider app/client identifier (e.g. DingTalk AppKey, Feishu App ID).
    #[serde(default)]
    pub client_id: String,
    /// Provider app/client secret (never echoed raw on read endpoints; preserved if blank on update).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_secret: String,
    /// Optional webhook verification token / callback secret for passive inbound providers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_token: Option<String>,
    /// Optional sender ID whitelist (`empty` = allow all senders in authorized group/chat).
    #[serde(default)]
    pub allowed_sender_ids: Vec<String>,
    /// Optional provider streaming card template ID (e.g. DingTalk AI Card `.schema` ID).
    /// When omitted on DingTalk, the driver uses the official public AI Card template and
    /// automatically falls back to instant status confirmation via `sessionWebhook`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_template_id: Option<String>,
    /// Enables real-time status confirmation & streaming card updates on supported providers.
    #[serde(default = "default_true")]
    pub streaming_enabled: bool,
    /// Auto-learned proactive push target (`openConversationId` for group or `senderStaffId` for DM)
    /// captured from the most recent inbound message so bidirectional-only bots can also push alerts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_chat_target: Option<String>,
    /// Chat target kind (`"dm"` | `"group"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_chat_type: Option<String>,
    /// How incoming plain-text IM messages are handled while the target agent is busy:
    /// `"queue"` (default: queue behind active turn with clear status notice) or
    /// `"steer"` (interrupt active turn and apply message as a live steering instruction).
    #[serde(default = "default_busy_message_mode")]
    pub busy_message_mode: String,
}

/// Live runtime status tracked per `channel_id` in [`HubState`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelRuntimeStatus {
    pub channel_id: String,
    pub provider: String,
    pub enabled: bool,
    pub connected: bool,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub last_connected_ts: i64,
    pub messages_handled: u64,
}

/// Spawns the unified pluggable `ChannelManager` reconciler loop.
///
/// Watches `state.channels_reload_notify()` and dynamically reconciles active background driver
/// tasks (e.g. DingTalk Stream WSS) and passive inbound driver statuses (e.g. Feishu / Generic)
/// whenever channels are added, edited, enabled, or disabled.
#[must_use]
pub fn spawn_channel_manager(state: Arc<HubState>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let notify = state.channels_reload_notify();
        let mut active_workers: HashMap<String, (String, JoinHandle<()>)> = HashMap::new();

        loop {
            let doc = state.get_webhook_config();
            let mut desired_ids: HashSet<String> = HashSet::new();

            for ch in &doc.webhooks {
                desired_ids.insert(ch.id.clone());
                let provider = ch.format.trim().to_ascii_lowercase();
                let bi_opt = ch.bidirectional.as_ref().filter(|b| ch.enabled && b.enabled);

                match (provider.as_str(), bi_opt) {
                    ("dingtalk", Some(bi)) => {
                        let fingerprint = format!(
                            "dingtalk|{}|{}|{:?}|{:?}|{}",
                            bi.client_id.trim(),
                            bi.client_secret.trim(),
                            bi.allowed_sender_ids,
                            bi.card_template_id,
                            bi.streaming_enabled
                        );
                        let needs_spawn = active_workers
                            .get(&ch.id)
                            .is_none_or(|(prev_fp, handle)| {
                                prev_fp != &fingerprint || handle.is_finished()
                            });
                        if needs_spawn {
                            if let Some((_, old_handle)) = active_workers.remove(&ch.id) {
                                old_handle.abort();
                            }
                            let handle = tokio::spawn(drivers::dingtalk::run_dingtalk_stream_channel(
                                Arc::clone(&state),
                                ch.id.clone(),
                                bi.clone(),
                            ));
                            active_workers.insert(ch.id.clone(), (fingerprint, handle));
                        }
                    }
                    ("feishu", Some(_)) | ("generic", Some(_)) => {
                        if let Some((_, old_handle)) = active_workers.remove(&ch.id) {
                            old_handle.abort();
                        }
                        state.set_channel_status(&ch.id, |st| {
                            st.provider = provider.clone();
                            st.enabled = true;
                            st.connected = true;
                            st.state = "ready_webhook".to_string();
                        });
                    }
                    _ => {
                        if let Some((_, old_handle)) = active_workers.remove(&ch.id) {
                            old_handle.abort();
                        }
                        state.set_channel_status(&ch.id, |st| {
                            st.provider = provider.clone();
                            st.enabled = false;
                            st.connected = false;
                            st.state = "disabled".to_string();
                        });
                    }
                }
            }

            // Stop and prune workers/statuses for removed channels.
            let stale_ids: Vec<String> = active_workers
                .keys()
                .filter(|id| !desired_ids.contains(*id))
                .cloned()
                .collect();
            for stale_id in stale_ids {
                if let Some((_, handle)) = active_workers.remove(&stale_id) {
                    handle.abort();
                }
            }
            state.prune_channel_statuses(&desired_ids);

            notify.notified().await;
        }
    })
}
