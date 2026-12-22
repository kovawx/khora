//! Lightweight, decoupled Rust client SDK (`khora-client`) for external presentation frontends.
//!
//! Connects to `khorad`'s `/v1/ws/client` endpoint over the pure-numeric wire protocol,
//! decodes typed broadcast frames (`op=401..405`, `900`, `999`), sends `op=201`/`209` commands,
//! and provides a pure data-driven [`PresentationMap`] loader with zero hardcoded presentation strings.

pub mod recovery;
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use http::HeaderValue;
use http::header::AUTHORIZATION;
use khora_discovery::{
    DEFAULT_DISCOVER_TIMEOUT_MS, DiscoveryError, discover_first_hub_client_ws_url,
};
use khora_proto::{
    AckPayload, ApprovalDecision, ApprovalDecisionPayload, ApprovalPendingPayload,
    ClientInputPayload, Envelope, ErrCode, ErrorBody, ExtDocDeltaPayload, LifecycleState,
    MetricDeltaPayload, NodeRecordsResponse, OpCode, PROTOCOL_VERSION, ProvisionNodeRequest,
    ProvisionNodeResponse, ReasonCode, SpaceMemberPayload, StateChangePayload, TurnStreamPayload,
    WorldStimulusBroadcastPayload, WorldStimulusRequest, WorldStimulusResponse,
};
use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

/// Default client WebSocket endpoint when neither explicit URL nor LAN mDNS yields a hub.
pub const DEFAULT_CLIENT_WS_URL: &str = "ws://127.0.0.1:18790/v1/ws/client";

/// Typed error returned by [`KhoraClient`], [`ClientConfig`], and [`PresentationMap`].
#[derive(Debug)]
pub enum ClientError {
    Config(&'static str),
    Discovery(DiscoveryError),
    InvalidHeader(String),
    WebSocket(String),
    Http(String),
    Serialization(serde_json::Error),
    Io(std::io::Error),
    Protocol(ErrCode),
    UnexpectedOp(OpCode),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(key) => write!(f, "config:{key}"),
            Self::Discovery(err) => write!(f, "discovery:{err}"),
            Self::InvalidHeader(msg) => write!(f, "header:{msg}"),
            Self::WebSocket(msg) => write!(f, "ws:{msg}"),
            Self::Http(msg) => write!(f, "http:{msg}"),
            Self::Serialization(err) => write!(f, "serde:{err}"),
            Self::Io(err) => write!(f, "io:{err}"),
            Self::Protocol(code) => write!(f, "proto:{code}"),
            Self::UnexpectedOp(op) => write!(f, "op:{}", *op as u16),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<DiscoveryError> for ClientError {
    fn from(err: DiscoveryError) -> Self {
        Self::Discovery(err)
    }
}

impl From<serde_json::Error> for ClientError {
    fn from(err: serde_json::Error) -> Self {
        Self::Serialization(err)
    }
}

impl From<std::io::Error> for ClientError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

/// Connection configuration for [`KhoraClient`].
///
/// URL resolution precedence:
/// 1. Explicit non-empty `hub_ws_url`
/// 2. Optional LAN mDNS discovery (`khora-discovery`) when `mdns_discover == true`
/// 3. Fallback default [`DEFAULT_CLIENT_WS_URL`] (`ws://127.0.0.1:18790/v1/ws/client`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientConfig {
    pub hub_ws_url: Option<String>,
    pub token: String,
    pub mdns_discover: bool,
    pub mdns_timeout_ms: u64,
}

impl ClientConfig {
    /// Creates a client configuration with the given Bearer token and default settings.
    #[must_use]
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            hub_ws_url: None,
            token: token.into(),
            mdns_discover: false,
            mdns_timeout_ms: DEFAULT_DISCOVER_TIMEOUT_MS,
        }
    }

    /// Sets an explicit WebSocket endpoint URL (`ws://<host>:<port>/v1/ws/client`).
    #[must_use]
    pub fn with_hub_ws_url(mut self, url: impl Into<String>) -> Self {
        self.hub_ws_url = Some(url.into());
        self
    }

    /// Enables or disables optional LAN mDNS discovery when `hub_ws_url` is unset.
    #[must_use]
    pub fn with_mdns_discover(mut self, enabled: bool) -> Self {
        self.mdns_discover = enabled;
        self
    }

    /// Sets the LAN mDNS discovery timeout in milliseconds.
    #[must_use]
    pub fn with_mdns_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.mdns_timeout_ms = timeout_ms;
        self
    }

    /// Resolves the target `/v1/ws/client` URL synchronously using configured precedence.
    pub fn resolve_ws_url(&self) -> Result<String, ClientError> {
        let timeout_ms = self.effective_mdns_timeout_ms();
        self.resolve_ws_url_with(|| {
            discover_first_hub_client_ws_url(Duration::from_millis(timeout_ms))
                .map_err(ClientError::from)
        })
    }

    fn effective_mdns_timeout_ms(&self) -> u64 {
        if self.mdns_timeout_ms == 0 {
            DEFAULT_DISCOVER_TIMEOUT_MS
        } else {
            self.mdns_timeout_ms
        }
    }

    fn resolve_ws_url_with<F>(&self, discover_fn: F) -> Result<String, ClientError>
    where
        F: FnOnce() -> Result<Option<String>, ClientError>,
    {
        if let Some(url) = self
            .hub_ws_url
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            return Ok(url.to_string());
        }

        if self.mdns_discover
            && let Some(discovered) = discover_fn()?
        {
            return Ok(discovered);
        }

        Ok(DEFAULT_CLIENT_WS_URL.to_string())
    }
}

/// Typed Hub -> Client broadcast and reply events delivered over `/v1/ws/client`.
#[derive(Debug, Clone, PartialEq)]
pub enum ClientEvent {
    /// `op=401`: Node lifecycle state transition.
    NodeState(StateChangePayload),
    /// `op=402`: Space membership change.
    SpaceMember(SpaceMemberPayload),
    /// `op=403`: Turn execution stream chunk or completion delivery.
    TurnStream(TurnStreamPayload),
    /// `op=404`: Tool execution waiting on human approval.
    ApprovalPending(ApprovalPendingPayload),
    /// `op=405`: Live node numeric metric delta broadcast.
    MetricDelta(MetricDeltaPayload),
    /// `op=406`: Lightweight invalidation notice for opaque external documents.
    ExtDocDelta(ExtDocDeltaPayload),
    /// `op=407`: Neutral world sensory stimulus or agent expression trajectory event.
    WorldStimulus(WorldStimulusBroadcastPayload),
    /// `op=900`: Command acknowledgement.
    Ack(AckPayload),
    /// `op=999`: Pure numeric protocol error frame.
    Error(ErrorBody),
}

impl ClientEvent {
    /// Decodes a wire [`Envelope`] into a typed [`ClientEvent`].
    pub fn from_envelope(env: Envelope) -> Result<Self, ClientError> {
        if env.v != PROTOCOL_VERSION {
            return Err(ClientError::Protocol(ErrCode::ProtoVersionMismatch));
        }
        match env.op {
            OpCode::NodeStateBroadcast => Ok(Self::NodeState(serde_json::from_value(env.p)?)),
            OpCode::SpaceMemberBroadcast => Ok(Self::SpaceMember(serde_json::from_value(env.p)?)),
            OpCode::TurnStreamBroadcast => Ok(Self::TurnStream(serde_json::from_value(env.p)?)),
            OpCode::ApprovalPendingBroadcast => {
                Ok(Self::ApprovalPending(serde_json::from_value(env.p)?))
            }
            OpCode::MetricDeltaBroadcast => Ok(Self::MetricDelta(serde_json::from_value(env.p)?)),
            OpCode::ExtDocBroadcast => Ok(Self::ExtDocDelta(serde_json::from_value(env.p)?)),
            OpCode::WorldStimulus => Ok(Self::WorldStimulus(serde_json::from_value(env.p)?)),
            OpCode::Ack => Ok(Self::Ack(serde_json::from_value(env.p)?)),
            OpCode::Error => Ok(Self::Error(serde_json::from_value(env.p)?)),
            other => Err(ClientError::UnexpectedOp(other)),
        }
    }
}

/// Authenticated WebSocket client for `khorad`'s `/v1/ws/client` endpoint.
pub struct KhoraClient {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_seq: u64,
    http_base_url: String,
    token: String,
    http: reqwest::Client,
}

impl fmt::Debug for KhoraClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KhoraClient")
            .field("next_seq", &self.next_seq)
            .field("http_base_url", &self.http_base_url)
            .finish()
    }
}

impl KhoraClient {
    /// Connects and authenticates to `/v1/ws/client` using `Authorization: Bearer <token>`.
    pub async fn connect(config: ClientConfig) -> Result<Self, ClientError> {
        let token = config.token.trim().to_string();
        if token.is_empty() {
            return Err(ClientError::Config("token"));
        }

        let url = resolve_ws_url_async(&config).await?;
        let http_base_url = ws_url_to_http_base(&url)?;
        let mut request = url
            .into_client_request()
            .map_err(|err| ClientError::WebSocket(err.to_string()))?;
        let auth_header = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|err| ClientError::InvalidHeader(err.to_string()))?;
        request.headers_mut().insert(AUTHORIZATION, auth_header);

        let (ws, relay) = recovery::connect(request)
            .await
            .map_err(|err| ClientError::WebSocket(err.to_string()))?;

        Ok(Self {
            ws,
            next_seq: 1,
            http_base_url,
            token,
            http: recovery::http_builder(relay.as_deref())
                .and_then(|builder| builder.build())
                .map_err(|_| ClientError::Config("KHORA_HUB_PROXY"))?,
        })
    }

    /// Queries node-scoped `event_log` records via `GET /v1/nodes/{node_id}/records`.
    pub async fn list_node_records(
        &self,
        node_id: &str,
        space_id: Option<&str>,
        ops: Option<&[u16]>,
        before_seq: Option<i64>,
        limit: Option<usize>,
    ) -> Result<NodeRecordsResponse, ClientError> {
        let url = format!("{}/v1/nodes/{node_id}/records", self.http_base_url);
        let mut query_params: Vec<(&str, String)> = Vec::new();
        if let Some(sid) = space_id {
            query_params.push(("space_id", sid.to_string()));
        }
        if let Some(op_codes) = ops
            && !op_codes.is_empty()
        {
            let joined = op_codes
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(",");
            query_params.push(("ops", joined));
        }
        if let Some(cursor) = before_seq {
            query_params.push(("before_seq", cursor.to_string()));
        }
        if let Some(lim) = limit {
            query_params.push(("limit", lim.to_string()));
        }

        let resp = self
            .http
            .get(&url)
            .bearer_auth(&self.token)
            .query(&query_params)
            .send()
            .await
            .map_err(|err| ClientError::Http(err.to_string()))?;

        let status = resp.status();
        let body = resp
            .bytes()
            .await
            .map_err(|err| ClientError::Http(err.to_string()))?;

        if !status.is_success() {
            if let Ok(err_body) = serde_json::from_slice::<ErrorBody>(&body) {
                return Err(ClientError::Protocol(err_body.err_code));
            }
            return Err(ClientError::Http(format!("status:{}", status.as_u16())));
        }

        let parsed: NodeRecordsResponse = serde_json::from_slice(&body)?;
        Ok(parsed)
    }

    /// Dynamically provisions a node and mints a live `TokenRole::Node` Bearer token via
    /// `POST /v1/nodes/provision` (requires an Admin Bearer token).
    pub async fn provision_node(
        &self,
        req: &ProvisionNodeRequest,
    ) -> Result<ProvisionNodeResponse, ClientError> {
        let url = format!("{}/v1/nodes/provision", self.http_base_url);
        let resp = self
            .http
            .post(&url)
            .bearer_auth(&self.token)
            .json(req)
            .send()
            .await
            .map_err(|err| ClientError::Http(err.to_string()))?;

        let status = resp.status();
        let body = resp
            .bytes()
            .await
            .map_err(|err| ClientError::Http(err.to_string()))?;

        if !status.is_success() {
            if let Ok(err_body) = serde_json::from_slice::<ErrorBody>(&body) {
                return Err(ClientError::Protocol(err_body.err_code));
            }
            return Err(ClientError::Http(format!("status:{}", status.as_u16())));
        }

        let parsed: ProvisionNodeResponse = serde_json::from_slice(&body)?;
        Ok(parsed)
    }

    /// Sends an objective world sensory stimulus via `POST /v1/world/stimulus`.
    pub async fn send_world_stimulus(
        &self,
        req: &WorldStimulusRequest,
    ) -> Result<WorldStimulusResponse, ClientError> {
        let url = format!("{}/v1/world/stimulus", self.http_base_url);
        let resp = self
            .http
            .post(&url)
            .bearer_auth(&self.token)
            .json(req)
            .send()
            .await
            .map_err(|err| ClientError::Http(err.to_string()))?;

        let status = resp.status();
        let body = resp
            .bytes()
            .await
            .map_err(|err| ClientError::Http(err.to_string()))?;

        if !status.is_success() {
            if let Ok(err_body) = serde_json::from_slice::<ErrorBody>(&body) {
                return Err(ClientError::Protocol(err_body.err_code));
            }
            return Err(ClientError::Http(format!("status:{}", status.as_u16())));
        }

        let parsed: WorldStimulusResponse = serde_json::from_slice(&body)?;
        Ok(parsed)
    }

    /// Sends `op=201` (`ClientInput`) and returns the outbound frame sequence number.
    pub async fn send_input(
        &mut self,
        space_id: impl Into<String>,
        target_node_id: Option<String>,
        input_type: u8,
        content: impl Into<String>,
    ) -> Result<u64, ClientError> {
        let payload = ClientInputPayload {
            space_id: space_id.into(),
            target_node_id,
            input_type,
            content: content.into(),
        };
        self.send_envelope(OpCode::ClientInput, &payload).await
    }

    /// Sends `op=209` (`ApprovalDecision`) and returns the outbound frame sequence number.
    pub async fn send_approval(
        &mut self,
        approval_id: impl Into<String>,
        decision: ApprovalDecision,
    ) -> Result<u64, ClientError> {
        let payload = ApprovalDecisionPayload {
            approval_id: approval_id.into(),
            decision,
        };
        self.send_envelope(OpCode::ApprovalDecision, &payload).await
    }

    /// Receives the next decoded [`ClientEvent`] from the hub, returning `None` on graceful close.
    pub async fn next_event(&mut self) -> Option<Result<ClientEvent, ClientError>> {
        loop {
            match self.ws.next().await {
                Some(Ok(Message::Text(text))) => {
                    let parsed = serde_json::from_str::<Envelope>(text.as_str())
                        .map_err(ClientError::from)
                        .and_then(ClientEvent::from_envelope);
                    return Some(parsed);
                }
                Some(Ok(Message::Ping(data))) => {
                    if let Err(err) = self.ws.send(Message::Pong(data)).await {
                        return Some(Err(ClientError::WebSocket(err.to_string())));
                    }
                }
                Some(Ok(Message::Pong(_) | Message::Frame(_))) => continue,
                Some(Ok(Message::Binary(_))) => {
                    return Some(Err(ClientError::Protocol(ErrCode::InvalidPayload)));
                }
                Some(Ok(Message::Close(_))) | None => return None,
                Some(Err(err)) => return Some(Err(ClientError::WebSocket(err.to_string()))),
            }
        }
    }

    /// Sends a WebSocket Close frame and consumes the client handle.
    pub async fn close(mut self) -> Result<(), ClientError> {
        self.ws
            .close(None)
            .await
            .map_err(|err| ClientError::WebSocket(err.to_string()))
    }

    async fn send_envelope<T: Serialize>(
        &mut self,
        op: OpCode,
        payload: &T,
    ) -> Result<u64, ClientError> {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        let env = Envelope {
            v: PROTOCOL_VERSION,
            op,
            seq,
            ref_seq: None,
            ts: unix_now_sec(),
            p: serde_json::to_value(payload)?,
        };
        let wire = serde_json::to_string(&env)?;
        self.ws
            .send(Message::Text(wire.into()))
            .await
            .map_err(|err| ClientError::WebSocket(err.to_string()))?;
        Ok(seq)
    }
}

fn ws_url_to_http_base(ws_url: &str) -> Result<String, ClientError> {
    let trimmed = ws_url.trim();
    let without_query = trimmed
        .split(['?', '#'])
        .next()
        .unwrap_or(trimmed)
        .trim_end_matches('/');
    let converted = if let Some(rest) = without_query.strip_prefix("wss://") {
        format!("https://{rest}")
    } else if let Some(rest) = without_query.strip_prefix("ws://") {
        format!("http://{rest}")
    } else if without_query.starts_with("https://") || without_query.starts_with("http://") {
        without_query.to_string()
    } else {
        return Err(ClientError::Config("hub_ws_url"));
    };
    let base = converted
        .strip_suffix("/v1/ws/client")
        .or_else(|| converted.strip_suffix("/v1/ws/node"))
        .unwrap_or(&converted)
        .trim_end_matches('/');
    Ok(base.to_string())
}

async fn resolve_ws_url_async(config: &ClientConfig) -> Result<String, ClientError> {
    if let Some(url) = config
        .hub_ws_url
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Ok(url.to_string());
    }

    if config.mdns_discover {
        let timeout_ms = config.effective_mdns_timeout_ms();
        let discovered = tokio::task::spawn_blocking(move || {
            discover_first_hub_client_ws_url(Duration::from_millis(timeout_ms))
        })
        .await
        .map_err(|err| ClientError::WebSocket(err.to_string()))??;
        if let Some(url) = discovered {
            return Ok(url);
        }
    }

    Ok(DEFAULT_CLIENT_WS_URL.to_string())
}

fn unix_now_sec() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |dur| i64::try_from(dur.as_secs()).unwrap_or(i64::MAX))
}

/// Pure data-driven external dictionary mapping numeric `(state, reason)` or `state` keys
/// to arbitrary presentation frontend action/motion identifiers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PresentationMap {
    entries: BTreeMap<String, String>,
}

impl PresentationMap {
    /// Loads a [`PresentationMap`] from a user-supplied JSON file on disk.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, ClientError> {
        let raw = fs::read_to_string(path)?;
        Self::from_json_str(&raw)
    }

    /// Parses a [`PresentationMap`] from a JSON object string.
    pub fn from_json_str(raw: &str) -> Result<Self, ClientError> {
        Ok(serde_json::from_str(raw)?)
    }

    /// Resolves an external action identifier by checking `"<state>:<reason>"` first,
    /// then falling back to `"<state>"`.
    #[must_use]
    pub fn resolve_action(&self, state: LifecycleState, reason: ReasonCode) -> Option<&str> {
        let state_code = state as u8;
        let reason_code = reason as u16;
        let specific_key = format!("{state_code}:{reason_code}");
        if let Some(action) = self.entries.get(&specific_key) {
            return Some(action.as_str());
        }
        let state_key = state_code.to_string();
        self.entries.get(&state_key).map(String::as_str)
    }

    /// Returns the number of configured dictionary entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no dictionary entries are configured.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns a read-only view of the loaded key-to-action map.
    #[must_use]
    pub fn entries(&self) -> &BTreeMap<String, String> {
        &self.entries
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    fn blueprint_dictionary_path() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("blueprints")
            .join("viewer-dictionary.example.json")
    }

    #[test]
    fn presentation_map_loads_blueprint_and_resolves_specific_override_vs_state_fallback()
    -> Result<(), ClientError> {
        let map = PresentationMap::from_file(blueprint_dictionary_path())?;
        assert!(!map.is_empty());

        // Specific (state, reason) override takes precedence over default state key.
        assert_eq!(
            map.resolve_action(LifecycleState::Offline, ReasonCode::QuotaExhausted),
            Some("motion_quota_depleted")
        );
        // Falls back to default state "1" when reason has no dedicated override.
        assert_eq!(
            map.resolve_action(LifecycleState::Offline, ReasonCode::GracefulDisconnect),
            Some("motion_offline")
        );

        // State-level fallbacks for Idle(2), Busy(3), Offboarded(6).
        assert_eq!(
            map.resolve_action(LifecycleState::Idle, ReasonCode::Normal),
            Some("motion_idle")
        );
        assert_eq!(
            map.resolve_action(LifecycleState::Busy, ReasonCode::EventWake),
            Some("motion_active")
        );
        assert_eq!(
            map.resolve_action(LifecycleState::Offboarded, ReasonCode::OffboardCommand),
            Some("motion_offboarded")
        );

        // Blocked(4): specific ApprovalRequired(401) override vs state fallback.
        assert_eq!(
            map.resolve_action(LifecycleState::Blocked, ReasonCode::ApprovalRequired),
            Some("motion_wait_approval")
        );
        assert_eq!(
            map.resolve_action(LifecycleState::Blocked, ReasonCode::Normal),
            Some("motion_blocked")
        );

        // Sleeping(5): specific IdleTimeout(101) hit; unmapped reason returns None when no "5" key exists.
        assert_eq!(
            map.resolve_action(LifecycleState::Sleeping, ReasonCode::IdleTimeout),
            Some("motion_sleep")
        );
        assert_eq!(
            map.resolve_action(LifecycleState::Sleeping, ReasonCode::Normal),
            None
        );
        assert_eq!(
            map.resolve_action(LifecycleState::Unregistered, ReasonCode::Normal),
            None
        );

        Ok(())
    }

    #[test]
    fn client_config_url_resolution_follows_explicit_then_mdns_then_default()
    -> Result<(), ClientError> {
        // 1. Explicit hub_ws_url wins even when mdns_discover is enabled; discovery is not called.
        let called = AtomicBool::new(false);
        let explicit = ClientConfig {
            hub_ws_url: Some("  ws://10.0.0.5:9000/v1/ws/client  ".to_string()),
            token: "tok".to_string(),
            mdns_discover: true,
            mdns_timeout_ms: 500,
        };
        let resolved_explicit = explicit.resolve_ws_url_with(|| {
            called.store(true, Ordering::SeqCst);
            Ok(Some("ws://192.168.1.9:18790/v1/ws/client".to_string()))
        })?;
        assert_eq!(resolved_explicit, "ws://10.0.0.5:9000/v1/ws/client");
        assert!(!called.load(Ordering::SeqCst));

        // 2. Empty/whitespace hub_ws_url + mdns_discover=true uses discovered LAN hub.
        let mdns_hit = ClientConfig {
            hub_ws_url: Some("   ".to_string()),
            token: "tok".to_string(),
            mdns_discover: true,
            mdns_timeout_ms: 500,
        };
        let resolved_mdns = mdns_hit
            .resolve_ws_url_with(|| Ok(Some("ws://192.168.1.42:18790/v1/ws/client".to_string())))?;
        assert_eq!(resolved_mdns, "ws://192.168.1.42:18790/v1/ws/client");

        // 3. mdns_discover=true with no hubs found falls back to DEFAULT_CLIENT_WS_URL.
        let mdns_miss = ClientConfig::new("tok").with_mdns_discover(true);
        let resolved_miss = mdns_miss.resolve_ws_url_with(|| Ok(None))?;
        assert_eq!(resolved_miss, DEFAULT_CLIENT_WS_URL);

        // 4. No explicit URL and mdns_discover=false uses DEFAULT_CLIENT_WS_URL without discovery.
        let called_default = AtomicBool::new(false);
        let default_cfg = ClientConfig::new("tok");
        let resolved_default = default_cfg.resolve_ws_url_with(|| {
            called_default.store(true, Ordering::SeqCst);
            Ok(Some("ws://192.168.1.99:18790/v1/ws/client".to_string()))
        })?;
        assert_eq!(resolved_default, DEFAULT_CLIENT_WS_URL);
        assert!(!called_default.load(Ordering::SeqCst));

        Ok(())
    }
}
