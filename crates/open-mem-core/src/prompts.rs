// =============================================================================
// open-mem (Rust) — XML Prompt Templates + Parser
// Mirrors src/ai/prompts.ts + src/ai/parser.ts (intentionally lenient regex
// parsing so slight model formatting drift is tolerated).
// =============================================================================

use crate::types::{ModeConfig, ObservationType};

pub fn estimate_tokens(text: &str) -> i64 {
    ((text.chars().count() as f64) / 4.0).ceil() as i64
}

// ---------------------------------------------------------------------------
// Prompts
// ---------------------------------------------------------------------------

pub fn build_compression_prompt(
    tool_name: &str,
    tool_output: &str,
    session_context: Option<&str>,
    mode_config: Option<&ModeConfig>,
) -> String {
    let context_block = session_context
        .map(|c| format!("<session_context>\n{c}\n</session_context>\n\n"))
        .unwrap_or_default();

    let observation_types = mode_config
        .map(|m| m.observation_types.join("|"))
        .unwrap_or_else(|| "decision|bugfix|feature|refactor|discovery|change".to_string());

    let default_vocab: Vec<&str> = vec![
        "how-it-works",
        "why-it-exists",
        "what-changed",
        "problem-solution",
        "gotcha",
        "pattern",
        "trade-off",
    ];
    let concept_vocab: Vec<String> = match mode_config {
        Some(m) => m.concept_vocabulary.clone(),
        None => default_vocab.iter().map(|s| s.to_string()).collect(),
    };

    let concept_lines: Vec<String> = concept_vocab
        .iter()
        .map(|c| {
            let desc = match c.as_str() {
                "how-it-works" => Some("Technical mechanisms and behaviors"),
                "why-it-exists" => Some("Rationale and motivations"),
                "what-changed" => Some("Modifications and their effects"),
                "problem-solution" => Some("Issues encountered and how they were resolved"),
                "gotcha" => Some("Surprising behaviors, edge cases, or pitfalls"),
                "pattern" => Some("Recurring design patterns or approaches"),
                "trade-off" => Some("Deliberate compromises between competing concerns"),
                "hypothesis" => Some("Proposed explanations or predictions"),
                "finding" => Some("Key results or discoveries"),
                "methodology" => Some("Research methods and approaches"),
                "evidence" => Some("Supporting data or observations"),
                "limitation" => Some("Known constraints or boundaries"),
                "implication" => Some("Consequences or downstream effects"),
                "comparison" => Some("Similarities and differences between approaches"),
                _ => None,
            };
            match desc {
                Some(d) => format!("- {c}: {d}"),
                None => format!("- {c}"),
            }
        })
        .collect();

    format!(
        "<task>\nAnalyze the following tool output and extract a structured observation.\n</task>\n\n<tool_name>{tool_name}</tool_name>\n\n<tool_output>\n{tool_output}\n</tool_output>\n\n{context_block}<instructions>\nExtract a structured observation from the tool output. Determine the most appropriate type and provide a concise but informative summary.\n\nWhen extracting concepts, prefer established vocabulary where appropriate:\n{concept_lines}\nYou may also use any domain-specific concepts relevant to the observation.\n\nRespond with EXACTLY this XML format:\n<observation>\n  <type>{observation_types}</type>\n  <title>Brief descriptive title (max 80 chars)</title>\n  <subtitle>One-line elaboration</subtitle>\n  <importance>1-5 (1=trivial/routine, 2=low, 3=normal, 4=significant, 5=critical decision or discovery)</importance>\n  <facts>\n    <fact>Specific factual detail 1</fact>\n    <fact>Specific factual detail 2</fact>\n  </facts>\n  <narrative>2-3 sentence narrative explaining what happened and why it matters</narrative>\n  <concepts>\n    <concept>relevant-concept-1</concept>\n    <concept>relevant-concept-2</concept>\n  </concepts>\n  <files_read>\n    <file>path/to/file/read</file>\n  </files_read>\n  <files_modified>\n    <file>path/to/file/modified</file>\n  </files_modified>\n</observation>\n</instructions>",
        concept_lines = concept_lines.join("\n")
    )
}

pub fn build_summarization_prompt(
    observations: &[(String, String, String)], // (type, title, narrative)
    session_id: &str,
) -> String {
    let list: Vec<String> = observations
        .iter()
        .enumerate()
        .map(|(i, (t, title, narrative))| {
            format!("  <obs index=\"{}\" type=\"{}\">\n    <title>{}</title>\n    <narrative>{}</narrative>\n  </obs>", i + 1, t, title, narrative)
        })
        .collect();
    format!(
        "<task>\nSummarize the following coding session based on its observations.\n</task>\n\n<session_id>{session_id}</session_id>\n\n<observations>\n{list}\n</observations>\n\n<instructions>\nCreate a concise session summary. Focus on key decisions, outcomes, and patterns.\n\nRespond with EXACTLY this XML format:\n<session_summary>\n  <request>What the user asked for (1-2 sentences)</request>\n  <investigated>What was explored or researched</investigated>\n  <learned>Key discoveries and insights</learned>\n  <completed>What was accomplished</completed>\n  <next_steps>What to do next (if any)</next_steps>\n  <summary>2-4 sentence summary of the entire session</summary>\n  <key_decisions>\n    <decision>Important decision made during session</decision>\n  </key_decisions>\n  <files_modified>\n    <file>path/to/modified/file</file>\n  </files_modified>\n  <concepts>\n    <concept>key-concept</concept>\n  </concepts>\n</session_summary>\n</instructions>",
        list = list.join("\n")
    )
}

#[derive(Debug, Clone)]
pub struct ConflictCandidate {
    pub id: String,
    pub title: String,
    pub narrative: String,
    pub concepts: Vec<String>,
    pub typ: String,
}

pub fn build_conflict_evaluation_prompt(
    new_title: &str,
    new_narrative: &str,
    new_concepts: &[String],
    new_type: &str,
    candidates: &[ConflictCandidate],
) -> String {
    let candidate_list: Vec<String> = candidates
        .iter()
        .map(|c| {
            format!(
                "  <candidate id=\"{}\">\n    <title>{}</title>\n    <narrative>{}</narrative>\n    <concepts>{}</concepts>\n    <type>{}</type>\n  </candidate>",
                c.id,
                c.title,
                c.narrative,
                c.concepts.join(", "),
                c.typ
            )
        })
        .collect();
    format!(
        "<conflict_evaluation>\n<new_observation>\n  <title>{new_title}</title>\n  <narrative>{new_narrative}</narrative>\n  <concepts>{}</concepts>\n  <type>{new_type}</type>\n</new_observation>\n<existing_candidates>\n{}\n</existing_candidates>\n<instructions>\nEvaluate whether the new observation represents:\n1. new_fact — genuinely new information not covered by any candidate\n2. update — supersedes/updates an existing candidate (newer version of same info)\n3. duplicate — semantically identical to an existing candidate\n\nRespond with EXACTLY this XML format:\n<evaluation>\n  <outcome>new_fact|update|duplicate</outcome>\n  <supersedes>candidate-id (only if outcome is update)</supersedes>\n  <reason>Brief explanation</reason>\n</evaluation>\n</instructions>\n</conflict_evaluation>",
        new_concepts.join(", "),
        candidate_list.join("\n")
    )
}

// ---------------------------------------------------------------------------
// Parser (lenient tag extraction, mirrors parser.ts)
// ---------------------------------------------------------------------------

pub fn extract_tag(xml: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let lower = xml.to_lowercase();
    if let Some(start) = lower.find(&open) {
        if let Some(gt) = lower[start..].find('>') {
            let content_start = start + gt + 1;
            if let Some(end_rel) = lower[content_start..].find(&close) {
                return xml[content_start..content_start + end_rel].trim().to_string();
            }
        }
    }
    String::new()
}

pub fn extract_all_tags(xml: &str, tag: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = xml.to_lowercase();
    let open_prefix = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(&open_prefix) {
        let start = pos + rel;
        if let Some(gt_rel) = lower[start..].find('>') {
            let content_start = start + gt_rel + 1;
            if let Some(end_rel) = lower[content_start..].find(&close) {
                let value = xml[content_start..content_start + end_rel].trim().to_string();
                if !value.is_empty() {
                    out.push(value);
                }
                pos = content_start + end_rel + close.len();
                continue;
            }
        }
        break;
    }
    out
}

#[derive(Debug, Clone)]
pub struct ParsedObservation {
    pub typ: ObservationType,
    pub title: String,
    pub subtitle: String,
    pub facts: Vec<String>,
    pub narrative: String,
    pub concepts: Vec<String>,
    pub files_read: Vec<String>,
    pub files_modified: Vec<String>,
    pub discovery_tokens: Option<i64>,
    pub importance: Option<i64>,
}

pub fn parse_observation_response(response: &str) -> Option<ParsedObservation> {
    let observation = extract_tag(response, "observation");
    if observation.is_empty() {
        return None;
    }
    let raw_type = extract_tag(&observation, "type").to_lowercase();
    let typ = ObservationType::from_str_lossy(&raw_type).unwrap_or(ObservationType::Discovery);
    let title = {
        let t = extract_tag(&observation, "title");
        if t.is_empty() { "Untitled observation".to_string() } else { t }
    };
    let subtitle = extract_tag(&observation, "subtitle");
    let narrative = extract_tag(&observation, "narrative");
    let facts = extract_all_tags(&extract_tag(&observation, "facts"), "fact");
    let concepts = extract_all_tags(&extract_tag(&observation, "concepts"), "concept");
    let files_read = extract_all_tags(&extract_tag(&observation, "files_read"), "file");
    let files_modified = extract_all_tags(&extract_tag(&observation, "files_modified"), "file");
    let raw_imp = extract_tag(&observation, "importance");
    let importance = raw_imp
        .parse::<i64>()
        .map(|v| v.clamp(1, 5))
        .unwrap_or(3);
    Some(ParsedObservation {
        typ,
        title,
        subtitle,
        facts,
        narrative,
        concepts,
        files_read,
        files_modified,
        discovery_tokens: None,
        importance: Some(importance),
    })
}

#[derive(Debug, Clone)]
pub struct ParsedSummary {
    pub summary: String,
    pub key_decisions: Vec<String>,
    pub files_modified: Vec<String>,
    pub concepts: Vec<String>,
    pub request: Option<String>,
    pub investigated: Option<String>,
    pub learned: Option<String>,
    pub completed: Option<String>,
    pub next_steps: Option<String>,
}

pub fn parse_summary_response(response: &str) -> Option<ParsedSummary> {
    let block = extract_tag(response, "session_summary");
    if block.is_empty() {
        return None;
    }
    let summary = {
        let s = extract_tag(&block, "summary");
        if s.is_empty() { "No summary available".to_string() } else { s }
    };
    let non_empty = |tag: &str| {
        let v = extract_tag(&block, tag);
        if v.is_empty() { None } else { Some(v) }
    };
    Some(ParsedSummary {
        summary,
        key_decisions: extract_all_tags(&extract_tag(&block, "key_decisions"), "decision"),
        files_modified: extract_all_tags(&extract_tag(&block, "files_modified"), "file"),
        concepts: extract_all_tags(&extract_tag(&block, "concepts"), "concept"),
        request: non_empty("request"),
        investigated: non_empty("investigated"),
        learned: non_empty("learned"),
        completed: non_empty("completed"),
        next_steps: non_empty("next_steps"),
    })
}

#[derive(Debug, Clone)]
pub struct ConflictEvaluation {
    pub outcome: String, // new_fact | update | duplicate
    pub supersedes_id: Option<String>,
    pub reason: String,
}

pub fn parse_conflict_evaluation_response(response: &str) -> Option<ConflictEvaluation> {
    let block = extract_tag(response, "evaluation");
    if block.is_empty() {
        return None;
    }
    let raw_outcome = extract_tag(&block, "outcome").trim().to_lowercase();
    if !["new_fact", "update", "duplicate"].contains(&raw_outcome.as_str()) {
        return None;
    }
    let reason = extract_tag(&block, "reason");
    if reason.is_empty() {
        return None;
    }
    let supersedes = extract_tag(&block, "supersedes");
    if raw_outcome == "update" && supersedes.is_empty() {
        return None;
    }
    Some(ConflictEvaluation {
        outcome: raw_outcome,
        supersedes_id: if supersedes.is_empty() { None } else { Some(supersedes) },
        reason,
    })
}

#[derive(Debug, Clone)]
pub struct ParsedEntity {
    pub name: String,
    pub entity_type: String,
}

#[derive(Debug, Clone)]
pub struct ParsedRelation {
    pub source_name: String,
    pub target_name: String,
    pub relationship: String,
}

/// Observation data used as input for entity extraction. Mirrors
/// `EntityExtractionObservation` in src/ai/prompts.ts.
#[derive(Debug, Clone)]
pub struct EntityExtractionObservation {
    pub title: String,
    pub typ: String,
    pub narrative: String,
    pub facts: Vec<String>,
    pub concepts: Vec<String>,
    pub files_read: Vec<String>,
    pub files_modified: Vec<String>,
}

/// Build the entity-extraction prompt. Default vocabularies mirror upstream
/// (mode-specific entity/relationship types are a K2 modes item, not ported yet).
pub fn build_reranking_prompt(query: &str, candidates: &[(&str, &str)]) -> String {
    let candidate_list: Vec<String> = candidates
        .iter()
        .enumerate()
        .map(|(i, (title, narrative))| {
            format!("  <candidate index=\"{i}\"><title>{}</title><narrative>{}</narrative></candidate>", title, narrative)
        })
        .collect();
    format!(
        "<rerank_request>\n<query>{}</query>\n<candidates>\n{}\n</candidates>\n<instructions>Reorder the candidates by relevance to the query. Return indices from most to least relevant.\n\nRespond with EXACTLY this XML format:\n<reranked>\n  <index>3</index>\n  <index>1</index>\n  <index>0</index>\n</reranked>\n</instructions>\n</rerank_request>",
        query,
        candidate_list.join("\n")
    )
}

pub fn parse_reranking_response(response: &str) -> Option<Vec<usize>> {
    let block = extract_tag(response, "reranked");
    if block.is_empty() {
        return None;
    }
    let raw_indices = extract_all_tags(&block, "index");
    if raw_indices.is_empty() {
        return None;
    }
    let mut indices = Vec::new();
    for raw in raw_indices {
        if let Ok(parsed) = raw.trim().parse::<usize>() {
            indices.push(parsed);
        } else {
            return None;
        }
    }
    Some(indices)
}
pub fn build_entity_extraction_prompt(obs: &EntityExtractionObservation) -> String {
    let mut all_files = obs.files_read.clone();
    all_files.extend(obs.files_modified.iter().cloned());
    format!(
        "<entity_extraction>\n<observation>\n  <title>{}</title>\n  <type>{}</type>\n  <narrative>{}</narrative>\n  <facts>{}</facts>\n  <files>{}</files>\n  <concepts>{}</concepts>\n</observation>\n<instructions>\nExtract entities and relationships from this observation.\n\nEntity types: technology, library, pattern, concept, file, person, project, other\nRelationship types: uses, depends_on, implements, extends, related_to, replaces, configures\n\nExtract entities that are clearly mentioned or strongly implied. For example, \"React hooks\" implies a relationship between React and hooks. Do not extract speculative relationships.\nRespond with EXACTLY this XML format:\n<extraction>\n  <entities>\n    <entity><name>React</name><type>library</type></entity>\n    <entity><name>useState</name><type>pattern</type></entity>\n  </entities>\n  <relations>\n    <relation><source>React</source><relationship>uses</relationship><target>useState</target></relation>\n  </relations>\n</extraction>\n</instructions>\n</entity_extraction>",
        obs.title,
        obs.typ,
        obs.narrative,
        obs.facts.join("\n"),
        all_files.join("\n"),
        obs.concepts.join(", "),
    )
}

pub fn parse_entity_extraction_response(
    response: &str,
) -> Option<(Vec<ParsedEntity>, Vec<ParsedRelation>)> {
    let extraction = extract_tag(response, "extraction");
    if extraction.is_empty() {
        return None;
    }
    let entities_block = extract_tag(&extraction, "entities");
    let relations_block = extract_tag(&extraction, "relations");
    let valid_entities = ["technology", "library", "pattern", "concept", "file", "person", "project", "other"];
    let valid_rels = ["uses", "depends_on", "implements", "extends", "related_to", "replaces", "configures"];
    let mut entities = Vec::new();
    for raw in extract_all_tags(&entities_block, "entity") {
        let name = extract_tag(&raw, "name");
        if name.is_empty() {
            continue;
        }
        let raw_type = extract_tag(&raw, "type").to_lowercase();
        let entity_type = if valid_entities.contains(&raw_type.as_str()) { raw_type } else { "other".to_string() };
        entities.push(ParsedEntity { name, entity_type });
    }
    let mut relations = Vec::new();
    for raw in extract_all_tags(&relations_block, "relation") {
        let source = extract_tag(&raw, "source");
        let target = extract_tag(&raw, "target");
        let rel = extract_tag(&raw, "relationship").to_lowercase();
        if source.is_empty() || target.is_empty() || rel.is_empty() {
            continue;
        }
        if !valid_rels.contains(&rel.as_str()) {
            continue;
        }
        relations.push(ParsedRelation { source_name: source, target_name: target, relationship: rel });
    }
    Some((entities, relations))
}

pub fn extract_file_paths(text: &str) -> Vec<String> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(?:^|\s)((?:\./|/|src/|tests/|lib/)\S+\.\w+)").unwrap());
    let mut out: Vec<String> = Vec::new();
    for cap in re.captures_iter(text) {
        let p = cap[1].trim_end_matches(|c: char| matches!(c, ',' | ';' | ')' | ']' | ':')).to_string();
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_observation() {
        let xml = "<observation><type>BUGFIX</type><title>Fix crash</title><subtitle>sub</subtitle><importance>4</importance><facts><fact>one</fact></facts><narrative>It crashed.</narrative><concepts><concept>gotcha</concept></concepts><files_read><file>src/a.rs</file></files_read><files_modified></files_modified></observation>";
        let p = parse_observation_response(xml).unwrap();
        assert_eq!(p.typ, ObservationType::Bugfix);
        assert_eq!(p.title, "Fix crash");
        assert_eq!(p.importance, Some(4));
        assert_eq!(p.facts, vec!["one".to_string()]);
    }

    #[test]
    fn builds_entity_extraction_prompt() {
        let obs = EntityExtractionObservation {
            title: "Use React hooks".into(),
            typ: "feature".into(),
            narrative: "React hooks changed state handling.".into(),
            facts: vec!["useState replaced class state".into()],
            concepts: vec!["react".into(), "hooks".into()],
            files_read: vec!["src/a.tsx".into()],
            files_modified: vec!["src/b.tsx".into()],
        };
        let prompt = build_entity_extraction_prompt(&obs);
        assert!(prompt.contains("<title>Use React hooks</title>"));
        assert!(prompt.contains("<type>feature</type>"));
        assert!(prompt.contains("<narrative>React hooks changed state handling.</narrative>"));
        assert!(prompt.contains("<facts>useState replaced class state</facts>"));
        assert!(prompt.contains("<files>src/a.tsx\nsrc/b.tsx</files>"));
        assert!(prompt.contains("<concepts>react, hooks</concepts>"));
        assert!(prompt.contains("technology, library, pattern, concept, file, person, project, other"));
        assert!(prompt.contains("uses, depends_on, implements, extends, related_to, replaces, configures"));
        assert!(prompt.contains("<extraction>"));
        assert!(prompt.contains("Do not extract speculative relationships."));
    }

    #[test]
    fn parses_entity_extraction() {
        let xml = "<extraction><entities><entity><name>React</name><type>library</type></entity><entity><name>useState</name><type>garbage</type></entity><entity><name></name><type>concept</type></entity></entities><relations><relation><source>React</source><relationship>uses</relationship><target>useState</target></relation><relation><source>React</source><relationship>nope</relationship><target>useState</target></relation></relations></extraction>";
        let (entities, relations) = parse_entity_extraction_response(xml).unwrap();
        assert_eq!(entities.len(), 2);
        assert_eq!(entities[0].name, "React");
        assert_eq!(entities[0].entity_type, "library");
        assert_eq!(entities[1].entity_type, "other");
        assert_eq!(relations.len(), 1);
        assert_eq!(relations[0].source_name, "React");
        assert_eq!(relations[0].relationship, "uses");
        assert_eq!(relations[0].target_name, "useState");
        assert!(parse_entity_extraction_response("no xml here").is_none());
    }

    #[test]
    fn reranking_prompt_and_parser() {
        let prompt = build_reranking_prompt("find auth", &[("Login", "Auth flow"), ("Docs", "Readme")]);
        assert!(prompt.contains("<query>find auth</query>"));
        assert!(prompt.contains("<title>Login</title>"));

        let resp = "<reranked><index>1</index><index>0</index></reranked>";
        let indices = parse_reranking_response(resp).unwrap();
        assert_eq!(indices, vec![1, 0]);
        assert!(parse_reranking_response("bad").is_none());
    }
}
