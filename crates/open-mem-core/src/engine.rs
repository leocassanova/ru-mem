// open-mem (Rust) - DefaultMemoryEngine. Mirrors src/core/memory-engine.ts.
// ingest/process are real here (daemon queue worker calls process_pending).

use crate::agents_md::{clean_folder_context, purge_folder_context, rebuild_folder_context};
use crate::ai::AiClient;
use crate::config::OpenMemConfig;
use crate::context::{build_compact_context, build_context_string, ContextBuilderConfig};
use crate::privacy::{redact_sensitive, strip_private_blocks};
use crate::prompts::{estimate_tokens, parse_observation_response, ConflictCandidate, ConflictEvaluation};
use crate::repos::{ConfigAuditRepo, EntityRepo, MaintenanceHistoryRepo, ObservationRepo, PendingRepo, SessionRepo, SummaryRepo};
use crate::search::SearchOrchestrator;
use crate::types::*;
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

pub struct DefaultMemoryEngine {
    pub observations: ObservationRepo,
    pub sessions: SessionRepo,
    pub summaries: SummaryRepo,
    pub pending: PendingRepo,
    pub entities: EntityRepo,
    pub config_audit: ConfigAuditRepo,
    pub maintenance: MaintenanceHistoryRepo,
    pub search: SearchOrchestrator,
    pub ai: AiClient,
    pub config: OpenMemConfig,
    pub project_path: String,
}

pub struct SaveInput {
    pub session_id: String,
    pub title: String,
    pub typ: ObservationType,
    pub narrative: String,
    pub concepts: Vec<String>,
    pub files: Vec<String>,
    pub importance: i64,
    pub scope: Option<String>,
}
impl Default for SaveInput {
    fn default() -> Self { Self { session_id: "mcp".into(), title: String::new(), typ: ObservationType::Discovery, narrative: String::new(), concepts: vec![], files: vec![], importance: 3, scope: None } }
}

#[derive(Default, Clone)]
pub struct UpdatePatchJson {
    pub id: String,
    pub title: Option<String>,
    pub narrative: Option<String>,
    pub typ: Option<ObservationType>,
    pub concepts: Option<Vec<String>>,
    pub importance: Option<i64>,
    pub subtitle: Option<String>,
    pub facts: Option<Vec<String>>,
    pub files_read: Option<Vec<String>>,
    pub files_modified: Option<Vec<String>>,
}

impl DefaultMemoryEngine {
    pub fn new(cfg: OpenMemConfig, project_path: PathBuf, db: Arc<crate::db::Database>) -> Self {
        let observations = ObservationRepo::new(db.clone());
        let proj = project_path.to_string_lossy().to_string();
        Self {
            search: SearchOrchestrator::new(observations.clone(), cfg.clone()),
            ai: AiClient::new(cfg.clone()),
            observations,
            sessions: SessionRepo::new(db.clone()),
            summaries: SummaryRepo::new(db.clone()),
            pending: PendingRepo::new(db.clone()),
            entities: EntityRepo::new(db.clone()),
            config_audit: ConfigAuditRepo::new(db.clone()),
            maintenance: MaintenanceHistoryRepo::new(db),
            config: cfg,
            project_path: proj,
        }
    }
    pub fn proj(&self) -> &str { &self.project_path }
    fn now() -> String { chrono::Utc::now().to_rfc3339() }
    pub fn now_pub() -> String { Self::now() }

    pub fn ingest(&self, session_id: &str, tool_name: &str, output: &str, call_id: &str) -> Result<()> {
        let lower = tool_name.to_lowercase();
        if self.config.ignored_tools.iter().any(|t| t.eq_ignore_ascii_case(tool_name)) { return Ok(()); }
        if (output.chars().count() as i64) < self.config.min_output_length { return Ok(()); }
        let stripped = strip_private_blocks(output, "[PRIVATE]");
        let redacted = redact_sensitive(&stripped, &self.config.sensitive_patterns, "[REDACTED]");
        let _ = lower;
        self.sessions.get_or_create(session_id, self.proj())?;
        self.pending.create(&PendingMessage {
            id: uuid::Uuid::new_v4().to_string(), session_id: session_id.into(),
            tool_name: tool_name.into(), tool_output: redacted, call_id: call_id.into(),
            created_at: Self::now(), status: "pending".into(), retry_count: 0, error: None,
        })?;
        Ok(())
    }

    pub async fn process_pending(&self, session_id: Option<&str>) -> Result<i64> {
        // pending repo has no session filter; get batch then filter in memory (batch small).
        let limit = self.config.batch_size.max(1);
        let all = self.pending.get_pending(limit * 10)?;
        let mut todo: Vec<_> = all.into_iter().filter(|p| session_id.map(|s| s == p.session_id).unwrap_or(true)).take(limit as usize).collect();
        if todo.is_empty() { return Ok(0); }
        let mut processed = 0i64;
        let mut touched_sessions: Vec<String> = Vec::new();
        for p in todo.drain(..) {
            let _ = self.pending.mark_processing(&p.id);
            let parsed = match self.ai.compress(&p.tool_name, &p.tool_output, None).await {
                Some(v) => v,
                None => self.ai.create_fallback_observation(&p.tool_name, &p.tool_output),
            };
            let dt = parsed.discovery_tokens;
            let imp = parsed.importance.unwrap_or(3).clamp(1, 5);
            let mut obs = Observation {
                id: uuid::Uuid::new_v4().to_string(), session_id: p.session_id.clone(),
                scope: Some("project".into()), typ: parsed.typ, title: parsed.title, subtitle: parsed.subtitle,
                facts: parsed.facts, narrative: parsed.narrative, concepts: parsed.concepts,
                files_read: parsed.files_read, files_modified: parsed.files_modified,
                raw_tool_output: p.tool_output.clone(), tool_name: p.tool_name.clone(),
                created_at: Self::now(), token_count: 0,
                discovery_tokens: dt.unwrap_or_else(|| estimate_tokens(&p.tool_output)),
                importance: imp,
                revision_of: None, deleted_at: None, superseded_by: None, superseded_at: None,
            };
            obs.token_count = estimate_tokens(&format!("{} {}", obs.title, obs.narrative));
            // Dedup / conflict resolution (best-effort, mirrors queue/processor.ts):
            // failure never blocks creation. Gate = embeddings active (upstream: embeddingModel).
            let mut skip_duplicate = false;
            let mut supersedes_id: Option<String> = None;
            if self.config.embedding_enabled || self.config.embedding_provider.is_some() {
                if let Ok(decision) = self.dedup_decision(&obs).await {
                    match decision {
                        DedupOutcome::Skip => { skip_duplicate = true; }
                        DedupOutcome::Supersede(id) => { supersedes_id = Some(id); }
                        DedupOutcome::Create => {}
                    }
                }
            }
            if skip_duplicate {
                let _ = self.pending.mark_completed(&p.id);
                processed += 1;
                if !touched_sessions.contains(&p.session_id) { touched_sessions.push(p.session_id.clone()); }
                continue;
            }
            match self.observations.create(&obs) {
                Ok(()) => {
                    self.search.embed_and_store(&obs.id, &format!("{} {} {}", obs.title, obs.narrative, obs.facts.join(" ")));
                    if let Some(old_id) = &supersedes_id {
                        if let Err(e) = self.observations.mark_superseded(old_id, &obs.id) {
                            tracing::warn!("[open-mem] failed to supersede {old_id} with {}: {e}", obs.id);
                        }
                    }
                    // Entity extraction (knowledge graph) — best-effort, mirrors
                    // queue/processor.ts: failure must NOT block creation.
                    if self.config.entity_extraction_enabled && self.ai.is_available() {
                        let extraction_obs = crate::prompts::EntityExtractionObservation {
                            title: obs.title.clone(),
                            typ: obs.typ.to_string(),
                            narrative: obs.narrative.clone(),
                            facts: obs.facts.clone(),
                            concepts: obs.concepts.clone(),
                            files_read: obs.files_read.clone(),
                            files_modified: obs.files_modified.clone(),
                        };
                        if let Some((entities, relations)) = self.ai.extract_entities(&extraction_obs).await {
                            if let Err(e) = crate::search::persist_entities(&self.entities, &obs.id, &entities, &relations) {
                                tracing::warn!("[open-mem] entity persist failed for {}: {e}", obs.id);
                            }
                        }
                    }
                    let _ = self.pending.mark_completed(&p.id);
                    processed += 1;
                    if !touched_sessions.contains(&p.session_id) { touched_sessions.push(p.session_id.clone()); }
                }
                Err(e) => { let _ = self.pending.mark_failed(&p.id, &e.to_string()); }
            }
        }
        for sid in touched_sessions { self.summarize_session(&sid).await; }
        Ok(processed)
    }

    /// Dedup/conflict decision for a not-yet-created observation.
    /// Caller treats any Err as "create" (failure never blocks creation).
    async fn dedup_decision(&self, obs: &Observation) -> Result<DedupOutcome> {
        let dims = self.config.embedding_dimensions.unwrap_or(512) as usize;
        let text = crate::search::prepare_observation_text(&obs.title, &obs.narrative, &obs.concepts);
        let embedding = crate::search::local_embed(&text, dims);
        let mut similar = self.observations.find_similar(self.proj(), &embedding, obs.typ)?;
        similar.retain(|(id, _)| id != &obs.id);
        similar.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

        let conflict_ai = self.config.conflict_resolution_enabled && self.ai.is_available();
        if !conflict_ai {
            // Simple dedup (upstream: findSimilar(0.92, 1) nonempty -> skip).
            if similar.first().map(|(_, sim)| *sim >= 0.92).unwrap_or(false) {
                return Ok(DedupOutcome::Skip);
            }
            return Ok(DedupOutcome::Create);
        }

        let band_low = self.config.conflict_similarity_band_low;
        let band_high = self.config.conflict_similarity_band_high;
        match conflict_decision(&similar, band_low, band_high) {
            ConflictDecision::SkipExact(_) => Ok(DedupOutcome::Skip),
            ConflictDecision::None => Ok(DedupOutcome::Create),
            ConflictDecision::GrayZone(ids) => {
                let mut candidates: Vec<ConflictCandidate> = Vec::new();
                for id in &ids {
                    if let Ok(Some(o)) = self.observations.get_by_id(id) {
                        candidates.push(ConflictCandidate {
                            id: o.id,
                            title: o.title,
                            narrative: o.narrative,
                            concepts: o.concepts,
                            typ: o.typ.as_str().to_string(),
                        });
                    }
                }
                if candidates.is_empty() {
                    return Ok(DedupOutcome::Create);
                }
                let eval: Option<ConflictEvaluation> = self.ai.evaluate_conflict(
                    &obs.title, &obs.narrative, &obs.concepts, obs.typ.as_str(), &candidates,
                ).await;
                match eval {
                    Some(ev) if ev.outcome == "duplicate" => Ok(DedupOutcome::Skip),
                    Some(ev) if ev.outcome == "update" => {
                        Ok(DedupOutcome::Supersede(ev.supersedes_id.unwrap_or_default()))
                    }
                    _ => Ok(DedupOutcome::Create),
                }
            }
        }
    }

    async fn summarize_session(&self, sid: &str) {
        // best effort: fold session observations (active) via list_by_project session filter
        let obs = match self.observations.list_by_project(self.proj(), 10000, 0, None, Some("current"), Some(sid)) {
            Ok(v) => v, Err(_) => return,
        };
        if obs.is_empty() { return; }
        let tuples: Vec<(String,String,String)> = obs.iter().map(|o| (o.typ.as_str().to_string(), o.title.clone(), o.narrative.clone())).collect();
        let parsed = self.ai.summarize(&tuples, sid).await;
        let (summary, kd, fm, concepts, req, inv, lea, comp, next) = match parsed {
            Some(p) => (p.summary, p.key_decisions, p.files_modified, p.concepts, p.request, p.investigated, p.learned, p.completed, p.next_steps),
            None => {
                let titles: Vec<String> = obs.iter().map(|o| o.title.clone()).collect();
                (format!("Session with {} observations: {}", obs.len(), titles.join("; ")), vec![], vec![], vec![], None, None, None, None, None)
            }
        };
        let s = SessionSummary {
            id: uuid::Uuid::new_v4().to_string(), session_id: sid.into(), summary: summary.clone(),
            key_decisions: kd, files_modified: fm, concepts, created_at: Self::now(),
            token_count: estimate_tokens(&summary), request: req, investigated: inv, learned: lea, completed: comp, next_steps: next,
        };
        let _ = self.summaries.upsert(&s);
    }

    pub async fn search(&self, q: &SearchQuery) -> Result<Vec<SearchResult>> {
        let mut res = self.search.search(q, self.proj()).await?;
        // TS orchestrator also filters; apply post-filters if present and not already in FTS leg.
        if let Some(min) = q.importance_min { res.retain(|r| r.observation.importance >= min); }
        if let Some(max) = q.importance_max { res.retain(|r| r.observation.importance <= max); }
        if let Some(after) = &q.created_after { res.retain(|r| &r.observation.created_at >= after); }
        if let Some(before) = &q.created_before { res.retain(|r| &r.observation.created_at <= before); }
        if let Some(concepts) = &q.concepts { if !concepts.is_empty() { res.retain(|r| concepts.iter().any(|c| r.observation.concepts.iter().any(|x| x.eq_ignore_ascii_case(c)))); } }
        if let Some(files) = &q.files { if !files.is_empty() { res.retain(|r| files.iter().any(|f| r.observation.files_modified.iter().chain(r.observation.files_read.iter()).any(|x| x == f))); } }
        Ok(res)
    }

    pub fn recall(&self, ids: &[String], limit: i64) -> Result<Vec<Observation>> {
        let mut out = Vec::new();
        for id in ids.iter().take(limit.max(0) as usize) {
            if let Some(o) = self.observations.get_by_id(id)? { out.push(o); }
        }
        Ok(out)
    }

    pub fn get_observation(&self, id: &str) -> Result<Option<Observation>> { self.observations.get_by_id(id) }

    pub fn save(&self, input: SaveInput) -> Result<Option<Observation>> {
        let scope = input.scope.as_deref().unwrap_or("project");
        if scope == "user" {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            let user_db_path = PathBuf::from(home).join(".config").join("open-mem").join("user-memory.db");
            if let Some(parent) = user_db_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let user_db = crate::user_memory::UserMemoryDatabase::new(&user_db_path)?;
            let user_repo = crate::user_memory::UserObservationRepo::new(user_db.db);
            let dummy_obs = Observation {
                id: uuid::Uuid::new_v4().to_string(),
                session_id: input.session_id.clone(),
                scope: Some("user".into()),
                typ: input.typ,
                title: input.title.clone(),
                subtitle: String::new(),
                facts: vec![],
                narrative: input.narrative.clone(),
                concepts: input.concepts,
                files_read: vec![],
                files_modified: input.files,
                raw_tool_output: format!("[Manual save] {}", input.narrative),
                tool_name: "mem-create".into(),
                created_at: Self::now(),
                token_count: estimate_tokens(&format!("{} {}", input.title, input.narrative)),
                discovery_tokens: 0,
                importance: input.importance.clamp(1,5),
                revision_of: None,
                deleted_at: None,
                superseded_by: None,
                superseded_at: None,
            };
            user_repo.create(&dummy_obs, self.proj())?;
            return Ok(Some(dummy_obs));
        }
        self.sessions.get_or_create(&input.session_id, self.proj())?;
        let obs = Observation {
            id: uuid::Uuid::new_v4().to_string(), session_id: input.session_id.clone(), scope: Some("project".into()),
            typ: input.typ, title: input.title.clone(), subtitle: String::new(), facts: vec![],
            narrative: input.narrative.clone(), concepts: input.concepts, files_read: vec![], files_modified: input.files,
            raw_tool_output: format!("[Manual save] {}", input.narrative), tool_name: "mem-create".into(),
            created_at: Self::now(), token_count: estimate_tokens(&format!("{} {}", input.title, input.narrative)),
            discovery_tokens: 0, importance: input.importance.clamp(1,5), revision_of: None, deleted_at: None, superseded_by: None, superseded_at: None,
        };
        self.observations.create(&obs)?;
        self.search.embed_and_store(&obs.id, &format!("{} {}", obs.title, obs.narrative));
        Ok(Some(obs))
    }

    pub fn timeline(&self, limit: i64, session_id: Option<&str>, anchor: Option<&str>, depth_before: i64, depth_after: i64) -> Result<Vec<TimelineResultJson>> {
        if let Some(a) = anchor {
            let anchor_obs = match self.observations.get_by_id(a)? { Some(o) => o, None => return Ok(vec![]) };
            let all = self.observations.list_by_project(self.proj(), 10000, 0, None, Some("current"), None)?;
            let mut sorted = all; sorted.sort_by(|x,y| x.created_at.cmp(&y.created_at));
            let pos = sorted.iter().position(|o| o.id == a).unwrap_or(0);
            let start = pos.saturating_sub(depth_before.max(0) as usize);
            let end = (pos + depth_after.max(0) as usize + 1).min(sorted.len());
            let slice: Vec<Observation> = sorted[start..end].to_vec();
            let sess = self.sessions.get_by_id(&anchor_obs.session_id)?.unwrap_or(Session {
                id: anchor_obs.session_id.clone(), project_path: self.proj().into(), started_at: anchor_obs.created_at.clone(),
                ended_at: None, status: "completed".into(), observation_count: 0, summary_id: None,
            });
            return Ok(vec![TimelineResultJson { session: sess, summary: None, observations: slice }]);
        }
        if let Some(sid) = session_id {
            let sess = match self.sessions.get_by_id(sid)? { Some(s) => s, None => return Ok(vec![]) };
            let summary = self.summaries.get_by_session_id(sid)?;
            let obs = self.observations.list_by_project(self.proj(), 10000, 0, None, Some("current"), Some(sid))?;
            let mut obs = obs; obs.sort_by(|x,y| x.created_at.cmp(&y.created_at));
            return Ok(vec![TimelineResultJson { session: sess, summary, observations: obs }]);
        }
        let recent = self.sessions.get_recent(self.proj(), limit)?;
        let mut out = Vec::new();
        for s in recent { out.push(TimelineResultJson { session: s.clone(), summary: self.summaries.get_by_session_id(&s.id)?, observations: vec![] }); }
        Ok(out)
    }

    pub fn update(&self, patch: &UpdatePatchJson) -> Result<Option<Observation>> {
        let existing = match self.observations.get_by_id(&patch.id)? { Some(o) => o, None => return Ok(None) };
        let sess = self.sessions.get_by_id(&existing.session_id)?;
        if sess.as_ref().map(|s| s.project_path.as_str()) != Some(self.proj()) { return Ok(None); }
        let mut rev = existing.clone();
        rev.id = uuid::Uuid::new_v4().to_string();
        rev.tool_name = "mem-revise".into();
        rev.created_at = Self::now();
        rev.revision_of = Some(existing.id.clone());
        rev.superseded_by = None; rev.superseded_at = None; rev.deleted_at = None;
        if let Some(v) = &patch.title { rev.title = v.clone(); }
        if let Some(v) = &patch.narrative { rev.narrative = v.clone(); }
        if let Some(v) = patch.typ { rev.typ = v; }
        if let Some(v) = &patch.concepts { rev.concepts = v.clone(); }
        if let Some(v) = patch.importance { rev.importance = v.clamp(1,5); }
        if let Some(v) = &patch.subtitle { rev.subtitle = v.clone(); }
        if let Some(v) = &patch.facts { rev.facts = v.clone(); }
        if let Some(v) = &patch.files_read { rev.files_read = v.clone(); }
        if let Some(v) = &patch.files_modified { rev.files_modified = v.clone(); }
        self.observations.create(&rev)?;
        self.observations.mark_superseded(&existing.id, &rev.id)?;
        self.search.embed_and_store(&rev.id, &format!("{} {}", rev.title, rev.narrative));
        Ok(Some(rev))
    }
    pub fn delete(&self, ids: &[String]) -> Result<i64> {
        let mut n = 0i64;
        for id in ids {
            let ex = match self.observations.get_by_id(id)? { Some(o) => o, None => continue };
            let sess = self.sessions.get_by_id(&ex.session_id)?;
            if sess.as_ref().map(|s| s.project_path.as_str()) != Some(self.proj()) { continue; }
            if self.observations.tombstone(id)? > 0 { n += 1; }
        }
        Ok(n)
    }
    pub fn list_observations(&self, limit: i64, offset: i64, typ: Option<ObservationType>, session_id: Option<&str>, state: Option<&str>) -> Result<Vec<Observation>> {
        self.observations.list_by_project(self.proj(), limit, offset, typ, state, session_id)
    }
    pub fn list_sessions(&self, limit: i64) -> Result<Vec<Session>> { self.sessions.get_recent(self.proj(), limit) }
    pub fn get_session(&self, id: &str) -> Result<Option<TimelineResultJson>> {
        let sess = match self.sessions.get_by_id(id)? { Some(s) => s, None => return Ok(None) };
        Ok(Some(TimelineResultJson { summary: self.summaries.get_by_session_id(id)?, observations: self.observations.list_by_project(self.proj(), 10000, 0, None, Some("current"), Some(id))?, session: sess }))
    }
    pub fn stats(&self) -> Result<serde_json::Value> {
        let idx = self.observations.get_index(self.proj(), 10000)?;
        let total: i64 = self.observations.count_active(self.proj()).unwrap_or(idx.len() as i64);
        let mut tc = 0i64; let mut dt = 0i64; let mut brk: HashMap<String,i64> = HashMap::new();
        for e in &idx { tc += e.token_count; dt += e.discovery_tokens; *brk.entry(e.typ.as_str().to_string()).or_insert(0) += 1; }
        let sessions = self.sessions.get_recent(self.proj(), 100000).map(|v| v.len() as i64).unwrap_or(0);
        Ok(serde_json::json!({"totalObservations": total, "totalSessions": sessions, "totalTokensSaved": dt-tc, "averageObservationSize": if idx.is_empty(){0}else{tc/(idx.len() as i64)}, "typeBreakdown": brk}))
    }
    pub fn get_lineage(&self, id: &str) -> Result<Option<Vec<serde_json::Value>>> {
        let anchor = match self.observations.get_by_id_including_archived(id)? { Some(o) => o, None => return Ok(None) };
        let mut root = anchor.clone(); let mut seen: HashSet<String> = HashSet::new(); seen.insert(anchor.id.clone());
        let mut hops = 0;
        while let Some(prev_id) = root.revision_of.clone() {
            if hops >= 256 { break; }
            let prev = match self.observations.get_by_id_including_archived(&prev_id)? { Some(o) => o, None => break };
            if !seen.insert(prev.id.clone()) { break; }
            root = prev; hops += 1;
        }
        let mut chain = Vec::new(); let mut seen2: HashSet<String> = HashSet::new(); let mut cur: Option<Observation> = Some(root); let mut h = 0;
        while let Some(c) = cur {
            if !seen2.insert(c.id.clone()) || h >= 256 { break; }
            let state = if c.deleted_at.is_some() { "tombstoned" } else if c.superseded_by.is_some() { "superseded" } else { "current" };
            chain.push(serde_json::json!({"id":c.id,"revisionOf":c.revision_of,"supersededBy":c.superseded_by,"supersededAt":c.superseded_at,"deletedAt":c.deleted_at,"state":state,"observation":serde_json::to_value(&c)?}));
            cur = match &c.superseded_by { Some(nid) => self.observations.get_by_id_including_archived(nid)?, None => None };
            h += 1;
        }
        Ok(Some(chain))
    }
    pub fn get_revision_diff(&self, id: &str, against_id: &str) -> Result<Option<RevisionDiff>> {
        let cur = match self.observations.get_by_id_including_archived(id)? { Some(o) => o, None => return Ok(None) };
        let ag = match self.observations.get_by_id_including_archived(against_id)? { Some(o) => o, None => return Ok(None) };
        let mut fields = Vec::new();
        macro_rules! cmp { ($name:expr, $b:expr, $a:expr) => { if $b != $a { fields.push(ChangedField{ field:$name.into(), before:serde_json::to_value(&$b)?, after:serde_json::to_value(&$a)? }); } } }
        cmp!("title", ag.title, cur.title); cmp!("subtitle", ag.subtitle, cur.subtitle); cmp!("narrative", ag.narrative, cur.narrative);
        cmp!("type", ag.typ.as_str(), cur.typ.as_str()); cmp!("facts", ag.facts, cur.facts); cmp!("concepts", ag.concepts, cur.concepts);
        cmp!("filesRead", ag.files_read, cur.files_read); cmp!("filesModified", ag.files_modified, cur.files_modified); cmp!("importance", ag.importance, cur.importance);
        let summary = if fields.is_empty() { "No material changes between revisions.".into() } else { format!("Changed {} field{}: {}.", fields.len(), if fields.len()==1{""}else{"s"}, fields.iter().map(|f|f.field.clone()).collect::<Vec<_>>().join(", ")) };
        Ok(Some(RevisionDiff{ from_id: against_id.into(), to_id: id.into(), summary, changed_fields: fields }))
    }
    pub fn export_project(&self, typ: Option<ObservationType>, limit: Option<i64>) -> Result<serde_json::Value> {
        let mut all = self.observations.list_by_project(self.proj(), 100000, 0, typ, Some("current"), None)?;
        all.sort_by(|a,b| a.created_at.cmp(&b.created_at));
        if let Some(l) = limit { if l >= 0 && (l as usize) < all.len() { all.truncate(l as usize); } }
        let obs_json: Vec<serde_json::Value> = all.iter().map(|o| { let mut v = serde_json::to_value(o).unwrap_or(serde_json::Value::Null); if let serde_json::Value::Object(m) = &mut v { m.remove("rawToolOutput"); } v }).collect();
        let sessions = self.sessions.get_recent(self.proj(), 100000)?;
        let mut summaries = Vec::new();
        for s in &sessions { if let Some(sm) = self.summaries.get_by_session_id(&s.id)? { summaries.push(serde_json::to_value(sm)?); } }
        Ok(serde_json::json!({"version":1,"exportedAt":Self::now(),"project":self.proj(),"observations":obs_json,"summaries":summaries}))
    }
    pub fn import_payload(&self, payload: &str, overwrite: bool) -> Result<(i64,i64)> {
        let data: serde_json::Value = serde_json::from_str(payload).map_err(|_| anyhow::anyhow!("Invalid JSON payload."))?;
        if data.get("version").and_then(|v| v.as_i64()) != Some(1) || data.get("observations").and_then(|v| v.as_array()).is_none() { anyhow::bail!("Unsupported export format."); }
        let arr = data["observations"].as_array().unwrap().clone();
        let (mut imported, mut skipped) = (0i64, 0i64);
        for raw in &arr {
            let id = raw.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if id.is_empty() { skipped += 1; continue; }
            let existing = self.observations.get_by_id(&id)?;
            if existing.is_some() && !overwrite { skipped += 1; continue; }
            if existing.is_some() && overwrite { let _ = self.observations.tombstone(&id); }
            let sid = raw.get("sessionId").and_then(|v| v.as_str()).unwrap_or("imported").to_string();
            self.sessions.get_or_create(&sid, self.proj())?;
            let obs: Observation = serde_json::from_value(serde_json::json!({
                "id": id, "sessionId": sid,
                "scope": raw.get("scope").cloned().unwrap_or(serde_json::json!("project")),
                "type": raw.get("type").cloned().unwrap_or(serde_json::json!("discovery")),
                "title": raw.get("title").cloned().unwrap_or(serde_json::json!("Untitled")),
                "subtitle": raw.get("subtitle").cloned().unwrap_or(serde_json::json!("")),
                "facts": raw.get("facts").cloned().unwrap_or(serde_json::json!([])),
                "narrative": raw.get("narrative").cloned().unwrap_or(serde_json::json!("")),
                "concepts": raw.get("concepts").cloned().unwrap_or(serde_json::json!([])),
                "filesRead": raw.get("filesRead").cloned().unwrap_or(serde_json::json!([])),
                "filesModified": raw.get("filesModified").cloned().unwrap_or(serde_json::json!([])),
                "rawToolOutput": raw.get("rawToolOutput").cloned().unwrap_or(serde_json::json!("")),
                "toolName": raw.get("toolName").cloned().unwrap_or(serde_json::json!("unknown")),
                "createdAt": raw.get("createdAt").cloned().unwrap_or(serde_json::json!(Self::now())),
                "tokenCount": raw.get("tokenCount").cloned().unwrap_or(serde_json::json!(0)),
                "discoveryTokens": raw.get("discoveryTokens").cloned().unwrap_or(serde_json::json!(0)),
                "importance": raw.get("importance").cloned().unwrap_or(serde_json::json!(3)),
                "revisionOf": raw.get("revisionOf").cloned().unwrap_or(serde_json::Value::Null),
                "deletedAt": raw.get("deletedAt").cloned().unwrap_or(serde_json::Value::Null),
                "supersededBy": raw.get("supersededBy").cloned().unwrap_or(serde_json::Value::Null),
                "supersededAt": raw.get("supersededAt").cloned().unwrap_or(serde_json::Value::Null),
            })).map_err(|e| anyhow::anyhow!("invalid observation: {e}"))?;
            // importObservation in TS inserts even superseded; create() does same (direct insert).
            self.observations.create(&obs)?;
            imported += 1;
        }
        if let Some(sums) = data.get("summaries").and_then(|v| v.as_array()) {
            for raw in sums {
                let sid = match raw.get("sessionId").and_then(|v| v.as_str()) { Some(s) => s.to_string(), None => continue };
                if self.summaries.get_by_session_id(&sid)?.is_some() { continue; }
                if let Ok(sm) = serde_json::from_value::<SessionSummary>(raw.clone()) {
                    self.sessions.get_or_create(&sid, self.proj())?;
                    let _ = self.summaries.upsert(&sm);
                }
            }
        }
        Ok((imported, skipped))
    }
    pub fn build_context(&self, mode: &str) -> Result<String> {
        if !self.config.context_injection_enabled && mode != "compaction" { return Ok(String::new()); }
        let recent = self.sessions.get_recent(self.proj(), 5)?;
        let mut summaries: Vec<SessionSummary> = Vec::new();
        for s in &recent { if s.summary_id.is_some() { if let Some(sm) = self.summaries.get_by_session_id(&s.id)? { summaries.push(sm); } } }
        let index = self.observations.get_index(self.proj(), self.config.max_observations)?;
        let bcfg = ContextBuilderConfig::from_config(&self.config);
        if mode == "compaction" { return Ok(build_compact_context(&index, &bcfg, self.config.max_context_tokens)); }
        let mut full: Vec<Observation> = Vec::new();
        for e in index.iter().take(self.config.context_full_observation_count.max(0) as usize) { if let Some(o) = self.observations.get_by_id(&e.id)? { full.push(o); } }
        Ok(build_context_string(&index, &full, &summaries, &bcfg, self.config.max_context_tokens))
    }
    pub fn guide(&self) -> String {
        ["# open-mem Workflow Guide","","## Reading Memories","1. `mem-find` — Search by query (returns IDs + summaries)","2. `mem-history` — Browse session timeline and summaries","3. `mem-get` — Fetch full details by ID (from find/history results)","","## When to Save (`mem-create`)","Save when the information is **stable, reusable, and non-obvious**:","- Architectural decisions + rationale (\"chose X over Y because...\")","- Non-obvious gotchas or workarounds discovered","- User preferences and conventions","- Cross-session plans or migration progress","- Environment constraints (\"Bedrock requires tool names matching [a-zA-Z0-9_-]+\")","","## When NOT to Save","Auto-capture already handles tool executions. Don't manually save:","- Ephemeral logs or one-off command outputs","- Information already visible in code or config files","- Routine file reads or edits (auto-captured)","","## Memory Types","- `decision` — Architectural choices with rationale","- `discovery` — Non-obvious findings, gotchas, constraints","- `bugfix` — Bug root causes and fixes","- `feature` — Feature implementations and design notes","- `refactor` — Refactoring rationale and approach","- `change` — General changes worth remembering","","## Editing & Cleanup","- `mem-revise` — Update outdated memories with new revisions","- `mem-remove` — Tombstone obsolete or incorrect memories","","## Privacy","Wrap sensitive content in `<private>` tags to exclude from memory.","","## Transfer","- `mem-export` — Backup/portability as JSON","- `mem-import` — Restore from JSON export"].join("\n")
    }
    pub fn health(&self) -> serde_json::Value {
        let pending = self.pending.count_pending().unwrap_or(0);
        serde_json::json!({"status":"ok","timestamp":Self::now(),"components":{"database":{"status":"ok"},"search":{"status":"ok"},"config":{"status":"ok"},"queue":{"status":"ok","pending":pending}}})
    }
    pub fn metrics(&self) -> Result<serde_json::Value> {
        let s = self.stats()?;
        Ok(serde_json::json!({"timestamp":Self::now(),"memory":{"totalObservations":s["totalObservations"],"totalSessions":s["totalSessions"],"totalTokensSaved":s["totalTokensSaved"],"averageObservationSize":s["averageObservationSize"]}}))
    }
    pub fn platforms(&self) -> serde_json::Value {
        serde_json::json!({"name":"open-mem","provider":self.config.provider,"dashboardEnabled":self.config.dashboard_enabled,"vectorEnabled":self.config.embedding_enabled})
    }
    pub fn adapter_statuses(&self) -> Vec<AdapterStatus> {
        let mk = |name: &str, ver: &str, en: bool, caps: Vec<(&str,bool)>| AdapterStatus { name: name.into(), version: ver.into(), enabled: en, capabilities: caps.into_iter().map(|(k,v)| (k.to_string(), v)).collect() };
        vec![
            mk("opencode","1.0",true, vec![("nativeSessionLifecycle",true),("nativeToolCapture",true),("nativeChatCapture",true),("emulatedIdleFlush",false)]),
            mk("claude-code","0.1",false, vec![("nativeSessionLifecycle",true),("nativeToolCapture",true),("nativeChatCapture",true),("emulatedIdleFlush",true)]),
            mk("cursor","0.1",false, vec![("nativeSessionLifecycle",false),("nativeToolCapture",true),("nativeChatCapture",true),("emulatedIdleFlush",true)]),
        ]
    }
    pub fn compress_with_generated(&self, session_id: &str, tool_name: &str, tool_output: &str, generated: &str) -> Result<Option<Observation>> {
        let parsed = match parse_observation_response(generated) { Some(p) => p, None => return Ok(None) };
        self.sessions.get_or_create(session_id, self.proj())?;
        let obs = Observation {
            id: uuid::Uuid::new_v4().to_string(), session_id: session_id.into(), scope: Some("project".into()),
            typ: parsed.typ, title: parsed.title, subtitle: parsed.subtitle, facts: parsed.facts,
            narrative: parsed.narrative, concepts: parsed.concepts, files_read: parsed.files_read, files_modified: parsed.files_modified,
            raw_tool_output: tool_output.into(), tool_name: tool_name.into(), created_at: Self::now(), token_count: 0,
            discovery_tokens: parsed.discovery_tokens.unwrap_or_else(|| estimate_tokens(tool_output)),
            importance: parsed.importance.unwrap_or(3).clamp(1,5), revision_of: None, deleted_at: None, superseded_by: None, superseded_at: None,
        };
        let mut obs = obs; obs.token_count = estimate_tokens(&format!("{} {}", obs.title, obs.narrative));
        self.observations.create(&obs)?;
        self.search.embed_and_store(&obs.id, &format!("{} {}", obs.title, obs.narrative));
        Ok(Some(obs))
    }
    pub fn maintain_folder_context(&self, action: &str, dry_run: bool) -> Result<serde_json::Value> {
        let proj = std::path::Path::new(self.proj());
        let fname = self.config.folder_context_filename.clone();
        let result = match action {
            "purge" => { let v = purge_folder_context(proj, &fname); serde_json::json!({"action":"purge","dryRun":false,"deleted":v["deleted"],"files":v["files"]}) }
            "rebuild" => {
                let all = self.observations.list_by_project(self.proj(), 100000, 0, None, Some("current"), None)?;
                let v = rebuild_folder_context(proj, &all, self.config.folder_context_max_depth, &self.config.folder_context_mode, &fname, dry_run);
                serde_json::json!({"action":"rebuild","dryRun":dry_run,"observations":v["observations"],"filesTouched":v["filesTouched"]})
            }
            _ => { let v = clean_folder_context(proj, &fname, dry_run); serde_json::json!({"action":"clean","dryRun":dry_run,"files":v["files"],"changed":v["changed"]}) }
        };
        let item = MaintenanceHistoryItem { id: uuid::Uuid::new_v4().to_string(), timestamp: Self::now(), action: action.into(), dry_run, result: result.clone() };
        let _ = self.maintenance.append(&item);
        Ok(result)
    }
    pub fn config_audit_timeline(&self) -> Result<Vec<ConfigAuditEvent>> { self.config_audit.list(100) }
    pub fn track_config_audit(&self, patch: serde_json::Value, previous: serde_json::Value, source: &str) -> Result<ConfigAuditEvent> {
        let ev = ConfigAuditEvent { id: format!("{}-{}", source, uuid::Uuid::new_v4()), timestamp: Self::now(), patch, previous_values: previous, source: source.into() };
        self.config_audit.append(&ev)?;
        Ok(ev)
    }
    pub fn rollback_config(&self, event_id: &str) -> Result<Option<ConfigAuditEvent>> {
        let ev = match self.config_audit.get_by_id(event_id)? { Some(e) => e, None => return Ok(None) };
        if !ev.previous_values.is_object() { return Ok(None); }
        // Persist rollback patch to .open-mem/config.json (merge previousValues shallowly).
        let cfg_path = std::path::Path::new(self.proj()).join(".open-mem").join("config.json");
        let mut cur: serde_json::Value = std::fs::read_to_string(&cfg_path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(serde_json::json!({}));
        if let (serde_json::Value::Object(cm), serde_json::Value::Object(pm)) = (&mut cur, &ev.previous_values) {
            for (k,v) in pm { cm.insert(k.clone(), v.clone()); }
        }
        if let Some(parent) = cfg_path.parent() { let _ = std::fs::create_dir_all(parent); }
        if let Err(e) = std::fs::write(&cfg_path, serde_json::to_string_pretty(&cur)?) {
            let fail = ConfigAuditEvent { id: format!("rollback-failed-{}", uuid::Uuid::new_v4()), timestamp: Self::now(), patch: ev.previous_values.clone(), previous_values: ev.patch.clone(), source: "rollback-failed".into() };
            let _ = self.config_audit.append(&fail);
            anyhow::bail!("rollback failed: {e}");
        }
        let rb = ConfigAuditEvent { id: format!("rollback-{}", uuid::Uuid::new_v4()), timestamp: Self::now(), patch: ev.previous_values.clone(), previous_values: ev.patch.clone(), source: "rollback".into() };
        self.config_audit.append(&rb)?;
        Ok(Some(rb))
    }
    pub fn maintenance_history(&self) -> Result<Vec<MaintenanceHistoryItem>> { self.maintenance.list(100) }

}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TimelineResultJson {
    pub session: Session,
    pub summary: Option<SessionSummary>,
    pub observations: Vec<Observation>,
}

/// Result of the dedup/conflict pre-check in `process_pending`.
#[derive(Debug, Clone, PartialEq)]
pub enum DedupOutcome {
    Create,
    Skip,
    Supersede(String),
}

/// Pure band decision over similarity-sorted (id, sim) pairs.
/// Mirrors upstream: exact duplicate = sim > bandHigh (strict);
/// gray zone = [bandLow, bandHigh].
#[derive(Debug, Clone, PartialEq)]
pub enum ConflictDecision {
    None,
    SkipExact(String),
    GrayZone(Vec<String>),
}

pub fn conflict_decision(similar: &[(String, f64)], band_low: f64, band_high: f64) -> ConflictDecision {
    if let Some((id, _)) = similar.iter().find(|(_, sim)| *sim > band_high) {
        return ConflictDecision::SkipExact(id.clone());
    }
    let gray: Vec<String> = similar
        .iter()
        .filter(|(_, sim)| *sim >= band_low && *sim <= band_high)
        .map(|(id, _)| id.clone())
        .collect();
    if gray.is_empty() {
        ConflictDecision::None
    } else {
        ConflictDecision::GrayZone(gray)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_decision_exact_dup_above_band_high_skips() {
        let similar = vec![("a".to_string(), 0.95), ("b".to_string(), 0.80)];
        assert_eq!(conflict_decision(&similar, 0.7, 0.92), ConflictDecision::SkipExact("a".into()));
    }

    #[test]
    fn conflict_decision_gray_zone_returns_candidates_in_band() {
        // caller sorts desc by similarity before calling (upstream findSimilar is ordered).
        let similar = vec![
            ("d".to_string(), 0.91),
            ("a".to_string(), 0.85),
            ("b".to_string(), 0.72),
            ("c".to_string(), 0.5),
        ];
        assert_eq!(
            conflict_decision(&similar, 0.7, 0.92),
            ConflictDecision::GrayZone(vec!["d".into(), "a".into(), "b".into()])
        );
    }

    #[test]
    fn conflict_decision_below_band_low_is_none() {
        let similar = vec![("a".to_string(), 0.69), ("b".to_string(), 0.2)];
        assert_eq!(conflict_decision(&similar, 0.7, 0.92), ConflictDecision::None);
    }

    #[test]
    fn conflict_decision_exact_at_band_high_boundary_is_gray() {
        // upstream: exactDup requires similarity > bandHigh (strict), gray zone is [low, high].
        let similar = vec![("a".to_string(), 0.92)];
        assert_eq!(conflict_decision(&similar, 0.7, 0.92), ConflictDecision::GrayZone(vec!["a".into()]));
    }
}
