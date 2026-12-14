# ru-mem — agent notes

Rust port of open-mem (persistent memory for AI coding assistants) + thin TS OpenCode V2 shim. Version `0.14.2` — bump root `Cargo.toml` `[workspace.package].version` and `plugin/package.json` together (manual sync, no script).

Read `README.md` + `docs/rust.md` first; executable sources below win on conflict.

**Upstream: `~/open-mem`** (original TypeScript implementation, remote `github.com/clopca/open-mem`). This repo (`leocassanova/ru-mem`) ports it 1:1 — Rust `crates/` mirrors TS `src/` modules (`config.ts` → `config.rs`, `core/memory-engine.ts` → `engine.rs`, `adapters/mcp/server.ts`, `ai/prompts.ts` → `prompts.rs`, etc.), DB schema/config/`OPEN_MEM_*` env surface stay TS-compatible. For behavior questions, diff against `~/open-mem/src/` rather than guessing. Note upstream also carries its own `crates/` copy (identical `Cargo.toml` workspace) plus TS-only extras this port drops: dashboard, Claude Code/Cursor adapters (`src/claude-code.ts`, `src/cursor.ts`), Bun build pipeline (`package.json` scripts). Port-specific deltas: V2 shim in `plugin/` (upstream ships built `dist/` bundles + V1-style `src/index.ts`), in-process cosine vectors instead of sqlite-vec.

**Scope decision: OpenCode-only.** Claude Code/Cursor support intentionally dropped — no platform adapters, bridge-client, `platform-worker`, daemon supervision (manager/pid/reaper), or `utils/bun-path`; see `todo.md` N/A items. `engine.adapter_statuses()` still returns the 3 static rows (claude-code/cursor `enabled:false`) purely for `/v1/platforms` + dashboard contract compatibility — that doesn't imply those platforms work. Remaining work items live in `todo.md` (4 categories, do 1 small batch + `cargo test` at a time).

## Layout (non-obvious wiring)

| Path | Role |
|---|---|
| `crates/open-mem-core/src/` | All logic: `config`, `db` (SQLite+FTS5), `repos`, `search` (hybrid RRF), `ai`, `prompts`, `context`, `privacy`, `agents_md`, `engine` (`DefaultMemoryEngine`), `tools` (dispatch), `platform` (OpenCode event normalization + chat capture), `http_api` (loopback server). Public surface re-exported in `lib.rs`. |
| `crates/open-mem-daemon/src/main.rs` | Binary `open-mem-daemon`: HTTP daemon + queue ticker. |
| `crates/open-mem-mcp/src/main.rs` | Binary `open-mem-mcp`: stdio JSON-RPC MCP server. |
| `crates/open-mem-cli/src/main.rs` | Binary **`open-mem`** (package name is `open-mem-cli`): `setup\|daemon\|doctor\|maintenance\|version`. |
| `plugin/src/index.ts` | TS V2 shim entry (`Plugin.define`); envelope builders in `plugin/src/platform-events.ts`, tests in `plugin/test/`. No build step — `package.json` exports `./src/index.ts` directly, `tsconfig.json` is `noEmit`. |

No CI, Makefile, lint/format config, or pre-commit hooks in repo. Don't invent gates; `cargo test` is the gate (see below).

## Build / test / smoke

```sh
cargo build --release        # → target/release/{open-mem-daemon,open-mem-mcp,open-mem}
cargo test                   # workspace; unit tests live only in open-mem-core (search, context, prompts, privacy, agents_md)
cargo test -p open-mem-core <test_name_substring>   # single test
cargo check/build -p open-mem-core                 # focused crate check
cd plugin && npx tsc --noEmit                      # plugin has no npm scripts
```

Known noise: `cargo test --no-run` warns `thiserror` + `tracing-subscriber` unused in `open-mem-core` — pre-existing, don't chase blindly.

Smoke (no OpenCode needed; ingest needs ≥50 chars = `minOutputLength`):

```sh
OPEN_MEM_DB_PATH=/tmp/opencode/om-test.db ./target/release/open-mem-daemon --project /tmp/opencode/om-proj &
curl localhost:3738/v1/health
curl -XPOST localhost:3738/v1/ingest -d '{"sessionId":"s1","toolName":"Read","output":"<50+ chars>","callId":"c1"}'
curl -XPOST localhost:3738/v1/process -d '{"sessionId":"s1"}'
curl localhost:3738/v1/context
```

`open-mem doctor [--project DIR]` validates config (exit 2 on error), migrates DB, prints integrity + WAL checkpoint.

## Architecture gotchas

- **Daemon owns the DB/engine.** `plugin/` and `open-mem-mcp` are transports only; logic changes go in `open-mem-core` (`engine.rs`/`tools.rs`), not in shim/MCP wrappers.
- **HTTP API** (`http_api.rs: serve/route/route2`, hand-rolled tokio TCP, no framework): `GET /v1/health|context`, `POST /v1/ingest|process|compress-with-context`, `/v1/tools/{name}`, `GET /v1/config/effective`, `/v1/memory/{observations,stats,sessions,search}`, `POST /v1/memory/recall`, `/v1/maintenance/folder-context/{dry-run,clean,rebuild,purge}`. Default `127.0.0.1:3738` (`OPEN_MEM_DAEMON_HOST/PORT`, daemon `--port` flag overrides config).
- **Daemon startup sequence** (`open-mem-daemon/src/main.rs`): `resolve_config(project)` → `ensure_db_directory` → `create_database` → `migrate()` → engine → spawn queue ticker (`process_pending` every `batchIntervalMs`, min 1000ms) → `http_api::serve`. Same resolve+migrate pattern in MCP and CLI — changes there usually belong in `config.rs`/`db.rs`.
- **Vectors are in-process, not sqlite-vec.** Root `Cargo.toml` comment: bundled rusqlite doesn't register sqlite-vec, so `search.rs` does cosine over the `embedding` column merged with FTS5 via RRF (k=60). `Database.has_vector_extension` is hard-coded `false`. Don't add sqlite-vec loading without revisiting this.
- **DB schema is TS-compatible** (`.open-mem/memory.db`, FTS5 porter, superseded/tombstone lineage). Migrations in `db.rs` must stay backward-compatible with existing user DBs.
- **`graphify-out/` is gitignored and usually absent** — don't expect a committed graph here; global graphify rules only apply if you generate one.

## Config

`resolve_config(project)` in `crates/open-mem-core/src/config.rs`: defaults → `<project>/.open-mem/config.json` → `OPEN_MEM_*` env overrides (full list at `config.rs:247+`, e.g. `OPEN_MEM_DB_PATH`, `OPEN_MEM_PROVIDER/MODEL/API_KEY`, `OPEN_MEM_COMPRESSION`, `OPEN_MEM_BATCH_SIZE`, `OPEN_MEM_RETENTION_DAYS`, `OPEN_MEM_EMBEDDING_*`, `OPEN_MEM_CONFLICT_RESOLUTION`, `OPEN_MEM_CONFLICT_BAND_LOW/HIGH`). `fallbackProviders` (default none, env `OPEN_MEM_FALLBACK_PROVIDERS`) extends the AI call chain in `ai.rs`: primary → each fallback provider with its upstream default model (`gpt-4o-mini`, `claude-sonnet-4-20250514`, …); failover only on retryable errors (429/500/503/overloaded), never on config errors (400/401/403) or from the last provider — mirrors upstream `FallbackLanguageModel`. Gemini calls are spaced per model via `enforce_rate_limit_for(model)` (`minimum_delay_ms(model)` since last call for that model); RPM table mirrors upstream (`gemini-2.5-flash-lite` 10 → 6100ms, unknown/non-Gemini models 5 → 12100ms) and only applies to google/gemini providers. Provider failures are classified structurally via `AiError` (`Http{status,body}`/`Network`/`NoApiKey`/`NoEndpoint`/`EmptyCompletion`/`Parse`, `Display` keeps the legacy `provider error {status}:` format) + `is_retryable`/`is_config_error` mirroring `src/ai/errors.ts` — `NoApiKey` is intentionally neither (upstream has no status for it), so fallback stops via non-retryable. Config field names are camelCase serde renames mirroring the original TS config — keep that surface stable. Note: `conflictResolutionEnabled` (default off, bands 0.7/0.92) gates AI conflict eval in `process_pending`; the older `conflictDetectionEnabled` field is dead (nothing reads it) — don't wire new logic to it. Dedup only runs when embeddings are active (`embeddingEnabled || embeddingProvider`, matching upstream `embeddingModel` gate); local hash embeddings are stored only then too (`search.rs::embed_and_store` is gated, not unconditional). Entity extraction (`entityExtractionEnabled`, default off) runs best-effort after create in `process_pending`; `entity_observations`/`entity_relations` have FKs to `observations`, so links silently no-op (`INSERT OR IGNORE`) when the observation row doesn't exist yet.

Three different "model" defaults — don't confuse them:
- Core/daemon AI path: `provider=google`, `model=gemini-2.5-flash-lite` (`config.rs` defaults).
- Plugin compression: `opencode/deepseek-v4.1-flash-free`, overridable via plugin `options.modelRef` (`"provider/model-id"`) or `OPEN_MEM_MODEL`. This machine uses `omnilb/auto/reasoning` via `~/.opencode/opencode.json` (outside repo).
- `modelRef=false` (or `"false"`) disables plugin AI compression → daemon fallback ingest.

## Plugin shim (`plugin/src/index.ts`) — sync points

- **Compression prompt duplication:** `buildCompressionPrompt` in the shim must match `build_compression_prompt` in `crates/open-mem-core/src/prompts.rs` — daemon parses the XML verbatim via `parse_observation_response`. Change both together. Shim truncates tool output to 50k chars before generating; generation failure falls back to plain `/v1/ingest` (generic observation).
- **Tool definitions duplicated 3×:** shim `TOOLS`, MCP `tool_defs()` (`open-mem-mcp/src/main.rs`), and dispatch in core `tools.rs`. Changing any `mem-*` tool's schema requires updating all three (plus README list). Tools: `mem-find|history|get|create|revise|remove|export|import|maintenance|help`.
- **Daemon autostart:** shim probes `/v1/health` (base from `OPEN_MEM_DAEMON_URL`, default `http://127.0.0.1:3738`), else spawns binary found via `OPEN_MEM_BIN` → PATH → `<repo>/target/{release,debug}/open-mem-daemon` → `~/.local/bin` → `~/.cargo/bin`, detached. `OPEN_MEM_DAEMON_AUTOSTART=false` disables. Gotcha: plugin option `daemonUrl` sets `process.env.OPEN_MEM_DAEMON_URL` in `setup()`, but `BASE` was already bound at module load — set the env var before load instead.
- **Capture rules:** `execute.after` hook only for `completed`, non-`mem-*` tools; `session.idle` event triggers `/v1/process` + folder-context rebuild; `context`/`compaction` hooks inject from `/v1/context`. Shim capture now goes through core `POST /v1/platform/event` (`platform.rs`): envelopes built in `plugin/src/platform-events.ts` (`tool.execute.after` fallback when AI compression fails, `chat.message` from the `prompt` hook for user text, `session.created`/`session.idle` lifecycle) → normalized in Rust → dispatch (tool→ingest, chat user→observation, session lifecycle). `/v1/ingest` is no longer called by the shim; AI compression still tries `/v1/compress-with-context` first. Shim builder tests: `cd plugin && node --experimental-strip-types --test test/platform-events.test.ts`.

## MCP server

Stdio JSON-RPC, `initialize` handshake required before other methods (protocols `2024-11-05`…`2025-11-25`; unsupported → `-32602`, uninitialized → `-32002`). `--project DIR` arg like daemon/CLI. Same 10 `mem-*` tools via `tools::execute_tool(engine, name, args, "mcp")`.

## Repo hygiene

- Gitignored, never commit: `target/`, `.open-mem/`, `plugin/node_modules/`, `plugin/package-lock.json`, `graphify-out/`.
- No root `AGENTS.md`/`opencode.json` existed before this file; install config lives in `~/.opencode/opencode.json` (plugin package pointing at `/home/tux/ru-mem/plugin`) and `~/.config/opencode/opencode.json` (MCP server) — outside this repo.
- README/docs mix Indonesian + English; code comments are English — match file you're editing.
