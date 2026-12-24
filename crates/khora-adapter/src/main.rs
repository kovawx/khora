//! Ultra-thin external agent adapter daemon (`khora-adapter`, e.g., for Codex / Claude Code).

use std::sync::Arc;

use khora_adapter::{
    AdapterConfig, ReconnectPolicy, SubprocessBackend, run_adapter_with_reconnect, upgrade,
};
use khora_proto::{NodeKind, PROTOCOL_VERSION};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    khora_client::recovery::enable_daemon_state();
    for arg in std::env::args().skip(1) {
        if arg == "--self-check" {
            println!("{}", upgrade::self_check_json());
            return Ok(());
        }
        if arg == "--version" || arg == "-V" {
            println!(
                "khora-adapter {} ({})",
                upgrade::adapter_version(),
                upgrade::target_triple()
            );
            return Ok(());
        }
    }

    upgrade::cleanup_stale_backup_on_startup();
    let config = AdapterConfig::from_env()?;
    let backend = Arc::new(SubprocessBackend::from_env()?);
    let reconnect = ReconnectPolicy::from_env();
    let kind = NodeKind::ExternalAdapter as u8;

    println!(
        "{{\"v\":{PROTOCOL_VERSION},\"node_kind\":{kind},\"node_id\":\"{}\",\"adapter_version\":\"{}\",\"target\":\"{}\"}}",
        config.node_id,
        upgrade::adapter_version(),
        upgrade::target_triple()
    );

    run_adapter_with_reconnect(config, backend, reconnect, shutdown_signal()).await?;
    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
