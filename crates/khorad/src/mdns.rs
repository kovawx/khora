//! Optional LAN mDNS beacon wrapper for `khorad` (`_khora._tcp.local.`, zero secrets).

use std::env;
use std::net::SocketAddr;

pub use khora_discovery::{
    DiscoveredHub, DiscoveryError, KHORA_MDNS_SERVICE_TYPE, MdnsBeacon, is_env_flag_enabled,
};

/// Starts the LAN mDNS beacon only when `enabled` is true.
pub fn maybe_start_beacon(
    bind_addr: SocketAddr,
    enabled: bool,
) -> Result<Option<MdnsBeacon>, DiscoveryError> {
    if !enabled {
        return Ok(None);
    }
    MdnsBeacon::start(bind_addr).map(Some)
}

/// Starts the LAN mDNS beacon only when `KHORA_MDNS_ENABLE=1` (or `true`).
///
/// Off by default so unit/integration tests and single-host runs never pollute the LAN.
pub fn maybe_start_beacon_from_env(
    bind_addr: SocketAddr,
) -> Result<Option<MdnsBeacon>, DiscoveryError> {
    let raw = env::var("KHORA_MDNS_ENABLE").ok();
    maybe_start_beacon(bind_addr, is_env_flag_enabled(raw.as_deref()))
}
