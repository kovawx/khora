//! External JSON configuration loader for `khorad` (`KHORA_CONFIG_PATH`).

use std::collections::BTreeMap;
use std::env;
use std::fmt;
use std::fs;
use std::net::{AddrParseError, SocketAddr};
use std::path::Path;
use std::sync::Arc;

use khora_core::HubEngine;
use khora_proto::{
    ErrCode, FlowEdge, GovPolicy, LifecycleState, NodeMeta, NodePricing, SecurityPolicy, Space,
    SpaceType, TokenRole,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::auth::TokenStore;
use crate::maintenance::{
    DEFAULT_AUTONOMOUS_PULSE_SEC, DEFAULT_DECAY_INTERVAL_SEC, DEFAULT_HEARTBEAT_TIMEOUT_SEC,
    DEFAULT_MAINT_TICK_SEC, MaintenanceConfig,
};
use crate::state::HubState;

/// Default `khorad` bind address when `bind_addr` is omitted in a JSON config file.
pub const DEFAULT_CONFIG_BIND_ADDR: &str = "127.0.0.1:18790";

/// Typed error returned while loading, validating, or applying [`HubConfig`].
#[derive(Debug)]
pub enum ConfigError {
    Io(std::io::Error),
    Parse(serde_json::Error),
    Addr(AddrParseError),
    Protocol(ErrCode),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "io:{err}"),
            Self::Parse(err) => write!(f, "json:{err}"),
            Self::Addr(err) => write!(f, "addr:{err}"),
            Self::Protocol(code) => write!(f, "err:{code}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl From<std::io::Error> for ConfigError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<serde_json::Error> for ConfigError {
    fn from(err: serde_json::Error) -> Self {
        Self::Parse(err)
    }
}

impl From<AddrParseError> for ConfigError {
    fn from(err: AddrParseError) -> Self {
        Self::Addr(err)
    }
}

impl From<ErrCode> for ConfigError {
    fn from(code: ErrCode) -> Self {
        Self::Protocol(code)
    }
}

/// Optional maintenance timer settings in [`HubConfig`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintenanceConfigFile {
    #[serde(default)]
    pub tick_sec: Option<u64>,
    #[serde(default)]
    pub heartbeat_timeout_sec: Option<u64>,
    #[serde(default)]
    pub decay_interval_sec: Option<u64>,
    #[serde(default)]
    pub autonomous_pulse_sec: Option<u64>,
}

/// Static Bearer token entry in [`HubConfig`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenConfigEntry {
    pub token: String,
    pub role: TokenRole,
    #[serde(default)]
    pub node_id: Option<String>,
}

/// Pre-registered JIT tool schema entry in [`HubConfig`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolConfigEntry {
    pub tool_id: String,
    pub schema: Value,
}

/// External JSON configuration schema for `khorad`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HubConfig {
    #[serde(default)]
    pub bind_addr: Option<String>,
    #[serde(default)]
    pub db_path: Option<String>,
    #[serde(default)]
    pub mdns_enable: Option<bool>,
    #[serde(default)]
    pub maintenance: Option<MaintenanceConfigFile>,
    #[serde(default)]
    pub tokens: Vec<TokenConfigEntry>,
    #[serde(default)]
    pub nodes: Vec<NodeMeta>,
    #[serde(default)]
    pub spaces: Vec<Space>,
    #[serde(default)]
    pub tools: Vec<ToolConfigEntry>,
    #[serde(default)]
    pub flows: Vec<FlowEdge>,
    #[serde(default)]
    pub node_security: BTreeMap<String, SecurityPolicy>,
    #[serde(default)]
    pub node_pricing: BTreeMap<String, NodePricing>,
}

/// Process environment overrides taking precedence over [`HubConfig`] values.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvOverrides {
    pub bind_addr: Option<String>,
    pub db_path: Option<String>,
    pub mdns_enable: Option<bool>,
    pub maint_tick_sec: Option<String>,
    pub heartbeat_timeout_sec: Option<String>,
    pub decay_interval_sec: Option<String>,
    pub autonomous_pulse_sec: Option<String>,
    pub admin_token: Option<String>,
    pub node_token: Option<String>,
    pub client_token: Option<String>,
}

impl EnvOverrides {
    /// Captures supported `KHORA_*` environment variables if set and non-empty.
    pub fn from_env() -> Result<Self, ConfigError> {
        let mdns_enable = match env::var("KHORA_MDNS_ENABLE").ok() {
            Some(raw) if !raw.trim().is_empty() => Some(parse_env_bool(&raw)?),
            _ => None,
        };
        Ok(Self {
            bind_addr: non_empty_env("KHORA_BIND"),
            db_path: non_empty_env("KHORA_DB_PATH"),
            mdns_enable,
            maint_tick_sec: non_empty_env("KHORA_MAINT_TICK_SEC"),
            heartbeat_timeout_sec: non_empty_env("KHORA_HEARTBEAT_TIMEOUT_SEC"),
            decay_interval_sec: non_empty_env("KHORA_DECAY_INTERVAL_SEC"),
            autonomous_pulse_sec: non_empty_env("KHORA_AUTONOMOUS_PULSE_SEC"),
            admin_token: non_empty_env("KHORA_ADMIN_TOKEN"),
            node_token: non_empty_env("KHORA_NODE_TOKEN"),
            client_token: non_empty_env("KHORA_CLIENT_TOKEN"),
        })
    }
}

/// Fully resolved runtime parameters after merging [`HubConfig`] with [`EnvOverrides`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRuntimeSettings {
    pub bind_addr: SocketAddr,
    pub db_path: Option<String>,
    pub mdns_enable: bool,
    pub maintenance: MaintenanceConfig,
}

impl HubConfig {
    /// Loads and deserializes a [`HubConfig`] JSON file from `path`.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let raw = fs::read_to_string(path)?;
        let parsed = serde_json::from_str::<Self>(&raw)?;
        Ok(parsed)
    }

    /// Resolves effective bind address, DB path, mDNS flag, and maintenance timers
    /// with precedence: environment variable > config file > default.
    pub fn resolve_settings(
        &self,
        env_overrides: &EnvOverrides,
    ) -> Result<ResolvedRuntimeSettings, ConfigError> {
        let bind_raw = first_non_empty(
            env_overrides.bind_addr.as_deref(),
            self.bind_addr.as_deref(),
        )
        .unwrap_or(DEFAULT_CONFIG_BIND_ADDR);
        let bind_addr: SocketAddr = bind_raw.parse()?;

        let db_path = first_non_empty(env_overrides.db_path.as_deref(), self.db_path.as_deref())
            .map(str::to_string);

        let mdns_enable = env_overrides
            .mdns_enable
            .or(self.mdns_enable)
            .unwrap_or(false);

        let cfg_maint = self.maintenance.as_ref();
        let tick_interval_sec = resolve_positive_u64(
            env_overrides.maint_tick_sec.as_deref(),
            cfg_maint.and_then(|m| m.tick_sec),
            DEFAULT_MAINT_TICK_SEC,
        )?;
        let heartbeat_timeout_sec = resolve_positive_u64(
            env_overrides.heartbeat_timeout_sec.as_deref(),
            cfg_maint.and_then(|m| m.heartbeat_timeout_sec),
            DEFAULT_HEARTBEAT_TIMEOUT_SEC,
        )?;
        let decay_interval_sec = resolve_positive_u64(
            env_overrides.decay_interval_sec.as_deref(),
            cfg_maint.and_then(|m| m.decay_interval_sec),
            DEFAULT_DECAY_INTERVAL_SEC,
        )?;
        let autonomous_pulse_sec = match env_overrides
            .autonomous_pulse_sec
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            Some(raw) => raw
                .parse::<u64>()
                .map_err(|_| ConfigError::Protocol(ErrCode::InvalidPayload))?,
            None => cfg_maint
                .and_then(|m| m.autonomous_pulse_sec)
                .unwrap_or(DEFAULT_AUTONOMOUS_PULSE_SEC),
        };

        Ok(ResolvedRuntimeSettings {
            bind_addr,
            db_path,
            mdns_enable,
            maintenance: MaintenanceConfig {
                tick_interval_sec,
                heartbeat_timeout_sec,
                decay_interval_sec,
                autonomous_pulse_sec,
                turn_stall_alert_sec: crate::maintenance::DEFAULT_TURN_STALL_ALERT_SEC,
                ..MaintenanceConfig::default()
            },
        })
    }

    /// Builds a live `(HubState, TokenStore)` by opening the configured storage,
    /// registering tokens, pre-registering nodes/spaces/tools, and applying env overrides.
    pub fn apply_to_runtime(
        &self,
        env_overrides: &EnvOverrides,
    ) -> Result<(HubState, TokenStore), ConfigError> {
        let resolved = self.resolve_settings(env_overrides)?;

        let engine = match resolved.db_path.as_deref() {
            Some(path) => Arc::new(HubEngine::with_db_path(path)?.configure_semantic_from_env()?),
            None => Arc::new(HubEngine::new()?.configure_semantic_from_env()?),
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

        let tokens = TokenStore::new();
        for (idx, entry) in self.tokens.iter().enumerate() {
            let trimmed_token = entry.token.trim();
            if trimmed_token.is_empty() {
                return Err(ConfigError::Protocol(ErrCode::InvalidPayload));
            }
            let principal_id = entry
                .node_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| default_principal_id(entry.role, idx));
            tokens.insert_token(trimmed_token, principal_id, entry.role)?;
        }

        if let Some(tok) = env_overrides.admin_token.as_deref() {
            tokens.insert_token(tok, "admin_env", TokenRole::Admin)?;
        }
        if let Some(tok) = env_overrides.node_token.as_deref() {
            tokens.insert_token(tok, "node_env", TokenRole::Node)?;
        }
        if let Some(tok) = env_overrides.client_token.as_deref() {
            tokens.insert_token(tok, "client_env", TokenRole::Client)?;
        }

        for node in &self.nodes {
            if node.node_id.trim().is_empty() {
                return Err(ConfigError::Protocol(ErrCode::InvalidPayload));
            }
            if let Some(existing) = engine.nodes().get_node(&node.node_id)? {
                if existing.meta.lifecycle_state == LifecycleState::Offboarded {
                    continue;
                }
                if existing.meta.meta_version >= node.meta_version {
                    continue;
                }
            }
            engine.upsert_node_meta(node.clone())?;
        }

        for space in &self.spaces {
            if engine.spaces().get_space(&space.space_id)?.is_none() {
                engine.create_space(space.clone())?;
            }
        }

        for tool in &self.tools {
            engine
                .tools()
                .register_tool(tool.tool_id.clone(), tool.schema.clone())?;
        }

        for flow in &self.flows {
            if engine.flows().get_flow(&flow.flow_id)?.is_none() {
                engine.register_flow(flow.clone())?;
            }
        }

        let state = HubState::new(engine, Arc::new(tokens.clone()));
        let now_ts = state.now_ts();
        for (node_id, policy) in &self.node_security {
            state
                .engine()
                .set_node_security_policy(node_id, policy.clone(), now_ts)?;
        }
        for (node_id, pricing) in &self.node_pricing {
            state
                .engine()
                .set_node_pricing(node_id, pricing.clone(), now_ts)?;
        }
        Ok((state, tokens))
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn first_non_empty<'a>(primary: Option<&'a str>, fallback: Option<&'a str>) -> Option<&'a str> {
    primary
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| fallback.map(str::trim).filter(|s| !s.is_empty()))
}

fn parse_env_bool(raw: &str) -> Result<bool, ConfigError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(ConfigError::Protocol(ErrCode::InvalidPayload)),
    }
}

fn resolve_positive_u64(
    env_raw: Option<&str>,
    cfg_val: Option<u64>,
    default_val: u64,
) -> Result<u64, ConfigError> {
    if let Some(raw) = env_raw.map(str::trim).filter(|s| !s.is_empty()) {
        let parsed = raw
            .parse::<u64>()
            .map_err(|_| ConfigError::Protocol(ErrCode::InvalidPayload))?;
        if parsed == 0 {
            return Err(ConfigError::Protocol(ErrCode::InvalidPayload));
        }
        return Ok(parsed);
    }
    if let Some(val) = cfg_val {
        if val == 0 {
            return Err(ConfigError::Protocol(ErrCode::InvalidPayload));
        }
        return Ok(val);
    }
    Ok(default_val)
}

fn default_principal_id(role: TokenRole, idx: usize) -> String {
    match role {
        TokenRole::Admin => format!("admin_{idx}"),
        TokenRole::Node => format!("node_{idx}"),
        TokenRole::Client => format!("client_{idx}"),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use axum::http::header::AUTHORIZATION;
    use axum::http::{HeaderMap, HeaderValue};
    use khora_proto::{
        CorePayload, EmpiricalStats, FeatureFlags, LifecycleState, NodeContract, ReasonCode,
    };

    use super::*;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_path(prefix: &str, ext: &str) -> PathBuf {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        env::temp_dir().join(format!("khora_cfg_{prefix}_{pid}_{seq}.{ext}"))
    }

    fn sample_node(node_id: &str) -> NodeMeta {
        NodeMeta {
            node_id: node_id.to_string(),
            meta_version: 1,
            lifecycle_state: LifecycleState::Offline,
            reason_code: ReasonCode::Normal,
            feature_flags: FeatureFlags::AUTO_SLEEP,
            contract: NodeContract {
                cap_codes: vec![1001],
                effective_ctx_tokens: 16_000,
                protocol_caps: 7,
                allowed_tools: vec!["demo.echo".to_string()],
                approval_required_tools: Vec::new(),
                idle_sleep_sec: 300,
                token_budget_daily: 100_000,
            },
            empirical: EmpiricalStats::default(),
            core_payload: CorePayload::default(),
            metrics: BTreeMap::new(),
            metric_rules: Vec::new(),
            runtime_control: None,
            capability_note: None,
        }
    }

    #[test]
    fn from_file_and_apply_to_runtime_loads_tokens_nodes_spaces_and_tools()
    -> Result<(), Box<dyn std::error::Error>> {
        let cfg_path = temp_path("hub", "json");
        let db_path = temp_path("hub", "sqlite3");

        let cfg = HubConfig {
            bind_addr: Some("127.0.0.1:19876".to_string()),
            db_path: Some(db_path.to_string_lossy().into_owned()),
            mdns_enable: Some(true),
            maintenance: Some(MaintenanceConfigFile {
                tick_sec: Some(5),
                heartbeat_timeout_sec: Some(45),
                decay_interval_sec: Some(600),
                autonomous_pulse_sec: None,
            }),
            tokens: vec![
                TokenConfigEntry {
                    token: "tok_admin_cfg".to_string(),
                    role: TokenRole::Admin,
                    node_id: None,
                },
                TokenConfigEntry {
                    token: "tok_node_cfg".to_string(),
                    role: TokenRole::Node,
                    node_id: Some("n_cfg_1".to_string()),
                },
            ],
            nodes: vec![sample_node("n_cfg_1")],
            spaces: vec![Space {
                space_id: "sp_cfg".to_string(),
                space_type: SpaceType::DynamicGroup,
                gov_policy: GovPolicy::SteppedTurn,
                member_ids: vec!["n_cfg_1".to_string()],
                shared_mem_scope_id: "mem_sp_cfg".to_string(),
                stage_hint: None,
                max_turns: 10,
                token_budget_cap: 50_000,
                on_close_archive_mode: 0,
            }],
            tools: vec![ToolConfigEntry {
                tool_id: "demo.echo".to_string(),
                schema: serde_json::json!({
                    "type": "object",
                    "properties": { "input": { "type": "string" } }
                }),
            }],
            flows: vec![FlowEdge {
                flow_id: "fl_cfg_1".to_string(),
                space_id: "sp_cfg".to_string(),
                from_node_id: "n_cfg_1".to_string(),
                to_node_id: "n_cfg_2".to_string(),
                trigger_status_code: 0,
                enabled: true,
            }],
            node_security: std::collections::BTreeMap::new(),
            node_pricing: std::collections::BTreeMap::new(),
        };

        fs::write(&cfg_path, serde_json::to_string_pretty(&cfg)?)?;

        let loaded = HubConfig::from_file(&cfg_path)?;
        let env_none = EnvOverrides::default();
        let resolved = loaded.resolve_settings(&env_none)?;
        assert_eq!(resolved.bind_addr, "127.0.0.1:19876".parse::<SocketAddr>()?);
        assert_eq!(
            resolved.db_path.as_deref(),
            Some(db_path.to_string_lossy().as_ref())
        );
        assert!(resolved.mdns_enable);
        assert_eq!(
            resolved.maintenance,
            MaintenanceConfig {
                tick_interval_sec: 5,
                heartbeat_timeout_sec: 45,
                decay_interval_sec: 600,
                autonomous_pulse_sec: 0,
                turn_stall_alert_sec: crate::maintenance::DEFAULT_TURN_STALL_ALERT_SEC,
                ..MaintenanceConfig::default()
            }
        );

        let (state, token_store) = loaded.apply_to_runtime(&env_none)?;

        let mut admin_hdr = HeaderMap::new();
        admin_hdr.insert(
            AUTHORIZATION,
            HeaderValue::from_static("Bearer tok_admin_cfg"),
        );
        let admin = token_store.authorize(&admin_hdr, &[TokenRole::Admin])?;
        assert_eq!(admin.role, TokenRole::Admin);

        let node_principal = state.tokens().resolve("tok_node_cfg")?;
        assert_eq!(node_principal.role, TokenRole::Node);
        assert_eq!(node_principal.id, "n_cfg_1");

        let nodes = state.engine().list_nodes()?;
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].node_id, "n_cfg_1");
        assert_eq!(nodes[0].lifecycle_state, LifecycleState::Offline);

        let space = state
            .engine()
            .spaces()
            .get_space("sp_cfg")?
            .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;
        assert_eq!(space.member_ids, vec!["n_cfg_1".to_string()]);
        let global_space = state
            .engine()
            .spaces()
            .get_space("sp_global")?
            .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;
        assert_eq!(global_space.space_type, SpaceType::GlobalPublic);

        let schema = state.engine().tools().get_schema("demo.echo")?;
        assert!(schema.is_some());
        let flows = state.engine().list_flows(Some("sp_cfg"))?;
        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].flow_id, "fl_cfg_1");

        drop(state);
        let _ = fs::remove_file(&cfg_path);
        let _ = fs::remove_file(&db_path);
        let _ = fs::remove_file(format!("{}-wal", db_path.display()));
        let _ = fs::remove_file(format!("{}-shm", db_path.display()));
        Ok(())
    }

    #[test]
    fn env_overrides_take_precedence_over_file_and_defaults()
    -> Result<(), Box<dyn std::error::Error>> {
        let default_cfg = HubConfig::default();
        let default_resolved = default_cfg.resolve_settings(&EnvOverrides::default())?;
        assert_eq!(
            default_resolved.bind_addr,
            DEFAULT_CONFIG_BIND_ADDR.parse::<SocketAddr>()?
        );
        assert_eq!(default_resolved.db_path, None);
        assert!(!default_resolved.mdns_enable);
        assert_eq!(default_resolved.maintenance, MaintenanceConfig::default());

        let file_cfg = HubConfig {
            bind_addr: Some("127.0.0.1:18791".to_string()),
            db_path: Some("file.sqlite3".to_string()),
            mdns_enable: Some(true),
            maintenance: Some(MaintenanceConfigFile {
                tick_sec: Some(12),
                heartbeat_timeout_sec: Some(60),
                decay_interval_sec: Some(1200),
                autonomous_pulse_sec: None,
            }),
            ..HubConfig::default()
        };

        let overrides = EnvOverrides {
            bind_addr: Some("127.0.0.1:19999".to_string()),
            db_path: Some("env_override.sqlite3".to_string()),
            mdns_enable: Some(false),
            maint_tick_sec: Some("3".to_string()),
            heartbeat_timeout_sec: Some("30".to_string()),
            decay_interval_sec: Some("900".to_string()),
            autonomous_pulse_sec: Some("45".to_string()),
            admin_token: Some("env_admin_tok".to_string()),
            node_token: None,
            client_token: None,
        };

        let resolved = file_cfg.resolve_settings(&overrides)?;
        assert_eq!(resolved.bind_addr, "127.0.0.1:19999".parse::<SocketAddr>()?);
        assert_eq!(resolved.db_path.as_deref(), Some("env_override.sqlite3"));
        assert!(!resolved.mdns_enable);
        assert_eq!(
            resolved.maintenance,
            MaintenanceConfig {
                tick_interval_sec: 3,
                heartbeat_timeout_sec: 30,
                decay_interval_sec: 900,
                autonomous_pulse_sec: 45,
                turn_stall_alert_sec: crate::maintenance::DEFAULT_TURN_STALL_ALERT_SEC,
                ..MaintenanceConfig::default()
            }
        );

        let mem_overrides = EnvOverrides {
            db_path: None,
            ..overrides
        };
        let in_mem_cfg = HubConfig {
            db_path: None,
            ..file_cfg
        };
        let (_state, tokens) = in_mem_cfg.apply_to_runtime(&mem_overrides)?;
        assert_eq!(tokens.resolve("env_admin_tok")?.role, TokenRole::Admin);
        Ok(())
    }

    #[test]
    fn minimal_hub_blueprint_example_parses_and_applies() -> Result<(), Box<dyn std::error::Error>>
    {
        let raw = include_str!("../../../blueprints/minimal-hub.example.json");
        let mut cfg: HubConfig = serde_json::from_str(raw)?;
        cfg.db_path = None;

        let (state, tokens) = cfg.apply_to_runtime(&EnvOverrides::default())?;
        assert_eq!(
            tokens.resolve("replace-admin-token")?.role,
            TokenRole::Admin
        );
        assert_eq!(tokens.resolve("replace-node-token")?.id, "n_worker_1");
        assert_eq!(state.engine().list_nodes()?.len(), 1);
        assert!(state.engine().tools().get_schema("demo.echo")?.is_some());
        let main_space = state
            .engine()
            .spaces()
            .get_space("sp_main")?
            .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;
        assert_eq!(main_space.space_id, "sp_main");
        Ok(())
    }

    #[test]
    fn multi_node_team_blueprint_example_parses_and_applies()
    -> Result<(), Box<dyn std::error::Error>> {
        let raw = include_str!("../../../blueprints/multi-node-team.example.json");
        let mut cfg: HubConfig = serde_json::from_str(raw)?;
        cfg.db_path = None;

        let (state, tokens) = cfg.apply_to_runtime(&EnvOverrides::default())?;
        assert_eq!(
            tokens.resolve("replace-admin-token")?.role,
            TokenRole::Admin
        );
        assert_eq!(tokens.resolve("replace-api-1-token")?.id, "n_api_1");
        assert_eq!(tokens.resolve("replace-api-2-token")?.id, "n_api_2");
        assert_eq!(tokens.resolve("replace-codex-1-token")?.id, "n_codex_1");
        assert_eq!(
            tokens.resolve("replace-client-token")?.role,
            TokenRole::Client
        );

        let nodes = state.engine().list_nodes()?;
        let node_ids: Vec<&str> = nodes.iter().map(|n| n.node_id.as_str()).collect();
        assert_eq!(node_ids, vec!["n_api_1", "n_api_2", "n_codex_1"]);

        let team_space = state
            .engine()
            .spaces()
            .get_space("sp_team")?
            .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;
        assert_eq!(
            team_space.member_ids,
            vec![
                "n_api_1".to_string(),
                "n_api_2".to_string(),
                "n_codex_1".to_string()
            ]
        );

        let flows = state.engine().list_flows(Some("sp_team"))?;
        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].from_node_id, "n_api_1");
        assert_eq!(flows[0].to_node_id, "n_codex_1");
        assert!(flows[0].enabled);

        assert!(state.engine().tools().get_schema("demo.echo")?.is_some());
        Ok(())
    }
}
