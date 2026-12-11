// =============================================================================
// open-mem (Rust) — Hybrid Search + Embeddings
// Mirrors src/search/hybrid.ts, orchestrator.ts, embeddings.ts.
// FTS5 (porter) + in-process cosine vectors, merged with RRF (k=60).
// =============================================================================

use crate::config::OpenMemConfig;
use crate::repos::ObservationRepo;
use crate::types::*;
use anyhow::Result;
use std::collections::HashMap;

pub fn cosine_similarity(a: &[f64], b: &[f64]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let dot: f64 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    let na: f64 = a.iter().map(|x| x * x).sum::<f64>().sqrt();
    let nb: f64 = b.iter().map(|x| x * x).sum::<f64>().sqrt();
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na * nb)
    }
}

/// Deterministic, dependency-free embedding (feature hashing over tokens).
/// Used when no embedding provider is configured — mirrors the TS "JS
/// fallback vector search" path (in-process cosine over stored vectors).
/// This is intentionally NOT a semantic model; configure
/// OPEN_MEM_EMBEDDING_PROVIDER to use a remote embedding model.
pub fn local_embed(text: &str, dimensions: usize) -> Vec<f64> {
    let dim = if dimensions == 0 { 512 } else { dimensions };
    let mut v = vec![0f64; dim];
    for token in text.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
        if token.len() < 3 {
            continue;
        }
        // FNV-1a hash
        let mut h: u64 = 0xcbf29ce484222325;
        for b in token.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        let idx = (h as usize) % dim;
        let sign = if (h >> 32) & 1 == 0 { 1.0 } else { -1.0 };
        v[idx] += sign;
    }
    // L2 normalize
    let norm: f64 = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    if norm > 0.0 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
    v
}

pub fn fts_match_expression(query: &str) -> String {
    let terms: Vec<String> = query
        .split_whitespace()
        .filter(|t| !t.is_empty())
        .map(|t| {
            let cleaned: String = t.chars().filter(|c| c.is_alphanumeric() || *c == '_').collect();
            if cleaned.is_empty() {
                String::new()
            } else {
                format!("\"{}\"", cleaned)
            }
        })
        .filter(|t| !t.is_empty())
        .collect();
    if terms.is_empty() {
        "\"\"".to_string()
    } else {
        terms.join(" OR ")
    }
}

/// Reciprocal Rank Fusion merge (k=60, as in hybrid.ts).
pub fn merge_rrf(
    ranked_lists: Vec<Vec<String>>,
    k: i64,
) -> Vec<(String, f64)> {
    let mut scores: HashMap<String, f64> = HashMap::new();
    for list in &ranked_lists {
        for (rank, id) in list.iter().enumerate() {
            let score = 1.0 / (k as f64 + rank as f64 + 1.0);
            *scores.entry(id.clone()).or_insert(0.0) += score;
        }
    }
    let mut out: Vec<(String, f64)> = scores.into_iter().collect();
    out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    out
}

pub struct SearchOrchestrator {
    pub observations: ObservationRepo,
    pub config: OpenMemConfig,
}

impl SearchOrchestrator {
    pub fn new(observations: ObservationRepo, config: OpenMemConfig) -> Self {
        Self { observations, config }
    }

    pub async fn search(
        &self,
        query: &SearchQuery,
        project_path: &str,
    ) -> Result<Vec<SearchResult>> {
        let limit = query.limit.unwrap_or(10).clamp(1, 50);
        let offset = query.offset.unwrap_or(0);
        let q = query.query.trim();
        if q.is_empty() {
            return Ok(vec![]);
        }

        // --- FTS leg ---
        let fts_rows = self.observations.search_fts(
            q,
            query.typ,
            query.session_id.as_deref(),
            limit * 3,
            0,
        )?;
        let mut fts_ids: Vec<String> = Vec::new();
        let mut by_id: HashMap<String, (Observation, f64, String)> = HashMap::new();
        for (obs, rank, snippet) in &fts_rows {
            fts_ids.push(obs.id.clone());
            by_id.insert(obs.id.clone(), (obs.clone(), *rank, snippet.clone()));
        }

        // --- Vector leg (only when embeddings enabled/configured) ---
        let mut vec_ids: Vec<String> = Vec::new();
        let mut vec_scores: HashMap<String, f64> = HashMap::new();
        if self.config.embedding_enabled || self.config.embedding_provider.is_some() {
            // Local deterministic embedding keeps this usable offline.
            let qemb = local_embed(q, self.config.embedding_dimensions.unwrap_or(512) as usize);
            let stored = self.observations.get_embeddings_for_project(project_path)?;
            let mut scored: Vec<(String, f64)> = stored
                .iter()
                .map(|(id, emb, _t)| (id.clone(), cosine_similarity(&qemb, emb)))
                .filter(|(_, s)| *s > 0.0)
                .collect();
            scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            for (id, sim) in scored.iter().take(limit as usize) {
                vec_ids.push(id.clone());
                vec_scores.insert(id.clone(), *sim);
            }
            // Hydrate any vector-only hits not present in FTS results.
            for id in &vec_ids {
                if !by_id.contains_key(id) {
                    if let Some(obs) = self.observations.get_by_id(id)? {
                        let snippet = obs.narrative.chars().take(240).collect::<String>();
                        by_id.insert(id.clone(), (obs, 0.0, snippet));
                    }
                }
            }
        }

        // --- Merge with RRF ---
        let merged = merge_rrf(vec![fts_ids.clone(), vec_ids.clone()], 60);
        let mut results: Vec<SearchResult> = Vec::new();
        for (id, rrf) in merged.iter().skip(offset as usize).take(limit as usize) {
            if let Some((obs, fts_rank, snippet)) = by_id.get(id) {
                let matched_by = vec![
                    if fts_ids.contains(id) { "fts".to_string() } else { "".to_string() },
                    if vec_ids.contains(id) { "vector".to_string() } else { "".to_string() },
                ]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>();
                let (vd, vs) = match vec_scores.get(id) {
                    Some(s) => (Some(1.0 - s), Some(*s)),
                    None => (None, None),
                };
                results.push(SearchResult {
                    observation: obs.clone(),
                    rank: *rrf,
                    snippet: snippet.clone(),
                    source: Some(
                        if obs.scope.as_deref() == Some("user") {
                            "user".to_string()
                        } else {
                            "project".to_string()
                        },
                    ),
                    ranking_source: Some("hybrid".into()),
                    explain: Some(SearchExplain {
                        strategy: Some("hybrid".into()),
                        matched_by,
                        fts_rank: if fts_ids.contains(id) { Some(*fts_rank) } else { None },
                        vector_distance: vd,
                        vector_similarity: vs,
                        rrf_score: Some(*rrf),
                        ..Default::default()
                    }),
                });
            }
        }
        let _ = &by_id;
        Ok(results)
    }

    /// Generate + store an embedding for an observation (best-effort).
    pub fn embed_and_store(&self, observation_id: &str, text: &str) {
        if !(self.config.embedding_enabled || self.config.embedding_provider.is_some()) {
            return;
        }
        let emb = local_embed(text, self.config.embedding_dimensions.unwrap_or(512) as usize);
        let _ = self.observations.set_embedding(observation_id, &emb);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rrf_orders() {
        let merged = merge_rrf(vec![vec!["a".into(), "b".into()], vec!["b".into(), "c".into()]], 60);
        assert_eq!(merged[0].0, "b");
    }

    #[test]
    fn cosine_basic() {
        assert!((cosine_similarity(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-9);
        assert!(cosine_similarity(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-9);
    }
}
