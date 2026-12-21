//! Optional semantic embedding vector slot for `khora-memory`.
//!
//! Default posture: 0-Token (disabled when `KHORA_EMBEDDING_BASE_URL` is unset).
//! When enabled, computes compact IEEE-754 `f32` semantic fingerprints via any
//! OpenAI-compatible `/v1/embeddings` endpoint and persists them in SQLite WAL.

use std::env;
use std::fmt;
use std::thread;
use std::time::Duration;

use khora_proto::{ErrCode, MemoryCard};
use serde::Deserialize;
use serde_json::{Value, json};

/// Default HTTP timeout for optional `/v1/embeddings` requests (5 seconds).
pub const DEFAULT_EMBEDDING_TIMEOUT_MS: u64 = 5_000;

/// Pluggable semantic embedding generator (must be `Send + Sync`).
pub trait EmbeddingProvider: Send + Sync + fmt::Debug {
    /// Returns the identifier of the embedding model used to tag persisted vectors.
    fn model_id(&self) -> &str;

    /// Computes a dense floating-point embedding vector for `text`.
    fn embed(&self, text: &str) -> Result<Vec<f32>, ErrCode>;
}

/// Configuration for [`OpenAiCompatEmbedder`] loaded from `KHORA_EMBEDDING_*`.
#[derive(Clone, PartialEq, Eq)]
pub struct EmbedderConfig {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub timeout_ms: u64,
}

impl fmt::Debug for EmbedderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmbedderConfig")
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("model", &self.model)
            .field("timeout_ms", &self.timeout_ms)
            .finish()
    }
}

impl EmbedderConfig {
    /// Creates an explicit embedder configuration.
    #[must_use]
    pub fn new(
        base_url: impl Into<String>,
        model: impl Into<String>,
        api_key: Option<String>,
    ) -> Self {
        Self {
            base_url: base_url.into(),
            api_key,
            model: model.into(),
            timeout_ms: DEFAULT_EMBEDDING_TIMEOUT_MS,
        }
    }

    /// Reads `KHORA_EMBEDDING_BASE_URL`, `KHORA_EMBEDDING_MODEL`, `KHORA_EMBEDDING_API_KEY`,
    /// and `KHORA_EMBEDDING_TIMEOUT_MS`.
    ///
    /// Returns `Ok(None)` when `KHORA_EMBEDDING_BASE_URL` is unset or empty (0-Token default).
    pub fn from_env() -> Result<Option<Self>, ErrCode> {
        let Some(base_url) = env::var("KHORA_EMBEDDING_BASE_URL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
        else {
            return Ok(None);
        };

        let model = env::var("KHORA_EMBEDDING_MODEL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .ok_or(ErrCode::InvalidPayload)?;

        let api_key = env::var("KHORA_EMBEDDING_API_KEY")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());

        let timeout_ms = match env::var("KHORA_EMBEDDING_TIMEOUT_MS") {
            Ok(raw) if !raw.trim().is_empty() => raw
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|&v| v > 0)
                .ok_or(ErrCode::InvalidPayload)?,
            _ => DEFAULT_EMBEDDING_TIMEOUT_MS,
        };

        Ok(Some(Self {
            base_url,
            api_key,
            model,
            timeout_ms,
        }))
    }
}

/// Normalizes a base URL into an OpenAI-compatible `/v1/embeddings` endpoint URL.
#[must_use]
pub fn normalize_embeddings_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/embeddings") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") || trimmed.ends_with("/openai") {
        format!("{trimmed}/embeddings")
    } else {
        format!("{trimmed}/v1/embeddings")
    }
}

/// Lightweight OpenAI-compatible `/v1/embeddings` client.
#[derive(Clone)]
pub struct OpenAiCompatEmbedder {
    endpoint: String,
    api_key: Option<String>,
    model: String,
    timeout: Duration,
}

impl fmt::Debug for OpenAiCompatEmbedder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiCompatEmbedder")
            .field("endpoint", &self.endpoint)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("model", &self.model)
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl OpenAiCompatEmbedder {
    /// Creates an [`OpenAiCompatEmbedder`] from [`EmbedderConfig`].
    pub fn new(cfg: EmbedderConfig) -> Result<Self, ErrCode> {
        let base = cfg.base_url.trim();
        let model = cfg.model.trim();
        if base.is_empty() || model.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        Ok(Self {
            endpoint: normalize_embeddings_url(base),
            api_key: cfg.api_key.filter(|k| !k.trim().is_empty()),
            model: model.to_string(),
            timeout: Duration::from_millis(cfg.timeout_ms.max(100)),
        })
    }

    /// Loads an optional embedder from `KHORA_EMBEDDING_*` environment variables.
    pub fn from_env() -> Result<Option<Self>, ErrCode> {
        match EmbedderConfig::from_env()? {
            Some(cfg) => Ok(Some(Self::new(cfg)?)),
            None => Ok(None),
        }
    }

    /// Returns the normalized `/v1/embeddings` endpoint URL.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
}

impl EmbeddingProvider for OpenAiCompatEmbedder {
    fn model_id(&self) -> &str {
        &self.model
    }

    fn embed(&self, text: &str) -> Result<Vec<f32>, ErrCode> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }

        let body = json!({
            "model": self.model,
            "input": trimmed,
        });

        let resp_val =
            post_json_sync(&self.endpoint, self.api_key.as_deref(), &body, self.timeout)?;

        #[derive(Deserialize)]
        struct EmbeddingItem {
            embedding: Vec<f32>,
        }
        #[derive(Deserialize)]
        struct EmbeddingResponse {
            data: Vec<EmbeddingItem>,
        }

        let parsed: EmbeddingResponse =
            serde_json::from_value(resp_val).map_err(|_| ErrCode::InvalidPayload)?;
        let vec = parsed
            .data
            .into_iter()
            .next()
            .map(|item| item.embedding)
            .filter(|v| !v.is_empty() && v.iter().all(|x| x.is_finite()))
            .ok_or(ErrCode::InvalidPayload)?;

        Ok(vec)
    }
}

/// Builds deterministic text input for computing a memory card's semantic fingerprint.
#[must_use]
pub fn format_card_embedding_text(card: &MemoryCard) -> String {
    if card.entity_ids.is_empty() {
        return card.summary.clone();
    }
    let mut out = String::with_capacity(card.summary.len() + 32);
    out.push_str(&card.summary);
    for ent in &card.entity_ids {
        let t = ent.trim();
        if !t.is_empty() {
            out.push(' ');
            out.push_str(t);
        }
    }
    out
}

/// Encodes a slice of `f32` values into compact little-endian bytes for SQLite `BLOB` storage.
#[must_use]
pub fn encode_f32_le(values: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(values.len().saturating_mul(4));
    for &v in values {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes
}

/// Decodes little-endian `f32` bytes from SQLite `BLOB` storage.
pub fn decode_f32_le(bytes: &[u8]) -> Result<Vec<f32>, ErrCode> {
    let (chunks, rem) = bytes.as_chunks::<4>();
    if chunks.is_empty() || !rem.is_empty() {
        return Err(ErrCode::InvalidPayload);
    }
    let mut out = Vec::with_capacity(chunks.len());
    for &arr in chunks {
        let val = f32::from_le_bytes(arr);
        if !val.is_finite() {
            return Err(ErrCode::InvalidPayload);
        }
        out.push(val);
    }
    Ok(out)
}

/// Executes an HTTP JSON POST safely from synchronous traits (both inside and outside Tokio
/// runtimes) by running a minimal isolated single-thread Tokio runtime on a worker OS thread.
pub(crate) fn post_json_sync(
    endpoint: &str,
    api_key: Option<&str>,
    body: &Value,
    timeout: Duration,
) -> Result<Value, ErrCode> {
    let endpoint = endpoint.to_string();
    let api_key = api_key.map(str::to_string);
    let body = body.clone();

    let handle = thread::spawn(move || -> Result<Value, ErrCode> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| ErrCode::InternalError)?;

        rt.block_on(async move {
            let client = reqwest::Client::builder()
                .timeout(timeout)
                .build()
                .map_err(|_| ErrCode::InternalError)?;

            let mut req = client.post(&endpoint).json(&body);
            if let Some(key) = api_key {
                req = req.bearer_auth(key);
            }

            let resp = req.send().await.map_err(|_| ErrCode::NodeUnavailable)?;
            if !resp.status().is_success() {
                return Err(ErrCode::NodeUnavailable);
            }
            resp.json::<Value>()
                .await
                .map_err(|_| ErrCode::InvalidPayload)
        })
    });

    handle.join().map_err(|_| ErrCode::InternalError)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_embeddings_url_and_blob_codec_round_trip() -> Result<(), ErrCode> {
        assert_eq!(
            normalize_embeddings_url("http://127.0.0.1:8080"),
            "http://127.0.0.1:8080/v1/embeddings"
        );
        assert_eq!(
            normalize_embeddings_url("http://127.0.0.1:8080/v1/"),
            "http://127.0.0.1:8080/v1/embeddings"
        );
        assert_eq!(
            normalize_embeddings_url("http://127.0.0.1:8080/v1/embeddings"),
            "http://127.0.0.1:8080/v1/embeddings"
        );

        let vec = vec![0.25_f32, -0.5, 1.0, 0.0];
        let blob = encode_f32_le(&vec);
        assert_eq!(blob.len(), 16);
        let decoded = decode_f32_le(&blob)?;
        assert_eq!(decoded, vec);
        assert_eq!(decode_f32_le(&[1, 2, 3]), Err(ErrCode::InvalidPayload));

        let cfg = EmbedderConfig::new(
            "http://127.0.0.1:8080",
            "text-embedding-3-small",
            Some("sk-secret-emb".to_string()),
        );
        let debug_str = format!("{cfg:?}");
        assert!(!debug_str.contains("sk-secret-emb"));
        assert!(debug_str.contains("[REDACTED]"));
        Ok(())
    }
}
