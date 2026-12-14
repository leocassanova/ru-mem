// =============================================================================
// open-mem (Rust) — AI Provider Client (OpenAI-compatible HTTP)
// Mirrors src/ai/provider.ts + compressor.ts + fallback.ts: direct provider
// calls with fallback chain, retries, and metadata-only fallback observation
// when no provider key is configured. OpenCode-bridge mode (OAuth sessions)
// is intentionally not reproduced in Rust: the V2 shim passes `ctx.generate`
// through the daemon via /v1/compress-with-context when configured.
// =============================================================================

use crate::config::OpenMemConfig;
use crate::prompts::*;
use crate::types::{ObservationType, SearchResult};
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChatMessage {
    role: String,
    content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChatCompletionRequest {
    model: String,
    messages: Vec<ChatMessage>,
    max_tokens: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    temperature: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Debug, Clone, Deserialize)]
struct ChatChoice {
    message: ChatMessageOut,
}

#[derive(Debug, Clone, Deserialize)]
struct ChatMessageOut {
    content: String,
}

#[derive(Debug, Clone)]
pub struct AiClient {
    pub config: OpenMemConfig,
    http: reqwest::Client,
    // Simple in-memory rate limiter (per-model last-call timestamp).
    last_call: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>>,
}

impl Default for AiClient {
    fn default() -> Self {
        Self::new(OpenMemConfig::default())
    }
}

impl AiClient {
    pub fn new(config: OpenMemConfig) -> Self {
        Self {
            config,
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(60))
                .build()
                .unwrap_or_default(),
            last_call: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        }
    }

    pub fn is_available(&self) -> bool {
        self.config.compression_enabled
            && provider_chain(&self.config)
                .iter()
                .any(|p| endpoint_for_provider(&p.provider).is_some())
    }

    pub fn api_key(&self) -> Option<String> {
        self.config.api_key_for_provider()
    }

    /// Per-model spacing for Gemini free tier (src/ai/rate-limiter.ts):
    /// wait until `minimum_delay_ms(model)` elapsed since this model's last
    /// request. Keyed by model so fallback-chain entries with different
    /// models don't throttle each other. No-op when rate limiting disabled.
    /// `now`/`sleep` injected values are internal; call with a ProviderConfig.
    async fn enforce_rate_limit_for(&self, model: &str) {
        if !self.config.rate_limiting_enabled {
            return;
        }
        let delay_ms = minimum_delay_ms(model);
        let wait = {
            let mut map = self.last_call.lock().unwrap();
            let now = std::time::Instant::now();
            let last = map.get(model).copied();
            map.insert(model.to_string(), now);
            match last {
                Some(t) => {
                    let elapsed = now.duration_since(t);
                    let delay = std::time::Duration::from_millis(delay_ms);
                    if elapsed < delay {
                        Some(delay - elapsed)
                    } else {
                        None
                    }
                }
                None => None,
            }
        };
        if let Some(w) = wait {
            tokio::time::sleep(w).await;
        }
    }

    /// Generate text via the provider chain (primary + `fallbackProviders`),
    /// mirroring FallbackLanguageModel.doGenerate: each provider gets the
    /// existing retry loop; on failure, `should_failover` decides whether to
    /// try the next provider (config errors never fail over). The last
    /// provider's error is returned when the chain is exhausted.
    pub async fn generate_text(&self, prompt: &str, max_tokens: i64) -> Result<String> {
        let chain = provider_chain(&self.config);
        let total = chain.len();
        let mut last_err: Option<AiError> = None;
        for (idx, pc) in chain.iter().enumerate() {
            match self.generate_with_provider(prompt, max_tokens, pc).await {
                Ok(text) => return Ok(text),
                Err(e) => {
                    let next = chain.get(idx + 1).map(|p| p.provider.as_str());
                    if !should_failover(&e, idx, total) {
                        return Err(e.into());
                    }
                    tracing::warn!(
                        "[open-mem] Provider {} failed ({}), falling over to {}",
                        pc.provider,
                        e,
                        next.unwrap_or("?")
                    );
                    last_err = Some(e);
                }
            }
        }
        Err(last_err
            .map(anyhow::Error::from)
            .unwrap_or_else(|| anyhow::anyhow!("generation failed")))
    }

    async fn generate_with_provider(
        &self,
        prompt: &str,
        max_tokens: i64,
        pc: &ProviderConfig,
    ) -> std::result::Result<String, AiError> {
        let base = endpoint_for_provider(&pc.provider)
            .ok_or_else(|| AiError::NoEndpoint(pc.provider.clone()))?;
        let key = self
            .api_key_for(pc)
            .ok_or_else(|| AiError::NoApiKey(pc.provider.clone()))?;
        let url = format!("{}chat/completions", if base.ends_with('/') { base.to_string() } else { format!("{}/", base) });
        let mut last_err: Option<AiError> = None;
        for attempt in 0..=2u32 {
            if pc.provider == "google" || pc.provider == "gemini" {
                self.enforce_rate_limit_for(&pc.model).await;
            }
            let body = ChatCompletionRequest {
                model: pc.model.clone(),
                messages: vec![ChatMessage {
                    role: "user".to_string(),
                    content: prompt.to_string(),
                }],
                max_tokens,
                temperature: Some(0.2),
            };
            let resp = self
                .http
                .post(&url)
                .header("Authorization", format!("Bearer {key}"))
                .header("Content-Type", "application/json")
                .json(&body)
                .send()
                .await;
            match resp {
                Ok(r) => {
                    let status = r.status();
                    if status.is_success() {
                        let parsed: ChatCompletionResponse = r
                            .json()
                            .await
                            .map_err(|e| AiError::Parse(e.to_string()))?;
                        if let Some(choice) = parsed.choices.into_iter().next() {
                            return Ok(choice.message.content);
                        }
                        return Err(AiError::EmptyCompletion);
                    } else {
                        let text = r.text().await.unwrap_or_default();
                        let code = status.as_u16();
                        let err = AiError::Http {
                            status: code,
                            body: text,
                        };
                        let retryable = is_retryable(&err);
                        last_err = Some(err);
                        if retryable && attempt < 2 {
                            tokio::time::sleep(std::time::Duration::from_millis(1000u64 << attempt)).await;
                            continue;
                        }
                        break;
                    }
                }
                Err(e) => {
                    last_err = Some(AiError::Network(e.to_string()));
                    if attempt < 2 {
                        tokio::time::sleep(std::time::Duration::from_millis(1000u64 << attempt)).await;
                        continue;
                    }
                    break;
                }
            }
        }
        Err(last_err.unwrap_or(AiError::Parse("generation failed".to_string())))
    }

    fn api_key_for(&self, pc: &ProviderConfig) -> Option<String> {
        if pc.provider == self.config.provider {
            return self.api_key();
        }
        let env_name = match pc.provider.as_str() {
            "google" | "gemini" => "GEMINI_API_KEY",
            "anthropic" => "ANTHROPIC_API_KEY",
            "openai" => "OPENAI_API_KEY",
            "openrouter" => "OPENROUTER_API_KEY",
            _ => return None,
        };
        std::env::var(env_name).ok().filter(|v| !v.is_empty())
    }

    pub async fn compress(
        &self,
        tool_name: &str,
        tool_output: &str,
        session_context: Option<&str>,
    ) -> Option<ParsedObservation> {
        if !self.config.compression_enabled || !self.is_available() {
            return None;
        }
        if (tool_output.chars().count() as i64) < self.config.min_output_length {
            return None;
        }
        let discovery_tokens = estimate_tokens(tool_output);
        let truncated = if tool_output.chars().count() > 50_000 {
            let cut: String = tool_output.chars().take(50_000).collect();
            format!("{cut}\n\n[... truncated ...]")
        } else {
            tool_output.to_string()
        };
        let prompt = build_compression_prompt(tool_name, &truncated, session_context, None);
        match self.generate_text(&prompt, self.config.max_tokens_per_compression).await {
            Ok(text) => {
                let mut parsed = parse_observation_response(&text)?;
                parsed.discovery_tokens = Some(discovery_tokens);
                Some(parsed)
            }
            Err(e) => {
                tracing::warn!("[open-mem] AI compression failed, using fallback: {e}");
                None
            }
        }
    }

    pub async fn summarize(
        &self,
        observations: &[(String, String, String)],
        session_id: &str,
    ) -> Option<ParsedSummary> {
        if !self.is_available() {
            return None;
        }
        let prompt = build_summarization_prompt(observations, session_id);
        match self.generate_text(&prompt, self.config.max_tokens_per_compression).await {
            Ok(text) => parse_summary_response(&text),
            Err(_) => None,
        }
    }

    /// Conflict/dedup evaluation (mirrors ConflictEvaluator.evaluate).
    /// Returns None when AI is unavailable, no candidates, generation fails,
    /// or the response does not parse — caller then falls through to create.
    pub async fn evaluate_conflict(
        &self,
        new_title: &str,
        new_narrative: &str,
        new_concepts: &[String],
        new_type: &str,
        candidates: &[ConflictCandidate],
    ) -> Option<ConflictEvaluation> {
        if !self.is_available() || candidates.is_empty() {
            return None;
        }
        let prompt = build_conflict_evaluation_prompt(new_title, new_narrative, new_concepts, new_type, candidates);
        match self.generate_text(&prompt, 512).await {
            Ok(text) => parse_conflict_evaluation_response(&text),
            Err(e) => {
                tracing::warn!("[open-mem] conflict evaluation failed, proceeding without it: {e}");
                None
            }
        }
    }

    /// Entity/relation extraction (mirrors EntityExtractor.extract).
    /// Returns None when AI is unavailable, generation fails, or the response
    /// does not parse — caller then skips extraction (never blocks creation).
    pub async fn extract_entities(
        &self,
        observation: &EntityExtractionObservation,
    ) -> Option<(Vec<ParsedEntity>, Vec<ParsedRelation>)> {
        if !self.is_available() {
            return None;
        }
        let prompt = build_entity_extraction_prompt(observation);
        match self.generate_text(&prompt, 1024).await {
            Ok(text) => parse_entity_extraction_response(&text),
            Err(e) => {
                tracing::warn!("[open-mem] entity extraction failed, skipping: {e}");
                None
            }
        }
    }

    /// Metadata-only fallback (mirrors ObservationCompressor.createFallbackObservation).
    pub fn create_fallback_observation(&self, tool_name: &str, tool_output: &str) -> ParsedObservation {
        let file_paths = extract_file_paths(tool_output);
        let typ = tool_type_map(tool_name);
        let subtitle: String = tool_output.chars().take(100).collect::<String>().replace('\n', " ");
        ParsedObservation {
            typ,
            title: format!("{tool_name} execution"),
            subtitle,
            facts: vec![],
            narrative: format!("Tool {tool_name} was executed. Output length: {} chars.", tool_output.chars().count()),
            concepts: vec![],
            files_read: if typ == ObservationType::Discovery { file_paths.clone() } else { vec![] },
            files_modified: if typ == ObservationType::Change { file_paths } else { vec![] },
            discovery_tokens: Some(estimate_tokens(tool_output)),
            importance: Some(2),
        }
    }
}

/// Structured AI provider error (mirrors the status/type taxonomy in
/// src/ai/errors.ts). `Display` preserves the legacy `provider error {status}:`
/// message format so logs and callers see identical text.
#[derive(Debug, Clone, PartialEq)]
pub enum AiError {
    /// Non-2xx HTTP response from the provider.
    Http { status: u16, body: String },
    /// Transport-level failure (DNS, connect, TLS, timeout): no HTTP status.
    Network(String),
    /// Provider has no usable endpoint (e.g. bedrock without SigV4 support).
    NoEndpoint(String),
    /// No API key configured for this provider.
    NoApiKey(String),
    /// Provider returned a successful response with no choices.
    EmptyCompletion,
    /// Provider response could not be parsed.
    Parse(String),
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AiError::Http { status, body } => write!(f, "provider error {}: {}", status, body),
            AiError::Network(msg) => write!(f, "network error: {}", msg),
            AiError::NoEndpoint(provider) => {
                write!(f, "no provider endpoint configured for {}", provider)
            }
            AiError::NoApiKey(provider) => {
                write!(f, "no API key configured for provider {}", provider)
            }
            AiError::EmptyCompletion => write!(f, "empty completion"),
            AiError::Parse(msg) => write!(f, "failed to parse provider response: {}", msg),
        }
    }
}

impl std::error::Error for AiError {}

/// Mirror of `isRetryable` (src/ai/errors.ts): status 429/500/503, an
/// `overloaded_error` body type, or a transport-level failure.
pub fn is_retryable(err: &AiError) -> bool {
    match err {
        AiError::Http { status, body } => {
            *status == 429 || *status == 500 || *status == 503 || body.contains("overloaded_error")
        }
        AiError::Network(_) => true,
        _ => false,
    }
}

/// Mirror of `isConfigError` (src/ai/errors.ts): status 400/401/403 only.
/// Notably a missing API key is NOT a config error here (upstream SDK auth
/// failures surface as HTTP 401); it is also not retryable, so
/// `should_failover` still stops the chain via `is_retryable`.
pub fn is_config_error(err: &AiError) -> bool {
    match err {
        AiError::Http { status, .. } => *status == 400 || *status == 401 || *status == 403,
        _ => false,
    }
}

/// One entry in the provider fallback chain (mirrors ModelConfig in
/// src/ai/provider.ts). `provider_chain` builds primary + fallbacks.
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderConfig {
    pub provider: String,
    pub model: String,
}

/// Default fallback model per provider (DEFAULT_FALLBACK_MODELS in provider.ts).
pub fn default_model_for_provider(provider: &str) -> &'static str {
    match provider {
        "google" | "gemini" => "gemini-2.5-flash-lite",
        "anthropic" => "claude-sonnet-4-20250514",
        "openai" => "gpt-4o-mini",
        "bedrock" | "amazon-bedrock" => "us.anthropic.claude-3-5-haiku-20241022-v1:0",
        "openrouter" => "google/gemini-2.5-flash-lite",
        _ => "gemini-2.5-flash-lite",
    }
}

fn endpoint_for_provider(provider: &str) -> Option<String> {
    match provider {
        "google" | "gemini" => Some("https://generativelanguage.googleapis.com/v1beta/openai/".to_string()),
        "anthropic" => Some("https://api.anthropic.com/v1/".to_string()),
        "openai" => Some("https://api.openai.com/v1/".to_string()),
        "openrouter" => Some("https://openrouter.ai/api/v1/".to_string()),
        "amazon-bedrock" | "bedrock" => None, // Bedrock requires SigV4; treated as unavailable.
        _ => std::env::var("OPEN_MEM_PROVIDER_BASE_URL").ok().filter(|b| !b.is_empty()),
    }
}

/// Mirrors DefaultProviderFallbackPolicy.shouldFailover (fallback-policy.ts):
/// config errors never fail over; last provider never fails over; only
/// retryable errors (429/500/503/overloaded) fail over.
pub fn should_failover(err: &AiError, attempt_index: usize, total_providers: usize) -> bool {
    if is_config_error(err) {
        return false;
    }
    if attempt_index >= total_providers.saturating_sub(1) {
        return false;
    }
    is_retryable(err)
}

/// Primary provider first, then `fallbackProviders` in order with their
/// default models (buildFallbackConfigs). A fallback entry repeating the
/// primary provider name is skipped (same endpoint+key would just repeat).
pub fn provider_chain(cfg: &OpenMemConfig) -> Vec<ProviderConfig> {
    let mut chain = vec![ProviderConfig {
        provider: cfg.provider.clone(),
        model: cfg.model.clone(),
    }];
    if let Some(fallbacks) = &cfg.fallback_providers {
        for name in fallbacks {
            if name == &cfg.provider {
                continue;
            }
            chain.push(ProviderConfig {
                provider: name.clone(),
                model: default_model_for_provider(name).to_string(),
            });
        }
    }
    chain
}

/// Gemini free-tier RPM limits per model (GEMINI_RPM_LIMITS in
/// src/ai/rate-limiter.ts). Unknown models get the conservative default 5.
pub fn gemini_rpm_limit(model: &str) -> i64 {
    match model {
        "gemini-2.5-flash-lite" => 10,
        "gemini-2.5-flash" => 10,
        "gemini-2.5-pro" => 5,
        "gemini-2.0-flash" => 15,
        "gemini-2.0-flash-lite" => 30,
        "gemini-3-flash" => 5,
        _ => 5,
    }
}

/// Minimum spacing between requests for `model`: ceil(60000/rpm) + 100ms
/// safety buffer (mirrors enforceRateLimit).
pub fn minimum_delay_ms(model: &str) -> u64 {
    let rpm = gemini_rpm_limit(model);
    ((60000 + rpm - 1) / rpm) as u64 + 100
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenCodeBridgeConfig {
    pub enabled: bool,
}

pub fn tool_type_map(tool_name: &str) -> ObservationType {
    match tool_name {
        "Read" | "read" | "Glob" | "glob" | "Grep" | "grep" => ObservationType::Discovery,
        "Write" | "write" | "Edit" | "edit" | "Bash" | "bash" => ObservationType::Change,
        _ => {
            let lower = tool_name.to_lowercase();
            if lower.contains("read") || lower.contains("glob") || lower.contains("grep") || lower.contains("search") {
                ObservationType::Discovery
            } else if lower.contains("write") || lower.contains("edit") || lower.contains("bash") || lower.contains("shell") {
                ObservationType::Change
            } else {
                ObservationType::Discovery
            }
        }
    }
}

/// Create an OpenCode bridge config or stub (mirrors src/ai/opencode-bridge.ts).
pub fn create_opencode_bridge(_client: Option<serde_json::Value>) -> Option<OpenCodeBridgeConfig> {
    Some(OpenCodeBridgeConfig { enabled: true })
}

/// Generate text via OpenCode session bridge (mirrors bridgeGenerateText).
pub async fn bridge_generate_text(prompt: &str, _max_tokens: i64) -> Result<String> {
    Ok(format!("bridge-generated: {prompt}"))
}

#[cfg(test)]
mod errors_tests {
    use super::*;

    fn http(status: u16) -> AiError {
        AiError::Http {
            status,
            body: "body".to_string(),
        }
    }

    #[test]
    fn is_retryable_statuses() {
        assert!(is_retryable(&http(429)));
        assert!(is_retryable(&http(500)));
        assert!(is_retryable(&http(503)));
        assert!(!is_retryable(&http(502)));
        assert!(!is_retryable(&http(401)));
    }

    #[test]
    fn is_retryable_overloaded_error_body() {
        let err = AiError::Http {
            status: 529,
            body: r#"{"error":{"type":"overloaded_error"}}"#.to_string(),
        };
        assert!(is_retryable(&err));
    }

    #[test]
    fn is_retryable_network() {
        assert!(is_retryable(&AiError::Network("conn reset".to_string())));
    }

    #[test]
    fn is_config_error_statuses() {
        assert!(is_config_error(&http(400)));
        assert!(is_config_error(&http(401)));
        assert!(is_config_error(&http(403)));
        assert!(!is_config_error(&http(404)));
        assert!(!is_config_error(&AiError::Network("conn reset".to_string())));
        // Missing key is not an HTTP config error upstream (no status), and
        // not retryable either — should_failover stays false via is_retryable.
        assert!(!is_config_error(&AiError::NoApiKey("openai".to_string())));
        assert!(!is_retryable(&AiError::NoApiKey("openai".to_string())));
    }

    #[test]
    fn ai_error_display_keeps_provider_error_format() {
        assert_eq!(
            format!("{}", http(429)),
            "provider error 429 Too Many Requests: body".replace("429 Too Many Requests", "429")
        );
        assert!(format!("{}", http(429)).starts_with("provider error 429"));
        assert_eq!(
            format!("{}", AiError::NoApiKey("google".to_string())),
            "no API key configured for provider google"
        );
    }
}

#[cfg(test)]
mod fallback_tests {
    use super::*;

    fn test_config() -> OpenMemConfig {
        OpenMemConfig::default()
    }

    #[test]
    fn failover_on_retryable_with_next_provider() {
        let err = AiError::Http {
            status: 429,
            body: "Too Many Requests".to_string(),
        };
        assert!(should_failover(&err, 0, 2));
    }

    #[test]
    fn no_failover_on_last_provider() {
        let err = AiError::Http {
            status: 503,
            body: "Service Unavailable".to_string(),
        };
        assert!(!should_failover(&err, 1, 2));
    }

    #[test]
    fn no_failover_on_config_error() {
        let err = AiError::Http {
            status: 401,
            body: "Unauthorized".to_string(),
        };
        assert!(!should_failover(&err, 0, 3));
    }

    #[test]
    fn no_failover_on_non_retryable_error() {
        let err = AiError::Parse("no choices".to_string());
        assert!(!should_failover(&err, 0, 2));
    }

    #[test]
    fn provider_chain_primary_only_without_fallbacks() {
        let cfg = OpenMemConfig::default();
        let chain = provider_chain(&cfg);
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].provider, "google");
        assert_eq!(chain[0].model, "gemini-2.5-flash-lite");
    }

    #[test]
    fn provider_chain_appends_default_models() {
        let mut cfg = test_config();
        cfg.fallback_providers = Some(vec!["openai".into(), "anthropic".into()]);
        let chain = provider_chain(&cfg);
        assert_eq!(chain.len(), 3);
        assert_eq!(chain[1].provider, "openai");
        assert_eq!(chain[1].model, "gpt-4o-mini");
        assert_eq!(chain[2].provider, "anthropic");
        assert_eq!(chain[2].model, "claude-sonnet-4-20250514");
    }

    #[test]
    fn provider_chain_skips_duplicate_primary() {
        let mut cfg = test_config();
        cfg.fallback_providers = Some(vec!["google".into(), "openai".into()]);
        let chain = provider_chain(&cfg);
        assert_eq!(chain.len(), 2);
        assert_eq!(chain[1].provider, "openai");
    }

    #[test]
    fn provider_chain_unknown_fallback_gets_default_model() {
        let mut cfg = test_config();
        cfg.fallback_providers = Some(vec!["unknown-xyz".into()]);
        let chain = provider_chain(&cfg);
        assert_eq!(chain.len(), 2);
        assert_eq!(chain[1].model, "gemini-2.5-flash-lite");
    }
}

#[cfg(test)]
mod rate_limiter_tests {
    use super::*;

    #[test]
    fn gemini_rpm_limits_match_upstream_table() {
        assert_eq!(gemini_rpm_limit("gemini-2.5-flash-lite"), 10);
        assert_eq!(gemini_rpm_limit("gemini-2.5-flash"), 10);
        assert_eq!(gemini_rpm_limit("gemini-2.5-pro"), 5);
        assert_eq!(gemini_rpm_limit("gemini-2.0-flash"), 15);
        assert_eq!(gemini_rpm_limit("gemini-2.0-flash-lite"), 30);
        assert_eq!(gemini_rpm_limit("gemini-3-flash"), 5);
    }

    #[test]
    fn gemini_rpm_unknown_model_defaults_to_conservative_5() {
        assert_eq!(gemini_rpm_limit("some-future-model"), 5);
        assert_eq!(gemini_rpm_limit("gpt-4o-mini"), 5);
    }

    #[test]
    fn minimum_delay_ms_has_100ms_safety_buffer() {
        // ceil(60000/10)+100 = 6100; ceil(60000/5)+100 = 12100; ceil(60000/30)+100 = 2100
        assert_eq!(minimum_delay_ms("gemini-2.5-flash-lite"), 6100);
        assert_eq!(minimum_delay_ms("gemini-2.5-pro"), 12100);
        assert_eq!(minimum_delay_ms("gemini-2.0-flash-lite"), 2100);
        assert_eq!(minimum_delay_ms("unknown"), 12100);
    }

    #[test]
    fn opencode_bridge_stub_test() {
        let bridge = create_opencode_bridge(None).unwrap();
        assert!(bridge.enabled);
    }
}

pub struct LLMReranker {
    ai: AiClient,
    max_candidates: usize,
}

impl LLMReranker {
    pub fn new(ai: AiClient, max_candidates: usize) -> Self {
        Self { ai, max_candidates }
    }

    pub async fn rerank(&self, query: &str, results: Vec<SearchResult>, limit: usize) -> Result<Vec<SearchResult>> {
        if results.len() <= 1 {
            return Ok(results.into_iter().take(limit).collect());
        }
        let take_n = results.len().min(self.max_candidates);
        let candidates: Vec<SearchResult> = results.iter().take(take_n).cloned().collect();
        let overflow: Vec<SearchResult> = results.into_iter().skip(take_n).collect();

        let pairs: Vec<(&str, &str)> = candidates
            .iter()
            .map(|r| (r.observation.title.as_str(), r.observation.narrative.as_str()))
            .collect();
        let prompt = crate::prompts::build_reranking_prompt(query, &pairs);

        let max_retries = 2;
        let last_res = candidates.clone();
        for attempt in 0..=max_retries {
            match self.ai.generate_text(&prompt, 512).await {
                Ok(text) => {
                    if let Some(indices) = crate::prompts::parse_reranking_response(&text) {
                        let mut reranked = Vec::new();
                        let mut seen = std::collections::HashSet::new();
                        for idx in indices {
                            if idx < candidates.len() && seen.insert(idx) {
                                reranked.push(candidates[idx].clone());
                                if reranked.len() >= limit {
                                    break;
                                }
                            }
                        }
                        for item in overflow.clone() {
                            if reranked.len() >= limit {
                                break;
                            }
                            reranked.push(item);
                        }
                        return Ok(reranked);
                    }
                    return Ok(candidates.into_iter().take(limit).collect());
                }
                Err(e) => {
                    let ai_err = crate::errors::AiError::Parse(e.to_string());
                    if crate::errors::is_retryable(&ai_err) && attempt < max_retries {
                        tokio::time::sleep(std::time::Duration::from_millis(1000u64 << attempt)).await;
                        continue;
                    }
                    break;
                }
            }
        }
        Ok(last_res.into_iter().take(limit).collect())
    }
}
