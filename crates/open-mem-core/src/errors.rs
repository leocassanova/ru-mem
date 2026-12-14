// =============================================================================
// open-mem (Rust) — Shared AI Error Handling Utilities
// Mirrors src/ai/errors.ts
// =============================================================================

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiError {
    Http { status: u16, body: String },
    Network(String),
    NoEndpoint(String),
    NoApiKey(String),
    EmptyCompletion,
    Parse(String),
}

impl fmt::Display for AiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AiError::Http { status, body } => write!(f, "provider error {status}: {body}"),
            AiError::Network(msg) => write!(f, "network error: {msg}"),
            AiError::NoEndpoint(p) => write!(f, "no provider endpoint configured for {p}"),
            AiError::NoApiKey(p) => write!(f, "no API key configured for provider {p}"),
            AiError::EmptyCompletion => write!(f, "empty completion"),
            AiError::Parse(msg) => write!(f, "failed to parse provider response: {msg}"),
        }
    }
}

impl std::error::Error for AiError {}

pub fn is_retryable(error: &AiError) -> bool {
    match error {
        AiError::Http { status, body } => {
            *status == 429 || *status == 500 || *status == 503 || body.contains("overloaded_error")
        }
        AiError::Network(_) => true,
        _ => false,
    }
}

pub fn is_config_error(error: &AiError) -> bool {
    match error {
        AiError::Http { status, .. } => *status == 400 || *status == 401 || *status == 403,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_retryable_statuses() {
        assert!(is_retryable(&AiError::Http { status: 429, body: "".into() }));
        assert!(is_retryable(&AiError::Http { status: 500, body: "".into() }));
        assert!(is_retryable(&AiError::Http { status: 503, body: "".into() }));
        assert!(is_retryable(&AiError::Http { status: 529, body: "overloaded_error".into() }));
        assert!(!is_retryable(&AiError::Http { status: 401, body: "".into() }));
    }

    #[test]
    fn test_is_config_error_statuses() {
        assert!(is_config_error(&AiError::Http { status: 400, body: "".into() }));
        assert!(is_config_error(&AiError::Http { status: 401, body: "".into() }));
        assert!(is_config_error(&AiError::Http { status: 403, body: "".into() }));
        assert!(!is_config_error(&AiError::Http { status: 429, body: "".into() }));
    }
}
