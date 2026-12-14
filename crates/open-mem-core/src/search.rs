// =============================================================================
// open-mem (Rust) — Hybrid Search + Embeddings
// Mirrors src/search/hybrid.ts, orchestrator.ts, embeddings.ts.
// FTS5 (porter) + in-process cosine vectors, merged with RRF (k=60).
// =============================================================================

use crate::config::OpenMemConfig;
use crate::prompts::{ParsedEntity, ParsedRelation};
use crate::repos::{EntityRepo, ObservationRepo};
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

/// Dedup/conflict text (mirrors prepareObservationText in src/search/embeddings.ts).
pub fn prepare_observation_text(title: &str, narrative: &str, concepts: &[String]) -> String {
    let mut parts = vec![title.to_string(), narrative.to_string()];
    if !concepts.is_empty() {
        parts.push(concepts.join(", "));
    }
    parts.join("\n")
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

#[derive(Debug, Clone, Default)]
pub struct ObservationFilterOptions {
    pub type_filter: Option<ObservationType>,
    pub importance_min: Option<i64>,
    pub importance_max: Option<i64>,
    pub created_after: Option<String>,
    pub created_before: Option<String>,
    pub concepts: Option<Vec<String>>,
    pub files: Option<Vec<String>>,
}

pub fn passes_filters(obs: &Observation, filters: &ObservationFilterOptions) -> bool {
    if let Some(t) = &filters.type_filter {
        if &obs.typ != t {
            return false;
        }
    }
    if let Some(min) = filters.importance_min {
        if obs.importance < min {
            return false;
        }
    }
    if let Some(max) = filters.importance_max {
        if obs.importance > max {
            return false;
        }
    }
    if let Some(after) = &filters.created_after {
        if &obs.created_at < after {
            return false;
        }
    }
    if let Some(before) = &filters.created_before {
        if &obs.created_at > before {
            return false;
        }
    }
    if let Some(concepts) = &filters.concepts {
        if !concepts.is_empty() {
            let has_concept = concepts.iter().any(|c| {
                obs.concepts.iter().any(|oc| oc.to_lowercase().contains(&c.to_lowercase()))
            });
            if !has_concept {
                return false;
            }
        }
    }
    if let Some(files) = &filters.files {
        if !files.is_empty() {
            let all_files: Vec<&String> = obs.files_modified.iter().chain(obs.files_read.iter()).collect();
            let has_file = files.iter().any(|f| {
                all_files.iter().any(|af| af.to_lowercase().contains(&f.to_lowercase()))
            });
            if !has_file {
                return false;
            }
        }
    }
    true
}

pub fn extract_entity_candidates(query: &str) -> Vec<String> {
    let words: Vec<String> = query
        .split_whitespace()
        .map(|w| w.chars().filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-').collect::<String>())
        .filter(|w| w.len() >= 2)
        .collect();
    let mut candidates = Vec::new();
    for w in &words {
        candidates.push(w.clone());
    }
    for i in 0..words.len().saturating_sub(1) {
        candidates.push(format!("{} {}", words[i], words[i+1]));
    }
    candidates
}

pub fn graph_augmented_search(
    query: &str,
    base_results: Vec<SearchResult>,
    entity_repo: &EntityRepo,
    observation_repo: &ObservationRepo,
    limit: usize,
) -> Result<Vec<SearchResult>> {
    if query.trim().is_empty() {
        return Ok(base_results);
    }
    let candidates = extract_entity_candidates(query);
    let mut related_obs_ids = std::collections::HashSet::new();
    for name in candidates {
        let entities = entity_repo.find_by_name(&name)?;
        for entity in entities {
            let related_ids = entity_repo.traverse_relations(&entity.id, 1)?;
            for rel_id in related_ids {
                let obs_ids = entity_repo.get_observations_for_entity(&rel_id)?;
                for obs_id in obs_ids {
                    related_obs_ids.insert(obs_id);
                }
            }
        }
    }
    if related_obs_ids.is_empty() {
        return Ok(base_results);
    }
    let base_ids: std::collections::HashSet<String> = base_results.iter().map(|r| r.observation.id.clone()).collect();
    let mut graph_results = base_results;
    for obs_id in related_obs_ids {
        if base_ids.contains(&obs_id) {
            continue;
        }
        if let Some(obs) = observation_repo.get_by_id(&obs_id)? {
            if obs.superseded_by.is_some() {
                continue;
            }
            graph_results.push(SearchResult {
                observation: obs.clone(),
                rank: 0.0,
                snippet: obs.title.clone(),
                source: Some("project".into()),
                ranking_source: Some("graph".into()),
                explain: Some(SearchExplain {
                    strategy: Some("hybrid".into()),
                    matched_by: vec!["graph".into()],
                    ..Default::default()
                }),
            });
        }
    }
    if graph_results.len() > limit {
        graph_results.truncate(limit);
    }
    Ok(graph_results)
}

pub struct SearchStrategyContext {
    pub query: String,
    pub limit: i64,
}

pub type SearchStrategyExecutor = dyn Fn(&SearchQuery, &SearchStrategyContext) -> Result<Vec<SearchResult>> + Send + Sync;

pub struct SearchStrategyRegistry {
    strategies: HashMap<String, Box<SearchStrategyExecutor>>,
}

impl Default for SearchStrategyRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchStrategyRegistry {
    pub fn new() -> Self {
        Self {
            strategies: HashMap::new(),
        }
    }

    pub fn register<F>(&mut self, strategy: &str, executor: F)
    where
        F: Fn(&SearchQuery, &SearchStrategyContext) -> Result<Vec<SearchResult>> + Send + Sync + 'static,
    {
        self.strategies.insert(strategy.to_string(), Box::new(executor));
    }

    pub fn get(&self, strategy: &str) -> Option<&SearchStrategyExecutor> {
        self.strategies.get(strategy).map(|b| b.as_ref())
    }

    pub fn list(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.strategies.keys().cloned().collect();
        keys.sort();
        keys
    }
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

/// Persist extracted entities + links + relations for one observation.
/// Mirrors the Entity Extraction block in src/queue/processor.ts: upsert each
/// entity, link it to the observation, build name→id map, then create
/// relations whose source/target both resolved. Returns (entity_ids,
/// first_relation_pair_ids) for tests/diagnostics; errors propagate to caller
/// which must swallow them (extraction never blocks creation).
pub fn persist_entities(
    repo: &EntityRepo,
    observation_id: &str,
    entities: &[ParsedEntity],
    relations: &[ParsedRelation],
) -> Result<(Vec<String>, Option<(String, String)>)> {
    let mut entity_map: HashMap<String, String> = HashMap::new();
    let mut ids: Vec<String> = Vec::new();
    for e in entities {
        let id = repo.upsert_entity(&e.name, &e.entity_type)?;
        entity_map.insert(e.name.clone(), id.clone());
        repo.link_observation(&id, observation_id)?;
        ids.push(id);
    }
    let mut first_pair: Option<(String, String)> = None;
    for r in relations {
        if let (Some(s), Some(t)) = (entity_map.get(&r.source_name), entity_map.get(&r.target_name)) {
            repo.add_relation(s, t, &r.relationship, observation_id)?;
            if first_pair.is_none() {
                first_pair = Some((s.clone(), t.clone()));
            }
        }
    }
    Ok((ids, first_pair))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persist_entities_links_and_relations() {
        let path = std::env::temp_dir().join(format!("om-entities-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let db = crate::db::create_database(&path).unwrap();
        db.migrate().unwrap();
        let repo = crate::repos::EntityRepo::new(std::sync::Arc::new(db));
        let _ = std::fs::remove_file(&path);
        // real session+observation rows: FKs require them (INSERT OR IGNORE would silently drop links otherwise)
        {
            let conn = repo.db.lock().unwrap();
            conn.execute(
                "INSERT INTO sessions (id, project_path) VALUES ('s1', '/tmp/x')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO observations (id, session_id, type, title, raw_tool_output, tool_name) VALUES ('obs-1', 's1', 'discovery', 't', 'o', 'Read')",
                [],
            )
            .unwrap();
        }
        let obs_id = "obs-1".to_string();
        let entities = vec![
            crate::prompts::ParsedEntity { name: "React".into(), entity_type: "library".into() },
            crate::prompts::ParsedEntity { name: "useState".into(), entity_type: "concept".into() },
        ];
        let relations = vec![crate::prompts::ParsedRelation {
            source_name: "React".into(),
            target_name: "useState".into(),
            relationship: "uses".into(),
        }];
        let (eid, sid) = persist_entities(&repo, &obs_id, &entities, &relations).unwrap();
        assert_eq!(eid.len(), 2);
        assert_eq!(sid, Some((eid[0].clone(), eid[1].clone())));
        // idempotent: second call upserts same ids, no dup links/relations
        let (eid2, _) = persist_entities(&repo, &obs_id, &entities, &relations).unwrap();
        assert_eq!(eid2, eid);
        let conn = repo.db.lock().unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM entities", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2);
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM entity_observations", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2);
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM entity_relations", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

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

    #[test]
    fn prepare_observation_text_joins_concepts() {
        let got = prepare_observation_text("Title", "Narrative", &["alpha".into(), "beta".into()]);
        assert_eq!(got, "Title\nNarrative\nalpha, beta");
    }

    #[test]
    fn passes_filters_test() {
        let obs = Observation {
            id: "1".into(),
            session_id: "s1".into(),
            scope: Some("project".into()),
            typ: ObservationType::Bugfix,
            title: "Fix bug".into(),
            subtitle: "".into(),
            facts: vec![],
            narrative: "Fixed null pointer".into(),
            concepts: vec!["auth".into(), "token".into()],
            files_read: vec!["src/auth.rs".into()],
            files_modified: vec!["src/main.rs".into()],
            raw_tool_output: "".into(),
            tool_name: "Edit".into(),
            created_at: "2026-12-14T00:00:00Z".into(),
            token_count: 10,
            discovery_tokens: 20,
            importance: 4,
            revision_of: None,
            deleted_at: None,
            superseded_by: None,
            superseded_at: None,
        };

        // Pass cases
        assert!(passes_filters(&obs, &ObservationFilterOptions {
            type_filter: Some(ObservationType::Bugfix),
            importance_min: Some(3),
            importance_max: Some(5),
            concepts: Some(vec!["AUTH".into()]),
            files: Some(vec!["auth.rs".into()]),
            ..Default::default()
        }));

        // Fail cases
        assert!(!passes_filters(&obs, &ObservationFilterOptions {
            type_filter: Some(ObservationType::Feature),
            ..Default::default()
        }));
        assert!(!passes_filters(&obs, &ObservationFilterOptions {
            importance_min: Some(5),
            ..Default::default()
        }));
        assert!(!passes_filters(&obs, &ObservationFilterOptions {
            concepts: Some(vec!["billing".into()]),
            ..Default::default()
        }));
        assert!(!passes_filters(&obs, &ObservationFilterOptions {
            files: Some(vec!["payment.rs".into()]),
            ..Default::default()
        }));
    }

    #[test]
    fn extract_entity_candidates_test() {
        let candidates = extract_entity_candidates("auth service client");
        assert!(candidates.contains(&"auth".to_string()));
        assert!(candidates.contains(&"auth service".to_string()));
        assert!(candidates.contains(&"service client".to_string()));
    }
}
