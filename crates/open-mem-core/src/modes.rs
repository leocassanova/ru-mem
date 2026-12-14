// =============================================================================
// open-mem (Rust) — Modes Resolver & Loader + Event Bus
// Mirrors src/modes/resolver.ts + loader.ts + src/events/bus.ts
// =============================================================================

use crate::types::ModeConfig;
use std::collections::HashMap;

pub fn default_code_mode() -> ModeConfig {
    ModeConfig {
        id: "code".into(),
        extends: None,
        locale: None,
        name: "Code".into(),
        observation_types: vec![
            "decision".into(),
            "bugfix".into(),
            "feature".into(),
            "refactor".into(),
            "discovery".into(),
            "change".into(),
        ],
        concept_vocabulary: vec![
            "how-it-works".into(),
            "why-it-exists".into(),
            "what-changed".into(),
            "problem-solution".into(),
            "gotcha".into(),
            "pattern".into(),
            "trade-off".into(),
        ],
        entity_types: vec![
            "technology".into(),
            "library".into(),
            "pattern".into(),
            "concept".into(),
            "file".into(),
            "person".into(),
            "project".into(),
            "other".into(),
        ],
        relationship_types: vec![
            "uses".into(),
            "depends_on".into(),
            "implements".into(),
            "extends".into(),
            "related_to".into(),
            "replaces".into(),
            "configures".into(),
        ],
        prompt_overrides: None,
    }
}

pub struct ModeResolver {
    modes: HashMap<String, ModeConfig>,
}

impl Default for ModeResolver {
    fn default() -> Self {
        let mut r = Self { modes: HashMap::new() };
        let code = default_code_mode();
        r.modes.insert(code.id.clone(), code);
        r
    }
}

impl ModeResolver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, mode: ModeConfig) {
        self.modes.insert(mode.id.clone(), mode);
    }

    pub fn resolve(&self, mode_id: &str) -> ModeConfig {
        self.modes.get(mode_id).cloned().unwrap_or_else(default_code_mode)
    }
}

// Simple event bus stub for repository notifications
pub struct MemoryEventBus {
    listeners: HashMap<String, Vec<Box<dyn Fn(&serde_json::Value) + Send + Sync>>>,
}

impl Default for MemoryEventBus {
    fn default() -> Self {
        Self { listeners: HashMap::new() }
    }
}

impl MemoryEventBus {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on<F>(&mut self, event: &str, callback: F)
    where
        F: Fn(&serde_json::Value) + Send + Sync + 'static,
    {
        self.listeners.entry(event.to_string()).or_default().push(Box::new(callback));
    }

    pub fn emit(&self, event: &str, payload: &serde_json::Value) {
        if let Some(list) = self.listeners.get(event) {
            for cb in list {
                cb(payload);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mode_resolver() {
        let resolver = ModeResolver::new();
        let code = resolver.resolve("code");
        assert_eq!(code.name, "Code");
        let unknown = resolver.resolve("unknown-mode");
        assert_eq!(unknown.id, "code"); // fallback
    }

    #[test]
    fn test_event_bus() {
        let mut bus = MemoryEventBus::new();
        let called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let c = called.clone();
        bus.on("observation:created", move |_| {
            c.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        bus.emit("observation:created", &serde_json::json!({"id": "1"}));
        assert!(called.load(std::sync::atomic::Ordering::SeqCst));
    }
}
