// =============================================================================
// open-mem (Rust) — Configuration Management
// Mirrors src/config.ts defaults and OPEN_MEM_* env var handling.
// =============================================================================

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenMemConfig {
    #[serde(rename = "dbPath")]
    pub db_path: String,
    pub provider: String,
    #[serde(rename = "apiKey", default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    pub model: String,
    #[serde(rename = "maxTokensPerCompression")]
    pub max_tokens_per_compression: i64,
    #[serde(rename = "compressionEnabled")]
    pub compression_enabled: bool,
    #[serde(rename = "contextInjectionEnabled")]
    pub context_injection_enabled: bool,
    #[serde(rename = "maxContextTokens")]
    pub max_context_tokens: i64,
    #[serde(rename = "batchSize")]
    pub batch_size: i64,
    #[serde(rename = "batchIntervalMs")]
    pub batch_interval_ms: i64,
    #[serde(rename = "ignoredTools")]
    pub ignored_tools: Vec<String>,
    #[serde(rename = "minOutputLength")]
    pub min_output_length: i64,
    #[serde(rename = "maxIndexEntries")]
    pub max_index_entries: i64,
    #[serde(rename = "sensitivePatterns")]
    pub sensitive_patterns: Vec<String>,
    #[serde(rename = "retentionDays")]
    pub retention_days: i64,
    #[serde(rename = "maxDatabaseSizeMb")]
    pub max_database_size_mb: i64,
    #[serde(rename = "logLevel")]
    pub log_level: String,
    #[serde(rename = "contextShowTokenCosts")]
    pub context_show_token_costs: bool,
    #[serde(rename = "contextObservationTypes")]
    pub context_observation_types: serde_json::Value,
    #[serde(rename = "contextFullObservationCount")]
    pub context_full_observation_count: i64,
    #[serde(rename = "maxObservations")]
    pub max_observations: i64,
    #[serde(rename = "contextShowLastSummary")]
    pub context_show_last_summary: bool,
    #[serde(rename = "rateLimitingEnabled")]
    pub rate_limiting_enabled: bool,
    #[serde(rename = "folderContextEnabled")]
    pub folder_context_enabled: bool,
    #[serde(rename = "folderContextMaxDepth")]
    pub folder_context_max_depth: i64,
    #[serde(rename = "folderContextMode")]
    pub folder_context_mode: String,
    #[serde(rename = "folderContextFilename")]
    pub folder_context_filename: String,
    #[serde(rename = "daemonEnabled")]
    pub daemon_enabled: bool,
    #[serde(rename = "dashboardPort")]
    pub dashboard_port: i64,
    #[serde(rename = "dashboardEnabled")]
    pub dashboard_enabled: bool,
    #[serde(rename = "embeddingProvider", default, skip_serializing_if = "Option::is_none")]
    pub embedding_provider: Option<String>,
    #[serde(rename = "embeddingModel", default, skip_serializing_if = "Option::is_none")]
    pub embedding_model: Option<String>,
    #[serde(rename = "embeddingDimensions", default, skip_serializing_if = "Option::is_none")]
    pub embedding_dimensions: Option<i64>,
    #[serde(rename = "embeddingEnabled")]
    pub embedding_enabled: bool,
    #[serde(rename = "entityExtractionEnabled")]
    pub entity_extraction_enabled: bool,
    #[serde(rename = "conflictDetectionEnabled")]
    pub conflict_detection_enabled: bool,
    #[serde(rename = "conflictResolutionEnabled", default)]
    pub conflict_resolution_enabled: bool,
    #[serde(rename = "conflictSimilarityBandLow", default = "default_conflict_band_low")]
    pub conflict_similarity_band_low: f64,
    #[serde(rename = "conflictSimilarityBandHigh", default = "default_conflict_band_high")]
    pub conflict_similarity_band_high: f64,
    #[serde(rename = "mode", default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(rename = "fallbackProviders", default, skip_serializing_if = "Option::is_none")]
    pub fallback_providers: Option<Vec<String>>,
    // HTTP transport (daemon API) — not part of the TS config surface.
    #[serde(default = "default_daemon_port")]
    pub daemon_port: u16,
    #[serde(default = "default_daemon_host")]
    pub daemon_host: String,
}

fn default_daemon_port() -> u16 {
    3738
}
fn default_daemon_host() -> String {
    "127.0.0.1".to_string()
}
fn default_conflict_band_low() -> f64 {
    0.7
}
fn default_conflict_band_high() -> f64 {
    0.92
}

impl Default for OpenMemConfig {
    fn default() -> Self {
        Self {
            db_path: ".open-mem/memory.db".into(),
            provider: "google".into(),
            api_key: None,
            model: "gemini-2.5-flash-lite".into(),
            max_tokens_per_compression: 1024,
            compression_enabled: true,
            context_injection_enabled: true,
            max_context_tokens: 4000,
            batch_size: 5,
            batch_interval_ms: 30_000,
            ignored_tools: vec![],
            min_output_length: 50,
            max_index_entries: 20,
            sensitive_patterns: vec![],
            retention_days: 90,
            max_database_size_mb: 500,
            log_level: "warn".into(),
            context_show_token_costs: true,
            context_observation_types: serde_json::Value::String("all".into()),
            context_full_observation_count: 3,
            max_observations: 50,
            context_show_last_summary: true,
            rate_limiting_enabled: true,
            folder_context_enabled: true,
            folder_context_max_depth: 5,
            folder_context_mode: "single".into(),
            folder_context_filename: "AGENTS.md".into(),
            daemon_enabled: false,
            dashboard_port: 3737,
            dashboard_enabled: true,
            embedding_provider: None,
            embedding_model: None,
            embedding_dimensions: None,
            embedding_enabled: false,
            entity_extraction_enabled: false,
            conflict_detection_enabled: false,
            conflict_resolution_enabled: false,
            conflict_similarity_band_low: default_conflict_band_low(),
            conflict_similarity_band_high: default_conflict_band_high(),
            mode: None,
            fallback_providers: None,
            daemon_port: default_daemon_port(),
            daemon_host: default_daemon_host(),
        }
    }
}

impl OpenMemConfig {
    pub fn api_key_for_provider(&self) -> Option<String> {
        if let Some(k) = &self.api_key {
            if !k.is_empty() {
                return Some(k.clone());
            }
        }
        let env = match self.provider.as_str() {
            "google" | "gemini" => "GEMINI_API_KEY",
            "anthropic" => "ANTHROPIC_API_KEY",
            "openai" => "OPENAI_API_KEY",
            "amazon-bedrock" => "AWS_ACCESS_KEY_ID",
            "openrouter" => "OPENROUTER_API_KEY",
            other => {
                let upper: String = other
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' })
                    .collect();
                // leak is avoided by returning through a temp key lookup below
                let _ = upper;
                return std::env::var("OPEN_MEM_API_KEY").ok().filter(|v| !v.is_empty()).or_else(|| {
                    std::env::var("OPENAI_API_KEY").ok().filter(|v| !v.is_empty())
                });
            }
        };
        if let Ok(v) = std::env::var(env) {
            if !v.is_empty() {
                return Some(v);
            }
        }
        std::env::var("OPEN_MEM_API_KEY").ok().filter(|v| !v.is_empty())
            .or_else(|| std::env::var("OPENAI_API_KEY").ok().filter(|v| !v.is_empty()))
    }

    pub fn resolved_db_path(&self, project_path: &Path) -> PathBuf {
        let p = Path::new(&self.db_path);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            project_path.join(p)
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }

    pub fn apply_patch(&mut self, patch: &serde_json::Value) {
        if let Ok(other) = serde_json::from_value::<OpenMemConfig>(merge_json(self.to_json(), patch.clone())) {
            *self = other;
        }
    }
}

fn merge_json(base: serde_json::Value, patch: serde_json::Value) -> serde_json::Value {
    match (base, patch) {
        (serde_json::Value::Object(mut a), serde_json::Value::Object(b)) => {
            for (k, v) in b {
                match a.get(&k).cloned() {
                    Some(existing) => {
                        a.insert(k, merge_json(existing, v));
                    }
                    None => {
                        a.insert(k, v);
                    }
                }
            }
            serde_json::Value::Object(a)
        }
        (_, other) => other,
    }
}

pub fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

pub fn load_from_env() -> HashMap<String, serde_json::Value> {
    let mut env = HashMap::new();
    macro_rules! put_str {
        ($k:expr, $e:expr) => {
            if let Some(v) = env_var($e) {
                env.insert($k.to_string(), serde_json::Value::String(v));
            }
        };
    }
    macro_rules! put_int {
        ($k:expr, $e:expr) => {
            if let Some(v) = env_var($e) {
                if let Ok(n) = v.parse::<i64>() {
                    env.insert($k.to_string(), serde_json::json!(n));
                }
            }
        };
    }
    macro_rules! put_bool_false {
        ($k:expr, $e:expr) => {
            if env_var($e).as_deref() == Some("false") {
                env.insert($k.to_string(), serde_json::json!(false));
            }
        };
    }

    put_str!("dbPath", "OPEN_MEM_DB_PATH");
    put_str!("provider", "OPEN_MEM_PROVIDER");
    put_str!("model", "OPEN_MEM_MODEL");
    put_int!("maxContextTokens", "OPEN_MEM_MAX_CONTEXT_TOKENS");
    put_bool_false!("compressionEnabled", "OPEN_MEM_COMPRESSION");
    put_bool_false!("contextInjectionEnabled", "OPEN_MEM_CONTEXT_INJECTION");
    if let Some(v) = env_var("OPEN_MEM_IGNORED_TOOLS") {
        let list: Vec<serde_json::Value> =
            v.split(',').map(|s| serde_json::json!(s.trim())).collect();
        env.insert("ignoredTools".into(), serde_json::Value::Array(list));
    }
    put_int!("batchSize", "OPEN_MEM_BATCH_SIZE");
    put_int!("retentionDays", "OPEN_MEM_RETENTION_DAYS");
    put_str!("logLevel", "OPEN_MEM_LOG_LEVEL");
    put_bool_false!("contextShowTokenCosts", "OPEN_MEM_CONTEXT_SHOW_TOKEN_COSTS");
    if let Some(v) = env_var("OPEN_MEM_CONTEXT_TYPES") {
        if v == "all" {
            env.insert(
                "contextObservationTypes".into(),
                serde_json::Value::String("all".into()),
            );
        } else {
            let list: Vec<serde_json::Value> =
                v.split(',').map(|s| serde_json::json!(s.trim())).collect();
            env.insert("contextObservationTypes".into(), serde_json::Value::Array(list));
        }
    }
    put_int!("contextFullObservationCount", "OPEN_MEM_CONTEXT_FULL_COUNT");
    put_int!("maxObservations", "OPEN_MEM_MAX_OBSERVATIONS");
    put_bool_false!("contextShowLastSummary", "OPEN_MEM_CONTEXT_SHOW_LAST_SUMMARY");
    put_str!("mode", "OPEN_MEM_MODE");
    if let Some(v) = env_var("OPEN_MEM_FALLBACK_PROVIDERS") {
        let list: Vec<serde_json::Value> = v
            .split(',')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| serde_json::Value::String(s.to_string()))
            .collect();
        env.insert("fallbackProviders".into(), serde_json::Value::Array(list));
    }
    put_int!("dashboardPort", "OPEN_MEM_DASHBOARD_PORT");
    put_str!("embeddingProvider", "OPEN_MEM_EMBEDDING_PROVIDER");
    put_str!("embeddingModel", "OPEN_MEM_EMBEDDING_MODEL");
    put_int!("embeddingDimensions", "OPEN_MEM_EMBEDDING_DIMENSIONS");
    if env_var("OPEN_MEM_CONFLICT_RESOLUTION").as_deref() == Some("true") {
        env.insert("conflictResolutionEnabled".to_string(), serde_json::json!(true));
    }
    macro_rules! put_float {
        ($k:expr, $e:expr) => {
            if let Some(v) = env_var($e) {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        env.insert($k.to_string(), serde_json::json!(n));
                    }
                }
            }
        };
    }
    put_float!("conflictSimilarityBandLow", "OPEN_MEM_CONFLICT_BAND_LOW");
    put_float!("conflictSimilarityBandHigh", "OPEN_MEM_CONFLICT_BAND_HIGH");
    if env_var("OPEN_MEM_DAEMON_PORT").is_some() {
        put_int!("daemonPort", "OPEN_MEM_DAEMON_PORT");
    }
    put_str!("daemonHost", "OPEN_MEM_DAEMON_HOST");
    env
}

pub fn load_from_project_file(project_path: &Path) -> Option<serde_json::Value> {
    let file = project_path.join(".open-mem").join("config.json");
    if file.exists() {
        if let Ok(text) = std::fs::read_to_string(&file) {
            return serde_json::from_str(&text).ok();
        }
    }
    None
}

pub fn resolve_config(project_path: &Path) -> OpenMemConfig {
    resolve_config_with_overrides(project_path, None)
}

pub fn resolve_config_with_overrides(
    project_path: &Path,
    overrides: Option<serde_json::Value>,
) -> OpenMemConfig {
    let mut cfg = OpenMemConfig::default();
    if let Some(file_cfg) = load_from_project_file(project_path) {
        cfg.apply_patch(&file_cfg);
    }
    let env_map = load_from_env();
    if !env_map.is_empty() {
        let patch = serde_json::Value::Object(env_map.into_iter().collect());
        cfg.apply_patch(&patch);
    }
    if let Some(ov) = overrides {
        cfg.apply_patch(&ov);
    }
    if cfg.api_key.is_none() {
        cfg.api_key = cfg.api_key_for_provider();
    }
    cfg
}

pub fn ensure_db_directory(cfg: &OpenMemConfig, project_path: &Path) -> PathBuf {
    let db_path = cfg.resolved_db_path(project_path);
    if let Some(parent) = db_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    db_path
}

pub fn validate_config(cfg: &OpenMemConfig) -> Vec<String> {
    let mut errors = Vec::new();
    if cfg.db_path.trim().is_empty() {
        errors.push("dbPath must not be empty".into());
    }
    if cfg.model.trim().is_empty() {
        errors.push("model must not be empty".into());
    }
    if cfg.max_context_tokens <= 0 {
        errors.push("maxContextTokens must be positive".into());
    }
    if cfg.batch_size <= 0 {
        errors.push("batchSize must be positive".into());
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_resolution_defaults_off_with_bands() {
        let cfg = OpenMemConfig::default();
        assert!(!cfg.conflict_resolution_enabled);
        assert_eq!(cfg.conflict_similarity_band_low, 0.7);
        assert_eq!(cfg.conflict_similarity_band_high, 0.92);
    }

    #[test]
    fn conflict_resolution_fields_roundtrip_via_json_names() {
        let mut cfg = OpenMemConfig::default();
        cfg.apply_patch(&serde_json::json!({
            "conflictResolutionEnabled": true,
            "conflictSimilarityBandLow": 0.65,
            "conflictSimilarityBandHigh": 0.9
        }));
        assert!(cfg.conflict_resolution_enabled);
        assert_eq!(cfg.conflict_similarity_band_low, 0.65);
        assert_eq!(cfg.conflict_similarity_band_high, 0.9);
    }

    #[test]
    fn fallback_providers_default_none() {
        let cfg = OpenMemConfig::default();
        assert!(cfg.fallback_providers.is_none());
    }

    #[test]
    fn fallback_providers_roundtrip_via_patch() {
        let mut cfg = OpenMemConfig::default();
        cfg.apply_patch(&serde_json::json!({
            "fallbackProviders": ["openai", "anthropic"]
        }));
        assert_eq!(
            cfg.fallback_providers,
            Some(vec!["openai".to_string(), "anthropic".to_string()])
        );
    }
}
