//! Optional LAN mDNS/DNS-SD zero-config hub beacon and discovery (`_khora._tcp.local.`).
//!
//! Strictly advertises only host, port, and numeric protocol version (`v=1`) — zero tokens,
//! zero node IDs, and zero secrets are ever published on the LAN.

use std::collections::BTreeSet;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use khora_proto::PROTOCOL_VERSION;
use mdns_sd::{ResolvedService, ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::{Deserialize, Serialize};

/// Canonical DNS-SD service type for Khora hubs on the LAN.
pub const KHORA_MDNS_SERVICE_TYPE: &str = "_khora._tcp.local.";

/// Default LAN discovery timeout in milliseconds.
pub const DEFAULT_DISCOVER_TIMEOUT_MS: u64 = 1_500;

/// Public zero-secret hub advertisement record discovered on the LAN.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DiscoveredHub {
    pub host: String,
    pub port: u16,
    pub v: u16,
}

impl DiscoveredHub {
    /// Formats the canonical WebSocket node endpoint (`ws://<host>:<port>/v1/ws/node`).
    #[must_use]
    pub fn ws_node_url(&self) -> String {
        format!(
            "ws://{}/v1/ws/node",
            format_host_port(&self.host, self.port)
        )
    }

    /// Formats the canonical WebSocket client endpoint (`ws://<host>:<port>/v1/ws/client`).
    #[must_use]
    pub fn ws_client_url(&self) -> String {
        format!(
            "ws://{}/v1/ws/client",
            format_host_port(&self.host, self.port)
        )
    }

    /// Formats the canonical HTTP base URL (`http://<host>:<port>`).
    #[must_use]
    pub fn http_base_url(&self) -> String {
        format!("http://{}", format_host_port(&self.host, self.port))
    }
}

fn format_host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Typed error returned by mDNS beacon and discovery helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveryError {
    Daemon(String),
    ServiceInfo(String),
    Register(String),
    Browse(String),
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Daemon(msg) => write!(f, "mdns_daemon:{msg}"),
            Self::ServiceInfo(msg) => write!(f, "mdns_info:{msg}"),
            Self::Register(msg) => write!(f, "mdns_register:{msg}"),
            Self::Browse(msg) => write!(f, "mdns_browse:{msg}"),
        }
    }
}

impl std::error::Error for DiscoveryError {}

/// Parses an opt-in boolean env flag (`"1"` or `"true"`, case-insensitive).
#[must_use]
pub fn is_env_flag_enabled(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("1" | "true")
    )
}

/// Builds a strictly secret-free DNS-SD `ServiceInfo` exposing ONLY `host`, `port`, and `v=<proto_ver>`.
pub fn build_beacon_service_info(
    bind_addr: SocketAddr,
    proto_ver: u16,
) -> Result<ServiceInfo, DiscoveryError> {
    let port = bind_addr.port();
    let instance_name = format!("khora-{port}");
    let host_name = format!("khora-{port}.local.");
    let ver_str = proto_ver.to_string();
    let properties = [("v", ver_str.as_str())];

    let ip_str = if bind_addr.ip().is_unspecified() {
        String::new()
    } else {
        bind_addr.ip().to_string()
    };

    let info = ServiceInfo::new(
        KHORA_MDNS_SERVICE_TYPE,
        &instance_name,
        &host_name,
        ip_str.as_str(),
        port,
        &properties[..],
    )
    .map_err(|err| DiscoveryError::ServiceInfo(err.to_string()))?;

    if bind_addr.ip().is_unspecified() {
        Ok(info.enable_addr_auto())
    } else {
        Ok(info)
    }
}

/// Active LAN mDNS responder handle for `khorad`; gracefully unregisters on drop or [`Self::shutdown`].
pub struct MdnsBeacon {
    daemon: Option<ServiceDaemon>,
    fullname: String,
}

impl fmt::Debug for MdnsBeacon {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MdnsBeacon")
            .field("fullname", &self.fullname)
            .finish()
    }
}

impl MdnsBeacon {
    /// Starts advertising `_khora._tcp.local.` with strictly `v=<PROTOCOL_VERSION>` TXT metadata.
    pub fn start(bind_addr: SocketAddr) -> Result<Self, DiscoveryError> {
        let daemon = ServiceDaemon::new().map_err(|err| DiscoveryError::Daemon(err.to_string()))?;
        let info = build_beacon_service_info(bind_addr, PROTOCOL_VERSION)?;
        let fullname = info.get_fullname().to_string();
        daemon
            .register(info)
            .map_err(|err| DiscoveryError::Register(err.to_string()))?;
        Ok(Self {
            daemon: Some(daemon),
            fullname,
        })
    }

    #[must_use]
    pub fn fullname(&self) -> &str {
        &self.fullname
    }

    /// Gracefully unregisters the beacon and shuts down the background mDNS thread.
    pub fn shutdown(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        if let Some(daemon) = self.daemon.take() {
            let _ = daemon.unregister(&self.fullname);
            let _ = daemon.shutdown();
        }
    }
}

impl Drop for MdnsBeacon {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

/// Discovers Khora hubs advertising `_khora._tcp.local.` on the LAN within `timeout`.
pub fn discover_hubs(timeout: Duration) -> Result<Vec<DiscoveredHub>, DiscoveryError> {
    let daemon = ServiceDaemon::new().map_err(|err| DiscoveryError::Daemon(err.to_string()))?;
    let rx = daemon
        .browse(KHORA_MDNS_SERVICE_TYPE)
        .map_err(|err| DiscoveryError::Browse(err.to_string()))?;

    let deadline = Instant::now() + timeout;
    let mut found: BTreeSet<DiscoveredHub> = BTreeSet::new();

    while Instant::now() < deadline {
        match rx.recv_deadline(deadline) {
            Ok(ServiceEvent::ServiceResolved(resolved)) => {
                if let Some(hub) = hub_from_resolved(&resolved) {
                    found.insert(hub);
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }

    let _ = daemon.stop_browse(KHORA_MDNS_SERVICE_TYPE);
    let _ = daemon.shutdown();
    Ok(found.into_iter().collect())
}

/// Discovers the first protocol-compatible Khora hub and returns its `ws://<host>:<port>/v1/ws/node` URL.
pub fn discover_first_hub_ws_url(timeout: Duration) -> Result<Option<String>, DiscoveryError> {
    let hubs = discover_hubs(timeout)?;
    Ok(hubs
        .into_iter()
        .find(|hub| hub.v == PROTOCOL_VERSION)
        .map(|hub| hub.ws_node_url()))
}

/// Discovers the first protocol-compatible Khora hub and returns its `ws://<host>:<port>/v1/ws/client` URL.
pub fn discover_first_hub_client_ws_url(
    timeout: Duration,
) -> Result<Option<String>, DiscoveryError> {
    let hubs = discover_hubs(timeout)?;
    Ok(hubs
        .into_iter()
        .find(|hub| hub.v == PROTOCOL_VERSION)
        .map(|hub| hub.ws_client_url()))
}

fn hub_from_resolved(resolved: &ResolvedService) -> Option<DiscoveredHub> {
    let proto_ver = resolved
        .get_property_val_str("v")
        .and_then(|raw| raw.parse::<u16>().ok())?;
    let port = resolved.get_port();
    if port == 0 {
        return None;
    }

    let mut v4_addrs: Vec<Ipv4Addr> = resolved.get_addresses_v4().into_iter().collect();
    v4_addrs.sort();
    let host = if let Some(non_loopback) = v4_addrs.iter().find(|ip| !ip.is_loopback()) {
        non_loopback.to_string()
    } else if let Some(first_v4) = v4_addrs.first() {
        first_v4.to_string()
    } else {
        let mut all_ips: Vec<IpAddr> = resolved
            .get_addresses()
            .iter()
            .map(|scoped| scoped.to_ip_addr())
            .collect();
        all_ips.sort();
        if let Some(first_ip) = all_ips.first() {
            first_ip.to_string()
        } else {
            let hostname = resolved.get_hostname().trim_end_matches('.');
            if hostname.is_empty() {
                return None;
            }
            hostname.to_string()
        }
    };

    Some(DiscoveredHub {
        host,
        port,
        v: proto_ver,
    })
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};

    use super::*;

    #[test]
    fn beacon_service_info_exposes_only_protocol_version_and_no_secrets()
    -> Result<(), DiscoveryError> {
        let unspecified = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 7420);
        let info_auto = build_beacon_service_info(unspecified, PROTOCOL_VERSION)?;
        assert_eq!(info_auto.get_type(), KHORA_MDNS_SERVICE_TYPE);
        assert_eq!(info_auto.get_port(), 7420);
        assert!(info_auto.is_addr_auto());
        assert_eq!(info_auto.get_properties().len(), 1);
        assert_eq!(
            info_auto.get_property_val_str("v"),
            Some(PROTOCOL_VERSION.to_string().as_str())
        );

        let specific = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20)), 7421);
        let info_fixed = build_beacon_service_info(specific, PROTOCOL_VERSION)?;
        assert_eq!(info_fixed.get_port(), 7421);
        assert!(!info_fixed.is_addr_auto());
        assert_eq!(info_fixed.get_properties().len(), 1);
        assert_eq!(info_fixed.get_property_val_str("token"), None);
        assert_eq!(info_fixed.get_property_val_str("node_id"), None);
        Ok(())
    }

    #[test]
    fn discovered_hub_serializes_exact_json_and_formats_urls() -> Result<(), serde_json::Error> {
        let v4 = DiscoveredHub {
            host: "192.168.1.42".to_string(),
            port: 7420,
            v: PROTOCOL_VERSION,
        };
        let wire = serde_json::to_value(&v4)?;
        assert_eq!(
            wire,
            serde_json::json!({
                "host": "192.168.1.42",
                "port": 7420,
                "v": 1
            })
        );
        assert_eq!(v4.ws_node_url(), "ws://192.168.1.42:7420/v1/ws/node");
        assert_eq!(v4.ws_client_url(), "ws://192.168.1.42:7420/v1/ws/client");
        assert_eq!(v4.http_base_url(), "http://192.168.1.42:7420");

        let v6 = DiscoveredHub {
            host: "fe80::1".to_string(),
            port: 7420,
            v: PROTOCOL_VERSION,
        };
        assert_eq!(v6.ws_node_url(), "ws://[fe80::1]:7420/v1/ws/node");
        assert_eq!(v6.ws_client_url(), "ws://[fe80::1]:7420/v1/ws/client");
        Ok(())
    }

    #[test]
    fn env_flag_helper_parses_1_and_true() {
        assert!(is_env_flag_enabled(Some("1")));
        assert!(is_env_flag_enabled(Some("true")));
        assert!(is_env_flag_enabled(Some(" TRUE ")));
        assert!(!is_env_flag_enabled(Some("0")));
        assert!(!is_env_flag_enabled(Some("false")));
        assert!(!is_env_flag_enabled(None));
    }
}
