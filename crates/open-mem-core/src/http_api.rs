// open-mem (Rust) - Hand-rolled loopback HTTP/1.1 API for daemon + V2 shim.
// Routes: /v1/health /v1/ingest /v1/process /v1/context /v1/tools/{name}
//         /v1/compress-with-context /v1/platform/event /v1/memory/* /v1/config/effective
//         /v1/maintenance/folder-context/{dry-run,clean,rebuild,purge}
use crate::engine::DefaultMemoryEngine;
use crate::platform::PlatformIngestionRuntime;
use crate::tools;
use crate::types::{ObservationType, SearchQuery};
use anyhow::Result;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

pub async fn serve(engine: Arc<DefaultMemoryEngine>, host: &str, port: u16, dashboard_dir: Option<std::path::PathBuf>) -> Result<()> {
    let listener = TcpListener::bind((host, port)).await?;
    tracing::info!("[open-mem] daemon listening on http://{host}:{port}");
    loop {
        let (mut sock, _) = listener.accept().await?;
        let eng = engine.clone();
        let dash = dashboard_dir.clone();
        tokio::spawn(async move { let _ = handle_conn(&mut sock, &eng, dash.as_deref()).await; });
    }
}

async fn handle_conn(sock: &mut tokio::net::TcpStream, eng: &Arc<DefaultMemoryEngine>, dash: Option<&std::path::Path>) -> Result<()> {
    let mut buf = vec![0u8; 65536];
    let mut data: Vec<u8> = Vec::new();
    let mut header_end: Option<usize> = None;
    let mut content_len: usize = 0;
    loop {
        let n = sock.read(&mut buf).await?;
        if n == 0 { break; }
        data.extend_from_slice(&buf[..n]);
        if header_end.is_none() {
            if let Some(p) = find(&data, b"\r\n\r\n") {
                header_end = Some(p + 4);
                let head = String::from_utf8_lossy(&data[..p]).to_lowercase();
                for line in head.lines() { if let Some(v) = line.strip_prefix("content-length:") { content_len = v.trim().parse().unwrap_or(0); } }
            }
        }
        if let Some(he) = header_end { if data.len() >= he + content_len { break; } }
        if data.len() > 8 * 1024 * 1024 { break; }
    }
    if data.is_empty() { return Ok(()); }
    let he = header_end.unwrap_or(data.len().min(4));
    let head = String::from_utf8_lossy(&data[..he.min(data.len())]).to_string();
    let mut parts = head.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_uppercase();
    let raw_path = parts.next().unwrap_or("/").to_string();
    let body_bytes = if data.len() > he { &data[he..] } else { &[][..] };
    let body: Value = if body_bytes.is_empty() { Value::Null } else { serde_json::from_slice(body_bytes).unwrap_or(Value::Null) };
    let (path, query) = match raw_path.split_once('?') { Some((a,b)) => (a.to_string(), b.to_string()), None => (raw_path, String::new()) };
    let q = parse_query(&query);
    let (status, ctype, payload) = route(eng, &method, &path, &q, &body, dash).await;
    let resp = format!("HTTP/1.1 {status} OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}", payload.len(), payload = payload);
    sock.write_all(resp.as_bytes()).await?;
    Ok(())
}
fn find(h: &[u8], n: &[u8]) -> Option<usize> { h.windows(n.len()).position(|w| w == n) }
fn parse_query(q: &str) -> std::collections::HashMap<String,String> {
    let mut m = std::collections::HashMap::new();
    for pair in q.split('&') { if let Some((k,v)) = pair.split_once('=') { m.insert(urldec(k), urldec(v)); } }
    m
}
fn urldec(s: &str) -> String {
    let mut out = String::new(); let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' { let h1 = chars.next().unwrap_or('0'); let h2 = chars.next().unwrap_or('0');
            let hex = format!("{h1}{h2}"); if let Ok(n) = u8::from_str_radix(&hex, 16) { out.push(n as char); } }
        else if c == '+' { out.push(' '); } else { out.push(c); }
    } out
}
fn j(v: Value) -> String { serde_json::to_string(&v).unwrap_or_else(|_| "{}".into()) }
fn qs(q: &std::collections::HashMap<String,String>, k: &str) -> Option<String> { q.get(k).cloned() }

async fn route(eng: &Arc<DefaultMemoryEngine>, method: &str, path: &str, q: &std::collections::HashMap<String,String>, body: &Value, dash: Option<&std::path::Path>) -> (u16, &'static str, String) {
    let js = "application/json";
    // health / context / ingest / process
    if path == "/v1/health" && method == "GET" { return (200, js, j(eng.health())); }
    if path == "/v1/context" && method == "GET" {
        let mode = qs(q,"mode").unwrap_or_else(|| "normal".into());
        return match eng.build_context(&mode) { Ok(c) => (200, js, j(json!({"context": c, "mode": mode}))), Err(e) => (500, js, j(json!({"error": e.to_string()}))) };
    }
    if path == "/v1/ingest" && method == "POST" {
        let sid = body.get("sessionId").and_then(|v| v.as_str()).unwrap_or("default");
        let tool = body.get("toolName").and_then(|v| v.as_str()).unwrap_or("");
        let out = body.get("output").and_then(|v| v.as_str()).unwrap_or("");
        let call = body.get("callId").and_then(|v| v.as_str()).unwrap_or("");
        return match eng.ingest(sid, tool, out, call) { Ok(()) => (200, js, j(json!({"ok":true}))), Err(e) => (500, js, j(json!({"error":e.to_string()}))) };
    }
    if path == "/v1/process" && method == "POST" {
        let sid = body.get("sessionId").and_then(|v| v.as_str()).map(|s| s.to_string());
        return match eng.process_pending(sid.as_deref()).await { Ok(n) => (200, js, j(json!({"processed": n}))), Err(e) => (500, js, j(json!({"error":e.to_string()}))) };
    }
    if path == "/v1/compress-with-context" && method == "POST" {
        let sid = body.get("sessionId").and_then(|v| v.as_str()).unwrap_or("default");
        let tool = body.get("toolName").and_then(|v| v.as_str()).unwrap_or("");
        let out = body.get("toolOutput").and_then(|v| v.as_str()).unwrap_or("");
        let gen = body.get("generatedText").and_then(|v| v.as_str()).unwrap_or("");
        return match eng.compress_with_generated(sid, tool, out, gen) {
            Ok(Some(o)) => (200, js, j(json!({"observation": serde_json::to_value(o).unwrap_or(Value::Null)}))),
            Ok(None) => (200, js, j(json!({"observation": null}))),
            Err(e) => (500, js, j(json!({"error": e.to_string()}))),
        };
    }
    if path == "/v1/platform/event" && method == "POST" {
        // OpenCode-only: body is {eventType, payload, output} in V2 hook shape.
        let rt = PlatformIngestionRuntime::new(eng);
        return match rt.ingest_raw(body) { Ok(b) => (200, js, j(json!({"ok":true,"ingested":b}))), Err(e) => (500, js, j(json!({"error":e.to_string()}))) };
    }
    if let Some(name) = path.strip_prefix("/v1/tools/") {
        if method == "POST" {
            let args = body.get("args").cloned().unwrap_or(Value::Object(Default::default()));
            let sid = body.get("sessionId").and_then(|v| v.as_str()).unwrap_or("mcp");
            let text = tools::execute_tool(eng, name, &args, sid).await;
            return (200, js, text);
        }
    }
    route2(eng, method, path, q, body, dash).await
}

async fn route2(eng: &Arc<DefaultMemoryEngine>, method: &str, path: &str, q: &std::collections::HashMap<String,String>, body: &Value, dash: Option<&std::path::Path>) -> (u16, &'static str, String) {
    let js = "application/json";
    if path == "/v1/memory/observations" && method == "GET" {
        let lim = qs(q,"limit").and_then(|v| v.parse().ok()).unwrap_or(50i64);
        let off = qs(q,"offset").and_then(|v| v.parse().ok()).unwrap_or(0i64);
        let typ = qs(q,"type").and_then(|v| ObservationType::from_str_lossy(&v));
        let st = qs(q,"state");
        match eng.list_observations(lim, off, typ, qs(q,"sessionId").as_deref(), st.as_deref()) {
            Ok(v) => return (200, js, j(json!({"observations": serde_json::to_value(v).unwrap_or(Value::Null)}))),
            Err(e) => return (500, js, j(json!({"error": e.to_string()}))),
        }
    }
    if path == "/v1/memory/stats" && method == "GET" { return match eng.stats() { Ok(v) => (200, js, j(v)), Err(e) => (500, js, j(json!({"error":e.to_string()}))) }; }
    if path == "/v1/memory/sessions" && method == "GET" {
        let lim = qs(q,"limit").and_then(|v| v.parse().ok()).unwrap_or(20i64);
        return match eng.list_sessions(lim) { Ok(v) => (200, js, j(json!({"sessions": serde_json::to_value(v).unwrap_or(Value::Null)}))), Err(e) => (500, js, j(json!({"error":e.to_string()}))) };
    }
    if path == "/v1/memory/search" && method == "GET" {
        let qq = qs(q,"q").unwrap_or_default();
        let lim = qs(q,"limit").and_then(|v| v.parse().ok()).unwrap_or(10i64);
        let query = SearchQuery { query: qq, limit: Some(lim), ..Default::default() };
        return match eng.search(&query).await { Ok(v) => (200, js, j(json!({"results": serde_json::to_value(v).unwrap_or(Value::Null)}))), Err(e) => (500, js, j(json!({"error":e.to_string()}))) };
    }
    if path == "/v1/memory/recall" && method == "POST" {
        let ids: Vec<String> = body.get("ids").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        let lim = body.get("limit").and_then(|v| v.as_i64()).unwrap_or(10);
        return match eng.recall(&ids, lim) { Ok(v) => (200, js, j(json!({"observations": serde_json::to_value(v).unwrap_or(Value::Null)}))), Err(e) => (500, js, j(json!({"error":e.to_string()}))) };
    }
    if path == "/v1/config/effective" && method == "GET" { return (200, js, j(eng.config.to_json())); }
    if let Some(act) = path.strip_prefix("/v1/maintenance/folder-context/") {
        let (a, dry) = match act { "dry-run" => ("clean", true), "clean" => ("clean", false), "rebuild" => ("rebuild", false), "purge" => ("purge", false), _ => return (404, js, j(json!({"error":"unknown action"}))) };
        return match eng.maintain_folder_context(a, dry) { Ok(v) => (200, js, j(v)), Err(e) => (500, js, j(json!({"error":e.to_string()}))) };
    }
    if method == "GET" {
        if let Some(dir) = dash {
            let rel = path.trim_start_matches('/');
            let file = if rel.is_empty() { dir.join("index.html") } else { dir.join(rel) };
            if file.is_file() {
                if let Ok(content) = std::fs::read_to_string(&file) {
                    let ct = if file.extension().map(|e| e=="js").unwrap_or(false) { "application/javascript" } else if file.extension().map(|e| e=="css").unwrap_or(false) { "text/css" } else { "text/html" };
                    return (200, ct, content);
                }
            }
        }
    }
    (404, js, j(json!({"error":"not found","path":path})))
}
