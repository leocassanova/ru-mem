// =============================================================================
// open-mem (Rust) — SQLite Repositories (ports)
// Mirrors src/db/*.ts: observations, sessions, summaries, pending, entities,
// config-audit, maintenance-history. Store ports are simple structs over the
// shared Database handle (no trait objects needed internally).
// =============================================================================

use crate::db::Database;
use crate::types::*;
use anyhow::Result;
use rusqlite::{params, OptionalExtension, Row};
use std::sync::Arc;

fn parse_json_vec(s: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(s).unwrap_or_default()
}

fn row_to_observation(row: &Row) -> rusqlite::Result<Observation> {
    Ok(Observation {
        id: row.get("id")?,
        session_id: row.get("session_id")?,
        scope: row.get("scope")?,
        typ: ObservationType::from_str_lossy(&row.get::<_, String>("type")?)
            .unwrap_or(ObservationType::Discovery),
        title: row.get("title")?,
        subtitle: row.get("subtitle")?,
        facts: parse_json_vec(&row.get::<_, String>("facts")?),
        narrative: row.get("narrative")?,
        concepts: parse_json_vec(&row.get::<_, String>("concepts")?),
        files_read: parse_json_vec(&row.get::<_, String>("files_read")?),
        files_modified: parse_json_vec(&row.get::<_, String>("files_modified")?),
        raw_tool_output: row.get("raw_tool_output")?,
        tool_name: row.get("tool_name")?,
        created_at: row.get("created_at")?,
        token_count: row.get("token_count")?,
        discovery_tokens: row.get("discovery_tokens")?,
        importance: row.get("importance")?,
        revision_of: row.get("revision_of")?,
        deleted_at: row.get("deleted_at")?,
        superseded_by: row.get("superseded_by")?,
        superseded_at: row.get("superseded_at")?,
    })
}

const OBS_COLS: &str = "id, session_id, scope, type, title, subtitle, facts, narrative, concepts, files_read, files_modified, raw_tool_output, tool_name, created_at, token_count, discovery_tokens, importance, revision_of, deleted_at, superseded_by, superseded_at";

#[derive(Clone)]
pub struct ObservationRepo {
    pub db: Arc<Database>,
}

impl ObservationRepo {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    pub fn create(&self, obs: &Observation) -> Result<()> {
        let conn = self.db.lock()?;
        conn.execute(
            "INSERT INTO observations (id, session_id, scope, type, title, subtitle, facts, narrative, concepts, files_read, files_modified, raw_tool_output, tool_name, created_at, token_count, discovery_tokens, importance, revision_of, deleted_at, superseded_by, superseded_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21)",
            params![
                obs.id,
                obs.session_id,
                obs.scope.clone().unwrap_or_else(|| "project".to_string()),
                obs.typ.as_str(),
                obs.title,
                obs.subtitle,
                serde_json::to_string(&obs.facts)?,
                obs.narrative,
                serde_json::to_string(&obs.concepts)?,
                serde_json::to_string(&obs.files_read)?,
                serde_json::to_string(&obs.files_modified)?,
                obs.raw_tool_output,
                obs.tool_name,
                obs.created_at,
                obs.token_count,
                obs.discovery_tokens,
                obs.importance,
                obs.revision_of,
                obs.deleted_at,
                obs.superseded_by,
                obs.superseded_at,
            ],
        )?;
        // maintain session observation_count
        let _ = conn.execute(
            "UPDATE sessions SET observation_count = observation_count + 1 WHERE id = ?1",
            params![obs.session_id],
        );
        Ok(())
    }

    pub fn delete_older_than(&self, days: i64) -> Result<usize> {
        let conn = self.db.lock()?;
        let mut stmt = conn.prepare(
            "DELETE FROM observations
             WHERE (created_at < datetime('now', '-' || ?1 || ' days') OR deleted_at IS NOT NULL)
             AND session_id NOT IN (SELECT id FROM sessions WHERE status != 'completed')
             RETURNING id",
        )?;
        let count = stmt.query_map(params![days], |r| r.get::<_, String>(0))?
            .count();
        Ok(count)
    }

    pub fn get_by_id(&self, id: &str) -> Result<Option<Observation>> {
        let conn = self.db.lock()?;
        let sql = format!("SELECT {OBS_COLS} FROM observations WHERE id = ?1 AND superseded_by IS NULL AND deleted_at IS NULL");
        let mut stmt = conn.prepare(&sql)?;
        let obs = stmt.query_row(params![id], row_to_observation).optional()?;
        Ok(obs)
    }

    pub fn get_by_id_including_archived(&self, id: &str) -> Result<Option<Observation>> {
        let conn = self.db.lock()?;
        let sql = format!("SELECT {OBS_COLS} FROM observations WHERE id = ?1");
        let mut stmt = conn.prepare(&sql)?;
        let obs = stmt.query_row(params![id], row_to_observation).optional()?;
        Ok(obs)
    }

    pub fn search_fts(
        &self,
        query: &str,
        typ: Option<ObservationType>,
        session_id: Option<&str>,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<(Observation, f64, String)>> {
        let conn = self.db.lock()?;
        // Build FTS5 MATCH expression: quoted terms joined with OR, fallback to bare.
        let match_expr = crate::search::fts_match_expression(query);
        let mut sql = format!(
            "SELECT {cols}, f.rank AS _rank, COALESCE(snippet(observations_fts, -1, '', '', '...', 24), '') AS _snippet
             FROM observations_fts f
             JOIN observations o ON o._rowid = f.rowid
             WHERE observations_fts MATCH ?1 AND o.superseded_by IS NULL AND o.deleted_at IS NULL",
            cols = OBS_COLS.split(',').map(|c| format!("o.{}", c.trim())).collect::<Vec<_>>().join(", ")
        );
        // Note: fts5 with content=observations exposes columns via the content table;
        // select via o. alias works because content tables share rowid.
        if typ.is_some() {
            sql.push_str(" AND o.type = ?");
        }
        if session_id.is_some() {
            sql.push_str(" AND o.session_id = ?");
        }
        sql.push_str(" ORDER BY f.rank LIMIT ? OFFSET ?");
        let mut stmt = conn.prepare(&sql)?;
        let mut idx = 2usize;
        let mut bind_params: Vec<rusqlite::types::Value> = vec![rusqlite::types::Value::Text(match_expr)];
        if let Some(t) = typ {
            bind_params.push(rusqlite::types::Value::Text(t.as_str().to_string()));
            idx += 1;
        }
        if let Some(s) = session_id {
            bind_params.push(rusqlite::types::Value::Text(s.to_string()));
            idx += 1;
        }
        bind_params.push(rusqlite::types::Value::Integer(limit));
        bind_params.push(rusqlite::types::Value::Integer(offset));
        let _ = idx;
        let rows = stmt.query_map(rusqlite::params_from_iter(bind_params.iter()), |row| {
            let obs = row_to_observation(row)?;
            let rank: f64 = row.get("_rank")?;
            let snippet: String = row.get("_snippet")?;
            Ok((obs, rank, snippet))
        });
        match rows {
            Ok(rows) => {
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                Ok(out)
            }
            Err(e) => {
                tracing::debug!("FTS search failed, falling back: {e}");
                Ok(vec![])
            }
        }
    }

    pub fn list_by_project(
        &self,
        project_path: &str,
        limit: i64,
        offset: i64,
        typ: Option<ObservationType>,
        state: Option<&str>,
        session_id: Option<&str>,
    ) -> Result<Vec<Observation>> {
        let conn = self.db.lock()?;
        let state_filter = match state {
            Some("superseded") => "o.superseded_by IS NOT NULL AND o.deleted_at IS NULL",
            Some("tombstoned") => "o.deleted_at IS NOT NULL",
            _ => "o.superseded_by IS NULL AND o.deleted_at IS NULL",
        };
        let mut sql = format!(
            "SELECT {cols} FROM observations o JOIN sessions s ON s.id = o.session_id
             WHERE s.project_path = ?1 AND {state_filter}",
            cols = OBS_COLS.split(',').map(|c| format!("o.{}", c.trim())).collect::<Vec<_>>().join(", ")
        );
        let mut binds: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Text(project_path.to_string())];
        if let Some(t) = typ {
            sql.push_str(" AND o.type = ?");
            binds.push(rusqlite::types::Value::Text(t.as_str().to_string()));
        }
        if let Some(s) = session_id {
            sql.push_str(" AND o.session_id = ?");
            binds.push(rusqlite::types::Value::Text(s.to_string()));
        }
        sql.push_str(" ORDER BY o.created_at DESC LIMIT ? OFFSET ?");
        binds.push(rusqlite::types::Value::Integer(limit));
        binds.push(rusqlite::types::Value::Integer(offset));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(binds.iter()), row_to_observation)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_index(&self, project_path: &str, limit: i64) -> Result<Vec<ObservationIndex>> {
        let conn = self.db.lock()?;
        let mut stmt = conn.prepare(
            "SELECT o.id, o.session_id, o.type, o.title, o.token_count, o.discovery_tokens, o.importance
             FROM observations o JOIN sessions s ON s.id = o.session_id
             WHERE s.project_path = ?1 AND o.superseded_by IS NULL AND o.deleted_at IS NULL
             ORDER BY o.created_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![project_path, limit], |row| {
            Ok(ObservationIndex {
                id: row.get("id")?,
                session_id: row.get("session_id")?,
                typ: ObservationType::from_str_lossy(&row.get::<_, String>("type")?)
                    .unwrap_or(ObservationType::Discovery),
                title: row.get("title")?,
                token_count: row.get("token_count")?,
                discovery_tokens: row.get("discovery_tokens")?,
                importance: row.get("importance")?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn mark_superseded(&self, old_id: &str, new_id: &str) -> Result<()> {
        let conn = self.db.lock()?;
        conn.execute(
            "UPDATE observations SET superseded_by = ?1, superseded_at = datetime('now') WHERE id = ?2",
            params![new_id, old_id],
        )?;
        Ok(())
    }

    pub fn tombstone(&self, id: &str) -> Result<usize> {
        let conn = self.db.lock()?;
        let n = conn.execute(
            "UPDATE observations SET deleted_at = datetime('now') WHERE id = ?1 AND deleted_at IS NULL",
            params![id],
        )?;
        Ok(n)
    }

    pub fn set_embedding(&self, id: &str, embedding: &[f64]) -> Result<()> {
        let conn = self.db.lock()?;
        conn.execute(
            "UPDATE observations SET embedding = ?1 WHERE id = ?2",
            params![serde_json::to_string(embedding)?, id],
        )?;
        Ok(())
    }

    pub fn get_embeddings_for_project(
        &self,
        project_path: &str,
    ) -> Result<Vec<(String, Vec<f64>, String)>> {
        let conn = self.db.lock()?;
        let mut stmt = conn.prepare(
            "SELECT o.id, o.embedding, o.title FROM observations o
             JOIN sessions s ON s.id = o.session_id
             WHERE s.project_path = ?1 AND o.embedding IS NOT NULL AND o.superseded_by IS NULL AND o.deleted_at IS NULL",
        )?;
        let rows = stmt.query_map(params![project_path], |row| {
            Ok((
                row.get::<_, String>("id")?,
                row.get::<_, String>("embedding")?,
                row.get::<_, String>("title")?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            let (id, emb_str, title) = r?;
            if let Ok(v) = serde_json::from_str::<Vec<f64>>(&emb_str) {
                out.push((id, v, title));
            }
        }
        Ok(out)
    }

    pub fn count_active(&self, project_path: &str) -> Result<i64> {
        let conn = self.db.lock()?;
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM observations o JOIN sessions s ON s.id = o.session_id
             WHERE s.project_path = ?1 AND o.superseded_by IS NULL AND o.deleted_at IS NULL",
            params![project_path],
            |r| r.get(0),
        )?;
        Ok(n)
    }

    pub fn find_similar(
        &self,
        project_path: &str,
        embedding: &[f64],
        typ: ObservationType,
    ) -> Result<Vec<(String, f64)>> {
        let conn = self.db.lock()?;
        let mut stmt = conn.prepare(
            "SELECT o.id, o.embedding FROM observations o
             JOIN sessions s ON s.id = o.session_id
             WHERE s.project_path = ?1 AND o.embedding IS NOT NULL AND o.type = ?2
               AND o.superseded_by IS NULL AND o.deleted_at IS NULL",
        )?;
        let rows = stmt.query_map(params![project_path, typ.as_str()], |row| {
            Ok((row.get::<_, String>("id")?, row.get::<_, String>("embedding")?))
        })?;
        let mut out = Vec::new();
        for r in rows {
            let (id, emb_str) = r?;
            if let Ok(v) = serde_json::from_str::<Vec<f64>>(&emb_str) {
                if v.len() == embedding.len() {
                    let sim = crate::search::cosine_similarity(embedding, &v);
                    out.push((id, sim));
                }
            }
        }
        Ok(out)
    }
}

#[derive(Clone)]
pub struct SessionRepo {
    pub db: Arc<Database>,
}

fn row_to_session(row: &Row) -> rusqlite::Result<Session> {
    Ok(Session {
        id: row.get("id")?,
        project_path: row.get("project_path")?,
        started_at: row.get("started_at")?,
        ended_at: row.get("ended_at")?,
        status: row.get("status")?,
        observation_count: row.get("observation_count")?,
        summary_id: row.get("summary_id")?,
    })
}

impl SessionRepo {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    pub fn get_or_create(&self, id: &str, project_path: &str) -> Result<Session> {
        if let Some(s) = self.get_by_id(id)? {
            return Ok(s);
        }
        let conn = self.db.lock()?;
        conn.execute(
            "INSERT INTO sessions (id, project_path, status) VALUES (?1, ?2, 'active')",
            params![id, project_path],
        )?;
        drop(conn);
        Ok(self.get_by_id(id)?.unwrap())
    }

    pub fn get_by_id(&self, id: &str) -> Result<Option<Session>> {
        let conn = self.db.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, project_path, started_at, ended_at, status, observation_count, summary_id FROM sessions WHERE id = ?1",
        )?;
        Ok(stmt.query_row(params![id], row_to_session).optional()?)
    }

    pub fn get_recent(&self, project_path: &str, limit: i64) -> Result<Vec<Session>> {
        let conn = self.db.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, project_path, started_at, ended_at, status, observation_count, summary_id FROM sessions
             WHERE project_path = ?1 ORDER BY started_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![project_path, limit], row_to_session)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn list(&self, limit: i64, project_path: Option<&str>) -> Result<Vec<Session>> {
        match project_path {
            Some(p) => self.get_recent(p, limit),
            None => {
                let conn = self.db.lock()?;
                let mut stmt = conn.prepare(
                    "SELECT id, project_path, started_at, ended_at, status, observation_count, summary_id FROM sessions
                     ORDER BY started_at DESC LIMIT ?1",
                )?;
                let rows = stmt.query_map(params![limit], row_to_session)?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                Ok(out)
            }
        }
    }

    pub fn mark_idle(&self, id: &str) -> Result<()> {
        let conn = self.db.lock()?;
        conn.execute("UPDATE sessions SET status='idle' WHERE id=?1", params![id])?;
        Ok(())
    }

    pub fn mark_completed(&self, id: &str, summary_id: Option<&str>) -> Result<()> {
        let conn = self.db.lock()?;
        conn.execute(
            "UPDATE sessions SET status='completed', ended_at=datetime('now'), summary_id=COALESCE(?2, summary_id) WHERE id=?1",
            params![id, summary_id],
        )?;
        Ok(())
    }
}

#[derive(Clone)]
pub struct SummaryRepo {
    pub db: Arc<Database>,
}

fn row_to_summary(row: &Row) -> rusqlite::Result<SessionSummary> {
    Ok(SessionSummary {
        id: row.get("id")?,
        session_id: row.get("session_id")?,
        summary: row.get("summary")?,
        key_decisions: parse_json_vec(&row.get::<_, String>("key_decisions")?),
        files_modified: parse_json_vec(&row.get::<_, String>("files_modified")?),
        concepts: parse_json_vec(&row.get::<_, String>("concepts")?),
        created_at: row.get("created_at")?,
        token_count: row.get("token_count")?,
        request: {
            let v: String = row.get("request")?;
            if v.is_empty() { None } else { Some(v) }
        },
        investigated: {
            let v: String = row.get("investigated")?;
            if v.is_empty() { None } else { Some(v) }
        },
        learned: {
            let v: String = row.get("learned")?;
            if v.is_empty() { None } else { Some(v) }
        },
        completed: {
            let v: String = row.get("completed")?;
            if v.is_empty() { None } else { Some(v) }
        },
        next_steps: {
            let v: String = row.get("next_steps")?;
            if v.is_empty() { None } else { Some(v) }
        },
    })
}

impl SummaryRepo {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    pub fn upsert(&self, s: &SessionSummary) -> Result<()> {
        let conn = self.db.lock()?;
        conn.execute(
            "INSERT INTO session_summaries (id, session_id, summary, key_decisions, files_modified, concepts, created_at, token_count, request, investigated, learned, completed, next_steps)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
             ON CONFLICT(session_id) DO UPDATE SET summary=excluded.summary, key_decisions=excluded.key_decisions, files_modified=excluded.files_modified, concepts=excluded.concepts, token_count=excluded.token_count, request=excluded.request, investigated=excluded.investigated, learned=excluded.learned, completed=excluded.completed, next_steps=excluded.next_steps",
            params![
                s.id,
                s.session_id,
                s.summary,
                serde_json::to_string(&s.key_decisions)?,
                serde_json::to_string(&s.files_modified)?,
                serde_json::to_string(&s.concepts)?,
                s.created_at,
                s.token_count,
                s.request.clone().unwrap_or_default(),
                s.investigated.clone().unwrap_or_default(),
                s.learned.clone().unwrap_or_default(),
                s.completed.clone().unwrap_or_default(),
                s.next_steps.clone().unwrap_or_default(),
            ],
        )?;
        Ok(())
    }

    pub fn get_by_session_id(&self, session_id: &str) -> Result<Option<SessionSummary>> {
        let conn = self.db.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, session_id, summary, key_decisions, files_modified, concepts, created_at, token_count, request, investigated, learned, completed, next_steps
             FROM session_summaries WHERE session_id = ?1",
        )?;
        Ok(stmt.query_row(params![session_id], row_to_summary).optional()?)
    }
}

#[derive(Clone)]
pub struct PendingRepo {
    pub db: Arc<Database>,
}

fn row_to_pending(row: &Row) -> rusqlite::Result<PendingMessage> {
    Ok(PendingMessage {
        id: row.get("id")?,
        session_id: row.get("session_id")?,
        tool_name: row.get("tool_name")?,
        tool_output: row.get("tool_output")?,
        call_id: row.get("call_id")?,
        created_at: row.get("created_at")?,
        status: row.get("status")?,
        retry_count: row.get("retry_count")?,
        error: row.get("error")?,
    })
}

impl PendingRepo {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    pub fn create(&self, p: &PendingMessage) -> Result<()> {
        let conn = self.db.lock()?;
        conn.execute(
            "INSERT INTO pending_messages (id, session_id, tool_name, tool_output, call_id, created_at, status, retry_count, error)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![p.id, p.session_id, p.tool_name, p.tool_output, p.call_id, p.created_at, p.status, p.retry_count, p.error],
        )?;
        Ok(())
    }

    pub fn get_pending(&self, limit: i64) -> Result<Vec<PendingMessage>> {
        let conn = self.db.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, session_id, tool_name, tool_output, call_id, created_at, status, retry_count, error
             FROM pending_messages WHERE status = 'pending' ORDER BY created_at ASC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], row_to_pending)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn mark_processing(&self, id: &str) -> Result<()> {
        let conn = self.db.lock()?;
        conn.execute(
            "UPDATE pending_messages SET status='processing' WHERE id=?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn mark_completed(&self, id: &str) -> Result<()> {
        let conn = self.db.lock()?;
        conn.execute(
            "UPDATE pending_messages SET status='completed', error=NULL WHERE id=?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn mark_failed(&self, id: &str, error: &str) -> Result<()> {
        let conn = self.db.lock()?;
        conn.execute(
            "UPDATE pending_messages SET status='failed', retry_count=retry_count+1, error=?2 WHERE id=?1",
            params![id, error],
        )?;
        Ok(())
    }

    pub fn delete_completed_older_than(&self, days: i64) -> Result<usize> {
        let conn = self.db.lock()?;
        let mut stmt = conn.prepare(
            "DELETE FROM pending_messages
             WHERE status = 'completed'
             AND created_at < datetime('now', '-' || ?1 || ' days')
             RETURNING id",
        )?;
        let count = stmt.query_map(params![days], |r| r.get::<_, String>(0))?
            .count();
        Ok(count)
    }

    pub fn count_pending(&self) -> Result<i64> {
        let conn = self.db.lock()?;
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pending_messages WHERE status='pending'",
            [],
            |r| r.get(0),
        )?;
        Ok(n)
    }

    pub fn get_by_session(&self, session_id: &str) -> Result<Vec<PendingMessage>> {
        let conn = self.db.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, session_id, tool_name, tool_output, call_id, created_at, status, retry_count, error
             FROM pending_messages WHERE session_id=?1 ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![session_id], row_to_pending)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }
}

#[derive(Clone)]
pub struct EntityRepo {
    pub db: Arc<Database>,
}

impl EntityRepo {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    pub fn find_by_name(&self, name: &str) -> Result<Vec<Entity>> {
        let conn = self.db.lock()?;
        let match_expr = crate::search::fts_match_expression(name);
        let mut stmt = conn.prepare(
            "SELECT e.id, e.name, e.entity_type, e.first_seen_at, e.last_seen_at, e.mention_count FROM entities_fts JOIN entities e ON e._rowid = entities_fts.rowid WHERE entities_fts MATCH ?1 ORDER BY rank",
        )?;
        let rows = stmt.query_map(params![match_expr], |r| {
            Ok(Entity {
                id: r.get(0)?,
                name: r.get(1)?,
                entity_type: r.get(2)?,
                first_seen_at: r.get(3)?,
                last_seen_at: r.get(4)?,
                mention_count: r.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_relations_for(&self, entity_id: &str) -> Result<Vec<EntityRelation>> {
        let conn = self.db.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, source_entity_id, target_entity_id, relationship, observation_id, created_at FROM entity_relations WHERE source_entity_id = ?1 OR target_entity_id = ?1",
        )?;
        let rows = stmt.query_map(params![entity_id], |r| {
            Ok(EntityRelation {
                id: r.get(0)?,
                source_entity_id: r.get(1)?,
                target_entity_id: r.get(2)?,
                relationship: r.get(3)?,
                observation_id: r.get(4)?,
                created_at: r.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn traverse_relations(&self, entity_id: &str, depth: i32) -> Result<std::collections::HashSet<String>> {
        let max_depth = depth.min(2);
        let max_visited = 100;
        let mut visited = std::collections::HashSet::new();
        let mut queue = vec![(entity_id.to_string(), 0)];
        visited.insert(entity_id.to_string());

        while let Some((current_id, current_depth)) = queue.pop() {
            if visited.len() >= max_visited || current_depth >= max_depth {
                continue;
            }
            let relations = self.get_relations_for(&current_id)?;
            for rel in relations {
                let neighbor_id = if rel.source_entity_id == current_id {
                    rel.target_entity_id
                } else {
                    rel.source_entity_id
                };
                if visited.insert(neighbor_id.clone()) {
                    queue.push((neighbor_id, current_depth + 1));
                }
            }
        }
        Ok(visited)
    }

    pub fn get_observations_for_entity(&self, entity_id: &str) -> Result<Vec<String>> {
        let conn = self.db.lock()?;
        let mut stmt = conn.prepare(
            "SELECT observation_id FROM entity_observations WHERE entity_id = ?1",
        )?;
        let rows = stmt.query_map(params![entity_id], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn upsert_entity(&self, name: &str, entity_type: &str) -> Result<String> {
        let conn = self.db.lock()?;
        conn.execute(
            "INSERT INTO entities (id, name, entity_type, mention_count) VALUES (?1, ?2, ?3, 1)
             ON CONFLICT(name, entity_type) DO UPDATE SET mention_count = mention_count + 1, last_seen_at = datetime('now')",
            params![uuid::Uuid::new_v4().to_string(), name, entity_type],
        )?;
        let id: String = conn.query_row(
            "SELECT id FROM entities WHERE name=?1 AND entity_type=?2",
            params![name, entity_type],
            |r| r.get(0),
        )?;
        Ok(id)
    }

    pub fn link_observation(&self, entity_id: &str, observation_id: &str) -> Result<()> {
        let conn = self.db.lock()?;
        let _ = conn.execute(
            "INSERT OR IGNORE INTO entity_observations (entity_id, observation_id) VALUES (?1,?2)",
            params![entity_id, observation_id],
        );
        Ok(())
    }

    pub fn add_relation(
        &self,
        source_id: &str,
        target_id: &str,
        relationship: &str,
        observation_id: &str,
    ) -> Result<()> {
        let conn = self.db.lock()?;
        let _ = conn.execute(
            "INSERT OR IGNORE INTO entity_relations (id, source_entity_id, target_entity_id, relationship, observation_id) VALUES (?1,?2,?3,?4,?5)",
            params![uuid::Uuid::new_v4().to_string(), source_id, target_id, relationship, observation_id],
        );
        Ok(())
    }

    pub fn search_entities(&self, query: &str, limit: i64) -> Result<Vec<String>> {
        let conn = self.db.lock()?;
        let match_expr = crate::search::fts_match_expression(query);
        let mut stmt = conn.prepare(
            "SELECT e.id FROM entities_fts JOIN entities e ON e._rowid = entities_fts.rowid WHERE entities_fts MATCH ?1 ORDER BY e.mention_count DESC LIMIT ?2",
        )?;
        let ids = stmt.query_map(params![match_expr, limit], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for i in ids {
            out.push(i?);
        }
        Ok(out)
    }

    pub fn observations_for_entities(&self, entity_ids: &[String], limit: i64) -> Result<Vec<String>> {
        if entity_ids.is_empty() {
            return Ok(vec![]);
        }
        let conn = self.db.lock()?;
        let placeholders = entity_ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!(
            "SELECT DISTINCT observation_id FROM entity_observations WHERE entity_id IN ({placeholders}) LIMIT ?"
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut binds: Vec<rusqlite::types::Value> = entity_ids
            .iter()
            .map(|s| rusqlite::types::Value::Text(s.clone()))
            .collect();
        binds.push(rusqlite::types::Value::Integer(limit));
        let rows = stmt.query_map(rusqlite::params_from_iter(binds.iter()), |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }
}

#[derive(Clone)]
pub struct ConfigAuditRepo {
    pub db: Arc<Database>,
}

impl ConfigAuditRepo {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    pub fn append(&self, ev: &ConfigAuditEvent) -> Result<()> {
        let conn = self.db.lock()?;
        conn.execute(
            "INSERT INTO config_audit_events (id, timestamp, patch, previous_values, source) VALUES (?1,?2,?3,?4,?5)",
            params![ev.id, ev.timestamp, serde_json::to_string(&ev.patch)?, serde_json::to_string(&ev.previous_values)?, ev.source],
        )?;
        Ok(())
    }

    pub fn list(&self, limit: i64) -> Result<Vec<ConfigAuditEvent>> {
        let conn = self.db.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, timestamp, patch, previous_values, source FROM config_audit_events ORDER BY timestamp DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |r| {
            Ok(ConfigAuditEvent {
                id: r.get("id")?,
                timestamp: r.get("timestamp")?,
                patch: serde_json::from_str(&r.get::<_, String>("patch")?).unwrap_or(serde_json::Value::Null),
                previous_values: serde_json::from_str(&r.get::<_, String>("previous_values")?).unwrap_or(serde_json::Value::Null),
                source: r.get("source")?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_by_id(&self, id: &str) -> Result<Option<ConfigAuditEvent>> {
        let conn = self.db.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, timestamp, patch, previous_values, source FROM config_audit_events WHERE id=?1",
        )?;
        Ok(stmt
            .query_row(params![id], |r| {
                Ok(ConfigAuditEvent {
                    id: r.get("id")?,
                    timestamp: r.get("timestamp")?,
                    patch: serde_json::from_str(&r.get::<_, String>("patch")?).unwrap_or(serde_json::Value::Null),
                    previous_values: serde_json::from_str(&r.get::<_, String>("previous_values")?).unwrap_or(serde_json::Value::Null),
                    source: r.get("source")?,
                })
            })
            .optional()?)
    }
}

#[derive(Clone)]
pub struct MaintenanceHistoryRepo {
    pub db: Arc<Database>,
}

impl MaintenanceHistoryRepo {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    pub fn append(&self, item: &MaintenanceHistoryItem) -> Result<()> {
        let conn = self.db.lock()?;
        conn.execute(
            "INSERT INTO maintenance_history (id, timestamp, action, dry_run, result) VALUES (?1,?2,?3,?4,?5)",
            params![item.id, item.timestamp, item.action, if item.dry_run { 1 } else { 0 }, serde_json::to_string(&item.result)?],
        )?;
        Ok(())
    }

    pub fn list(&self, limit: i64) -> Result<Vec<MaintenanceHistoryItem>> {
        let conn = self.db.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, timestamp, action, dry_run, result FROM maintenance_history ORDER BY timestamp DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |r| {
            Ok(MaintenanceHistoryItem {
                id: r.get("id")?,
                timestamp: r.get("timestamp")?,
                action: r.get("action")?,
                dry_run: r.get::<_, i64>("dry_run")? != 0,
                result: serde_json::from_str(&r.get::<_, String>("result")?).unwrap_or(serde_json::Value::Null),
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }
}
