// open-mem CLI: setup / daemon / doctor / maintenance / version
use open_mem_core::config::{ensure_db_directory, resolve_config, validate_config};
use open_mem_core::db::create_database;

fn project_arg(args: &[String]) -> std::path::PathBuf {
    let mut p = std::env::current_dir().unwrap_or_else(|_| ".".into());
    let mut i = 1; while i < args.len() { if args[i] == "--project" && i + 1 < args.len() { p = args[i+1].clone().into(); i += 2; } else { i += 1; } }
    p
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("");
    let project = project_arg(&args);
    match cmd {
        "setup" | "install" => {
            println!("// OpenCode V2: add to opencode.json(c):");
            println!("{{ \"$schema\": \"https://opencode.ai/config.json\", \"plugins\": [{{\"package\": \"./plugin\", \"options\": {{}}}}] }}");
            println!();
            println!("// Or copy plugin/ to .opencode/plugins/open-mem/ (auto-discovery).");
            println!("// Daemon autostart: OPEN_MEM_DAEMON_AUTOSTART=true (default), binary via OPEN_MEM_BIN or PATH.");
        }
        "daemon" => {
            let bin = std::env::var("OPEN_MEM_BIN").unwrap_or_else(|_| "open-mem-daemon".into());
            let st = tokio::process::Command::new(bin).arg("--project").arg(&project).status().await?;
            std::process::exit(st.code().unwrap_or(1));
        }
        "doctor" => {
            let cfg = resolve_config(&project);
            let errs = validate_config(&cfg);
            println!("provider={} model={}", cfg.provider, cfg.model);
            println!("dbPath={} daemon={}:{}", cfg.db_path, cfg.daemon_host, cfg.daemon_port);
            if !errs.is_empty() { for e in &errs { println!("ERROR: {e}"); } std::process::exit(2); }
            let db_path = ensure_db_directory(&cfg, &project);
            let db = create_database(&db_path)?; db.migrate()?;
            println!("database={} integrity={}", db_path.display(), db.integrity_check()?);
            db.checkpoint_wal()?; println!("doctor: ok");
        }
        "maintenance" => {
            let cfg = resolve_config(&project);
            let db_path = ensure_db_directory(&cfg, &project);
            let db = create_database(&db_path)?; db.migrate()?;
            db.checkpoint_wal()?; println!("checkpoint ok, integrity={}", db.integrity_check()?);
        }
        "version" | "--version" | "-V" => println!("open-mem {}", env!("CARGO_PKG_VERSION")),
        _ => {
            println!("open-mem {}\nusage: open-mem <setup|daemon|doctor|maintenance|version> [--project DIR]", env!("CARGO_PKG_VERSION"));
            if !cmd.is_empty() && cmd != "help" && cmd != "--help" { std::process::exit(2); }
        }
    }
    Ok(())
}
