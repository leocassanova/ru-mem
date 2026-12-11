# ru-mem — TODO Porting dari open-mem (TypeScript)

Status acuan: Rust workspace di `crates/open-mem-{core,daemon,mcp,cli}` + shim V2 `plugin/`.
Original TS: `/home/tux/open-mem/src` (99 file). Ter-port penuh: engine (`DefaultMemoryEngine`), types, config, privacy, db+repos (SQLite/FTS5), prompts/parser, fallback compressor, context builder, agents-md, 10 tools `mem-*`, HTTP API loopback (sebagian), MCP stdio, shim V2, CLI dasar, queue ticker.

## 1. Adapter platform lain

- [ ] `adapters/platform/claude-code.ts` + entry `claude-code.ts` — capture hook Claude Code asli (sekarang `platforms()` di engine hanya klaim statis, tanpa capture nyata)
- [ ] `adapters/platform/cursor.ts` + entry `cursor.ts` — sama untuk Cursor
- [ ] `adapters/platform/bridge-client.ts` — klien bridge ke platform eksternal via HTTP
- [ ] `adapters/platform/builtin.ts`, `normalize.ts`, `runtime.ts`, `types.ts`, `opencode.ts`, `index.ts` — registry/normalisasi event platform
- [ ] `platform-worker.ts` — worker proses terpisah untuk platform non-OpenCode

## 2. Dashboard

- [ ] `dashboard/` React (App.tsx, pages/, components/, hooks/, lib/) — build ke `dashboard-dist/`; saat ini daemon hanya serve static bila folder ada, tanpa UI yang ter-build dari repo ini
- [ ] `adapters/http/server.ts` (Hono, 40+ route `/v1/*`, `/api/config/*`) — Rust `http_api.rs` baru sebagian (health, context, ingest, process, tools, memory/*, config/effective, maintenance)
- [ ] `adapters/http/sse.ts` — Server-Sent Events `/v1/events` belum ada di Rust
- [ ] `adapters/http/loopback.ts` — guard loopback-only setara (saat ini bind 127.0.0.1 implisit)

## 3. Daemon supervision

- [ ] `daemon/manager.ts` — lifecycle start/stop/restart daemon
- [ ] `daemon/pid.ts` — pidfile + deteksi instance hidup
- [ ] `daemon/reaper.ts` — bersih-bersih proses yatim
- [ ] `daemon/worker.ts`, `daemon.ts` — mode worker terpisah (sekarang ticker menyatu di binary daemon)

## 4. AI lanjutan

- [ ] `ai/conflict-evaluator.ts` — deteksi konflik otomatis (new_fact/update/duplicate). Prompt+parser sudah ada di `prompts.rs`, belum ter-wire ke engine
- [ ] `ai/entity-extractor.ts` — ekstraksi entitas & relasi dari observasi. Tabel `entities`/`entity_relations` sudah ada, ekstraksi AI belum jalan
- [ ] `ai/fallback.ts` + `ai/fallback-policy.ts` — rantai fallback multi-provider (sekarang satu `AiClient` OpenAI-compatible)
- [ ] `ai/rate-limiter.ts` — rate limiter per-provider (khususnya Google); sekarang limiter global kasar + retry 429/5xx
- [ ] `ai/provider.ts` — dukungan provider native (Anthropic Messages API beda dari OpenAI-compatible; Bedrock SigV4 belum)
- [ ] `ai/opencode-bridge.ts` — jembatan generate via host OpenCode sebagai jalur utama daemon (saat ini hanya jalur shim `ctx.experimental.generate`)
- [ ] `ai/errors.ts` — taksonomi error AI terstruktur

## 5. Search lanjutan

- [ ] `search/registry.ts` — registry strategi search
- [ ] `search/strategies/filter-only.ts`, `semantic.ts`, `hybrid.ts`, `types.ts` — strategi terpisah (sekarang satu `SearchOrchestrator`)
- [ ] `search/graph.ts` — traversal graph entitas sebagai leg pencarian
- [ ] `search/reranker.ts` — reranking AI atas kandidat hybrid
- [ ] `search/filters.ts` — modul filter mandiri (sekarang post-filter inline di engine)
- [ ] `search/embeddings.ts` — embedding semantik asli via sqlite-vec; sekarang hash lokal FNV (`local_embed`) di `search.rs`

## 6. User memory DB

- [ ] `db/user-memory.ts` — database user terpisah (`~/.config/open-mem/user-memory.db`)
- [ ] `save(scope: "user")` — saat ini mengembalikan `None` (engine.rs); `mem-find scope:user/all` kosong dari sisi user

## 7. Hooks & konteks

- [ ] `hooks/chat-capture.ts` — capture prompt user sebagai observasi (tidak ada padanan di shim/engine)
- [ ] `context/progressive.ts` — konteks progresif multi-level (sekarang satu `build_context_string`)
- [ ] `context/relevance.ts` — pemilihan observasi relevan per query konteks
- [ ] `events/bus.ts` — event bus internal (sekarang tidak ada)

## 8. Util, infra, layanan

- [ ] `utils/retention.ts` — pruning berdasarkan `retentionDays`/`maxDatabaseSizeMb`
- [ ] `utils/worktree.ts` — deteksi project path via git worktree
- [ ] `utils/bun-path.ts` — resolusi binary bun
- [ ] `db/advisory-lock.ts` — lock file antar-proses (sekarang hanya WAL + busy_timeout)
- [ ] `config/store.ts` — audit config penuh + rollback yang memulihkan nilai lama secara tepat (Rust hanya merge `previousValues` ke `.open-mem/config.json`)
- [ ] `modes/loader.ts`, `modes/resolver.ts` — mode `code|research` (field `ModeConfig` ada, loader/resolver belum)
- [ ] `doctor.ts` — diagnostics lengkap (sekarang `open-mem doctor` hanya cek config+DB dasar)
- [ ] `services/readiness.ts`, `services/setup-diagnostics.ts` — readiness probe & diagnostik setup
- [ ] `runtime/metrics.ts`, `runtime/queue-runtime.ts` — metrik runtime terstruktur (sekarang endpoint metrics minimal + ticker sederhana)
- [ ] `maintenance.ts` — perintah maintenance standalone di luar tool `mem-maintenance`
- [ ] `mcp.ts` — entrypoint MCP alternatif bila berbeda dari `adapters/mcp/server.ts` (yang sudah ter-port ke `open-mem-mcp`)
- [ ] `store/ports.ts`, `store/sqlite/adapters.ts` — lapisan ports eksplisit setara TS (Rust menyatu di `repos.rs`)

## 9. Tes & kualitas

- [ ] Port suite `test/` TS (integration + unit) ke Rust — sekarang hanya 8 unit test inline
- [ ] Uji kompatibilitas DB dua arah: buka DB buatan TS di Rust dan sebaliknya, verifikasi FTS5 trigger + lineage
- [ ] Uji e2e shim V2 dengan binary `ocd` asli di lingkungan bersih (selama ini terverifikasi load + tool call di sesi berjalan)
- [ ] Hilangkan warning unused dependency di `crates/open-mem-core/Cargo.toml` (`async-trait`, `thiserror`, `tracing-subscriber`)

## 10. Lainnya

- [ ] `index.ts` (entry plugin V1) — kompatibilitas V1 `server()` hooks object tidak di-port; shim V2-only (`Plugin.define`)
- [ ] `claude-code.ts`, `cursor.ts` sebagai entry plugin mandiri — lihat §1
