// =============================================================================
// open-mem (Rust) — Core library
// Public API: types, config, db, repos, search, ai, context, privacy, prompts, agents_md
// =============================================================================

pub mod agents_md;
pub mod ai;
pub mod config;
pub mod context;
pub mod db;
pub mod engine;
pub mod http_api;
pub mod privacy;
pub mod prompts;
pub mod repos;
pub mod search;
pub mod types;
pub mod tools;

// Engine module with default implementation
pub use agents_md::{generate_folder_context, replace_tagged_content, remove_managed_section};
pub use ai::AiClient;
pub use config::{resolve_config, OpenMemConfig};
pub use context::{build_context_string, build_compact_context, ContextBuilderConfig};
pub use db::{Database, create_database};
pub use privacy::{redact_sensitive, strip_private_blocks};
pub use prompts::{parse_observation_response, parse_summary_response};
pub use types::{
    Observation, ObservationIndex, Session, SessionSummary, PendingMessage, QueueItem,
    SearchQuery, SearchResult, SearchExplain, TimelineEntry, RevisionDiff,
    ChangedField, AdapterStatus, ConfigAuditEvent, MaintenanceHistoryItem, ModeConfig,
    ObservationType,
};