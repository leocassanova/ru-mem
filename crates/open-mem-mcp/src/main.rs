// open-mem-mcp: stdio JSON-RPC MCP server (mirrors src/adapters/mcp/server.ts)
use open_mem_core::config::{ensure_db_directory, resolve_config};
use open_mem_core::db::create_database;
use open_mem_core::engine::DefaultMemoryEngine;
use open_mem_core::tools;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::sync::Arc;

fn tool_defs() -> Value {
    let t = |name: &str, desc: &str, props: Value, req: Vec<&str>| json!({
        "name": name, "description": desc,
        "inputSchema": {"type":"object","properties":props,"required":req,"additionalProperties":false}
    });
    let otyp = json!({"type":"string","enum":["decision","bugfix","feature","refactor","discovery","change"]});
    json!([
        t("mem-find","Search open-mem persistent memory for past tool outputs, decisions, and session context.", json!({"query":{"type":"string"},"scope":{"type":"string","enum":["project","user","all"]},"types":{"type":"array","items":otyp},"limit":{"type":"integer","minimum":1,"maximum":50},"cursor":{"type":"string"},"include":{"type":"object","properties":{"snippets":{"type":"boolean"},"scores":{"type":"boolean"},"relations":{"type":"boolean"}}} }), vec!["query"]),
        t("mem-history","Browse recent sessions and summaries as a timeline.", json!({"limit":{"type":"integer","minimum":1,"maximum":20},"cursor":{"type":"string"},"sessionId":{"type":"string"},"anchor":{"type":"string"},"depthBefore":{"type":"integer","minimum":0,"maximum":20},"depthAfter":{"type":"integer","minimum":0,"maximum":20}}), vec![]),
        t("mem-get","Fetch full memory details by ID.", json!({"ids":{"type":"array","items":{"type":"string"}},"includeHistory":{"type":"boolean"},"limit":{"type":"integer","minimum":1,"maximum":50}}), vec!["ids"]),
        t("mem-create","Save a memory manually.", json!({"title":{"type":"string"},"type":otyp,"narrative":{"type":"string"},"concepts":{"type":"array","items":{"type":"string"}},"files":{"type":"array","items":{"type":"string"}},"importance":{"type":"integer","minimum":1,"maximum":5},"scope":{"type":"string","enum":["project","user"]}}), vec!["title","type","narrative"]),
        t("mem-revise","Revise an existing memory (creates new revision).", json!({"id":{"type":"string"},"title":{"type":"string"},"narrative":{"type":"string"},"type":otyp,"concepts":{"type":"array","items":{"type":"string"}},"importance":{"type":"integer","minimum":1,"maximum":5},"reason":{"type":"string"}}), vec!["id"]),
        t("mem-remove","Remove a memory (tombstone).", json!({"id":{"type":"string"},"reason":{"type":"string"}}), vec!["id"]),
        t("mem-export","Export project memories as JSON.", json!({"scope":{"type":"string","enum":["project"]},"type":otyp,"limit":{"type":"integer"},"format":{"type":"string","enum":["json"]}}), vec![]),
        t("mem-import","Import memories from a JSON export.", json!({"payload":{"type":"string"},"mode":{"type":"string","enum":["skip","merge","replace"]}}), vec!["payload"]),
        t("mem-maintenance","Run folder-context maintenance.", json!({"action":{"type":"string","enum":["folderContextDryRun","folderContextClean","folderContextRebuild","folderContextPurge"]}}), vec!["action"]),
        t("mem-help","Show open-mem workflow guide.", json!({}), vec![]),
    ])
}

fn send(out: &mut impl Write, v: Value) { let _ = writeln!(out, "{}", v.to_string()); let _ = out.flush(); }
fn err_resp(id: Value, code: i64, msg: &str, data: Option<Value>) -> Value {
    let mut e = json!({"code": code, "message": msg}); if let Some(d) = data { e["data"] = d; }
    json!({"jsonrpc":"2.0","id":id,"error":e})
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mut project = std::env::current_dir()?;
    let mut i = 1;
    while i < args.len() { if args[i] == "--project" && i + 1 < args.len() { project = args[i+1].clone().into(); i += 2; } else { i += 1; } }
    let cfg = resolve_config(&project);
    let db_path = ensure_db_directory(&cfg, &project);
    let db = create_database(&db_path)?; db.migrate()?;
    let engine = Arc::new(DefaultMemoryEngine::new(cfg, project, Arc::new(db)));
    let supported = ["2024-11-05".to_string(), "2025-03-26".to_string(), "2025-06-18".to_string(), "2025-11-25".to_string()];
    let mut initialized = false;
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = match line { Ok(l) => l, Err(_) => break };
        let trimmed = line.trim(); if trimmed.is_empty() { continue; }
        let msg: Value = match serde_json::from_str(trimmed) { Ok(v) => v, Err(_) => { send(&mut stdout, err_resp(Value::Null, -32700, "Parse error", None)); continue; } };
        if msg.get("jsonrpc").and_then(|v| v.as_str()) != Some("2.0") || msg.get("method").is_none() { send(&mut stdout, err_resp(Value::Null, -32600, "Invalid Request", None)); continue; }
        let method = msg["method"].as_str().unwrap_or("").to_string();
        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        if method == "notifications/initialized" { initialized = true; continue; }
        if id.is_null() { continue; }
        if method == "initialize" {
            let req = msg.get("params").and_then(|p| p.get("protocolVersion")).and_then(|v| v.as_str()).unwrap_or("2024-11-05").to_string();
            if !supported.contains(&req) { send(&mut stdout, err_resp(id, -32602, &format!("Unsupported protocol version: {req}"), Some(json!({"supported": supported})))); continue; }
            initialized = true;
            send(&mut stdout, json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":req,"capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"open-mem","version":env!("CARGO_PKG_VERSION")}}}));
            continue;
        }
        if !initialized { send(&mut stdout, err_resp(id, -32002, "Server not initialized", None)); continue; }
        match method.as_str() {
            "tools/list" => send(&mut stdout, json!({"jsonrpc":"2.0","id":id,"result":{"tools":tool_defs()}})),
            "ping" => send(&mut stdout, json!({"jsonrpc":"2.0","id":id,"result":{}})),
            "tools/call" => {
                let params = msg.get("params").cloned().unwrap_or(Value::Null);
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
                if name.is_empty() {
                    let text = serde_json::to_string_pretty(&tools::fail("VALIDATION_ERROR", "name: required", Value::Null)).unwrap_or_default();
                    send(&mut stdout, json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":text}],"isError":true}})); continue;
                }
                let text = tools::execute_tool(&engine, &name, &arguments, "mcp").await;
                let is_err = text.contains("\"error\": {") || text.contains("\"error\":{");
                send(&mut stdout, json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":text}],"isError":is_err}}));
            }
            _ => send(&mut stdout, err_resp(id, -32601, &format!("Method not found: {method}"), None)),
        }
    }
    Ok(())
}
