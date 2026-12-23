//! Deterministic 0-Token hippocampal associative recall:
//! - CJK bigram/trigram + ASCII word BM25 lexical scoring (works accurately without external embeddings)
//! - Optional hybrid cosine semantic similarity
//! - Place / social context modulation (active space + active colleagues)
//! - 2-hop Hebbian synaptic spreading activation (`memory_synapses` + shared `entity_ids`)
//! - Strict activation threshold gating (0 noise injected on unrelated casual chat)
//! - Hard token-budget truncation

use std::collections::{HashMap, HashSet};

use khora_proto::MemoryCard;

const TOP_K_SEEDS: usize = 3;
const MIN_LEXICAL_SIM: f32 = 0.16;
const MIN_SEMANTIC_SIM: f32 = 0.28;
const MIN_FINAL_ACTIVATION: f32 = 0.16;
const ONE_HOP_SYNAPSE_DAMPING: f32 = 0.62;
const TWO_HOP_SYNAPSE_DAMPING: f32 = 0.56;
const ONE_HOP_ENTITY_DECAY: f32 = 0.55;

/// Returns `true` for overly broad structural/space tags that must NOT act as 1-hop associative
/// bridges (otherwise matching a single word would drag in an entire workspace's memory cards).
fn is_generic_hub_entity(ent: &str) -> bool {
    let lower = ent.trim().to_lowercase();
    lower.is_empty()
        || lower.starts_with("sp_")
        || matches!(
            lower.as_str(),
            "global" | "all" | "distilled" | "khora_skill" | "world" | "studio" | "default"
        )
}

/// Optional spatial, social, and Hebbian synaptic cues supplied to hippocampal recall.
#[derive(Debug, Default)]
pub struct RecallContext<'a> {
    pub active_space_id: Option<&'a str>,
    pub participant_ids: &'a [String],
    pub synapses: Option<&'a HashMap<String, Vec<(String, f32)>>>,
}

/// Computes cosine similarity between two equal-length embedding vectors in `[-1.0, 1.0]`.
/// Returns `0.0` for mismatched dimensions, empty slices, or zero-norm vectors.
#[must_use]
pub fn cosine_similarity(lhs: &[f32], rhs: &[f32]) -> f32 {
    if lhs.is_empty() || lhs.len() != rhs.len() {
        return 0.0;
    }
    let mut dot = 0.0_f64;
    let mut norm_a = 0.0_f64;
    let mut norm_b = 0.0_f64;
    for (&a, &b) in lhs.iter().zip(rhs.iter()) {
        if !a.is_finite() || !b.is_finite() {
            return 0.0;
        }
        let af = f64::from(a);
        let bf = f64::from(b);
        dot += af * bf;
        norm_a += af * af;
        norm_b += bf * bf;
    }
    let denom = norm_a.sqrt() * norm_b.sqrt();
    if denom <= f64::EPSILON {
        return 0.0;
    }
    ((dot / denom) as f32).clamp(-1.0, 1.0)
}

/// Deterministic 0-Token token count estimator (~4 ASCII chars/token, 1 token/non-ASCII char).
#[must_use]
pub fn estimate_tokens(text: &str) -> u32 {
    let mut ascii_chars: u64 = 0;
    let mut non_ascii_chars: u64 = 0;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii_chars = ascii_chars.saturating_add(1);
        } else {
            non_ascii_chars = non_ascii_chars.saturating_add(1);
        }
    }
    let est = ascii_chars.div_ceil(4).saturating_add(non_ascii_chars);
    u32::try_from(est).unwrap_or(u32::MAX)
}

/// Deterministic token cost of a single recalled memory card slice.
#[must_use]
pub fn estimate_card_tokens(card: &MemoryCard) -> u32 {
    estimate_tokens(&card.summary).max(1)
}

/// Ranks accessible candidate cards using 0-Token CJK/EN BM25 + heat weighting,
/// performs entity + synaptic spreading activation, and enforces hard `max_tokens` truncation.
#[must_use]
pub fn rank_and_truncate_associative(
    candidates: Vec<MemoryCard>,
    query: &str,
    max_tokens: u32,
) -> Vec<MemoryCard> {
    let empty_vecs = HashMap::new();
    rank_and_truncate_hippocampal(
        candidates,
        query,
        None,
        &empty_vecs,
        &RecallContext::default(),
        max_tokens,
    )
}

/// Hybrid associative ranker combining 0-Token CJK/EN BM25 + optional cosine similarity
/// with entity expansion and hard `max_tokens` truncation.
#[must_use]
pub fn rank_and_truncate_associative_with_vectors(
    candidates: Vec<MemoryCard>,
    query: &str,
    query_embedding: Option<&[f32]>,
    card_embeddings: &HashMap<String, Vec<f32>>,
    max_tokens: u32,
) -> Vec<MemoryCard> {
    rank_and_truncate_hippocampal(
        candidates,
        query,
        query_embedding,
        card_embeddings,
        &RecallContext::default(),
        max_tokens,
    )
}

/// Full hippocampal associative ranker:
/// 1. CJK bigram/trigram + ASCII word BM25 lexical scoring + optional cosine similarity.
/// 2. Place/context cell boost (active space + active colleagues) on matching seeds.
/// 3. 2-hop spreading activation across Hebbian `memory_synapses` and shared `entity_ids`.
/// 4. Strict noise gate (`MIN_FINAL_ACTIVATION`) and hard `max_tokens` truncation.
#[must_use]
pub fn rank_and_truncate_hippocampal(
    candidates: Vec<MemoryCard>,
    query: &str,
    query_embedding: Option<&[f32]>,
    card_embeddings: &HashMap<String, Vec<f32>>,
    ctx: &RecallContext<'_>,
    max_tokens: u32,
) -> Vec<MemoryCard> {
    rank_and_truncate_hippocampal_with_limits(
        candidates,
        query,
        query_embedding,
        card_embeddings,
        ctx,
        max_tokens,
        usize::MAX,
    )
}

/// Full hippocampal associative ranker with both hard `max_tokens` and `max_cards` caps.
#[must_use]
pub fn rank_and_truncate_hippocampal_with_limits(
    candidates: Vec<MemoryCard>,
    query: &str,
    query_embedding: Option<&[f32]>,
    card_embeddings: &HashMap<String, Vec<f32>>,
    ctx: &RecallContext<'_>,
    max_tokens: u32,
    max_cards: usize,
) -> Vec<MemoryCard> {
    if candidates.is_empty() || max_tokens == 0 || max_cards == 0 {
        return Vec::new();
    }

    let trimmed_query = query.trim();
    let query_lower = trimmed_query.to_lowercase();
    let q_terms = extract_cjk_and_ascii_terms(&query_lower);

    // Pre-extract terms and document frequencies across candidates for BM25 IDF weighting.
    let mut card_terms: Vec<HashSet<String>> = Vec::with_capacity(candidates.len());
    let mut df: HashMap<String, usize> = HashMap::new();
    let mut idx_by_id: HashMap<&str, usize> = HashMap::with_capacity(candidates.len());
    for (idx, card) in candidates.iter().enumerate() {
        idx_by_id.insert(card.card_id.as_str(), idx);
        let mut combined = String::with_capacity(card.summary.len() + 32);
        combined.push_str(&card.summary);
        for ent in &card.entity_ids {
            combined.push(' ');
            combined.push_str(ent);
        }
        let terms = extract_cjk_and_ascii_terms(&combined.to_lowercase());
        for t in &terms {
            *df.entry(t.clone()).or_insert(0) += 1;
        }
        card_terms.push(terms);
    }

    let total_docs = candidates.len() as f32;
    let avg_dl = (card_terms.iter().map(HashSet::len).sum::<usize>() as f32 / total_docs).max(1.0);

    let mut seed_scores = vec![0.0_f32; candidates.len()];
    for (idx, card) in candidates.iter().enumerate() {
        let score = if trimmed_query.is_empty() {
            let base = card.heat_score.clamp(0.01, 1.0);
            if card.pinned { base * 1.25 } else { base }
        } else {
            let semantic_sim = query_embedding
                .and_then(|qv| {
                    card_embeddings
                        .get(&card.card_id)
                        .map(|cv| cosine_similarity(qv, cv).max(0.0))
                })
                .unwrap_or(0.0);
            compute_seed_score(
                card,
                &query_lower,
                &q_terms,
                &card_terms[idx],
                &df,
                total_docs,
                avg_dl,
                semantic_sim,
                ctx,
            )
        };
        seed_scores[idx] = score;
    }

    // Identify Top-K seed indices (strictly with seed_score > 0.0).
    let mut seed_indices: Vec<usize> = (0..candidates.len())
        .filter(|&idx| seed_scores[idx] > 0.0)
        .collect();
    seed_indices.sort_by(|&a, &b| {
        seed_scores[b]
            .total_cmp(&seed_scores[a])
            .then_with(|| {
                candidates[b]
                    .heat_score
                    .total_cmp(&candidates[a].heat_score)
            })
            .then_with(|| candidates[a].card_id.cmp(&candidates[b].card_id))
    });
    seed_indices.truncate(TOP_K_SEEDS);

    // 1) 1-hop entity-link strength from Top-K seeds (excluding generic space/global hub tags).
    let mut entity_strength: HashMap<&str, f32> = HashMap::new();
    for &idx in &seed_indices {
        let seed_score = seed_scores[idx];
        for ent in &candidates[idx].entity_ids {
            if is_generic_hub_entity(ent) {
                continue;
            }
            let entry = entity_strength.entry(ent.as_str()).or_insert(0.0);
            if seed_score > *entry {
                *entry = seed_score;
            }
        }
    }

    // 2) 2-hop Hebbian synaptic spreading activation from Top-K seeds.
    let mut hop1_activation = vec![0.0_f32; candidates.len()];
    let mut hop2_activation = vec![0.0_f32; candidates.len()];
    if let Some(synapses) = ctx.synapses {
        for &seed_idx in &seed_indices {
            let seed_act = seed_scores[seed_idx];
            if let Some(edges) = synapses.get(candidates[seed_idx].card_id.as_str()) {
                for (dst_id, weight) in edges {
                    if let Some(&dst_idx) = idx_by_id.get(dst_id.as_str())
                        && dst_idx != seed_idx
                    {
                        let heat_factor =
                            0.45 + 0.55 * candidates[dst_idx].heat_score.clamp(0.0, 1.0);
                        let act = seed_act
                            * weight.clamp(0.0, 1.0)
                            * ONE_HOP_SYNAPSE_DAMPING
                            * heat_factor;
                        if act > hop1_activation[dst_idx] {
                            hop1_activation[dst_idx] = act;
                        }
                    }
                }
            }
        }
        // Second hop from strongly activated 1-hop neurons.
        for (mid_idx, &mid_act) in hop1_activation.iter().enumerate() {
            if mid_act < MIN_FINAL_ACTIVATION * 0.6 {
                continue;
            }
            if let Some(edges) = synapses.get(candidates[mid_idx].card_id.as_str()) {
                for (dst_id, weight) in edges {
                    if let Some(&dst_idx) = idx_by_id.get(dst_id.as_str())
                        && dst_idx != mid_idx
                        && seed_scores[dst_idx] <= 0.0
                    {
                        let heat_factor =
                            0.45 + 0.55 * candidates[dst_idx].heat_score.clamp(0.0, 1.0);
                        let act = mid_act
                            * weight.clamp(0.0, 1.0)
                            * TWO_HOP_SYNAPSE_DAMPING
                            * heat_factor;
                        if act > hop2_activation[dst_idx] {
                            hop2_activation[dst_idx] = act;
                        }
                    }
                }
            }
        }
    }

    let min_gate = if trimmed_query.is_empty() {
        0.0
    } else {
        MIN_FINAL_ACTIVATION
    };

    let mut scored_indices: Vec<(usize, f32)> = Vec::with_capacity(candidates.len());
    for (idx, card) in candidates.iter().enumerate() {
        let seed = seed_scores[idx];
        let mut max_link = 0.0_f32;
        let mut shared_links = 0_u32;
        for ent in &card.entity_ids {
            if let Some(&strength) = entity_strength.get(ent.as_str()) {
                shared_links = shared_links.saturating_add(1);
                if strength > max_link {
                    max_link = strength;
                }
            }
        }

        let entity_hop_boost = if max_link > 0.0 {
            let multi_link_bonus = 1.0 + 0.15 * (shared_links.saturating_sub(1) as f32).min(3.0);
            let heat_factor = 0.5 + 0.5 * card.heat_score.clamp(0.0, 1.0);
            max_link * ONE_HOP_ENTITY_DECAY * heat_factor * multi_link_bonus
        } else {
            0.0
        };

        let synapse_boost = hop1_activation[idx].max(hop2_activation[idx]);
        let final_score = seed + entity_hop_boost.max(synapse_boost);
        if final_score > min_gate {
            scored_indices.push((idx, final_score));
        }
    }

    scored_indices.sort_by(|&(idx_a, score_a), &(idx_b, score_b)| {
        score_b
            .total_cmp(&score_a)
            .then_with(|| {
                candidates[idx_b]
                    .heat_score
                    .total_cmp(&candidates[idx_a].heat_score)
            })
            .then_with(|| {
                candidates[idx_b]
                    .last_recalled_at
                    .cmp(&candidates[idx_a].last_recalled_at)
            })
            .then_with(|| candidates[idx_a].card_id.cmp(&candidates[idx_b].card_id))
    });

    // Enforce hard max_tokens and max_cards truncation.
    let mut selected_indices = Vec::new();
    let mut used_tokens: u32 = 0;
    for (idx, _) in scored_indices {
        if selected_indices.len() >= max_cards {
            break;
        }
        let cost = estimate_card_tokens(&candidates[idx]);
        if used_tokens.saturating_add(cost) <= max_tokens {
            used_tokens = used_tokens.saturating_add(cost);
            selected_indices.push(idx);
        }
    }

    let mut slots: Vec<Option<MemoryCard>> = candidates.into_iter().map(Some).collect();
    let mut out = Vec::with_capacity(selected_indices.len());
    for idx in selected_indices {
        if let Some(card) = slots[idx].take() {
            out.push(card);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn compute_seed_score(
    card: &MemoryCard,
    query_lower: &str,
    q_terms: &HashSet<String>,
    c_terms: &HashSet<String>,
    df: &HashMap<String, usize>,
    total_docs: f32,
    avg_dl: f32,
    semantic_sim: f32,
    ctx: &RecallContext<'_>,
) -> f32 {
    // BM25-weighted overlap normalized against maximum possible query IDF so scores stay in [0, ~1.5].
    let bm25_sim = if q_terms.is_empty() || c_terms.is_empty() {
        0.0
    } else {
        let dl = c_terms.len() as f32;
        let k1 = 1.2_f32;
        let b = 0.65_f32;
        let norm_factor = (k1 + 1.0) / (1.0 + k1 * (1.0 - b + b * (dl / avg_dl)));
        let mut matched_idf = 0.0_f32;
        let mut total_idf = 0.0_f32;
        for term in q_terms {
            let doc_freq = df.get(term).copied().unwrap_or(0) as f32;
            let idf = ((total_docs - doc_freq + 0.5) / (doc_freq + 0.5) + 1.0)
                .ln()
                .max(0.2);
            total_idf += idf;
            if c_terms.contains(term) {
                matched_idf += idf * norm_factor;
            }
        }
        if total_idf <= f32::EPSILON {
            0.0
        } else {
            (matched_idf / total_idf).clamp(0.0, 1.25)
        }
    };

    let entity_hit_boost = if card
        .entity_ids
        .iter()
        .any(|e| e.len() >= 2 && query_lower.contains(&e.to_lowercase()))
    {
        0.48
    } else {
        0.0
    };

    let lexical_sim = bm25_sim + entity_hit_boost;
    let effective_semantic = if semantic_sim >= MIN_SEMANTIC_SIM {
        semantic_sim
    } else {
        0.0
    };
    let effective_lexical = if lexical_sim >= MIN_LEXICAL_SIM {
        lexical_sim
    } else {
        0.0
    };

    let relevance = if effective_lexical > 0.0 && effective_semantic > 0.0 {
        effective_lexical.max(effective_semantic) + 0.35 * effective_lexical.min(effective_semantic)
    } else {
        effective_lexical.max(effective_semantic)
    };
    if relevance <= 0.0 {
        return 0.0;
    }

    // Place / Social Context Cell modulation (only boosts cards that already have real cue match).
    let mut context_mult = 1.0_f32;
    if let Some(space_id) = ctx.active_space_id
        && (card.owner_id == space_id || card.entity_ids.iter().any(|e| e == space_id))
    {
        context_mult += 0.12;
    }
    if !ctx.participant_ids.is_empty()
        && ctx.participant_ids.iter().any(|pid| {
            card.entity_ids.iter().any(|e| e == pid) || card.summary.contains(pid.as_str())
        })
    {
        context_mult += 0.18;
    }

    let heat_weight = 0.42 + 0.58 * card.heat_score.clamp(0.0, 1.0);
    let pin_bonus = if card.pinned { 0.08 } else { 0.0 };
    relevance * context_mult * heat_weight + pin_bonus
}

/// Extracts hybrid terms for zero-dependency multilingual recall:
/// - Contiguous ASCII alphanumeric sequences -> lowercase word tokens (`len >= 2`, filtering noise)
/// - Contiguous non-ASCII (CJK) runs -> overlapping 2-char bigrams + 3-char trigrams
pub(crate) fn extract_cjk_and_ascii_terms(text_lower: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut ascii_buf = String::new();
    let mut non_ascii_buf: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, out: &mut HashSet<String>| {
        if !buf.is_empty() {
            let word = std::mem::take(buf);
            if word.len() >= 2 && !is_ascii_stopword(&word) {
                out.insert(word);
            }
        }
    };

    let flush_non_ascii = |buf: &mut Vec<char>, out: &mut HashSet<String>| {
        if buf.is_empty() {
            return;
        }
        if buf.len() == 1 {
            // Single isolated non-ASCII char is too noisy unless paired
            buf.clear();
            return;
        }
        for win in buf.windows(2) {
            out.insert(win.iter().collect());
        }
        if buf.len() >= 3 {
            for win in buf.windows(3) {
                out.insert(win.iter().collect());
            }
        }
        buf.clear();
    };

    for ch in text_lower.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            flush_non_ascii(&mut non_ascii_buf, &mut out);
            ascii_buf.push(ch);
        } else if ch.is_alphanumeric() && !ch.is_ascii() {
            flush_ascii(&mut ascii_buf, &mut out);
            non_ascii_buf.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut out);
            flush_non_ascii(&mut non_ascii_buf, &mut out);
        }
    }
    flush_ascii(&mut ascii_buf, &mut out);
    flush_non_ascii(&mut non_ascii_buf, &mut out);
    out
}

fn is_ascii_stopword(word: &str) -> bool {
    matches!(
        word,
        "the" | "and" | "for" | "with" | "this" | "that" | "from" | "are" | "was" | "have" | "has"
    )
}
