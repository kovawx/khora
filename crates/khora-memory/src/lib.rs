//! Multi-scope cognitive memory kernel: 0-Token decay, tier classification,
//! 1-hop associative recall, and persistent SQLite WAL storage.

pub mod consolidation;
pub mod embeddings;
pub mod recall;
pub mod sqlite;

pub use consolidation::{
    CONSOLIDATION_SYSTEM_PROMPT, ConsolidatorConfig, DEFAULT_CONSOLIDATOR_TIMEOUT_MS,
    OpenAiCompatConsolidator, RuleConsolidator, SleepConsolidator,
    build_consolidation_curator_prompt, extract_consolidatable_snippets,
    normalize_consolidator_url, parse_distilled_cards_json,
};
pub use embeddings::{
    DEFAULT_EMBEDDING_TIMEOUT_MS, EmbedderConfig, EmbeddingProvider, OpenAiCompatEmbedder,
    decode_f32_le, encode_f32_le, format_card_embedding_text, normalize_embeddings_url,
};
pub use recall::{
    RecallContext, cosine_similarity, estimate_card_tokens, estimate_tokens,
    rank_and_truncate_associative, rank_and_truncate_associative_with_vectors,
    rank_and_truncate_hippocampal, rank_and_truncate_hippocampal_with_limits,
};
pub use sqlite::{
    MemorySynapseRecord, NamespaceStorageStat, SqliteMemoryStore, StoragePruneReport,
    StorageRetentionPolicy, StorageStats, TurnUsageRecord,
};

use khora_proto::{ErrCode, MemScope, MemTier, MemoryCard, OffboardMemPolicy};

/// Configurable 0-Token forgetting curve parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecayConfig {
    /// Exponential decay constant per day.
    pub lambda_per_day: f32,
    /// Recall reinforcement strength.
    pub recall_alpha: f32,
    /// Minimum heat score to remain in Hot tier (0).
    pub hot_threshold: f32,
    /// Minimum heat score to remain in Warm tier (1); below -> ColdArchive (2).
    pub cold_threshold: f32,
}

impl Default for DecayConfig {
    fn default() -> Self {
        Self {
            lambda_per_day: 0.08,
            recall_alpha: 0.65,
            hot_threshold: 0.45,
            cold_threshold: 0.15,
        }
    }
}

/// Computes updated heat/retrievability score in pure Rust with 0 LLM calls using a
/// dynamic-stability forgetting curve:
/// - Higher initial `importance` yields a longer baseline stability window.
/// - Each successful recall nonlinearly compounds memory stability (FSRS / testing effect),
///   while unreferenced low-importance traces decay naturally out of active recall.
#[must_use]
pub fn compute_heat_score(
    importance: f32,
    elapsed_secs: i64,
    recall_count: u32,
    cfg: DecayConfig,
) -> f32 {
    let clamped_importance = importance.clamp(0.0, 1.0);
    if elapsed_secs <= 0 {
        return clamped_importance;
    }
    let delta_days = (elapsed_secs as f32) / 86_400.0;
    let importance_stability = 0.55 + 0.90 * clamped_importance;
    let recall_stability = 1.0 + cfg.recall_alpha * (recall_count as f32).powf(1.25);
    let stability = (importance_stability * recall_stability).max(0.25);
    let exponent = -cfg.lambda_per_day * (delta_days / stability);
    (clamped_importance * exponent.exp()).clamp(0.0, 1.0)
}

/// Maps heat score and pin status to pure numeric `MemTier`.
#[must_use]
pub fn classify_tier(heat_score: f32, pinned: bool, cfg: DecayConfig) -> MemTier {
    if pinned || heat_score >= cfg.hot_threshold {
        MemTier::Hot
    } else if heat_score >= cfg.cold_threshold {
        MemTier::Warm
    } else {
        MemTier::ColdArchive
    }
}

/// Canonical storage interface for Khora's multi-scope memory engine.
pub trait MemoryStore {
    fn write_card(&mut self, card: MemoryCard) -> Result<String, ErrCode>;
    fn update_tier(
        &mut self,
        card_id: &str,
        tier: MemTier,
        pinned: Option<bool>,
    ) -> Result<(), ErrCode>;
    fn list_accessible(
        &self,
        node_id: &str,
        active_space_id: Option<&str>,
        scopes: &[MemScope],
        include_cold: bool,
    ) -> Result<Vec<MemoryCard>, ErrCode>;
    fn apply_offboard_policy(
        &mut self,
        node_id: &str,
        policy: OffboardMemPolicy,
        target_node_id: Option<&str>,
    ) -> Result<u32, ErrCode>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heat_decays_over_time_and_reinforces_with_recalls() {
        let cfg = DecayConfig::default();
        let fresh = compute_heat_score(0.8, 0, 0, cfg);
        assert!((fresh - 0.8).abs() < 1e-6);

        let aged_no_recall = compute_heat_score(0.8, 30 * 86_400, 0, cfg);
        let aged_recalled = compute_heat_score(0.8, 30 * 86_400, 10, cfg);
        assert!(aged_no_recall < fresh);
        assert!(aged_recalled > aged_no_recall);
    }

    #[test]
    fn tier_classification_respects_pin_and_cold_demotion() {
        let cfg = DecayConfig::default();
        assert_eq!(classify_tier(0.60, false, cfg), MemTier::Hot);
        assert_eq!(classify_tier(0.30, false, cfg), MemTier::Warm);
        assert_eq!(classify_tier(0.05, false, cfg), MemTier::ColdArchive);
        assert_eq!(classify_tier(0.01, true, cfg), MemTier::Hot);
    }
}
