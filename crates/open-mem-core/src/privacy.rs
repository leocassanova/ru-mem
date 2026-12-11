// =============================================================================
// open-mem (Rust) — Privacy Utilities
// Mirrors src/utils/privacy.ts
// =============================================================================

use regex::Regex;
use std::sync::OnceLock;

static DANGEROUS_PATTERN_STR: OnceLock<Regex> = OnceLock::new();

fn dangerous_pattern() -> &'static Regex {
    DANGEROUS_PATTERN_STR.get_or_init(|| Regex::new(r"(\([\s\S]*[+*]\)\s*[+*?])|(\(\.\*\)\+)|(\(\.\+\)\+)").unwrap())
}

/// Strip `<private>...</private>` blocks (case-insensitive, multiline-safe).
pub fn strip_private_blocks(text: &str, replacement: &str) -> String {
    if text.is_empty() {
        return text.to_string();
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?is)<private>.*?</private>").unwrap());
    re.replace_all(text, replacement).to_string()
}

/// Redact content matching sensitive regex patterns.
/// Invalid, oversized or potentially catastrophic patterns are skipped.
pub fn redact_sensitive(text: &str, patterns: &[String], replacement: &str) -> String {
    if text.is_empty() || patterns.is_empty() {
        return text.to_string();
    }
    let mut result = text.to_string();
    for pattern in patterns {
        if pattern.chars().count() > 200 {
            tracing::warn!("[open-mem] Skipping oversized redaction pattern");
            continue;
        }
        if dangerous_pattern().is_match(pattern) {
            tracing::warn!("[open-mem] Skipping potentially dangerous redaction pattern");
            continue;
        }
        match Regex::new(pattern) {
            Ok(re) => {
                result = re.replace_all(&result, replacement).to_string();
            }
            Err(_) => {
                // Invalid regex — skip (mirrors TS behaviour)
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_private() {
        assert_eq!(strip_private_blocks("a <private>secret</private> b", "[PRIVATE]"), "a [PRIVATE] b");
    }

    #[test]
    fn redacts() {
        let out = redact_sensitive("key sk-12345 end", &["sk-[0-9]+".to_string()], "[REDACTED]");
        assert_eq!(out, "key [REDACTED] end");
    }
}
