//! Pluggable IM & notification channel driver registry.

pub mod dingtalk;
pub mod feishu;

use serde::{Deserialize, Serialize};

/// Declarative capability descriptor for a registered built-in channel driver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelProviderDescriptor {
    pub id: String,
    pub supports_outbound: bool,
    pub supports_bidirectional: bool,
    /// Whether this channel supports real-time status ack / streaming reply updates.
    #[serde(default)]
    pub supports_streaming: bool,
    /// Whether this channel supports inbound image / sticker / file attachments via `/v1/files`.
    #[serde(default)]
    pub supports_media: bool,
    /// `"stream_ws"` | `"event_webhook"` | `"inbound_api"` | `"none"`
    pub bidirectional_transport: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_token_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_template_hint: Option<String>,
}

/// Returns all registered pluggable channel drivers and their capabilities.
#[must_use]
pub fn builtin_providers() -> Vec<ChannelProviderDescriptor> {
    vec![
        ChannelProviderDescriptor {
            id: "dingtalk".to_string(),
            supports_outbound: true,
            supports_bidirectional: true,
            supports_streaming: true,
            supports_media: true,
            bidirectional_transport: "stream_ws".to_string(),
            client_id_hint: Some("AppKey / ClientId".to_string()),
            client_secret_hint: Some("AppSecret / ClientSecret".to_string()),
            verification_token_hint: None,
            card_template_hint: Some(
                "Optional AI Card template ID (default: 02fcf2f4-5e02-4a85-b672-46d1f715543e.schema)"
                    .to_string(),
            ),
        },
        ChannelProviderDescriptor {
            id: "feishu".to_string(),
            supports_outbound: true,
            supports_bidirectional: true,
            supports_streaming: true,
            supports_media: true,
            bidirectional_transport: "event_webhook".to_string(),
            client_id_hint: Some("App ID".to_string()),
            client_secret_hint: Some("App Secret".to_string()),
            verification_token_hint: Some("Verification Token (optional)".to_string()),
            card_template_hint: None,
        },
        ChannelProviderDescriptor {
            id: "slack".to_string(),
            supports_outbound: true,
            supports_bidirectional: false,
            supports_streaming: false,
            supports_media: false,
            bidirectional_transport: "none".to_string(),
            client_id_hint: None,
            client_secret_hint: None,
            verification_token_hint: None,
            card_template_hint: None,
        },
        ChannelProviderDescriptor {
            id: "telegram".to_string(),
            supports_outbound: true,
            supports_bidirectional: false,
            supports_streaming: false,
            supports_media: false,
            bidirectional_transport: "none".to_string(),
            client_id_hint: None,
            client_secret_hint: None,
            verification_token_hint: None,
            card_template_hint: None,
        },
        ChannelProviderDescriptor {
            id: "generic".to_string(),
            supports_outbound: true,
            supports_bidirectional: true,
            supports_streaming: true,
            supports_media: true,
            bidirectional_transport: "inbound_api".to_string(),
            client_id_hint: None,
            client_secret_hint: None,
            verification_token_hint: Some("Bearer / Callback Secret (optional)".to_string()),
            card_template_hint: None,
        },
    ]
}
