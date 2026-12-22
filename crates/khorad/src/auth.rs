//! Bearer Token 3-tier authorization (`token_role: 0=Admin, 1=Node, 2=Client`).
//!
//! Security hardening:
//! - Tokens are never retained in plaintext; only per-store salted SHA-256 digests are stored.
//! - Digest verification uses constant-time 32-byte comparison.
//! - `Debug` output is strictly redacted so secrets cannot leak into logs.

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::HeaderMap;
use axum::http::header::AUTHORIZATION;
use khora_proto::{ErrCode, TokenRole};
use sha2::{Digest, Sha256};

static SALT_COUNTER: AtomicU64 = AtomicU64::new(1);
static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Generates a strong `<prefix><32 hex chars>` Bearer token using salted SHA-256
/// over a monotonic counter, nanosecond timestamp, process ID, and multiple `RandomState` hashes.
#[must_use]
pub fn generate_prefixed_token(prefix: &str) -> String {
    let mut hasher = Sha256::new();
    let seq = TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();

    hasher.update(b"khora_token_v1:");
    hasher.update(prefix.as_bytes());
    hasher.update(seq.to_le_bytes());
    hasher.update(nanos.to_le_bytes());
    hasher.update(pid.to_le_bytes());

    for idx in 0_u64..4 {
        let rs = RandomState::new();
        let mut h = rs.build_hasher();
        h.write_u64(seq ^ idx.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        hasher.update(h.finish().to_le_bytes());
    }

    let digest: [u8; 32] = hasher.finalize().into();
    let mut out = String::with_capacity(prefix.len() + 32);
    out.push_str(prefix);
    for byte in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Generates a strong `khn_<32 hex chars>` node Bearer token.
#[must_use]
pub fn generate_node_token() -> String {
    generate_prefixed_token("khn_")
}

/// Computes a hex-encoded salted SHA-256 digest for persistent dynamic access passes.
#[must_use]
pub fn hash_secret_with_salt_hex(salt_hex: &str, raw_secret: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(salt_hex.as_bytes());
    hasher.update([0x00]);
    hasher.update(raw_secret.as_bytes());
    let digest: [u8; 32] = hasher.finalize().into();
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Constant-time comparison of two 64-char hex SHA-256 strings.
#[must_use]
pub fn constant_time_eq_hex(lhs: &str, rhs: &str) -> bool {
    let a = lhs.as_bytes();
    let b = rhs.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Fixed-width salted SHA-256 token digest with redacted `Debug` output.
#[derive(Clone, Copy, Eq)]
struct TokenDigest([u8; 32]);

impl PartialEq for TokenDigest {
    fn eq(&self, other: &Self) -> bool {
        constant_time_eq_32(&self.0, &other.0)
    }
}

impl std::hash::Hash for TokenDigest {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl fmt::Debug for TokenDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// Authenticated principal bound to a Bearer token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Principal {
    pub id: String,
    pub role: TokenRole,
    pub read_only_observer: bool,
    pub is_guest: bool,
    pub pass_id: Option<String>,
    pub expires_at: Option<i64>,
}

/// Persisted-compatible dynamic token entry (for Observer `kho_*` & Guest Pass `khg_*`).
#[derive(Clone)]
pub struct DynamicTokenEntry {
    pub pass_id: String,
    pub salt_hex: String,
    pub token_hash_hex: String,
    pub principal: Principal,
    pub revoked: bool,
}

impl fmt::Debug for DynamicTokenEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynamicTokenEntry")
            .field("pass_id", &self.pass_id)
            .field("principal", &self.principal)
            .field("revoked", &self.revoked)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TokenEntry {
    principal: Principal,
    expires_at: Option<i64>,
}

/// Thread-safe in-memory Bearer token registry storing salted SHA-256 digests only.
#[derive(Clone)]
pub struct TokenStore {
    salt: [u8; 32],
    tokens: Arc<RwLock<HashMap<TokenDigest, TokenEntry>>>,
    dynamic_tokens: Arc<RwLock<Vec<DynamicTokenEntry>>>,
}

impl Default for TokenStore {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for TokenStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.tokens.read().map(|guard| guard.len()).unwrap_or(0);
        let dyn_count = self
            .dynamic_tokens
            .read()
            .map(|guard| guard.len())
            .unwrap_or(0);
        f.debug_struct("TokenStore")
            .field("token_count", &count)
            .field("dynamic_token_count", &dyn_count)
            .finish_non_exhaustive()
    }
}

impl TokenStore {
    #[must_use]
    pub fn new() -> Self {
        Self {
            salt: generate_store_salt(),
            tokens: Arc::new(RwLock::new(HashMap::new())),
            dynamic_tokens: Arc::new(RwLock::new(Vec::new())),
        }
    }

    /// Registers a Bearer token for a principal with the specified `TokenRole`.
    /// Only the salted SHA-256 digest is persisted in memory.
    pub fn insert_token(
        &self,
        token: impl AsRef<str>,
        id: impl Into<String>,
        role: TokenRole,
    ) -> Result<(), ErrCode> {
        self.insert_token_with_expiry(token, id, role, None)
    }

    /// Registers a Bearer token with an optional Unix expiration timestamp (`expires_at`).
    pub fn insert_token_with_expiry(
        &self,
        token: impl AsRef<str>,
        id: impl Into<String>,
        role: TokenRole,
        expires_at: Option<i64>,
    ) -> Result<(), ErrCode> {
        let raw = token.as_ref().trim();
        if raw.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let digest = compute_digest(&self.salt, raw);
        let mut guard = self.tokens.write().map_err(|_| ErrCode::InternalError)?;
        guard.insert(
            digest,
            TokenEntry {
                principal: Principal {
                    id: id.into(),
                    role,
                    read_only_observer: false,
                    is_guest: false,
                    pass_id: None,
                    expires_at,
                },
                expires_at,
            },
        );
        Ok(())
    }

    /// Inserts or updates a dynamic pass entry (`kho_*` Observer or `khg_*` Guest Pass).
    pub fn upsert_dynamic_token(&self, entry: DynamicTokenEntry) -> Result<(), ErrCode> {
        let mut guard = self
            .dynamic_tokens
            .write()
            .map_err(|_| ErrCode::InternalError)?;
        if let Some(existing) = guard.iter_mut().find(|e| e.pass_id == entry.pass_id) {
            *existing = entry;
        } else {
            guard.push(entry);
        }
        Ok(())
    }

    /// Removes a dynamic pass entry by `pass_id`.
    pub fn remove_dynamic_token(&self, pass_id: &str) {
        if let Ok(mut guard) = self.dynamic_tokens.write() {
            guard.retain(|e| e.pass_id != pass_id);
        }
    }

    /// Resolves a raw Bearer token string to its `Principal` using constant-time digest matching,
    /// enforcing static expiry and dynamic pass revocation/expiry against current wall-clock time.
    pub fn resolve(&self, raw_token: &str) -> Result<Principal, ErrCode> {
        let now_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        self.resolve_at(raw_token, now_ts)
    }

    /// Resolves a raw Bearer token string at `now_ts`, rejecting expired tokens with `AuthInvalid`.
    pub fn resolve_at(&self, raw_token: &str, now_ts: i64) -> Result<Principal, ErrCode> {
        self.resolve_internal(raw_token, now_ts, false)
    }

    /// Resolves a raw Bearer token string even if its `expires_at` has passed (used strictly for
    /// guest self-renewal requests via `POST /v1/access/renew`). Revoked tokens still fail.
    pub fn resolve_allow_expired(&self, raw_token: &str) -> Result<Principal, ErrCode> {
        let now_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_secs()).unwrap_or(0))
            .unwrap_or(0);
        self.resolve_internal(raw_token, now_ts, true)
    }

    fn resolve_internal(
        &self,
        raw_token: &str,
        now_ts: i64,
        allow_expired: bool,
    ) -> Result<Principal, ErrCode> {
        let candidate = compute_digest(&self.salt, raw_token);
        {
            let guard = self.tokens.read().map_err(|_| ErrCode::InternalError)?;
            if let Some((stored, entry)) = guard.get_key_value(&candidate)
                && constant_time_eq_32(&stored.0, &candidate.0)
            {
                if !allow_expired && entry.expires_at.is_some_and(|exp| now_ts >= exp) {
                    return Err(ErrCode::AuthInvalid);
                }
                return Ok(entry.principal.clone());
            }
        }
        let dyn_guard = self
            .dynamic_tokens
            .read()
            .map_err(|_| ErrCode::InternalError)?;
        for entry in dyn_guard.iter() {
            if entry.revoked || entry.token_hash_hex.is_empty() {
                continue;
            }
            let digest_hex = hash_secret_with_salt_hex(&entry.salt_hex, raw_token);
            if constant_time_eq_hex(&digest_hex, &entry.token_hash_hex) {
                if !allow_expired
                    && let Some(exp) = entry.principal.expires_at
                    && exp > 0
                    && now_ts >= exp
                {
                    return Err(ErrCode::AuthInvalid);
                }
                return Ok(entry.principal.clone());
            }
        }
        Err(ErrCode::AuthInvalid)
    }

    /// Validates a raw token string against the token registry and role gates.
    pub fn authorize_raw_token(
        &self,
        raw_token: &str,
        allowed_roles: &[TokenRole],
    ) -> Result<Principal, ErrCode> {
        let now_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        self.authorize_raw_token_at(raw_token, allowed_roles, now_ts)
    }

    /// Validates a raw token string at `now_ts` against expiration and role gates.
    pub fn authorize_raw_token_at(
        &self,
        raw_token: &str,
        allowed_roles: &[TokenRole],
        now_ts: i64,
    ) -> Result<Principal, ErrCode> {
        let token = raw_token.trim();
        if token.is_empty() {
            return Err(ErrCode::AuthInvalid);
        }
        let principal = self.resolve_at(token, now_ts)?;
        if !allowed_roles.contains(&principal.role) {
            return Err(ErrCode::PermissionDenied);
        }
        Ok(principal)
    }

    /// Extracts `Authorization: Bearer <token>`, validates the token, and checks role gates.
    pub fn authorize(
        &self,
        headers: &HeaderMap,
        allowed_roles: &[TokenRole],
    ) -> Result<Principal, ErrCode> {
        let now_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        self.authorize_at(headers, allowed_roles, now_ts)
    }

    /// Extracts `Authorization: Bearer <token>`, validates expiration at `now_ts`, and checks role gates.
    pub fn authorize_at(
        &self,
        headers: &HeaderMap,
        allowed_roles: &[TokenRole],
        now_ts: i64,
    ) -> Result<Principal, ErrCode> {
        let token = extract_bearer_token(headers)?;
        self.authorize_raw_token_at(token, allowed_roles, now_ts)
    }

    /// Like [`Self::authorize`], additionally rejecting read-only Observer tokens (`kho_*`) with
    /// `ErrCode::PermissionDenied`. Use on ALL mutating and sensitive endpoints.
    pub fn authorize_write(
        &self,
        headers: &HeaderMap,
        allowed_roles: &[TokenRole],
    ) -> Result<Principal, ErrCode> {
        let principal = self.authorize(headers, allowed_roles)?;
        if principal.read_only_observer {
            return Err(ErrCode::PermissionDenied);
        }
        Ok(principal)
    }

    /// Extracts Bearer token and resolves it allowing expired guest passes (for self-renewal only).
    pub fn authorize_allow_expired(&self, headers: &HeaderMap) -> Result<Principal, ErrCode> {
        let token = extract_bearer_token(headers)?;
        self.resolve_allow_expired(token)
    }
}

fn extract_bearer_token(headers: &HeaderMap) -> Result<&str, ErrCode> {
    let raw_header = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or(ErrCode::AuthInvalid)?;
    raw_header
        .strip_prefix("Bearer ")
        .or_else(|| raw_header.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(ErrCode::AuthInvalid)
}

fn generate_store_salt() -> [u8; 32] {
    let mut hasher = Sha256::new();
    let seq = SALT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();

    hasher.update(seq.to_le_bytes());
    hasher.update(nanos.to_le_bytes());
    hasher.update(pid.to_le_bytes());

    for idx in 0_u64..4 {
        let rs = RandomState::new();
        let mut h = rs.build_hasher();
        h.write_u64(seq ^ idx);
        hasher.update(h.finish().to_le_bytes());
    }

    hasher.finalize().into()
}

fn compute_digest(salt: &[u8; 32], raw_token: &str) -> TokenDigest {
    let mut hasher = Sha256::new();
    hasher.update(salt);
    hasher.update([0x00]);
    hasher.update(raw_token.as_bytes());
    TokenDigest(hasher.finalize().into())
}

fn constant_time_eq_32(lhs: &[u8; 32], rhs: &[u8; 32]) -> bool {
    let mut diff = 0_u8;
    for (a, b) in lhs.iter().zip(rhs.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    #[test]
    fn bearer_three_tier_roles_enforce_1001_and_2001() -> Result<(), Box<dyn std::error::Error>> {
        let store = TokenStore::new();
        store.insert_token("adm_tok", "admin_0", TokenRole::Admin)?;
        store.insert_token("nod_tok", "node_1", TokenRole::Node)?;
        store.insert_token("cli_tok", "client_2", TokenRole::Client)?;

        let empty = HeaderMap::new();
        assert_eq!(
            store.authorize(&empty, &[TokenRole::Node, TokenRole::Admin]),
            Err(ErrCode::AuthInvalid)
        );

        let mut bad = HeaderMap::new();
        bad.insert(AUTHORIZATION, HeaderValue::from_static("Bearer nope"));
        assert_eq!(
            store.authorize(&bad, &[TokenRole::Client]),
            Err(ErrCode::AuthInvalid)
        );

        let mut client_hdr = HeaderMap::new();
        client_hdr.insert(AUTHORIZATION, HeaderValue::from_static("Bearer cli_tok"));
        assert_eq!(
            store.authorize(&client_hdr, &[TokenRole::Node, TokenRole::Admin]),
            Err(ErrCode::PermissionDenied)
        );
        assert_eq!(
            store
                .authorize(&client_hdr, &[TokenRole::Client, TokenRole::Admin])?
                .role,
            TokenRole::Client
        );

        let mut admin_hdr = HeaderMap::new();
        admin_hdr.insert(AUTHORIZATION, HeaderValue::from_static("Bearer adm_tok"));
        assert_eq!(
            store
                .authorize(&admin_hdr, &[TokenRole::Node, TokenRole::Admin])?
                .role,
            TokenRole::Admin
        );
        assert_eq!(
            store
                .authorize(&admin_hdr, &[TokenRole::Client, TokenRole::Admin])?
                .role,
            TokenRole::Admin
        );

        assert_eq!(
            store.authorize_raw_token("   ", &[TokenRole::Client]),
            Err(ErrCode::AuthInvalid)
        );
        assert_eq!(
            store.authorize_raw_token("nod_tok", &[TokenRole::Client]),
            Err(ErrCode::PermissionDenied)
        );
        assert_eq!(
            store
                .authorize_raw_token("cli_tok", &[TokenRole::Client, TokenRole::Admin])?
                .id,
            "client_2"
        );
        Ok(())
    }

    #[test]
    fn token_store_redacts_debug_and_uses_per_instance_salted_digests()
    -> Result<(), Box<dyn std::error::Error>> {
        let secret = "super_secret_token_987654321";
        let store_a = TokenStore::new();
        let store_b = TokenStore::new();
        assert_ne!(store_a.salt, store_b.salt);

        store_a.insert_token(secret, "admin_0", TokenRole::Admin)?;
        assert_eq!(store_a.resolve(secret)?.id, "admin_0");
        assert_eq!(
            store_a.insert_token("   ", "bad", TokenRole::Client),
            Err(ErrCode::InvalidPayload)
        );

        let debug_repr = format!("{store_a:?}");
        assert!(!debug_repr.contains(secret));
        assert!(debug_repr.contains("token_count: 1"));

        let d1 = compute_digest(&store_a.salt, secret);
        let d2 = compute_digest(&store_b.salt, secret);
        assert_ne!(d1.0, d2.0);
        assert_eq!(format!("{d1:?}"), "[REDACTED]");
        assert!(constant_time_eq_32(&d1.0, &d1.0));
        assert!(!constant_time_eq_32(&d1.0, &d2.0));
        Ok(())
    }

    #[test]
    fn generate_node_token_produces_unique_khn_prefixed_hex_tokens() {
        let t1 = generate_node_token();
        let t2 = generate_node_token();
        assert_ne!(t1, t2);
        for tok in [&t1, &t2] {
            assert!(tok.starts_with("khn_"));
            assert_eq!(tok.len(), 36);
            assert!(
                tok[4..]
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
        }
    }
}
