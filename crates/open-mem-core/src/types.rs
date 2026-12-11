// =============================================================================
// open-mem (Rust) — Shared Types and Interfaces
// Mirrors src/types.ts of the TypeScript implementation.
// =============================================================================

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ObservationType {
    Decision,
    Bugfix,
    Feature,
    Refactor,
    Discovery,
    Change,
}

impl ObservationType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ObservationType::Decision => "decision",
            ObservationType::Bugfix => "bugfix",
            ObservationType::Feature => "feature",
            ObservationType::Refactor => "refactor",
            ObservationType::Discovery => "discovery",
            ObservationType::Change => "change",
        }
    }

    pub fn from_str_lossy(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "decision" => Some(ObservationType::Decision),
            "bugfix" => Some(ObservationType::Bugfix),
            "feature" => Some(ObservationType::Feature),
            "refactor" => Some(ObservationType::Refactor),
            "discovery" => Some(ObservationType::Discovery),
            "change" => Some(ObservationType::Change),
            _ => None,
        }
    }

    pub fn valid_types() -> [&'static str; 6] {
        ["decision", "bugfix", "feature", "refactor", "discovery", "change"]
    }
}

impl fmt::Display for ObservationType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Observation {
    pub id: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(rename = "type")]
    pub typ: ObservationType,
    pub title: String,
    pub subtitle: String,
    pub facts: Vec<String>,
    pub narrative: String,
    pub concepts: Vec<String>,
    #[serde(rename = "filesRead")]
    pub files_read: Vec<String>,
    #[serde(rename = "filesModified")]
    pub files_modified: Vec<String>,
    #[serde(rename = "rawToolOutput")]
    pub raw_tool_output: String,
    #[serde(rename = "toolName")]
    pub tool_name: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "tokenCount")]
    pub token_count: i64,
    #[serde(rename = "discoveryTokens")]
    pub discovery_tokens: i64,
    pub importance: i64,
    #[serde(rename = "revisionOf", skip_serializing_if = "Option::is_none")]
    pub revision_of: Option<String>,
    #[serde(rename = "deletedAt", skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<String>,
    #[serde(rename = "supersededBy", skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    #[serde(rename = "supersededAt", skip_serializing_if = "Option::is_none")]
    pub superseded_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservationIndex {
    pub id: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "type")]
    pub typ: ObservationType,
    pub title: String,
    #[serde(rename = "tokenCount")]
    pub token_count: i64,
    #[serde(rename = "discoveryTokens")]
    pub discovery_tokens: i64,
    pub importance: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    #[serde(rename = "projectPath")]
    pub project_path: String,
    #[serde(rename = "startedAt")]
    pub started_at: String,
    #[serde(rename = "endedAt")]
    pub ended_at: Option<String>,
    pub status: String,
    #[serde(rename = "observationCount")]
    pub observation_count: i64,
    #[serde(rename = "summaryId")]
    pub summary_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    pub summary: String,
    #[serde(rename = "keyDecisions")]
    pub key_decisions: Vec<String>,
    #[serde(rename = "filesModified")]
    pub files_modified: Vec<String>,
    pub concepts: Vec<String>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "tokenCount")]
    pub token_count: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub investigated: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub learned: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "nextSteps")]
    pub next_steps: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingMessage {
    pub id: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "toolName")]
    pub tool_name: String,
    #[serde(rename = "toolOutput")]
    pub tool_output: String,
    #[serde(rename = "callId")]
    pub call_id: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    pub status: String,
    #[serde(rename = "retryCount")]
    pub retry_count: i64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum QueueItem {
    Compress {
        #[serde(rename = "pendingMessageId")]
        pending_message_id: String,
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "toolName")]
        tool_name: String,
        #[serde(rename = "toolOutput")]
        tool_output: String,
        #[serde(rename = "callId")]
        call_id: String,
    },
    Summarize {
        #[serde(rename = "sessionId")]
        session_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SearchQuery {
    pub query: String,
    #[serde(rename = "sessionId", default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub typ: Option<ObservationType>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    #[serde(rename = "projectPath", default, skip_serializing_if = "Option::is_none")]
    pub project_path: Option<String>,
    #[serde(rename = "importanceMin", default, skip_serializing_if = "Option::is_none")]
    pub importance_min: Option<i64>,
    #[serde(rename = "importanceMax", default, skip_serializing_if = "Option::is_none")]
    pub importance_max: Option<i64>,
    #[serde(rename = "createdAfter", default, skip_serializing_if = "Option::is_none")]
    pub created_after: Option<String>,
    #[serde(rename = "createdBefore", default, skip_serializing_if = "Option::is_none")]
    pub created_before: Option<String>,
    pub concepts: Option<Vec<String>>,
    pub files: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResult {
    pub observation: Observation,
    pub rank: f64,
    pub snippet: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "rankingSource")]
    pub ranking_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explain: Option<SearchExplain>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchExplain {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy: Option<String>,
    #[serde(default)]
    #[serde(rename = "matchedBy")]
    pub matched_by: Vec<String>,
    #[serde(rename = "ftsRank", default, skip_serializing_if = "Option::is_none")]
    pub fts_rank: Option<f64>,
    #[serde(rename = "vectorDistance", default, skip_serializing_if = "Option::is_none")]
    pub vector_distance: Option<f64>,
    #[serde(rename = "vectorSimilarity", default, skip_serializing_if = "Option::is_none")]
    pub vector_similarity: Option<f64>,
    #[serde(rename = "rrfScore", default, skip_serializing_if = "Option::is_none")]
    pub rrf_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signals: Option<Vec<SearchExplainSignal>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lineage: Option<SearchLineageRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchExplainSignal {
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchLineageRef {
    #[serde(rename = "rootId")]
    pub root_id: String,
    pub depth: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineEntry {
    pub session: Session,
    pub summary: Option<SessionSummary>,
    #[serde(rename = "observationCount")]
    pub observation_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevisionDiff {
    #[serde(rename = "fromId")]
    pub from_id: String,
    #[serde(rename = "toId")]
    pub to_id: String,
    pub summary: String,
    #[serde(rename = "changedFields")]
    pub changed_fields: Vec<ChangedField>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangedField {
    pub field: String,
    pub before: serde_json::Value,
    pub after: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdapterStatus {
    pub name: String,
    pub version: String,
    pub enabled: bool,
    pub capabilities: std::collections::HashMap<String, bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigAuditEvent {
    pub id: String,
    pub timestamp: String,
    pub patch: serde_json::Value,
    #[serde(rename = "previousValues")]
    pub previous_values: serde_json::Value,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaintenanceHistoryItem {
    pub id: String,
    pub timestamp: String,
    pub action: String,
    #[serde(rename = "dryRun")]
    pub dry_run: bool,
    pub result: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModeConfig {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extends: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    pub name: String,
    #[serde(rename = "observationTypes")]
    pub observation_types: Vec<String>,
    #[serde(rename = "conceptVocabulary")]
    pub concept_vocabulary: Vec<String>,
    #[serde(rename = "entityTypes")]
    pub entity_types: Vec<String>,
    #[serde(rename = "relationshipTypes")]
    pub relationship_types: Vec<String>,
    #[serde(rename = "promptOverrides", default, skip_serializing_if = "Option::is_none")]
    pub prompt_overrides: Option<std::collections::HashMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entity {
    pub id: String,
    pub name: String,
    #[serde(rename = "entityType")]
    pub entity_type: String,
    #[serde(rename = "firstSeenAt")]
    pub first_seen_at: String,
    #[serde(rename = "lastSeenAt")]
    pub last_seen_at: String,
    #[serde(rename = "mentionCount")]
    pub mention_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityRelation {
    pub id: String,
    #[serde(rename = "sourceEntityId")]
    pub source_entity_id: String,
    #[serde(rename = "targetEntityId")]
    pub target_entity_id: String,
    pub relationship: String,
    #[serde(rename = "observationId")]
    pub observation_id: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
}
