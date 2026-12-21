//! Khora headless world engine daemon entrypoint (`khorad`).

use std::env;
use std::net::SocketAddr;
use std::sync::Arc;

use khora_core::HubEngine;
use khora_proto::{GovPolicy, PROTOCOL_VERSION, Space, SpaceType, TokenRole};
use khorad::{
    EnvOverrides, HubConfig, HubState, MaintenanceConfig, TokenStore, build_router,
    channels::spawn_channel_manager, maybe_start_beacon, maybe_start_beacon_from_env,
    spawn_maintenance_loop,
};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("khorad=info,khora_core=info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(true)
        .try_init();
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    init_tracing();
    let config_path = env::var("KHORA_CONFIG_PATH")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());

    let (bind_addr, maint_cfg, state, mdns_enable_opt) = if let Some(path) = config_path {
        let cfg = HubConfig::from_file(path)?;
        let env_overrides = EnvOverrides::from_env()?;
        let resolved = cfg.resolve_settings(&env_overrides)?;
        let (hub_state, _tokens) = cfg.apply_to_runtime(&env_overrides)?;
        (
            resolved.bind_addr,
            resolved.maintenance,
            Arc::new(hub_state),
            Some(resolved.mdns_enable),
        )
    } else {
        let bind_addr: SocketAddr = env::var("KHORA_BIND")
            .unwrap_or_else(|_| "127.0.0.1:7420".to_string())
            .parse()?;

        let tokens = Arc::new(TokenStore::new());
        if let Ok(tok) = env::var("KHORA_ADMIN_TOKEN")
            && !tok.trim().is_empty()
        {
            tokens.insert_token(tok, "admin_0", TokenRole::Admin)?;
        }
        if let Ok(tok) = env::var("KHORA_NODE_TOKEN")
            && !tok.trim().is_empty()
        {
            tokens.insert_token(tok, "node_0", TokenRole::Node)?;
        }
        if let Ok(tok) = env::var("KHORA_CLIENT_TOKEN")
            && !tok.trim().is_empty()
        {
            tokens.insert_token(tok, "client_0", TokenRole::Client)?;
        }

        let engine = match env::var("KHORA_DB_PATH") {
            Ok(path) if !path.trim().is_empty() => {
                Arc::new(HubEngine::with_db_path(path)?.configure_semantic_from_env()?)
            }
            _ => Arc::new(HubEngine::new()?.configure_semantic_from_env()?),
        };
        if engine.spaces().get_space("sp_global")?.is_none() {
            engine.create_space(Space {
                space_id: "sp_global".to_string(),
                space_type: SpaceType::GlobalPublic,
                gov_policy: GovPolicy::SteppedTurn,
                member_ids: Vec::new(),
                shared_mem_scope_id: "mem_global".to_string(),
                stage_hint: None,
                max_turns: 0,
                token_budget_cap: 0,
                on_close_archive_mode: 0,
            })?;
        }

        let maint_cfg = MaintenanceConfig::from_env()?;
        let state = Arc::new(HubState::new(engine, tokens));
        (bind_addr, maint_cfg, state, None)
    };

    let maint_handle = spawn_maintenance_loop(Arc::clone(&state), maint_cfg);
    let channels_handle = spawn_channel_manager(Arc::clone(&state));
    let app = build_router(state);
    let listener = TcpListener::bind(bind_addr).await?;
    let local_addr = listener.local_addr()?;
    let mdns_beacon = match mdns_enable_opt {
        Some(enabled) => maybe_start_beacon(local_addr, enabled)?,
        None => maybe_start_beacon_from_env(local_addr)?,
    };

    println!("{{\"v\":{PROTOCOL_VERSION},\"role\":0,\"addr\":\"{local_addr}\"}}");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    maint_handle.abort();
    channels_handle.abort();
    if let Some(beacon) = mdns_beacon {
        beacon.shutdown();
    }
    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
