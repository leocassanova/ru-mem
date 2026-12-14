// =============================================================================
// open-mem (Rust) — User-Level Cross-Project Memory Database
// Mirrors src/db/user-memory.ts
// =============================================================================

use crate::db::{create_database, Database};
use crate::types::*;
use anyhow::Result;
use rusqlite::{params, Row};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct UserMemoryDatabase {
    pub db: Arc<Database>,
}

impl UserMemoryDatabase {
    pub fn new(db_path: &Path) -> Result<Self> {
        let db = Arc::new(create_database(db_path)?);
        db.migrate_user()?;
        Ok(Self { db })
    }
}

impl Database {
    pub fn migrate_user(&self) -> Result<()> {
        let conn = self.lock()?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS _open_mem_migrations (
                version INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                applied_at TEXT NOT NULL DEFAULT (datetime('now'))
            );",
        )?;
        let applied: bool = conn.query_row(
            "SELECT COUNT(*) > 0 FROM _open_mem_migrations WHERE version = 1",
            [],
            |r| r.get::<_, bool>(0),
        )?;
        if applied {
            return Ok(());
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS user_observations (
                _rowid INTEGER PRIMARY KEY AUTOINCREMENT,
                id TEXT UNIQUE NOT NULL,
                type TEXT NOT NULL,
                title TEXT NOT NULL,
                subtitle TEXT NOT NULL DEFAULT '',
                facts TEXT NOT NULL DEFAULT '[]',
                narrative TEXT NOT NULL DEFAULT '',
                concepts TEXT NOT NULL DEFAULT '[]',
                files_read TEXT NOT NULL DEFAULT '[]',
                files_modified TEXT NOT NULL DEFAULT '[]',
                tool_name TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                token_count INTEGER NOT NULL DEFAULT 0,
                importance INTEGER NOT NULL DEFAULT 3,
                source_project TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX IF NOT EXISTS idx_user_obs_created ON user_observations(created_at DESC);
            CREATE VIRTUAL TABLE IF NOT EXISTS user_observations_fts USING fts5(
                title, subtitle, narrative, facts, concepts, files_read, files_modified,
                content=user_observations, content_rowid=_rowid, tokenize='porter unicode61'
            );
            INSERT INTO _open_mem_migrations (version, name) VALUES (1, 'create-user-observations');",
        )?;
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct UserObservation {
    pub id: String,
    pub typ: ObservationType,
    pub title: String,
    pub subtitle: String,
    pub facts: Vec<String>,
    pub narrative: String,
    pub concepts: Vec<String>,
    pub files_read: Vec<String>,
    pub files_modified: Vec<String>,
    pub tool_name: String,
    pub created_at: String,
    pub token_count: i64,
    pub importance: i64,
    pub source_project: String,
}

pub struct UserObservationRepo {
    pub db: Arc<Database>,
}

impl UserObservationRepo {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    pub fn create(&self, obs: &Observation, source_project: &str) -> Result<UserObservation> {
        let conn = self.db.lock()?;
        let id = uuid::Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO user_observations (id, type, title, subtitle, facts, narrative, concepts, files_read, files_modified, tool_name, created_at, token_count, importance, source_project)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                id,
                obs.typ.as_str(),
                obs.title,
                obs.subtitle,
                serde_json::to_string(&obs.facts)?,
                obs.narrative,
                serde_json::to_string(&obs.concepts)?,
                serde_json::to_string(&obs.files_read)?,
                serde_json::to_string(&obs.files_modified)?,
                obs.tool_name,
                now,
                obs.token_count,
                obs.importance,
                source_project,
            ],
        )?;
        Ok(UserObservation {
            id,
            typ: obs.typ,
            title: obs.title.clone(),
            subtitle: obs.subtitle.clone(),
            facts: obs.facts.clone(),
            narrative: obs.narrative.clone(),
            concepts: obs.concepts.clone(),
            files_read: obs.files_read.clone(),
            files_modified: obs.files_modified.clone(),
            tool_name: obs.tool_name.clone(),
            created_at: now,
            token_count: obs.token_count,
            importance: obs.importance,
            source_project: source_project.to_string(),
        })
    }
}
