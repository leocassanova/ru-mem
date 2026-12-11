// =============================================================================
// open-mem (Rust) — Context Builder (progressive disclosure)
// Mirrors src/context/builder.ts + progressive.ts + hooks/context-inject.ts.
// =============================================================================

use crate::config::OpenMemConfig;
use crate::prompts::estimate_tokens;
use crate::types::{Observation, ObservationIndex, SessionSummary};

pub struct ContextBuilderConfig {
    pub show_token_costs: bool,
    pub observation_types: serde_json::Value, // "all" or [...]
    pub full_observation_count: i64,
    pub show_last_summary: bool,
}

impl Default for ContextBuilderConfig {
    fn default() -> Self {
        Self {
            show_token_costs: true,
            observation_types: serde_json::Value::String("all".into()),
            full_observation_count: 3,
            show_last_summary: true,
        }
    }
}

impl ContextBuilderConfig {
    pub fn from_config(cfg: &OpenMemConfig) -> Self {
        Self {
            show_token_costs: cfg.context_show_token_costs,
            observation_types: cfg.context_observation_types.clone(),
            full_observation_count: cfg.context_full_observation_count,
            show_last_summary: cfg.context_show_last_summary,
        }
    }

    fn allows(&self, typ: &str) -> bool {
        match &self.observation_types {
            serde_json::Value::String(s) if s == "all" => true,
            serde_json::Value::Array(a) => a.iter().any(|v| v.as_str() == Some(typ)),
            _ => true,
        }
    }
}

fn type_icon(typ: &str) -> &'static str {
    match typ {
        "bugfix" => "🔴",
        "feature" => "🟣",
        "refactor" => "🔄",
        "change" => "✅",
        "discovery" => "🔵",
        "decision" => "⚖️",
        _ => "•",
    }
}

pub fn group_by_file(observations: &[Observation]) -> Vec<(String, Vec<&Observation>)> {
    let mut groups: Vec<(String, Vec<&Observation>)> = Vec::new();
    for obs in observations {
        let files: Vec<&String> = obs.files_modified.iter().chain(obs.files_read.iter()).collect();
        if files.is_empty() {
            groups.push(("".to_string(), vec![obs]));
        } else {
            for f in files {
                if let Some(g) = groups.iter_mut().find(|(k, _)| k == f) {
                    g.1.push(obs);
                } else {
                    groups.push((f.clone(), vec![obs]));
                }
            }
        }
    }
    groups
}

pub fn build_context_string(
    index: &[ObservationIndex],
    full: &[Observation],
    summaries: &[SessionSummary],
    config: &ContextBuilderConfig,
    max_tokens: i64,
) -> String {
    let mut parts: Vec<String> = Vec::new();

    // --- summaries (progressive disclosure: latest summary on top) ---
    if config.show_last_summary {
        if let Some(latest) = summaries.first() {
            parts.push("## Latest Session Summary\n".to_string());
            parts.push(latest.summary.clone());
            if !latest.key_decisions.is_empty() {
                parts.push("\n**Key decisions:**".to_string());
                for d in &latest.key_decisions {
                    parts.push(format!("- {d}"));
                }
            }
            parts.push(String::new());
        }
    }

    // --- full observations (up to full_observation_count, importance desc) ---
    let mut full_sorted: Vec<&Observation> = full.iter().collect();
    full_sorted.sort_by(|a, b| b.importance.cmp(&a.importance));
    let full_take = (config.full_observation_count.max(0) as usize).min(full_sorted.len());
    if full_take > 0 {
        parts.push(format!("## Recent Observations (top {})\n", full_take));
        for obs in full_sorted.iter().take(full_take) {
            let icon = type_icon(obs.typ.as_str());
            let cost = if config.show_token_costs {
                format!(" [{} tok]", obs.token_count)
            } else {
                String::new()
            };
            parts.push(format!("### {icon} {} ({}){}\n", obs.title, obs.typ, cost));
            if !obs.subtitle.is_empty() {
                parts.push(format!("_{}_\n", obs.subtitle));
            }
            parts.push(obs.narrative.clone());
            if !obs.facts.is_empty() {
                parts.push("\n**Facts:**".to_string());
                for f in &obs.facts {
                    parts.push(format!("- {f}"));
                }
            }
            parts.push(String::new());
        }
    }

    // --- index (progressive disclosure) ---
    let filtered: Vec<&ObservationIndex> = index
        .iter()
        .filter(|o| config.allows(o.typ.as_str()))
        .collect();
    if !filtered.is_empty() {
        parts.push("## Observation Index\n".to_string());
        parts.push("_Use `mem-get` with an observation ID to fetch full details._\n".to_string());
        for entry in &filtered {
            let icon = type_icon(entry.typ.as_str());
            let cost = if config.show_token_costs {
                format!(" ({} tok, saved {} tok)", entry.token_count, entry.discovery_tokens - entry.token_count)
            } else {
                String::new()
            };
            parts.push(format!(
                "- `{}` {icon} **{}** [{}]{} — {}",
                entry.id,
                entry.title,
                entry.typ,
                cost,
                entry.importance
            ));
        }
        parts.push(String::new());
    }

    // --- ROI footer ---
    let total_saved: i64 = index.iter().map(|o| (o.discovery_tokens - o.token_count).max(0)).sum();
    if config.show_token_costs && total_saved > 0 {
        parts.push(format!("_open-mem has saved ~{} tokens across {} observations._", total_saved, index.len()));
    }

    let joined = parts.join("\n");
    if max_tokens <= 0 {
        return joined;
    }
    // Token-budget truncation (preserve head).
    let est = estimate_tokens(&joined);
    if est <= max_tokens {
        return joined;
    }
    let max_chars = (max_tokens * 4) as usize;
    let cut: String = joined.chars().take(max_chars).collect();
    format!("{cut}\n\n[... open-mem context truncated to token budget ...]")
}

pub fn build_compact_context(
    index: &[ObservationIndex],
    config: &ContextBuilderConfig,
    max_tokens: i64,
) -> String {
    let filtered: Vec<&ObservationIndex> = index
        .iter()
        .filter(|o| config.allows(o.typ.as_str()))
        .collect();
    let mut parts: Vec<String> = vec![
        "## open-mem context (compact)\n".to_string(),
        "_Use `mem-find` / `mem-get` for full details._\n".to_string(),
    ];
    for entry in &filtered {
        let icon = type_icon(entry.typ.as_str());
        parts.push(format!("- `{}` {icon} **{}** [{}]", entry.id, entry.title, entry.typ));
    }
    let joined = parts.join("\n");
    if max_tokens <= 0 || estimate_tokens(&joined) <= max_tokens {
        return joined;
    }
    let max_chars = (max_tokens * 4) as usize;
    joined.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ObservationType;

    fn sample_obs() -> Observation {
        Observation {
            id: "o1".into(),
            session_id: "s1".into(),
            scope: Some("project".into()),
            typ: ObservationType::Bugfix,
            title: "Fix crash".into(),
            subtitle: "sub".into(),
            facts: vec!["f1".into()],
            narrative: "It crashed because x.".into(),
            concepts: vec!["gotcha".into()],
            files_read: vec![],
            files_modified: vec!["src/main.rs".into()],
            raw_tool_output: "raw".into(),
            tool_name: "bash".into(),
            created_at: "2026-01-01T00:00:00Z".into(),
            token_count: 10,
            discovery_tokens: 100,
            importance: 4,
            revision_of: None,
            deleted_at: None,
            superseded_by: None,
            superseded_at: None,
        }
    }

    #[test]
    fn builds_context() {
        let obs = sample_obs();
        let idx = ObservationIndex {
            id: obs.id.clone(),
            session_id: obs.session_id.clone(),
            typ: obs.typ,
            title: obs.title.clone(),
            token_count: obs.token_count,
            discovery_tokens: obs.discovery_tokens,
            importance: obs.importance,
        };
        let cfg = ContextBuilderConfig::default();
        let out = build_context_string(&[idx], &[obs], &[], &cfg, 4000);
        assert!(out.contains("Fix crash"));
        assert!(out.contains("Observation Index"));
    }
}
