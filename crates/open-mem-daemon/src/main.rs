// open-mem-daemon: loopback HTTP API + queue worker. Owns engine+SQLite.
use open_mem_core::config::{ensure_db_directory, resolve_config};
use open_mem_core::db::create_database;
use open_mem_core::engine::DefaultMemoryEngine;
use open_mem_core::http_api;
use std::path::PathBuf;
use std::sync::Arc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mut project = std::env::current_dir()?;
    let mut port_override: Option<u16> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--project" if i + 1 < args.len() => { project = PathBuf::from(&args[i+1]); i += 2; }
            "--port" if i + 1 < args.len() => { port_override = args[i+1].parse().ok(); i += 2; }
            "-h" | "--help" => { println!("open-mem-daemon [--project DIR] [--port N]"); return Ok(()); }
            _ => { i += 1; }
        }
    }
    let cfg = resolve_config(&project);
    let _ = tracing_subscriber::fmt().with_env_filter(format!("open_mem={}", cfg.log_level)).try_init();
    let db_path = ensure_db_directory(&cfg, &project);
    let db = create_database(&db_path)?;
    db.migrate()?;
    let engine = Arc::new(DefaultMemoryEngine::new(cfg.clone(), project.clone(), Arc::new(db)));
    // queue ticker
    {
        let eng = engine.clone();
        let interval = std::time::Duration::from_millis(cfg.batch_interval_ms.max(1000) as u64);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                let _ = eng.process_pending(None).await;
            }
        });
    }
    let port = port_override.unwrap_or(cfg.daemon_port);
    let host = cfg.daemon_host.clone();
    let dash = std::env::var("OPEN_MEM_DASHBOARD_DIR").ok().map(PathBuf::from)
        .or_else(|| { let d = project.join("dashboard-dist"); if d.exists() { Some(d) } else { None } });
    http_api::serve(engine, &host, port, dash).await
}
