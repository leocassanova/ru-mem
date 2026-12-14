// =============================================================================
// open-mem (Rust) — Platform adapter (OpenCode only).
// Mirrors src/adapters/platform/{types,builtin,opencode,normalize,runtime}.ts
// + src/hooks/chat-capture.ts. Claude Code / Cursor are intentionally NOT
// ported (OpenCode-only scope decision, see todo.md).
// =============================================================================

use crate::engine::DefaultMemoryEngine;
use crate::privacy::{redact_sensitive, strip_private_blocks};
use crate::types::{Observation, ObservationType};
use anyhow::Result;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

// ---------------------------------------------------------------------------
// Types (mirrors types.ts, OpenCode-only variants)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformEventKind {
    SessionStart,
    SessionEnd,
    ChatMessage,
    ToolExecute,
    IdleFlush,
}

impl PlatformEventKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SessionStart => "session.start",
            Self::SessionEnd => "session.end",
            Self::ChatMessage => "chat.message",
            Self::ToolExecute => "tool.execute",
            Self::IdleFlush => "idle.flush",
        }
    }
}

pub type PlatformName = &'static str; // only "opencode" is supported

#[derive(Debug, Clone)]
pub struct NormalizedPlatformEvent {
    pub kind: PlatformEventKind,
    pub platform: PlatformName,
    pub session_id: String,
    pub occurred_at: String,
    pub call_id: Option<String>,
    pub tool_name: Option<String>,
    pub output: Option<String>,
    pub role: Option<String>,
    pub text: Option<String>,
    pub metadata: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct PlatformCapabilities {
    pub native_session_lifecycle: bool,
    pub native_tool_capture: bool,
    pub native_chat_capture: bool,
    pub emulated_idle_flush: bool,
}

#[derive(Debug, Clone)]
pub struct PlatformAdapterDescriptor {
    pub name: PlatformName,
    pub version: &'static str,
    pub capabilities: PlatformCapabilities,
}

/// Mirrors OPEN_CODE_ADAPTER in builtin.ts.
pub const OPEN_CODE_ADAPTER: PlatformAdapterDescriptor = PlatformAdapterDescriptor {
    name: "opencode",
    version: "1.0",
    capabilities: PlatformCapabilities {
        native_session_lifecycle: true,
        native_tool_capture: true,
        native_chat_capture: true,
        emulated_idle_flush: false,
    },
};

/// Mirrors `PlatformAdapter` interface (opencode.ts) — only implementation.
pub trait PlatformAdapter {
    fn descriptor(&self) -> &PlatformAdapterDescriptor;
    fn normalize(&self, raw: &Value) -> Option<NormalizedPlatformEvent>;
}

#[derive(Debug, Default)]
pub struct OpenCodeAdapter;

impl PlatformAdapter for OpenCodeAdapter {
    fn descriptor(&self) -> &PlatformAdapterDescriptor {
        &OPEN_CODE_ADAPTER
    }
    fn normalize(&self, raw: &Value) -> Option<NormalizedPlatformEvent> {
        let obj = raw.as_object()?;
        let event_type = obj.get("eventType")?.as_str()?;
        normalize_opencode_event(event_type, obj.get("payload"), obj.get("output"))
    }
}

// ---------------------------------------------------------------------------
// Normalization (mirrors normalizeOpenCodeEvent in normalize.ts)
// ---------------------------------------------------------------------------

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn as_object(v: Option<&Value>) -> Option<&serde_json::Map<String, Value>> {
    v.and_then(|x| x.as_object())
}

fn as_string(v: Option<&Value>) -> Option<String> {
    v.and_then(|x| x.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
}

fn base(kind: PlatformEventKind, session_id: String) -> NormalizedPlatformEvent {
    NormalizedPlatformEvent {
        kind,
        platform: "opencode",
        session_id,
        occurred_at: now_iso(),
        call_id: None,
        tool_name: None,
        output: None,
        role: None,
        text: None,
        metadata: None,
    }
}

pub fn normalize_opencode_event(
    event_type: &str,
    payload: Option<&Value>,
    output: Option<&Value>,
) -> Option<NormalizedPlatformEvent> {
    match event_type {
        "tool.execute.after" => {
            let p = as_object(payload)?;
            let out = as_object(output)?;
            let session_id = as_string(p.get("sessionID"))?;
            let call_id = as_string(p.get("callID"))?;
            let tool_name = as_string(p.get("tool"))?;
            let out_text = as_string(out.get("output"))?;
            let mut ev = base(PlatformEventKind::ToolExecute, session_id);
            ev.call_id = Some(call_id);
            ev.tool_name = Some(tool_name);
            ev.output = Some(out_text);
            ev.metadata = Some(serde_json::json!({ "title": out.get("title").cloned().unwrap_or(Value::Null) }));
            Some(ev)
        }
        "chat.message" => {
            let p = as_object(payload)?;
            let out = as_object(output)?;
            let session_id = as_string(p.get("sessionID"))?;
            // upstream reads message.role / message.content; fall back to
            // flat text/content/parts fields emitted by newer hosts.
            let (msg_obj, msg_val) = match out.get("message") {
                Some(v) => (v.as_object(), Some(v.clone())),
                None => (None, None),
            };
            let role_raw = msg_obj.and_then(|m| as_string(m.get("role")))
                .or_else(|| as_string(out.get("role")))
                .unwrap_or_else(|| "user".to_string());
            let role = if role_raw == "assistant" || role_raw == "system" {
                role_raw
            } else {
                "user".to_string()
            };
            let text = msg_obj.and_then(|m| as_string(m.get("content")))
                .or_else(|| as_string(out.get("text")))
                .or_else(|| as_string(out.get("content")))
                .or_else(|| out.get("parts").map(|p| extract_text_from_parts_value(p)))
                .or_else(|| msg_val.as_ref().and_then(|v| v.as_str()).map(|s| s.to_string()))
                .filter(|s| !s.trim().is_empty())?;
            let mut ev = base(PlatformEventKind::ChatMessage, session_id);
            ev.role = Some(role);
            ev.text = Some(text);
            Some(ev)
        }
        "event" => {
            let p = as_object(payload)?;
            let event = as_object(p.get("event"))?;
            let typ = as_string(event.get("type"))?;
            let props = as_object(event.get("properties"));
            let session_id = as_string(props.and_then(|pr| pr.get("sessionID")))?;
            let kind = match typ.as_str() {
                "session.idle" => PlatformEventKind::IdleFlush,
                "session.started" | "session.created" => PlatformEventKind::SessionStart,
                "session.ended" | "session.completed" => PlatformEventKind::SessionEnd,
                _ => return None,
            };
            let mut ev = base(kind, session_id);
            ev.metadata = props.map(|pr| Value::Object(pr.clone()));
            Some(ev)
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Chat capture (mirrors src/hooks/chat-capture.ts)
// ---------------------------------------------------------------------------

pub const CHAT_MIN_MESSAGE_LENGTH: usize = 20;
pub const CHAT_MAX_NARRATIVE_LENGTH: usize = 2000;
pub const CHAT_MAX_TITLE_CONTENT_LENGTH: usize = 60;

fn has_text_property(v: &Value) -> Option<String> {
    let o = v.as_object()?;
    o.get("text")?.as_str().map(|s| s.to_string())
}

pub fn extract_text_from_parts_value(parts: &Value) -> String {
    let arr = match parts.as_array() {
        Some(a) => a,
        None => return String::new(),
    };
    let mut texts: Vec<String> = Vec::new();
    for part in arr {
        if let Some(s) = part.as_str() {
            texts.push(s.to_string());
        } else if let Some(t) = has_text_property(part) {
            texts.push(t);
        }
    }
    texts.join("\n").trim().to_string()
}

fn extract_concepts(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let cleaned: String = lower
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c.is_whitespace() || c == '-' { c } else { ' ' })
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for w in cleaned.split_whitespace() {
        if w.len() > 4 && seen.insert(w.to_string()) {
            out.push(w.to_string());
            if out.len() >= 5 {
                break;
            }
        }
    }
    out
}

/// Shared capture path for chat messages (persistChatMessage in chat-capture.ts).
/// Returns Ok(true) when an observation was created.
pub fn persist_chat_message(
    engine: &DefaultMemoryEngine,
    session_id: &str,
    text: &str,
    agent: Option<&str>,
) -> Result<bool> {
    // User messages have agent=None; assistant messages have agent set.
    if let Some(a) = agent {
        if a != "user" {
            return Ok(false);
        }
    }
    let stripped = strip_private_blocks(text, "[PRIVATE]");
    let processed = redact_sensitive(&stripped, &engine.config.sensitive_patterns, "[REDACTED]");
    if processed.chars().count() < CHAT_MIN_MESSAGE_LENGTH {
        return Ok(false);
    }
    engine.sessions.get_or_create(session_id, engine.proj())?;

    let truncated: String = if processed.chars().count() > CHAT_MAX_TITLE_CONTENT_LENGTH {
        format!("{}...", processed.chars().take(CHAT_MAX_TITLE_CONTENT_LENGTH).collect::<String>())
    } else {
        processed.clone()
    };
    let title = format!("User request: {truncated}");
    let narrative: String = if processed.chars().count() > CHAT_MAX_NARRATIVE_LENGTH {
        format!("{}...", processed.chars().take(CHAT_MAX_NARRATIVE_LENGTH).collect::<String>())
    } else {
        processed.clone()
    };
    let token_count = ((narrative.chars().count() + 3) / 4) as i64;
    let concepts = extract_concepts(&processed);
    let obs = Observation {
        id: uuid::Uuid::new_v4().to_string(),
        session_id: session_id.into(),
        scope: Some("project".into()),
        typ: ObservationType::Discovery,
        title,
        subtitle: String::new(),
        facts: vec![],
        narrative,
        concepts,
        files_read: vec![],
        files_modified: vec![],
        raw_tool_output: String::new(),
        tool_name: "chat.message".into(),
        created_at: DefaultMemoryEngine::now_pub(),
        token_count,
        discovery_tokens: 0,
        importance: 3,
        revision_of: None,
        deleted_at: None,
        superseded_by: None,
        superseded_at: None,
    };
    engine.observations.create(&obs)?;
    engine.search.embed_and_store(&obs.id, &format!("{} {}", obs.title, obs.narrative));
    Ok(true)
}

// ---------------------------------------------------------------------------
// Runtime dispatch (mirrors PlatformIngestionRuntime in runtime.ts)
// ---------------------------------------------------------------------------

pub struct PlatformIngestionRuntime<'a> {
    pub engine: &'a DefaultMemoryEngine,
}

impl<'a> PlatformIngestionRuntime<'a> {
    pub fn new(engine: &'a DefaultMemoryEngine) -> Self {
        Self { engine }
    }

    pub fn platform(&self) -> PlatformName {
        OPEN_CODE_ADAPTER.name
    }

    /// Normalize a raw payload `{eventType, payload, output}` and dispatch.
    /// Returns Ok(true) when the event was recognized and handled.
    pub fn ingest_raw(&self, raw: &Value) -> Result<bool> {
        let adapter = OpenCodeAdapter;
        match adapter.normalize(raw) {
            Some(ev) => {
                self.ingest_normalized(&ev)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    pub fn ingest_normalized(&self, event: &NormalizedPlatformEvent) -> Result<()> {
        let eng = self.engine;
        match event.kind {
            PlatformEventKind::SessionStart => {
                eng.sessions.get_or_create(&event.session_id, eng.proj())?;
                handle_session_created(eng);
            }
            PlatformEventKind::SessionEnd => {
                // handleSessionLifecycleEvent "session.ended": process batch,
                // summarize, mark completed, folder context.
                handle_session_ended(eng, &event.session_id);
            }
            PlatformEventKind::IdleFlush => {
                // session.idle: mark idle + folder context (batch processing
                // is triggered by /v1/process + daemon ticker in this port).
                let _ = eng.sessions.mark_idle(&event.session_id);
                trigger_folder_context(eng, &event.session_id);
            }
            PlatformEventKind::ToolExecute => {
                let tool = event.tool_name.as_deref().unwrap_or("");
                let output = event.output.as_deref().unwrap_or("");
                let call_id = event.call_id.as_deref().unwrap_or("");
                eng.ingest(&event.session_id, tool, output, call_id)?;
            }
            PlatformEventKind::ChatMessage => {
                let agent = event.role.as_deref().map(|r| if r == "user" { "user" } else { r });
                if let Some(text) = event.text.as_deref() {
                    // upstream runtime maps role != user to agent name, which
                    // persistChatMessage then rejects — same net effect here.
                    let _ = persist_chat_message(eng, &event.session_id, text, agent);
                }
            }
        }
        Ok(())
    }
}

fn handle_session_created(eng: &DefaultMemoryEngine) {
    // retention + gitignore entry are K3 items (utils/retention.ts); the
    // Rust port has no equivalent yet, so only session creation is done here.
    let _ = eng;
}

fn handle_session_ended(eng: &DefaultMemoryEngine, session_id: &str) {
    // Batch processing + summarization are async in this codebase; the
    // /v1/process route and daemon ticker cover queue draining. Here we only
    // finalize session state + folder context (synchronous parts).
    let _ = eng.sessions.mark_completed(session_id, None);
    trigger_folder_context(eng, session_id);
}

fn trigger_folder_context(eng: &DefaultMemoryEngine, session_id: &str) {
    if !eng.config.folder_context_enabled {
        return;
    }
    let obs = match eng
        .observations
        .list_by_project(eng.proj(), 10000, 0, None, Some("current"), Some(session_id))
    {
        Ok(v) => v,
        Err(_) => return,
    };
    if obs.is_empty() {
        return;
    }
    let proj = Path::new(eng.proj());
    let _ = crate::agents_md::update_folder_context(
        proj,
        &obs,
        &eng.config.folder_context_mode,
        &eng.config.folder_context_filename,
        eng.config.folder_context_max_depth,
    );
}

// ---------------------------------------------------------------------------
// Manager (mirrors adapters/platform/index.ts registry access)
// ---------------------------------------------------------------------------

pub fn builtin_platform_adapters() -> Vec<PlatformAdapterDescriptor> {
    vec![OPEN_CODE_ADAPTER.clone()]
}

pub fn adapter_status_map(d: &PlatformAdapterDescriptor) -> HashMap<String, bool> {
    let mut m = HashMap::new();
    m.insert("nativeSessionLifecycle".into(), d.capabilities.native_session_lifecycle);
    m.insert("nativeToolCapture".into(), d.capabilities.native_tool_capture);
    m.insert("nativeChatCapture".into(), d.capabilities.native_chat_capture);
    m.insert("emulatedIdleFlush".into(), d.capabilities.emulated_idle_flush);
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_tool_execute_after() {
        let raw = serde_json::json!({
            "eventType": "tool.execute.after",
            "payload": {"sessionID": "s1", "callID": "c1", "tool": "Read"},
            "output": {"output": "file contents here", "title": "Read file"}
        });
        let adapter = OpenCodeAdapter;
        let ev = adapter.normalize(&raw).expect("tool event");
        assert_eq!(ev.kind, PlatformEventKind::ToolExecute);
        assert_eq!(ev.platform, "opencode");
        assert_eq!(ev.session_id, "s1");
        assert_eq!(ev.call_id.as_deref(), Some("c1"));
        assert_eq!(ev.tool_name.as_deref(), Some("Read"));
        assert_eq!(ev.output.as_deref(), Some("file contents here"));
    }

    #[test]
    fn normalize_tool_execute_missing_fields_returns_none() {
        let raw = serde_json::json!({
            "eventType": "tool.execute.after",
            "payload": {"sessionID": "s1"},
            "output": {"output": "x"}
        });
        assert!(OpenCodeAdapter.normalize(&raw).is_none());
    }

    #[test]
    fn normalize_chat_message_message_shape() {
        let raw = serde_json::json!({
            "eventType": "chat.message",
            "payload": {"sessionID": "s2"},
            "output": {"message": {"role": "assistant", "content": "hello there user"}}
        });
        let ev = OpenCodeAdapter.normalize(&raw).expect("chat event");
        assert_eq!(ev.kind, PlatformEventKind::ChatMessage);
        assert_eq!(ev.role.as_deref(), Some("assistant"));
        assert_eq!(ev.text.as_deref(), Some("hello there user"));
    }

    #[test]
    fn normalize_chat_message_parts_fallback() {
        let raw = serde_json::json!({
            "eventType": "chat.message",
            "payload": {"sessionID": "s2"},
            "output": {"parts": [{"type": "text", "text": "part one"}, "part two"]}
        });
        let ev = OpenCodeAdapter.normalize(&raw).expect("chat parts event");
        assert_eq!(ev.text.as_deref(), Some("part one\npart two"));
        assert_eq!(ev.role.as_deref(), Some("user"));
    }

    #[test]
    fn normalize_session_events() {
        for (typ, kind) in [
            ("session.idle", PlatformEventKind::IdleFlush),
            ("session.created", PlatformEventKind::SessionStart),
            ("session.started", PlatformEventKind::SessionStart),
            ("session.ended", PlatformEventKind::SessionEnd),
            ("session.completed", PlatformEventKind::SessionEnd),
        ] {
            let raw = serde_json::json!({
                "eventType": "event",
                "payload": {"event": {"type": typ, "properties": {"sessionID": "s3"}}}
            });
            let ev = OpenCodeAdapter.normalize(&raw).unwrap_or_else(|| panic!("event {typ}"));
            assert_eq!(ev.kind, kind, "type {typ}");
        }
        let unknown = serde_json::json!({
            "eventType": "event",
            "payload": {"event": {"type": "message.updated", "properties": {"sessionID": "s3"}}}
        });
        assert!(OpenCodeAdapter.normalize(&unknown).is_none());
    }

    #[test]
    fn normalize_unknown_event_type_returns_none() {
        let raw = serde_json::json!({"eventType": "nope", "payload": {}});
        assert!(OpenCodeAdapter.normalize(&raw).is_none());
        assert!(OpenCodeAdapter.normalize(&serde_json::json!([])).is_none());
        assert!(OpenCodeAdapter.normalize(&serde_json::json!({"payload": {}})).is_none());
    }

    #[test]
    fn extract_concepts_basic() {
        let got = extract_concepts("Refactoring the authentication module to fix token refresh bug");
        assert!(got.contains(&"refactoring".to_string()));
        assert!(got.len() <= 5);
    }
}
