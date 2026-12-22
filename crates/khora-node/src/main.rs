//! Lightweight pure-API Khora node daemon (`khora-node`, zero Python).
//!
//! Supports both single-command plug-and-play platform registration and
//! multi-node local launch via `--config <path>`. Platform API keys remain
//! strictly local and are never transmitted to `khorad`.

use std::env;
use std::path::PathBuf;
use std::str::FromStr;

use clap::Parser;
use khora_discovery::is_env_flag_enabled;
use khora_node::{
    NodeConfig, NodeError, NodesBundleConfig, PlatformPreset, ProviderSpec, ReconnectPolicy,
    WireFormat, build_provider, resolve_hub_ws_url_with_mdns, run_node_with_reconnect,
    run_nodes_bundle,
};
use khora_proto::{NodeKind, PROTOCOL_VERSION};

#[derive(Debug, Parser)]
#[command(name = "khora-node", version)]
struct NodeCli {
    #[arg(long, env = "KHORA_NODES_CONFIG")]
    config: Option<PathBuf>,

    #[arg(long, env = "KHORA_PROVIDER")]
    provider: Option<String>,

    #[arg(long, env = "KHORA_API_KEY")]
    api_key: Option<String>,

    #[arg(long, env = "KHORA_MODEL")]
    model: Option<String>,

    #[arg(long, env = "KHORA_NODE_ID")]
    node_id: Option<String>,

    #[arg(long, env = "KHORA_TOKEN")]
    token: Option<String>,

    #[arg(long = "hub-url", alias = "hub-ws-url", env = "KHORA_HUB_WS_URL")]
    hub_url: Option<String>,

    #[arg(long = "base-url", env = "KHORA_API_BASE_URL")]
    base_url: Option<String>,

    #[arg(long = "wire-format", env = "KHORA_WIRE_FORMAT")]
    wire_format: Option<u8>,

    #[arg(
        long = "daily-quota",
        alias = "daily-token-quota",
        env = "KHORA_DAILY_TOKEN_QUOTA"
    )]
    daily_quota: Option<u64>,

    #[arg(long = "work-dir", env = "KHORA_WORK_DIR")]
    work_dir: Option<PathBuf>,

    #[arg(long, default_value_t = false)]
    discover: bool,

    #[arg(long = "no-stream", default_value_t = false)]
    no_stream: bool,
}

fn resolve_single_node_launch(
    cli: &NodeCli,
    env_mdns_discover: bool,
) -> Result<(NodeConfig, ProviderSpec), NodeError> {
    let mdns_discover = cli.discover || env_mdns_discover;
    let hub_ws_url = resolve_hub_ws_url_with_mdns(cli.hub_url.as_deref(), mdns_discover)?;

    let node_id = cli
        .node_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or(NodeError::Config("KHORA_NODE_ID"))?
        .to_string();
    let token = cli
        .token
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or(NodeError::Config("KHORA_TOKEN"))?
        .to_string();
    let model = cli
        .model
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or(NodeError::Config("KHORA_MODEL"))?
        .to_string();

    let preset = match cli
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(raw) => PlatformPreset::from_str(raw)?,
        None if cli
            .base_url
            .as_deref()
            .map(str::trim)
            .is_some_and(|v| !v.is_empty()) =>
        {
            PlatformPreset::Custom
        }
        None => return Err(NodeError::Config("KHORA_PROVIDER")),
    };

    let wire_format = match cli.wire_format {
        Some(code) => Some(WireFormat::try_from(code)?),
        None => None,
    };

    let mut node_cfg = NodeConfig::new(hub_ws_url, node_id, token);
    node_cfg.work_dir = cli.work_dir.clone();
    node_cfg.daily_token_quota = cli.daily_quota.filter(|&q| q > 0);

    let spec = ProviderSpec {
        preset,
        base_url: cli.base_url.clone(),
        wire_format,
        api_key: cli.api_key.clone(),
        api_key_env: None,
        model,
        stream: !cli.no_stream,
        reasoning_effort: None,
        thinking_budget_tokens: None,
    };

    Ok((node_cfg, spec))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    khora_client::recovery::enable_daemon_state();
    let cli = NodeCli::parse();
    let reconnect = ReconnectPolicy::from_env();
    let env_mdns_discover = is_env_flag_enabled(env::var("KHORA_MDNS_DISCOVER").ok().as_deref());
    let kind = NodeKind::ApiShell as u8;

    if let Some(ref config_path) = cli.config {
        let mut bundle = NodesBundleConfig::from_file(config_path)?;
        if bundle.hub_ws_url.is_none() && cli.hub_url.is_some() {
            bundle.hub_ws_url = cli.hub_url.clone();
        }
        if bundle.mdns_discover.is_none() && (cli.discover || env_mdns_discover) {
            bundle.mdns_discover = Some(true);
        }
        if let Some(ref cli_work_dir) = cli.work_dir {
            for entry in &mut bundle.nodes {
                if entry.work_dir.is_none() {
                    entry.work_dir = Some(cli_work_dir.clone());
                }
            }
        }
        let node_count = bundle.nodes.len();
        println!("{{\"v\":{PROTOCOL_VERSION},\"node_kind\":{kind},\"nodes\":{node_count}}}");

        let outcomes = run_nodes_bundle(bundle, reconnect, shutdown_signal()).await?;
        for outcome in outcomes {
            match outcome.result {
                Ok(summary) => {
                    let stop_code = summary.stop_reason.map_or(0u16, |r| r as u16);
                    println!(
                        "{{\"v\":{PROTOCOL_VERSION},\"node_id\":\"{}\",\"spent_tokens\":{},\"reason_code\":{stop_code}}}",
                        outcome.node_id, summary.spent_tokens
                    );
                }
                Err(err) => {
                    println!(
                        "{{\"v\":{PROTOCOL_VERSION},\"node_id\":\"{}\",\"error\":\"{err}\"}}",
                        outcome.node_id
                    );
                }
            }
        }
        return Ok(());
    }

    let (config, spec) = resolve_single_node_launch(&cli, env_mdns_discover)?;
    let provider = build_provider(&spec)?;

    println!(
        "{{\"v\":{PROTOCOL_VERSION},\"node_kind\":{kind},\"node_id\":\"{}\"}}",
        config.node_id
    );

    let summary = run_node_with_reconnect(config, provider, reconnect, shutdown_signal()).await?;
    let stop_code = summary.stop_reason.map_or(0u16, |r| r as u16);
    println!(
        "{{\"v\":{PROTOCOL_VERSION},\"spent_tokens\":{},\"reason_code\":{stop_code}}}",
        summary.spent_tokens
    );
    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clap_parses_single_node_quick_launch_flags() -> Result<(), Box<dyn std::error::Error>> {
        let cli = NodeCli::try_parse_from([
            "khora-node",
            "--provider",
            "deepseek",
            "--api-key",
            "sk-local-ds",
            "--model",
            "deepseek-chat",
            "--node-id",
            "n_ds",
            "--token",
            "hub-tok-1",
            "--hub-url",
            "ws://127.0.0.1:7420/v1/ws/node",
            "--daily-quota",
            "150000",
        ])?;

        assert!(cli.config.is_none());
        let (cfg, spec) = resolve_single_node_launch(&cli, false)?;
        assert_eq!(cfg.node_id, "n_ds");
        assert_eq!(cfg.token, "hub-tok-1");
        assert_eq!(cfg.hub_ws_url, "ws://127.0.0.1:7420/v1/ws/node");
        assert_eq!(cfg.daily_token_quota, Some(150_000));
        assert_eq!(spec.preset, PlatformPreset::DeepSeek);
        assert_eq!(spec.api_key.as_deref(), Some("sk-local-ds"));
        assert_eq!(spec.model, "deepseek-chat");
        assert!(spec.stream);
        let (endpoint, wire) = spec.resolve_endpoint()?;
        assert_eq!(endpoint, "https://api.deepseek.com/v1/chat/completions");
        assert_eq!(wire, WireFormat::OpenAiCompat);
        Ok(())
    }

    #[test]
    fn clap_parses_config_bundle_and_custom_anthropic_override()
    -> Result<(), Box<dyn std::error::Error>> {
        let cfg_cli = NodeCli::try_parse_from([
            "khora-node",
            "--config",
            "blueprints/nodes-keys.example.json",
            "--discover",
        ])?;
        assert_eq!(
            cfg_cli.config.as_deref(),
            Some(std::path::Path::new("blueprints/nodes-keys.example.json"))
        );
        assert!(cfg_cli.discover);

        let custom_cli = NodeCli::try_parse_from([
            "khora-node",
            "--provider",
            "custom",
            "--base-url",
            "https://anthropic-proxy.local",
            "--wire-format",
            "1",
            "--model",
            "claude-sonnet-4-20250514",
            "--node-id",
            "n_proxy",
            "--token",
            "hub-tok-2",
            "--no-stream",
        ])?;
        let (_cfg, spec) = resolve_single_node_launch(&custom_cli, false)?;
        assert_eq!(spec.preset, PlatformPreset::Custom);
        assert_eq!(spec.wire_format, Some(WireFormat::AnthropicMessages));
        assert!(!spec.stream);
        let (endpoint, wire) = spec.resolve_endpoint()?;
        assert_eq!(endpoint, "https://anthropic-proxy.local/v1/messages");
        assert_eq!(wire, WireFormat::AnthropicMessages);
        Ok(())
    }
}
