//! Ultra-thin Khora CLI client and argument definitions (`khora-cli`).
//!
//! Communicates with `khorad` REST Control API and outputs pure JSON only.

pub mod launcher;

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, Subcommand};
use khora_discovery::{DEFAULT_DISCOVER_TIMEOUT_MS, DiscoveryError, discover_hubs};
use khora_proto::{
    ApprovalDecision, ApprovalDecisionBody, CreateScheduledTaskBody, ErrCode, ErrorBody, GovPolicy,
    MemCardPatchPayload, MemScope, MemTier, OffboardMemPolicy, OffboardReqPayload, Space,
    SpaceType,
};
use reqwest::RequestBuilder;
use serde_json::Value;

pub use launcher::{
    DEFAULT_READY_TIMEOUT_MS, DEFAULT_UP_BIND_ADDR, DEFAULT_WORKSPACE_FILE, InitSummary,
    SynthesizedConfigs, UpOptions, WorkspaceAdapterEntry, WorkspaceAgentEntry, WorkspaceManifest,
    WorkspaceTokens, init_workspace, run_workspace_up, synthesize_runtime_configs,
};

/// Typed error returned by [`KhoraClient`] and CLI execution.
#[derive(Debug)]
pub enum CliError {
    InvalidCode(ErrCode),
    Http(reqwest::Error),
    Api { status: u16, body: Value },
    Serialization(serde_json::Error),
    Discovery(DiscoveryError),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCode(code) => write!(f, "{{\"err_code\":{}}}", *code as u16),
            Self::Http(_) | Self::Discovery(_) => {
                write!(f, "{{\"err_code\":{}}}", ErrCode::InternalError as u16)
            }
            Self::Api { body, .. } => write!(f, "{body}"),
            Self::Serialization(_) => {
                write!(f, "{{\"err_code\":{}}}", ErrCode::InvalidPayload as u16)
            }
        }
    }
}

impl std::error::Error for CliError {}

impl From<reqwest::Error> for CliError {
    fn from(err: reqwest::Error) -> Self {
        Self::Http(err)
    }
}

impl From<serde_json::Error> for CliError {
    fn from(err: serde_json::Error) -> Self {
        Self::Serialization(err)
    }
}

impl From<ErrCode> for CliError {
    fn from(code: ErrCode) -> Self {
        Self::InvalidCode(code)
    }
}

impl From<DiscoveryError> for CliError {
    fn from(err: DiscoveryError) -> Self {
        Self::Discovery(err)
    }
}

/// Top-level `khora-cli` command-line arguments.
#[derive(Debug, Parser)]
#[command(name = "khora-cli")]
pub struct Cli {
    #[arg(long, env = "KHORA_HUB_URL", default_value = "http://127.0.0.1:7420")]
    pub hub_url: String,

    #[arg(long, env = "KHORA_TOKEN")]
    pub token: Option<String>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    Spec,
    Nodes {
        #[command(subcommand)]
        action: NodesAction,
    },
    Spaces {
        #[command(subcommand)]
        action: SpacesAction,
    },
    Mem {
        #[command(subcommand)]
        action: MemAction,
    },
    Approve {
        #[arg(long)]
        approval_id: String,
        #[arg(long)]
        decision: u8,
    },
    Schedules {
        #[command(subcommand)]
        action: SchedulesAction,
    },
    Discover {
        #[arg(long, default_value_t = DEFAULT_DISCOVER_TIMEOUT_MS)]
        timeout_ms: u64,
    },
    Init {
        #[arg(long, default_value = ".")]
        dir: PathBuf,
        #[arg(long, default_value = DEFAULT_UP_BIND_ADDR)]
        bind: String,
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    Up {
        #[arg(long, default_value = DEFAULT_WORKSPACE_FILE)]
        config: PathBuf,
        #[arg(long = "bin-dir")]
        bin_dir: Option<PathBuf>,
        #[arg(long = "no-nodes", default_value_t = false)]
        no_nodes: bool,
        #[arg(long = "ready-timeout-ms", default_value_t = DEFAULT_READY_TIMEOUT_MS)]
        ready_timeout_ms: u64,
    },
}

#[derive(Debug, Subcommand)]
pub enum NodesAction {
    List,
    Offboard {
        #[arg(long)]
        node_id: String,
        #[arg(long)]
        policy: u8,
        #[arg(long)]
        target: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum SpacesAction {
    Create {
        #[arg(long)]
        space_id: String,
        #[arg(long)]
        space_type: u8,
        #[arg(long)]
        gov_policy: u8,
        #[arg(long)]
        stage_hint: Option<String>,
        #[arg(long, default_value_t = 0)]
        max_turns: u32,
        #[arg(long, default_value_t = 0)]
        token_budget_cap: u64,
    },
}

#[derive(Debug, Subcommand)]
pub enum MemAction {
    List {
        #[arg(long)]
        scope: Option<u8>,
        #[arg(long)]
        owner_id: Option<String>,
        #[arg(long, default_value_t = false)]
        include_cold: bool,
    },
    Tier {
        #[arg(long)]
        card_id: String,
        #[arg(long)]
        tier: u8,
        #[arg(long)]
        pinned: Option<bool>,
    },
}

#[derive(Debug, Subcommand)]
pub enum SchedulesAction {
    List,
    Create {
        #[arg(long)]
        space_id: String,
        #[arg(long)]
        owner: String,
        #[arg(long)]
        content: String,
        #[arg(long)]
        start_at: Option<i64>,
        #[arg(long)]
        delay_sec: Option<u64>,
        #[arg(long, default_value_t = 0)]
        repeat_sec: u64,
    },
    Cancel {
        #[arg(long)]
        task_id: String,
    },
}

/// Pure-JSON HTTP client for `khorad` Control Plane REST endpoints.
#[derive(Debug, Clone)]
pub struct KhoraClient {
    http: reqwest::Client,
    hub_url: String,
    token: Option<String>,
}

impl KhoraClient {
    #[must_use]
    pub fn new(hub_url: impl Into<String>, token: Option<String>) -> Self {
        let normalized = hub_url.into().trim_end_matches('/').to_string();
        Self {
            http: reqwest::Client::new(),
            hub_url: normalized,
            token,
        }
    }

    fn apply_auth(&self, req: RequestBuilder) -> RequestBuilder {
        match self.token.as_deref() {
            Some(tok) if !tok.trim().is_empty() => req.bearer_auth(tok),
            _ => req,
        }
    }

    async fn send_json(&self, req: RequestBuilder) -> Result<Value, CliError> {
        let resp = self.apply_auth(req).send().await?;
        let status = resp.status();
        let bytes = resp.bytes().await?;
        let body: Value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                serde_json::to_value(ErrorBody {
                    err_code: ErrCode::InternalError,
                })
                .unwrap_or(Value::Null)
            })
        };

        if status.is_success() {
            Ok(body)
        } else {
            Err(CliError::Api {
                status: status.as_u16(),
                body,
            })
        }
    }

    /// `GET /v1/spec`
    pub async fn spec(&self) -> Result<Value, CliError> {
        let url = format!("{}/v1/spec", self.hub_url);
        self.send_json(self.http.get(url)).await
    }

    /// `GET /v1/nodes`
    pub async fn nodes_list(&self) -> Result<Value, CliError> {
        let url = format!("{}/v1/nodes", self.hub_url);
        self.send_json(self.http.get(url)).await
    }

    /// `POST /v1/nodes/{node_id}/offboard`
    pub async fn nodes_offboard(
        &self,
        node_id: &str,
        policy: OffboardMemPolicy,
        target_node_id: Option<String>,
    ) -> Result<Value, CliError> {
        let url = format!("{}/v1/nodes/{node_id}/offboard", self.hub_url);
        let payload = OffboardReqPayload {
            offboard_mem_policy: policy,
            target_node_id,
        };
        self.send_json(self.http.post(url).json(&payload)).await
    }

    /// `POST /v1/spaces`
    pub async fn spaces_create(&self, space: &Space) -> Result<Value, CliError> {
        let url = format!("{}/v1/spaces", self.hub_url);
        self.send_json(self.http.post(url).json(space)).await
    }

    /// `GET /v1/memory/cards`
    pub async fn mem_list(
        &self,
        scope: Option<MemScope>,
        owner_id: Option<&str>,
        include_cold: bool,
    ) -> Result<Value, CliError> {
        let url = format!("{}/v1/memory/cards", self.hub_url);
        let mut query: Vec<(&str, String)> = Vec::new();
        if let Some(sc) = scope {
            query.push(("scope", (sc as u8).to_string()));
        }
        if let Some(owner) = owner_id {
            query.push(("owner_id", owner.to_string()));
        }
        if include_cold {
            query.push(("include_cold", "true".to_string()));
        }
        self.send_json(self.http.get(url).query(&query)).await
    }

    /// `PATCH /v1/memory/cards/{card_id}`
    pub async fn mem_tier(
        &self,
        card_id: &str,
        tier: MemTier,
        pinned: Option<bool>,
    ) -> Result<Value, CliError> {
        let url = format!("{}/v1/memory/cards/{card_id}", self.hub_url);
        let payload = MemCardPatchPayload {
            mem_tier: Some(tier),
            pinned,
        };
        self.send_json(self.http.patch(url).json(&payload)).await
    }

    /// `POST /v1/approvals/{approval_id}`
    pub async fn approve(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<Value, CliError> {
        let url = format!("{}/v1/approvals/{approval_id}", self.hub_url);
        let payload = ApprovalDecisionBody { decision };
        self.send_json(self.http.post(url).json(&payload)).await
    }

    /// `GET /v1/schedules`
    pub async fn schedules_list(&self) -> Result<Value, CliError> {
        let url = format!("{}/v1/schedules", self.hub_url);
        self.send_json(self.http.get(url)).await
    }

    /// `POST /v1/schedules`
    pub async fn schedules_create(
        &self,
        body: &CreateScheduledTaskBody,
    ) -> Result<Value, CliError> {
        let url = format!("{}/v1/schedules", self.hub_url);
        self.send_json(self.http.post(url).json(body)).await
    }

    /// `DELETE /v1/schedules/{task_id}`
    pub async fn schedules_cancel(&self, task_id: &str) -> Result<Value, CliError> {
        let url = format!("{}/v1/schedules/{task_id}", self.hub_url);
        self.send_json(self.http.delete(url)).await
    }

    /// Executes a parsed CLI [`Command`] and returns the pure-JSON response body.
    pub async fn execute(&self, command: Command) -> Result<Value, CliError> {
        match command {
            Command::Spec => self.spec().await,
            Command::Nodes { action } => match action {
                NodesAction::List => self.nodes_list().await,
                NodesAction::Offboard {
                    node_id,
                    policy,
                    target,
                } => {
                    let parsed_policy = OffboardMemPolicy::try_from(policy)?;
                    self.nodes_offboard(&node_id, parsed_policy, target).await
                }
            },
            Command::Spaces { action } => match action {
                SpacesAction::Create {
                    space_id,
                    space_type,
                    gov_policy,
                    stage_hint,
                    max_turns,
                    token_budget_cap,
                } => {
                    let parsed_space_type = SpaceType::try_from(space_type)?;
                    let parsed_gov_policy = GovPolicy::try_from(gov_policy)?;
                    let space = Space {
                        shared_mem_scope_id: format!("mem_{space_id}"),
                        space_id,
                        space_type: parsed_space_type,
                        gov_policy: parsed_gov_policy,
                        member_ids: Vec::new(),
                        stage_hint,
                        max_turns,
                        token_budget_cap,
                        on_close_archive_mode: 0,
                    };
                    self.spaces_create(&space).await
                }
            },
            Command::Mem { action } => match action {
                MemAction::List {
                    scope,
                    owner_id,
                    include_cold,
                } => {
                    let parsed_scope = match scope {
                        Some(raw) => Some(MemScope::try_from(raw)?),
                        None => None,
                    };
                    self.mem_list(parsed_scope, owner_id.as_deref(), include_cold)
                        .await
                }
                MemAction::Tier {
                    card_id,
                    tier,
                    pinned,
                } => {
                    let parsed_tier = MemTier::try_from(tier)?;
                    self.mem_tier(&card_id, parsed_tier, pinned).await
                }
            },
            Command::Approve {
                approval_id,
                decision,
            } => {
                let parsed_decision = ApprovalDecision::try_from(decision)?;
                self.approve(&approval_id, parsed_decision).await
            }
            Command::Schedules { action } => match action {
                SchedulesAction::List => self.schedules_list().await,
                SchedulesAction::Create {
                    space_id,
                    owner,
                    content,
                    start_at,
                    delay_sec,
                    repeat_sec,
                } => {
                    let body = CreateScheduledTaskBody {
                        space_id,
                        owner_node_id: owner,
                        content,
                        start_at_ts: start_at,
                        delay_sec,
                        repeat_interval_sec: repeat_sec,
                    };
                    self.schedules_create(&body).await
                }
                SchedulesAction::Cancel { task_id } => self.schedules_cancel(&task_id).await,
            },
            Command::Discover { timeout_ms } => {
                let timeout = Duration::from_millis(timeout_ms.max(1));
                let hubs = tokio::task::spawn_blocking(move || discover_hubs(timeout))
                    .await
                    .map_err(|_| CliError::InvalidCode(ErrCode::InternalError))??;
                Ok(serde_json::to_value(hubs)?)
            }
            Command::Init { dir, bind, force } => {
                let summary = init_workspace(&dir, &bind, force)?;
                Ok(serde_json::to_value(summary)?)
            }
            Command::Up {
                config,
                bin_dir,
                no_nodes,
                ready_timeout_ms,
            } => {
                let opts = UpOptions {
                    config_path: config,
                    bin_dir,
                    no_nodes,
                    ready_timeout_ms,
                };
                run_workspace_up(opts, async {
                    let _ = tokio::signal::ctrl_c().await;
                })
                .await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clap_parses_all_required_subcommands() -> Result<(), clap::Error> {
        let c1 = Cli::try_parse_from(["khora-cli", "--hub-url", "http://127.0.0.1:7420", "spec"])?;
        assert!(matches!(c1.command, Command::Spec));

        let c2 = Cli::try_parse_from([
            "khora-cli",
            "--token",
            "tok",
            "nodes",
            "offboard",
            "--node-id",
            "n_1",
            "--policy",
            "1",
            "--target",
            "n_2",
        ])?;
        assert!(matches!(
            c2.command,
            Command::Nodes {
                action: NodesAction::Offboard { policy: 1, .. }
            }
        ));

        let c3 = Cli::try_parse_from([
            "khora-cli",
            "spaces",
            "create",
            "--space-id",
            "sp_1",
            "--space-type",
            "1",
            "--gov-policy",
            "2",
        ])?;
        assert!(matches!(
            c3.command,
            Command::Spaces {
                action: SpacesAction::Create {
                    space_type: 1,
                    gov_policy: 2,
                    ..
                }
            }
        ));

        let c4 = Cli::try_parse_from([
            "khora-cli",
            "mem",
            "tier",
            "--card-id",
            "mc_1",
            "--tier",
            "2",
            "--pinned",
            "true",
        ])?;
        assert!(matches!(
            c4.command,
            Command::Mem {
                action: MemAction::Tier {
                    tier: 2,
                    pinned: Some(true),
                    ..
                }
            }
        ));

        let c5 = Cli::try_parse_from([
            "khora-cli",
            "approve",
            "--approval-id",
            "apr_1",
            "--decision",
            "2",
        ])?;
        assert!(matches!(c5.command, Command::Approve { decision: 2, .. }));

        let c6 = Cli::try_parse_from(["khora-cli", "discover"])?;
        assert!(matches!(
            c6.command,
            Command::Discover {
                timeout_ms: DEFAULT_DISCOVER_TIMEOUT_MS
            }
        ));

        let c7 = Cli::try_parse_from(["khora-cli", "discover", "--timeout-ms", "2500"])?;
        assert!(matches!(c7.command, Command::Discover { timeout_ms: 2500 }));

        let c8 = Cli::try_parse_from([
            "khora-cli",
            "schedules",
            "create",
            "--space-id",
            "sp_team",
            "--owner",
            "n_lead",
            "--start-at",
            "1735689600",
            "--repeat-sec",
            "86400",
            "--content",
            "nightly_audit",
        ])?;
        assert!(matches!(
            c8.command,
            Command::Schedules {
                action: SchedulesAction::Create {
                    start_at: Some(1_735_689_600),
                    repeat_sec: 86_400,
                    ..
                }
            }
        ));
        Ok(())
    }
}
