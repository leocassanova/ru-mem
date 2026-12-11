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
use crate::types::ObservationType;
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
        self.config.compression_enabled && self.provider_endpoint().is_some()
    }

    fn provider_endpoint(&self) -> Option<String> {
        match self.config.provider.as_str() {
            "google" | "gemini" => Some("https://generativelanguage.googleapis.com/v1beta/openai/".to_string()),
            "anthropic" => Some("https://api.anthropic.com/v1/".to_string()),
            "openai" => Some("https://api.openai.com/v1/".to_string()),
            "openrouter" => Some("https://openrouter.ai/api/v1/".to_string()),
            "amazon-bedrock" => None, // Bedrock requires SigV4; treated as unavailable (fallback observation).
            _ => {
                if let Ok(base) = std::env::var("OPEN_MEM_PROVIDER_BASE_URL") {
                    if !base.is_empty() {
                        return Some(base);
                    }
                }
                None
            }
        }
    }

    pub fn api_key(&self) -> Option<String> {
        self.config.api_key_for_provider()
    }

    async fn enforce_rate_limit(&self) {
        if !self.config.rate_limiting_enabled {
            return;
        }
        // ~1s spacing for Gemini free tier (mirrors src/ai/rate-limiter.ts intent).
        let key = format!("{}:{}", self.config.provider, self.config.model);
        let wait = {
            let mut map = self.last_call.lock().unwrap();
            let now = std::time::Instant::now();
            let last = map.get(&key).copied();
            map.insert(key.clone(), now);
            match last {
                Some(t) => {
                    let elapsed = now.duration_since(t);
                    if elapsed < std::time::Duration::from_millis(1000) {
                        Some(std::time::Duration::from_millis(1000) - elapsed)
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

    /// Single generate call with retry (max 2 retries, exponential backoff).
    pub async fn generate_text(&self, prompt: &str, max_tokens: i64) -> Result<String> {
        let base = self
            .provider_endpoint()
            .ok_or_else(|| anyhow::anyhow!("no provider endpoint configured"))?;
        let key = self
            .api_key()
            .ok_or_else(|| anyhow::anyhow!("no API key configured for provider {}", self.config.provider))?;
        let url = format!("{}chat/completions", if base.ends_with('/') { base.to_string() } else { format!("{}/", base) });
        let mut last_err: Option<anyhow::Error> = None;
        for attempt in 0..=2u32 {
            if self.config.provider == "google" || self.config.provider == "gemini" {
                self.enforce_rate_limit().await;
            }
            let body = ChatCompletionRequest {
                model: self.config.model.clone(),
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
                        let parsed: ChatCompletionResponse = r.json().await?;
                        if let Some(choice) = parsed.choices.into_iter().next() {
                            return Ok(choice.message.content);
                        }
                        return Err(anyhow::anyhow!("empty completion"));
                    } else {
                        let text = r.text().await.unwrap_or_default();
                        let retryable = status.as_u16() == 429 || status.as_u16() >= 500;
                        last_err = Some(anyhow::anyhow!("provider error {status}: {text}"));
                        if retryable && attempt < 2 {
                            tokio::time::sleep(std::time::Duration::from_millis(1000u64 << attempt)).await;
                            continue;
                        }
                        break;
                    }
                }
                Err(e) => {
                    last_err = Some(e.into());
                    if attempt < 2 {
                        tokio::time::sleep(std::time::Duration::from_millis(1000u64 << attempt)).await;
                        continue;
                    }
                    break;
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!("generation failed")))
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
