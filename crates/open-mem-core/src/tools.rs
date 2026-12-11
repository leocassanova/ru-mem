// open-mem (Rust) - Tool dispatch shared by daemon HTTP + MCP stdio.
// Mirrors src/adapters/opencode/tools.ts + src/contracts/{api,schemas}.ts
use crate::engine::{DefaultMemoryEngine, SaveInput, UpdatePatchJson};
use crate::types::{ObservationType, SearchQuery};
use anyhow::Result;
use serde_json::{json, Value};

pub fn ok(data: Value) -> Value { json!({"data": data, "error": null, "meta": {}}) }
pub fn fail(code: &str, msg: &str, details: Value) -> Value {
    json!({"data": null, "error": {"code": code, "message": msg, "details": details}, "meta": {}})
}
pub fn val_err(msg: &str) -> String { serde_json::to_string_pretty(&fail("VALIDATION_ERROR", msg, Value::Null)).unwrap() }
fn s(v: &Value, k: &str) -> Option<String> { v.get(k).and_then(|x| x.as_str()).map(|x| x.to_string()) }
fn i64v(v: &Value, k: &str, d: i64) -> i64 { v.get(k).and_then(|x| x.as_i64()).unwrap_or(d) }
fn strs(v: &Value, k: &str) -> Vec<String> {
    v.get(k).and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}
fn typ(v: &Value, k: &str) -> Option<ObservationType> {
    v.get(k).and_then(|x| x.as_str()).and_then(ObservationType::from_str_lossy)
}
fn need_typ(v: &Value, k: &str) -> Result<ObservationType> {
    typ(v, k).ok_or_else(|| anyhow::anyhow!("invalid or missing type"))
}

fn map_search(results: &[crate::types::SearchResult], scope: &str) -> Vec<Value> {
    results.iter().filter(|r| {
        let src = r.source.as_deref().unwrap_or("project");
        scope == "all" || (scope == "user" && src == "user") || (scope != "user" && src != "user")
    }).map(|r| json!({
        "id": r.observation.id, "title": r.observation.title, "type": r.observation.typ.as_str(),
        "summary": r.observation.narrative, "snippet": r.snippet, "score": r.rank,
        "source": r.source.clone().unwrap_or_else(|| "project".into()), "createdAt": r.observation.created_at,
    })).collect()
}

pub async fn execute_tool(engine: &DefaultMemoryEngine, name: &str, args: &Value, session_id: &str) -> String {
    let env: Value = match name {
        "mem-find" => {
            let q = match s(args, "query") { Some(v) if !v.trim().is_empty() => v, _ => return val_err("Invalid find arguments") };
            let limit = i64v(args, "limit", 10).clamp(1, 50);
            let scope = s(args, "scope").unwrap_or_else(|| "project".into());
            let first_type = args.get("types").and_then(|x| x.as_array()).and_then(|a| a.first()).and_then(|x| x.as_str()).and_then(ObservationType::from_str_lossy);
            let query = SearchQuery { query: q, typ: first_type, limit: Some(limit), ..Default::default() };
            match engine.search(&query).await {
                Ok(res) => ok(json!({"results": map_search(&res, &scope), "nextCursor": null})),
                Err(e) => fail("VALIDATION_ERROR", "Invalid find arguments", json!(e.to_string())),
            }
        }
        "mem-history" => {
            let limit = i64v(args, "limit", 5).clamp(1, 20);
            match engine.timeline(limit, s(args,"sessionId").as_deref(), s(args,"anchor").as_deref(),
                i64v(args,"depthBefore",5).clamp(0,20), i64v(args,"depthAfter",5).clamp(0,20)) {
                Ok(rows) => ok(json!({"items": serde_json::to_value(rows).unwrap_or(Value::Null), "nextCursor": null})),
                Err(e) => fail("VALIDATION_ERROR", "Invalid history arguments", json!(e.to_string())),
            }
        }
        "mem-get" => {
            let ids = strs(args, "ids");
            if ids.is_empty() { return val_err("Invalid get arguments"); }
            let limit = i64v(args, "limit", 10).clamp(1, 50);
            match engine.recall(&ids, limit) {
                Ok(obs) => ok(json!({"observations": serde_json::to_value(obs).unwrap_or(Value::Null)})),
                Err(e) => fail("VALIDATION_ERROR", "Invalid get arguments", json!(e.to_string())),
            }
        }
        "mem-create" => {
            let (title, narrative) = match (s(args,"title"), s(args,"narrative")) { (Some(a), Some(b)) => (a,b), _ => return val_err("Invalid create arguments") };
            let t = match need_typ(args, "type") { Ok(v) => v, Err(_) => return val_err("Invalid create arguments") };
            let input = SaveInput { session_id: session_id.into(), title, typ: t, narrative,
                concepts: strs(args,"concepts"), files: strs(args,"files"),
                importance: i64v(args,"importance",3).clamp(1,5), scope: s(args,"scope") };
            match engine.save(input) {
                Ok(Some(obs)) => ok(json!({"observation": serde_json::to_value(obs).unwrap_or(Value::Null)})),
                Ok(None) => fail("CONFLICT", "Unable to create memory", Value::Null),
                Err(e) => fail("VALIDATION_ERROR", "Invalid create arguments", json!(e.to_string())),
            }
        }
        "mem-revise" => {
            let id = match s(args,"id") { Some(v) => v, None => return val_err("Invalid revise arguments") };
            let patch = UpdatePatchJson { id: id.clone(), title: s(args,"title"), narrative: s(args,"narrative"),
                typ: typ(args,"type"), concepts: if args.get("concepts").is_some() { Some(strs(args,"concepts")) } else { None },
                importance: args.get("importance").and_then(|x| x.as_i64()), subtitle: s(args,"subtitle"),
                facts: if args.get("facts").is_some() { Some(strs(args,"facts")) } else { None },
                files_read: if args.get("filesRead").is_some() { Some(strs(args,"filesRead")) } else { None },
                files_modified: if args.get("filesModified").is_some() { Some(strs(args,"filesModified")) } else { None } };
            match engine.update(&patch) {
                Ok(Some(u)) => ok(json!({"previousId": id, "newId": u.id, "observation": serde_json::to_value(u).unwrap_or(Value::Null)})),
                Ok(None) => fail("NOT_FOUND", &format!("Observation {id} not found"), Value::Null),
                Err(e) => fail("VALIDATION_ERROR", "Invalid revise arguments", json!(e.to_string())),
            }
        }
        "mem-remove" => {
            let id = match s(args,"id") { Some(v) => v, None => return val_err("Invalid remove arguments") };
            match engine.delete(&[id.clone()]) {
                Ok(0) => fail("NOT_FOUND", &format!("Observation {id} not found"), Value::Null),
                Ok(_) => ok(json!({"id": id, "tombstoned": true})),
                Err(e) => fail("VALIDATION_ERROR", "Invalid remove arguments", json!(e.to_string())),
            }
        }
        "mem-export" => {
            match engine.export_project(typ(args,"type"), args.get("limit").and_then(|x| x.as_i64())) {
                Ok(payload) => ok(json!({"payload": payload, "format": s(args,"format").unwrap_or_else(|| "json".into())})),
                Err(e) => fail("VALIDATION_ERROR", "Invalid export arguments", json!(e.to_string())),
            }
        }
        "mem-import" => {
            let payload = match s(args,"payload") { Some(v) => v, None => return val_err("Invalid import arguments") };
            let mode_arg = s(args,"mode").unwrap_or_else(|| "skip".into());
            match engine.import_payload(&payload, mode_arg == "replace") {
                Ok((imported, skipped)) => ok(json!({"imported": imported, "skipped": skipped, "mode": mode_arg})),
                Err(e) => fail("VALIDATION_ERROR", "Invalid import arguments", json!(e.to_string())),
            }
        }
        "mem-maintenance" => {
            let action = match s(args,"action") { Some(v) => v, None => return val_err("Invalid maintenance arguments") };
            let (act, dry) = match action.as_str() {
                "folderContextDryRun" => ("clean", true), "folderContextClean" => ("clean", false),
                "folderContextPurge" => ("purge", false), _ => ("rebuild", false),
            };
            match engine.maintain_folder_context(act, dry) {
                Ok(v) => ok(v), Err(e) => fail("VALIDATION_ERROR", "Invalid maintenance arguments", json!(e.to_string())),
            }
        }
        "mem-help" => ok(json!({"guide": engine.guide()})),
        _ => fail("VALIDATION_ERROR", &format!("Unknown tool {name}"), Value::Null),
    };
    serde_json::to_string_pretty(&env).unwrap_or_else(|_| "{}".into())
}
