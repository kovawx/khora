//! Dynamic Public Read-Only Observer Tokens (`kho_*`), Time-Limited / One-Time Guest Agent
//! Passes (`khg_*` / `khi_*`), Guest Self-Renewal Approval Workflow, and Observer Redaction.
//!
//! 100% engine-native and vendor-agnostic:
//! - Never persists raw secrets in SQLite; only per-pass salted SHA-256 digests and masked hints.
//! - Survives `khorad` restarts via `world.access/passes` and `world.access/renewals` in SQLite.
//! - Enforces hard guest sandbox policies (`GuestSandboxPolicy`) in `khora-core`.

use khora_core::{
    GuestSandboxPolicy, HubEvent, WORLD_ACCESS_EXT_NS, default_guest_allowed_tools,
};
use khora_proto::{
    ErrCode, FeatureFlags, GovPolicy, LifecycleState, NodeKind, NodeRecordItem, OpCode,
    ProvisionNodeRequest, Space, SpaceType, TokenRole,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::auth::{
    DynamicTokenEntry, Principal, constant_time_eq_hex, generate_prefixed_token,
    hash_secret_with_salt_hex,
};
use crate::state::HubState;

pub const ACCESS_PASSES_EXT_KEY: &str = "passes";
pub const ACCESS_RENEWALS_EXT_KEY: &str = "renewals";
pub const DEFAULT_GUEST_SPACE_ID: &str = "sp_lobby";
const DEFAULT_GUEST_TURNS_PER_HOUR: u32 = 20;
const DEFAULT_GUEST_DAILY_TOKENS: u64 = 150_000;
const MAX_PASSES: usize = 200;
const MAX_RENEWALS: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessPassKind {
    Observer,
    Guest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessPassRecord {
    pub pass_id: String,
    pub kind: AccessPassKind,
    pub label: String,
    pub principal_id: String,
    #[serde(default)]
    pub salt_hex: String,
    #[serde(default)]
    pub token_hash_hex: String,
    #[serde(default)]
    pub token_hint: String,
    #[serde(default)]
    pub one_time_invite: bool,
    #[serde(default)]
    pub invite_salt_hex: String,
    #[serde(default)]
    pub invite_hash_hex: String,
    #[serde(default)]
    pub invite_hint: String,
    #[serde(default)]
    pub ttl_hours: u32,
    pub issued_at: i64,
    #[serde(default)]
    pub claimed_at: Option<i64>,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub revoked: bool,
    #[serde(default)]
    pub allowed_space_id: String,
    #[serde(default = "default_max_turns_per_hour")]
    pub max_turns_per_hour: u32,
    #[serde(default = "default_max_daily_tokens")]
    pub max_daily_tokens: u64,
    #[serde(default = "default_guest_allowed_tools")]
    pub allowed_tools: Vec<String>,
}

fn default_max_turns_per_hour() -> u32 {
    DEFAULT_GUEST_TURNS_PER_HOUR
}

fn default_max_daily_tokens() -> u64 {
    DEFAULT_GUEST_DAILY_TOKENS
}

/// Sanitized operator view of an [`AccessPassRecord`] (never exposes raw secrets or hashes).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessPassView {
    pub pass_id: String,
    pub kind: AccessPassKind,
    pub label: String,
    pub principal_id: String,
    pub token_hint: String,
    pub one_time_invite: bool,
    pub invite_hint: String,
    pub claimed: bool,
    pub claimed_at: Option<i64>,
    pub ttl_hours: u32,
    pub issued_at: i64,
    pub expires_at: Option<i64>,
    pub expired: bool,
    pub revoked: bool,
    pub status: String,
    pub allowed_space_id: String,
    pub max_turns_per_hour: u32,
    pub turns_used_this_hour: u32,
    pub max_daily_tokens: u64,
    pub allowed_tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenewalRequestRecord {
    pub renewal_id: String,
    pub pass_id: String,
    pub principal_id: String,
    pub label: String,
    pub requested_extend_hours: u32,
    pub reason: String,
    #[serde(default)]
    pub contact: Option<String>,
    pub status: String, // "pending" | "approved" | "denied"
    pub created_at: i64,
    #[serde(default)]
    pub resolved_at: Option<i64>,
    #[serde(default)]
    pub resolved_by: Option<String>,
    #[serde(default)]
    pub approved_extend_hours: Option<u32>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateAccessPassBody {
    pub kind: AccessPassKind,
    #[serde(default)]
    pub label: Option<String>,
    /// Lifetime in hours (`0` means non-expiring for Observer; defaults to `24` for Guest).
    #[serde(default)]
    pub ttl_hours: Option<u32>,
    /// Guest only: if true, issues a single-use `khi_*` invite code claimable via `POST /v1/access/claim`.
    #[serde(default)]
    pub one_time_invite: Option<bool>,
    /// Guest only: space ID the guest is restricted to (default: `sp_lobby`).
    #[serde(default)]
    pub allowed_space_id: Option<String>,
    /// Guest only: per-hour interaction turn cap (default: `20`).
    #[serde(default)]
    pub max_turns_per_hour: Option<u32>,
    /// Guest only: daily token budget cap (default: `150_000`).
    #[serde(default)]
    pub max_daily_tokens: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ClaimGuestInviteBody {
    pub invite_code: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub essence: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SubmitRenewalBody {
    /// Optional raw guest token if caller did not pass `Authorization: Bearer khg_*`.
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub requested_extend_hours: Option<u32>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub contact: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ResolveRenewalBody {
    pub approve: bool,
    #[serde(default)]
    pub extend_hours: Option<u32>,
    #[serde(default)]
    pub note: Option<String>,
}

fn mask_token_hint(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    if chars.len() <= 10 {
        return "****".to_string();
    }
    let head: String = chars.iter().take(6).collect();
    let tail: String = chars.iter().skip(chars.len() - 4).collect();
    format!("{head}...{tail}")
}

fn make_short_id(prefix: &str, state: &HubState, now_ts: i64) -> String {
    let seq = state.next_seq();
    let raw = generate_prefixed_token("");
    let suffix: String = raw.chars().take(6).collect();
    format!("{prefix}_{}_{}_{suffix}", now_ts % 100_000, seq)
}

fn load_passes(state: &HubState) -> Vec<AccessPassRecord> {
    state
        .engine()
        .get_ext_doc(WORLD_ACCESS_EXT_NS, ACCESS_PASSES_EXT_KEY)
        .ok()
        .and_then(|d| {
            d.data
                .get("passes")
                .cloned()
                .and_then(|v| serde_json::from_value::<Vec<AccessPassRecord>>(v).ok())
        })
        .unwrap_or_default()
}

fn save_passes(state: &HubState, passes: &[AccessPassRecord], now_ts: i64) -> Result<(), ErrCode> {
    let trimmed: Vec<AccessPassRecord> = passes.iter().take(MAX_PASSES).cloned().collect();
    let _ = state.engine().put_ext_doc(
        WORLD_ACCESS_EXT_NS,
        ACCESS_PASSES_EXT_KEY,
        json!({ "passes": trimmed, "updated_at": now_ts }),
        now_ts,
    )?;
    Ok(())
}

pub fn load_renewals(state: &HubState) -> Vec<RenewalRequestRecord> {
    state
        .engine()
        .get_ext_doc(WORLD_ACCESS_EXT_NS, ACCESS_RENEWALS_EXT_KEY)
        .ok()
        .and_then(|d| {
            d.data
                .get("renewals")
                .cloned()
                .and_then(|v| serde_json::from_value::<Vec<RenewalRequestRecord>>(v).ok())
        })
        .unwrap_or_default()
}

fn save_renewals(
    state: &HubState,
    renewals: &[RenewalRequestRecord],
    now_ts: i64,
) -> Result<(), ErrCode> {
    let trimmed: Vec<RenewalRequestRecord> = renewals.iter().take(MAX_RENEWALS).cloned().collect();
    let _ = state.engine().put_ext_doc(
        WORLD_ACCESS_EXT_NS,
        ACCESS_RENEWALS_EXT_KEY,
        json!({ "renewals": trimmed, "updated_at": now_ts }),
        now_ts,
    )?;
    Ok(())
}

fn sync_pass_to_runtime(state: &HubState, rec: &AccessPassRecord) {
    if rec.revoked || rec.token_hash_hex.is_empty() {
        state.tokens().remove_dynamic_token(&rec.pass_id);
        if rec.kind == AccessPassKind::Guest {
            state.engine().remove_guest_policy(&rec.principal_id);
        }
        return;
    }
    let principal = match rec.kind {
        AccessPassKind::Observer => Principal {
            id: rec.principal_id.clone(),
            role: TokenRole::Client,
            read_only_observer: true,
            is_guest: false,
            pass_id: Some(rec.pass_id.clone()),
            expires_at: rec.expires_at,
        },
        AccessPassKind::Guest => Principal {
            id: rec.principal_id.clone(),
            role: TokenRole::Node,
            read_only_observer: false,
            is_guest: true,
            pass_id: Some(rec.pass_id.clone()),
            expires_at: rec.expires_at,
        },
    };
    let _ = state.tokens().upsert_dynamic_token(DynamicTokenEntry {
        pass_id: rec.pass_id.clone(),
        salt_hex: rec.salt_hex.clone(),
        token_hash_hex: rec.token_hash_hex.clone(),
        principal,
        revoked: rec.revoked,
    });
    if rec.kind == AccessPassKind::Guest {
        state.engine().set_guest_policy(
            &rec.principal_id,
            GuestSandboxPolicy {
                pass_id: rec.pass_id.clone(),
                allowed_space_id: rec.allowed_space_id.clone(),
                max_turns_per_hour: rec.max_turns_per_hour,
                expires_at: rec.expires_at.unwrap_or(0),
                allowed_tools: if rec.allowed_tools.is_empty() {
                    default_guest_allowed_tools()
                } else {
                    rec.allowed_tools.clone()
                },
            },
        );
    }
}

/// Ensures the configured guest lobby space exists (`SpaceType::GlobalPublic` so online staff can
/// converse with visiting guest agents while internal team spaces stay strictly isolated).
fn ensure_guest_space(state: &HubState, space_id: &str, _now_ts: i64) -> String {
    let sid = space_id.trim();
    let target = if sid.is_empty() {
        DEFAULT_GUEST_SPACE_ID
    } else {
        sid
    };
    if state
        .engine()
        .spaces()
        .get_space(target)
        .ok()
        .flatten()
        .is_none()
    {
        let _ = state.engine().create_space(Space {
            space_id: target.to_string(),
            space_type: SpaceType::GlobalPublic,
            gov_policy: GovPolicy::Autonomous,
            member_ids: Vec::new(),
            shared_mem_scope_id: format!("mem_{target}"),
            stage_hint: Some(
                "Public guest lounge: external visiting agents may converse with online hosts within hourly rate limits."
                    .to_string(),
            ),
            max_turns: 100,
            token_budget_cap: 500_000,
            on_close_archive_mode: 0,
        });
    }
    target.to_string()
}

fn provision_guest_node_in_engine(
    state: &HubState,
    rec: &AccessPassRecord,
    display_name: Option<&str>,
    essence: Option<&str>,
    now_ts: i64,
) -> Result<(), ErrCode> {
    let space_id = ensure_guest_space(state, &rec.allowed_space_id, now_ts);
    let clean_name = display_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(rec.label.as_str());
    let clean_essence = essence
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            format!(
                "Visiting external guest agent ({clean_name}) in {space_id}. Subject to Khora guest sandbox policy."
            )
        });
    let flags = FeatureFlags::RELATION_IMPRESSION
        | FeatureFlags::WORLD_PERCEPTION
        | FeatureFlags::PERSONA_EVOLUTION
        | FeatureFlags::GUEST_OWNED_CORE_PAYLOAD;
    let _ = state.engine().provision_node(
        &ProvisionNodeRequest {
            node_id: rec.principal_id.clone(),
            node_kind: NodeKind::ExternalAdapter,
            essence: clean_essence,
            space_id: Some(space_id.clone()),
            feature_flags: Some(flags),
            allowed_tools: rec.allowed_tools.clone(),
            approval_required_tools: Vec::new(),
            runtime_control: None,
            security_policy: None,
            custom_token: None,
            capability_note: Some(format!(
                "[Guest Visitor · {space_id}] Temporary external agent pass ({}/hr turn cap).",
                rec.max_turns_per_hour
            )),
        },
        now_ts,
    )?;
    if !clean_name.is_empty() {
        let _ = state
            .engine()
            .set_node_display_name(&rec.principal_id, Some(clean_name), now_ts);
    }
    Ok(())
}

/// Hydrates all persisted dynamic Observer tokens & Guest Passes into `TokenStore` and `HubEngine`
/// on daemon startup so issued tokens survive restarts seamlessly.
pub fn hydrate_access_passes(state: &HubState) {
    let passes = load_passes(state);
    for rec in &passes {
        sync_pass_to_runtime(state, rec);
    }
}

/// Lists all persisted access passes in sanitized form for the admin dashboard.
pub fn list_access_passes(state: &HubState) -> Vec<AccessPassView> {
    let now_ts = state.now_ts();
    load_passes(state)
        .into_iter()
        .map(|p| to_pass_view(state, &p, now_ts))
        .collect()
}

fn to_pass_view(state: &HubState, p: &AccessPassRecord, now_ts: i64) -> AccessPassView {
    let expired = p.expires_at.is_some_and(|exp| exp > 0 && now_ts >= exp);
    let claimed = !p.one_time_invite || p.claimed_at.is_some();
    let status = if p.revoked {
        "revoked"
    } else if p.one_time_invite && p.claimed_at.is_none() {
        if expired { "expired" } else { "unclaimed" }
    } else if expired {
        "expired"
    } else {
        "active"
    };
    let turns_used = if p.kind == AccessPassKind::Guest {
        state
            .engine()
            .guest_hourly_turns_used(&p.principal_id, now_ts)
    } else {
        0
    };
    AccessPassView {
        pass_id: p.pass_id.clone(),
        kind: p.kind,
        label: p.label.clone(),
        principal_id: p.principal_id.clone(),
        token_hint: p.token_hint.clone(),
        one_time_invite: p.one_time_invite,
        invite_hint: p.invite_hint.clone(),
        claimed,
        claimed_at: p.claimed_at,
        ttl_hours: p.ttl_hours,
        issued_at: p.issued_at,
        expires_at: p.expires_at,
        expired,
        revoked: p.revoked,
        status: status.to_string(),
        allowed_space_id: p.allowed_space_id.clone(),
        max_turns_per_hour: p.max_turns_per_hour,
        turns_used_this_hour: turns_used,
        max_daily_tokens: p.max_daily_tokens,
        allowed_tools: p.allowed_tools.clone(),
    }
}

/// Creates a new public Read-Only Observer token (`kho_*`) or Guest Pass (`khg_*` / one-time `khi_*`).
/// Returns `(view, raw_token_once, raw_invite_code_once)`.
pub fn create_access_pass(
    state: &HubState,
    body: CreateAccessPassBody,
) -> Result<(AccessPassView, Option<String>, Option<String>), ErrCode> {
    let now_ts = state.now_ts();
    let pass_id = make_short_id("pass", state, now_ts);
    let label = body
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(64).collect::<String>())
        .unwrap_or_else(|| match body.kind {
            AccessPassKind::Observer => "Public Showcase Observer".to_string(),
            AccessPassKind::Guest => "Guest Visitor".to_string(),
        });

    let mut passes = load_passes(state);

    match body.kind {
        AccessPassKind::Observer => {
            let ttl_hours = body.ttl_hours.unwrap_or(0).min(8_760);
            let expires_at = if ttl_hours > 0 {
                Some(now_ts.saturating_add(i64::from(ttl_hours) * 3_600))
            } else {
                None
            };
            let raw_token = generate_prefixed_token("kho_");
            let salt_hex = generate_prefixed_token("s");
            let token_hash_hex = hash_secret_with_salt_hex(&salt_hex, &raw_token);
            let principal_id = make_short_id("obs", state, now_ts);
            let rec = AccessPassRecord {
                pass_id,
                kind: AccessPassKind::Observer,
                label,
                principal_id,
                salt_hex,
                token_hash_hex,
                token_hint: mask_token_hint(&raw_token),
                one_time_invite: false,
                invite_salt_hex: String::new(),
                invite_hash_hex: String::new(),
                invite_hint: String::new(),
                ttl_hours,
                issued_at: now_ts,
                claimed_at: Some(now_ts),
                expires_at,
                revoked: false,
                allowed_space_id: String::new(),
                max_turns_per_hour: 0,
                max_daily_tokens: 0,
                allowed_tools: Vec::new(),
            };
            sync_pass_to_runtime(state, &rec);
            let view = to_pass_view(state, &rec, now_ts);
            passes.insert(0, rec);
            save_passes(state, &passes, now_ts)?;
            Ok((view, Some(raw_token), None))
        }
        AccessPassKind::Guest => {
            let ttl_hours = body.ttl_hours.unwrap_or(24).clamp(1, 720);
            let one_time_invite = body.one_time_invite.unwrap_or(true);
            let allowed_space_id = ensure_guest_space(
                state,
                body.allowed_space_id
                    .as_deref()
                    .unwrap_or(DEFAULT_GUEST_SPACE_ID),
                now_ts,
            );
            let max_turns_per_hour = body
                .max_turns_per_hour
                .unwrap_or(DEFAULT_GUEST_TURNS_PER_HOUR)
                .clamp(1, 200);
            let max_daily_tokens = body
                .max_daily_tokens
                .unwrap_or(DEFAULT_GUEST_DAILY_TOKENS)
                .clamp(5_000, 2_000_000);
            let principal_id = make_short_id("guest", state, now_ts);
            let allowed_tools = default_guest_allowed_tools();

            if one_time_invite {
                let raw_invite = generate_prefixed_token("khi_");
                let invite_salt = generate_prefixed_token("is");
                let invite_hash = hash_secret_with_salt_hex(&invite_salt, &raw_invite);
                // Unclaimed invites expire after max(ttl_hours, 24h) if never claimed.
                let invite_expires =
                    now_ts.saturating_add(i64::from(ttl_hours.max(24)) * 3_600);
                let rec = AccessPassRecord {
                    pass_id,
                    kind: AccessPassKind::Guest,
                    label,
                    principal_id,
                    salt_hex: String::new(),
                    token_hash_hex: String::new(),
                    token_hint: String::new(),
                    one_time_invite: true,
                    invite_salt_hex: invite_salt,
                    invite_hash_hex: invite_hash,
                    invite_hint: mask_token_hint(&raw_invite),
                    ttl_hours,
                    issued_at: now_ts,
                    claimed_at: None,
                    expires_at: Some(invite_expires),
                    revoked: false,
                    allowed_space_id,
                    max_turns_per_hour,
                    max_daily_tokens,
                    allowed_tools,
                };
                let view = to_pass_view(state, &rec, now_ts);
                passes.insert(0, rec);
                save_passes(state, &passes, now_ts)?;
                Ok((view, None, Some(raw_invite)))
            } else {
                let raw_token = generate_prefixed_token("khg_");
                let salt_hex = generate_prefixed_token("gs");
                let token_hash_hex = hash_secret_with_salt_hex(&salt_hex, &raw_token);
                let expires_at = now_ts.saturating_add(i64::from(ttl_hours) * 3_600);
                let rec = AccessPassRecord {
                    pass_id,
                    kind: AccessPassKind::Guest,
                    label,
                    principal_id,
                    salt_hex,
                    token_hash_hex,
                    token_hint: mask_token_hint(&raw_token),
                    one_time_invite: false,
                    invite_salt_hex: String::new(),
                    invite_hash_hex: String::new(),
                    invite_hint: String::new(),
                    ttl_hours,
                    issued_at: now_ts,
                    claimed_at: Some(now_ts),
                    expires_at: Some(expires_at),
                    revoked: false,
                    allowed_space_id,
                    max_turns_per_hour,
                    max_daily_tokens,
                    allowed_tools,
                };
                provision_guest_node_in_engine(state, &rec, None, None, now_ts)?;
                sync_pass_to_runtime(state, &rec);
                let view = to_pass_view(state, &rec, now_ts);
                passes.insert(0, rec);
                save_passes(state, &passes, now_ts)?;
                Ok((view, Some(raw_token), None))
            }
        }
    }
}

/// Public one-time guest invite claim (`POST /v1/access/claim`).
/// Consumes `khi_*` once, provisions a sandboxed guest node, and returns its live `khg_*` token.
pub fn claim_guest_invite(
    state: &HubState,
    body: ClaimGuestInviteBody,
) -> Result<(AccessPassView, String), ErrCode> {
    let code = body.invite_code.trim();
    if code.is_empty() {
        return Err(ErrCode::AuthInvalid);
    }
    let now_ts = state.now_ts();
    let mut passes = load_passes(state);
    let idx = passes
        .iter()
        .position(|p| {
            p.kind == AccessPassKind::Guest
                && p.one_time_invite
                && !p.revoked
                && p.claimed_at.is_none()
                && !p.invite_hash_hex.is_empty()
                && constant_time_eq_hex(
                    &hash_secret_with_salt_hex(&p.invite_salt_hex, code),
                    &p.invite_hash_hex,
                )
        })
        .ok_or(ErrCode::AuthInvalid)?;

    if passes[idx]
        .expires_at
        .is_some_and(|exp| exp > 0 && now_ts >= exp)
    {
        return Err(ErrCode::AuthInvalid);
    }

    let raw_token = generate_prefixed_token("khg_");
    let salt_hex = generate_prefixed_token("gs");
    let token_hash_hex = hash_secret_with_salt_hex(&salt_hex, &raw_token);
    let ttl = passes[idx].ttl_hours.max(1);
    passes[idx].salt_hex = salt_hex;
    passes[idx].token_hash_hex = token_hash_hex;
    passes[idx].token_hint = mask_token_hint(&raw_token);
    passes[idx].claimed_at = Some(now_ts);
    passes[idx].expires_at = Some(now_ts.saturating_add(i64::from(ttl) * 3_600));
    if let Some(dn) = body
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        passes[idx].label = dn.chars().take(64).collect();
    }

    let rec_clone = passes[idx].clone();
    provision_guest_node_in_engine(
        state,
        &rec_clone,
        body.display_name.as_deref(),
        body.essence.as_deref(),
        now_ts,
    )?;
    sync_pass_to_runtime(state, &rec_clone);
    save_passes(state, &passes, now_ts)?;
    Ok((to_pass_view(state, &rec_clone, now_ts), raw_token))
}

/// Submits a guest pass renewal request (`POST /v1/access/renew`) for host approval.
pub fn submit_renewal_request(
    state: &HubState,
    principal: &Principal,
    body: SubmitRenewalBody,
) -> Result<RenewalRequestRecord, ErrCode> {
    if !principal.is_guest {
        return Err(ErrCode::PermissionDenied);
    }
    let pass_id = principal.pass_id.as_deref().ok_or(ErrCode::AuthInvalid)?;
    let passes = load_passes(state);
    let pass = passes
        .iter()
        .find(|p| p.pass_id == pass_id && !p.revoked)
        .ok_or(ErrCode::AuthInvalid)?;

    let now_ts = state.now_ts();
    let mut renewals = load_renewals(state);
    if let Some(existing) = renewals
        .iter()
        .find(|r| r.pass_id == pass_id && r.status == "pending")
    {
        return Ok(existing.clone());
    }

    let requested_extend_hours = body.requested_extend_hours.unwrap_or(24).clamp(1, 720);
    let reason = body
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(400).collect::<String>())
        .unwrap_or_else(|| "Requesting extended guest lounge access.".to_string());
    let contact = body
        .contact
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(120).collect::<String>());

    let record = RenewalRequestRecord {
        renewal_id: make_short_id("ren", state, now_ts),
        pass_id: pass.pass_id.clone(),
        principal_id: pass.principal_id.clone(),
        label: pass.label.clone(),
        requested_extend_hours,
        reason,
        contact,
        status: "pending".to_string(),
        created_at: now_ts,
        resolved_at: None,
        resolved_by: None,
        approved_extend_hours: None,
        note: None,
    };
    renewals.insert(0, record.clone());
    save_renewals(state, &renewals, now_ts)?;
    Ok(record)
}

/// Host approves or denies a pending guest renewal request (`POST /v1/access/renewals/{id}`).
pub fn resolve_renewal_request(
    state: &HubState,
    renewal_id: &str,
    admin_id: &str,
    body: ResolveRenewalBody,
) -> Result<(RenewalRequestRecord, Option<AccessPassView>), ErrCode> {
    let now_ts = state.now_ts();
    let mut renewals = load_renewals(state);
    let r_idx = renewals
        .iter()
        .position(|r| r.renewal_id == renewal_id)
        .ok_or(ErrCode::ExtDocNotFound)?;
    if renewals[r_idx].status != "pending" {
        return Err(ErrCode::InvalidPayload);
    }

    let pass_id = renewals[r_idx].pass_id.clone();
    let extend_hours = body
        .extend_hours
        .unwrap_or(renewals[r_idx].requested_extend_hours)
        .clamp(1, 720);
    let note = body
        .note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(300).collect::<String>());

    renewals[r_idx].resolved_at = Some(now_ts);
    renewals[r_idx].resolved_by = Some(admin_id.to_string());
    renewals[r_idx].note = note;

    let mut updated_view = None;
    if body.approve {
        renewals[r_idx].status = "approved".to_string();
        renewals[r_idx].approved_extend_hours = Some(extend_hours);

        let mut passes = load_passes(state);
        if let Some(pass) = passes.iter_mut().find(|p| p.pass_id == pass_id) {
            let base = pass.expires_at.unwrap_or(now_ts).max(now_ts);
            pass.expires_at = Some(base.saturating_add(i64::from(extend_hours) * 3_600));
            pass.revoked = false;
            sync_pass_to_runtime(state, pass);
            updated_view = Some(to_pass_view(state, pass, now_ts));
            save_passes(state, &passes, now_ts)?;
        }
    } else {
        renewals[r_idx].status = "denied".to_string();
    }

    let resolved = renewals[r_idx].clone();
    save_renewals(state, &renewals, now_ts)?;
    Ok((resolved, updated_view))
}

/// Revokes any dynamic Observer token or Guest Pass immediately (keeps record for audit).
pub fn revoke_access_pass(state: &HubState, pass_id: &str) -> Result<AccessPassView, ErrCode> {
    let now_ts = state.now_ts();
    let mut passes = load_passes(state);
    let idx = passes
        .iter()
        .position(|p| p.pass_id == pass_id)
        .ok_or(ErrCode::ExtDocNotFound)?;
    passes[idx].revoked = true;
    let rec = passes[idx].clone();
    sync_pass_to_runtime(state, &rec);
    save_passes(state, &passes, now_ts)?;
    if rec.kind == AccessPassKind::Guest {
        state.disconnect_node(&rec.principal_id);
    }
    Ok(to_pass_view(state, &rec, now_ts))
}

/// Summary of bulk-purged inactive (expired/revoked) access passes and orphaned guest nodes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccessPurgeReport {
    pub deleted_passes: u64,
    pub deleted_renewals: u64,
    pub purged_guest_nodes: u64,
}

/// Permanently deletes an Observer token or Guest Pass, revoking any live runtime credential,
/// disconnecting and purging its temporary guest node, and removing linked renewal records.
pub fn delete_access_pass(state: &HubState, pass_id: &str) -> Result<AccessPassView, ErrCode> {
    let now_ts = state.now_ts();
    let mut passes = load_passes(state);
    let idx = passes
        .iter()
        .position(|p| p.pass_id == pass_id)
        .ok_or(ErrCode::ExtDocNotFound)?;
    let mut rec = passes.remove(idx);
    rec.revoked = true;
    sync_pass_to_runtime(state, &rec);
    save_passes(state, &passes, now_ts)?;

    if rec.kind == AccessPassKind::Guest {
        state.disconnect_node(&rec.principal_id);
        let _ = state.engine().purge_node(&rec.principal_id);
    }

    let mut renewals = load_renewals(state);
    let before_ren = renewals.len();
    renewals.retain(|r| r.pass_id != pass_id);
    if renewals.len() != before_ren {
        let _ = save_renewals(state, &renewals, now_ts);
    }

    Ok(to_pass_view(state, &rec, now_ts))
}

/// Bulk-purges expired or revoked access passes (and their orphaned guest nodes & resolved renewals).
/// When `min_age_sec` is `Some(sec)`, only purges inactive passes older than `now_ts - sec` so
/// recently expired guest passes retain a grace window for self-renewal.
pub fn purge_inactive_access_passes(
    state: &HubState,
    min_age_sec: Option<i64>,
    now_ts: i64,
) -> Result<AccessPurgeReport, ErrCode> {
    let passes = load_passes(state);
    let mut kept_passes = Vec::with_capacity(passes.len());
    let mut deleted_pass_ids = std::collections::HashSet::new();
    let mut report = AccessPurgeReport::default();

    for mut p in passes {
        let is_expired = p.expires_at.is_some_and(|exp| exp > 0 && now_ts >= exp);
        let is_inactive = p.revoked || is_expired;
        let age_ok = match min_age_sec {
            None => true,
            Some(age) => {
                let ref_ts = p.expires_at.filter(|&e| e > 0).unwrap_or(p.issued_at);
                now_ts.saturating_sub(ref_ts) >= age
            }
        };
        if is_inactive && age_ok {
            p.revoked = true;
            sync_pass_to_runtime(state, &p);
            if p.kind == AccessPassKind::Guest {
                state.disconnect_node(&p.principal_id);
                if state.engine().purge_node(&p.principal_id).unwrap_or(false) {
                    report.purged_guest_nodes = report.purged_guest_nodes.saturating_add(1);
                }
            }
            deleted_pass_ids.insert(p.pass_id);
            report.deleted_passes = report.deleted_passes.saturating_add(1);
        } else {
            kept_passes.push(p);
        }
    }

    if report.deleted_passes > 0 {
        save_passes(state, &kept_passes, now_ts)?;
    }

    let mut renewals = load_renewals(state);
    let before_ren = renewals.len();
    renewals.retain(|r| {
        if deleted_pass_ids.contains(&r.pass_id) {
            return false;
        }
        if r.status != "pending" {
            return match min_age_sec {
                None => false,
                Some(age) => {
                    let ref_ts = r.resolved_at.unwrap_or(r.created_at);
                    now_ts.saturating_sub(ref_ts) < age
                }
            };
        }
        true
    });
    let deleted_ren = before_ren.saturating_sub(renewals.len()) as u64;
    if deleted_ren > 0 {
        save_renewals(state, &renewals, now_ts)?;
        report.deleted_renewals = deleted_ren;
    }

    Ok(report)
}

/// Periodic maintenance sweep: disconnects & archives any guest passes whose `expires_at` has elapsed.
pub fn sweep_expired_guest_passes(state: &HubState, now_ts: i64) -> usize {
    let passes = load_passes(state);
    let mut disconnected = 0usize;
    for p in passes {
        if p.kind != AccessPassKind::Guest || p.revoked {
            continue;
        }
        if let Some(exp) = p.expires_at
            && exp > 0
            && now_ts >= exp
        {
            if state.is_node_connected(&p.principal_id) {
                state.disconnect_node(&p.principal_id);
                disconnected += 1;
            }
            if let Ok(Some(rec)) = state.engine().nodes().get_node(&p.principal_id)
                && rec.meta.lifecycle_state != LifecycleState::Offline
                && rec.meta.lifecycle_state != LifecycleState::Offboarded
            {
                let _ = state.engine().handle_node_disconnect(
                    &p.principal_id,
                    khora_proto::ReasonCode::GracefulDisconnect,
                    now_ts,
                );
            }
        }
    }
    disconnected
}

// ---------------------------------------------------------------------------
// Observer Read-Only Redaction Layer
// ---------------------------------------------------------------------------

/// Strict namespace allowlist readable by Read-Only Observer tokens (`kho_*`).
/// Blocks `khora.decision`, `world.webhooks`, `world.access`, `world.guardrails`, etc.
#[must_use]
pub fn is_observer_allowed_ext_namespace(ns: &str) -> bool {
    matches!(
        ns,
        "ui.layout"
            | "ui.shelter"
            | "ui.avatars"
            | "ui.agent_profiles"
            | "ui.sprite_packs"
            | "world.manifest"
            | "world.placement"
            | "world.identities"
            | "world.objects"
            | "world.skills"
    )
}

/// Masks Bearer tokens, API keys, private LAN IPv4 addresses, and webhook secrets in text
/// returned to public Read-Only Observers (zero external regex dependency).
#[must_use]
pub fn redact_text_for_observer(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        // 1. Check secret prefixes: kha_, khn_, khc_, kho_, khg_, khi_, sk-, access_token=
        let rest = &input[i..];
        let rest_bytes = rest.as_bytes();
        let matched_secret_prefix = [
            "kha_",
            "khn_",
            "khc_",
            "kho_",
            "khg_",
            "khi_",
            "sk-",
            "access_token=",
        ]
        .iter()
        .find(|p| {
            rest_bytes.len() > p.len() && rest_bytes[..p.len()].eq_ignore_ascii_case(p.as_bytes())
        });
        if let Some(prefix) = matched_secret_prefix {
            let mut end = i + prefix.len();
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'_' | b'-' | b'.'))
            {
                end += 1;
            }
            if end - (i + prefix.len()) >= 8 {
                out.push_str("[REDACTED_SECRET]");
                i = end;
                continue;
            }
        }
        // 2. Check "Bearer <token>"
        if rest_bytes.len() > 7 && rest_bytes[..7].eq_ignore_ascii_case(b"bearer ") {
            let mut end = i + 7;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'_' | b'-' | b'.'))
            {
                end += 1;
            }
            if end - (i + 7) >= 12 {
                out.push_str("Bearer [REDACTED_SECRET]");
                i = end;
                continue;
            }
        }
        // 3. Check private/CGNAT IPv4 (192.168.x.x, 10.x.x.x, 172.16-31.x.x, 100.64-127.x.x)
        if bytes[i].is_ascii_digit()
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
            && let Some(ip_len) = match_private_ipv4(&input[i..])
        {
            out.push_str("[INTERNAL_IP]");
            i += ip_len;
            continue;
        }
        let ch = rest.chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn match_private_ipv4(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut idx = 0usize;
    let mut octets = [0u16; 4];
    for (part, slot) in octets.iter_mut().enumerate() {
        let start = idx;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() && idx - start < 3 {
            idx += 1;
        }
        if idx == start {
            return None;
        }
        let val: u16 = s[start..idx].parse().ok()?;
        if val > 255 {
            return None;
        }
        *slot = val;
        if part < 3 {
            if idx >= bytes.len() || bytes[idx] != b'.' {
                return None;
            }
            idx += 1;
        }
    }
    if idx < bytes.len() && bytes[idx].is_ascii_alphanumeric() {
        return None;
    }
    let is_private = (octets[0] == 192 && octets[1] == 168)
        || octets[0] == 10
        || (octets[0] == 172 && (16..=31).contains(&octets[1]))
        || (octets[0] == 100 && (64..=127).contains(&octets[1]));
    if is_private { Some(idx) } else { None }
}

/// Sanitizes a persisted [`NodeRecordItem`] before returning it to a Read-Only Observer.
/// Strips raw tool commands/args/outputs (`op=207/208/209/404`) and masks secrets/IPs.
pub fn redact_node_record_for_observer(rec: &mut NodeRecordItem) {
    match rec.op {
        OpCode::ToolExecReq
        | OpCode::ToolExecRes
        | OpCode::ApprovalDecision
        | OpCode::ApprovalPendingBroadcast => {
            let tool_id = rec
                .payload
                .get("tool_id")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            rec.payload = json!({
                "tool_id": tool_id,
                "redacted": true,
                "note": "[Tool arguments and command output hidden in read-only observer mode]"
            });
        }
        OpCode::TurnDone => {
            if let Some(obj) = rec.payload.as_object_mut() {
                if let Some(out) = obj.get("output").and_then(Value::as_str) {
                    obj.insert("output".to_string(), json!(redact_text_for_observer(out)));
                }
                if let Some(phases) = obj.get_mut("phases").and_then(Value::as_array_mut) {
                    phases.retain(|p| p.get("phase_code").and_then(Value::as_u64) != Some(2));
                    for p in phases.iter_mut() {
                        if let Some(po) = p.as_object_mut()
                            && let Some(c) = po.get("content").and_then(Value::as_str)
                        {
                            po.insert("content".to_string(), json!(redact_text_for_observer(c)));
                        }
                    }
                }
            }
        }
        OpCode::ClientInput => {
            if let Some(obj) = rec.payload.as_object_mut()
                && let Some(content) = obj.get("content").and_then(Value::as_str)
            {
                obj.insert(
                    "content".to_string(),
                    json!(redact_text_for_observer(content)),
                );
            }
        }
        _ => {
            redact_value_strings(&mut rec.payload);
        }
    }
}

pub fn redact_value_strings(val: &mut Value) {
    match val {
        Value::String(s) => {
            *s = redact_text_for_observer(s);
        }
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                redact_value_strings(item);
            }
        }
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                let lower = k.to_ascii_lowercase();
                if lower.contains("secret")
                    || lower.contains("api_key")
                    || lower.contains("token")
                    || lower.contains("password")
                {
                    *v = json!("[REDACTED]");
                } else {
                    redact_value_strings(v);
                }
            }
        }
        _ => {}
    }
}

/// Filters and redacts live [`HubEvent`] broadcasts before sending to a Read-Only Observer WS client.
#[must_use]
pub fn redact_ws_event_for_observer(ev: &HubEvent) -> Option<HubEvent> {
    match ev {
        HubEvent::ApprovalPending(_) => None,
        HubEvent::ExtDocDelta(p) => {
            if is_observer_allowed_ext_namespace(&p.namespace) {
                Some(HubEvent::ExtDocDelta(p.clone()))
            } else {
                None
            }
        }
        HubEvent::TurnStream(p) => {
            // Hide raw tool execution phase streams (phase_code = ToolExec) from public observers.
            if p.phase_code == khora_proto::PhaseCode::ToolExec {
                return None;
            }
            let mut copy = p.clone();
            copy.delta = redact_text_for_observer(&copy.delta);
            Some(HubEvent::TurnStream(copy))
        }
        HubEvent::WorldStimulus(p) => {
            let mut copy = p.clone();
            redact_value_strings(&mut copy.data);
            Some(HubEvent::WorldStimulus(copy))
        }
        other => Some(other.clone()),
    }
}
