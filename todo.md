# ru-mem — TODO Porting dari open-mem (TypeScript)

Status acuan: Rust workspace di `crates/open-mem-{core,daemon,mcp,cli}` + shim V2 `plugin/`.
Original TS: `/home/tux/open-mem/src` (99 file). Ter-port penuh: engine (`DefaultMemoryEngine`), types, config, privacy, db+repos (SQLite/FTS5), prompts/parser, fallback compressor, context builder, agents-md, 10 tools `mem-*`, HTTP API loopback (sebagian), MCP stdio, shim V2, CLI dasar, queue ticker.

Porting bertahap, sedikit-sedikit: kerjakan per item (1 item = 1 batch kecil + `cargo test`), urut kategori 1→4. Pemetaan dari section lama: K1 = §1 + §7 chat-capture + §10, K2 = §4 + §5 + §7 context, K3 = §6 + §3 + §8 infra + §7 events, K4 = §2 + §8 operasional + §9.

Keputusan scope: **OpenCode-only.** Support Claude Code/Cursor dibatalkan (lihat N/A di bawah); `adapter_statuses()` tetap mengembalikan 3 baris statis (claude-code/cursor `enabled:false`) demi kompatibilitas kontrak `/v1/platforms` + dashboard upstream.

## Kategori 1 — Platform & Capture

Fokus OpenCode saja: normalisasi payload hook OpenCode + capture chat. Claude Code/Cursor/bridge/worker **tidak** di-port (N/A).

- [x] `adapters/platform/opencode.ts` + `normalize.ts` (bagian `normalizeOpenCodeEvent`) + `types.ts`, `builtin.ts` (descriptor OpenCode saja), `runtime.ts` (dispatch `tool.execute`/`session.*`/`chat.message` ke handler engine) — **selesai**: `crates/open-mem-core/src/platform.rs` (`OpenCodeAdapter`, `normalize_opencode_event`, `PlatformIngestionRuntime`) + route `POST /v1/platform/event`; dispatch `session.end` hanya finalize sync (batch+summarize tetap via `/v1/process` + ticker, async — lihat catatan di kode). Claude Code/Cursor/bridge-client/entry `claude-code.ts`/`cursor.ts`/`platform-worker.ts` **N/A — dibatalkan**.
- [x] `hooks/chat-capture.ts` — **selesai**: `persist_chat_message` di `platform.rs` (min 20 char, strip-private + redact, `agent!=user` ditolak; dipakai `chat.message` dispatch). Di-wire dari shim V2 lewat hook `prompt` → envelope `chat.message`.
- [x] Wire shim V2 → `POST /v1/platform/event` — **selesai**: fallback capture sekarang envelope `tool.execute.after` (bukan `/v1/ingest` langsung); `session.created` + `session.idle` juga dikirim sebagai envelope `event`; jalur AI `/v1/compress-with-context` tidak berubah. Builder dipisah di `plugin/src/platform-events.ts`, dites di `plugin/test/platform-events.test.ts`.
- [ ] Integrasi DCP × ru-mem (ide, belum didesain) — ketika DCP aktif, ru-mem capture: koordinator capture bersama agar tidak dobel (DCP memadatkan konteks, ru-mem mengabadikan observasi). Perlu desain dulu: siapa yang memicu capture, format event bersama, toggle/config. Simpan dulu sebelum porting K2.
- [ ] `index.ts` (entry plugin V1) — kompatibilitas V1 `server()` hooks object tidak di-port; shim V2-only (`Plugin.define`)

## Kategori 2 — Intelligence: AI, Search & Context

Otak di balik observasi: kompresi AI lanjutan, strategi pencarian, konteks progresif.

### AI lanjutan

- [x] `ai/conflict-evaluator.ts` — deteksi konflik otomatis (new_fact/update/duplicate). Prompt+parser sudah ada di `prompts.rs`, belum ter-wire ke engine → **selesai**: `AiClient::evaluate_conflict` (`ai.rs`, prompt+`generate_text(512)`+parser, `None` bila AI unavailable/kandidat kosong/error) + wiring di `process_pending` (`engine.rs::dedup_decision`, best-effort, gagal = create). Gate = `embeddingEnabled || embeddingProvider` (upstream: `embeddingModel`); embed via `local_embed(prepare_observation_text(...))` (`search.rs`) + `find_similar` project-filtered (`repos.rs`). Above `conflictSimilarityBandHigh` (default 0.92) = skip tanpa AI call; gray zone `[conflictSimilarityBandLow=0.7, 0.92]` → AI; `duplicate` = skip; `update` = create lalu `mark_superseded`. Conflict off tapi embeddings on → simple dedup 0.92. Config baru: `conflictResolutionEnabled` (default false; env `OPEN_MEM_CONFLICT_RESOLUTION=true`), `conflictSimilarityBandLow/High` (env `OPEN_MEM_CONFLICT_BAND_LOW/HIGH`). Field lama `conflictDetectionEnabled` masih dead — cleanup terpisah.
- [x] `ai/entity-extractor.ts` — ekstraksi entitas & relasi dari observasi. Tabel `entities`/`entity_relations` sudah ada, ekstraksi AI belum jalan → **selesai**: `build_entity_extraction_prompt` + `EntityExtractionObservation` (`prompts.rs`, parser `parse_entity_extraction_response` sudah ada sebelumnya), `AiClient::extract_entities` (`ai.rs`, prompt + `generate_text(1024)` + parser, `None` bila AI unavailable/error/parse gagal), `persist_entities` (`search.rs`: upsert + link + relasi, mirror blok Entity Extraction di `queue/processor.ts`). Wiring di `process_pending` setelah create+embed+supersede, gated `entityExtractionEnabled` (default false, config lama sudah ada) + AI available; best-effort — gagal hanya warn, tidak blokir pembuatan observasi. Gotcha FK: `entity_observations`/`entity_relations` butuh baris observations nyata (`INSERT OR IGNORE` menelan pelanggaran FK diam-diam).
- [x] `ai/fallback.ts` + `ai/fallback-policy.ts` — rantai fallback multi-provider: ported ke `ai.rs` — `provider_chain()` (primary + `fallbackProviders` dengan default model per provider dari `DEFAULT_FALLBACK_MODELS` upstream, duplikat primary di-skip), `should_failover()` mirror `DefaultProviderFallbackPolicy` (config error 400/401/403 tidak failover; provider terakhir tidak failover; hanya retryable 429/500/503/overloaded yang failover, log warn), `generate_text` loop chain delegasi ke `generate_with_provider` (retry loop lama per provider) dan `is_available` true bila ada endpoint mana pun di chain. Config: field `fallbackProviders` (default none) + env `OPEN_MEM_FALLBACK_PROVIDERS` (comma-split, trim, kosong dibuang). 10 unit test baru (config 2 + ai 8: chain shape/default models/dedup/unknown fallback, failover policy 4 kasus). Smoke tanpa API key: chain `google→openai` gagal graceful (no API key = config error, tidak failover) → fallback observation; jalur failover-sukses butuh key asli, hanya unit-tested.
- [x] `ai/rate-limiter.ts` — **selesai**: `gemini_rpm_limit(model)` (tabel upstream: flash-lite/flash 10, pro 5, 2.0-flash 15, 2.0-flash-lite 30, gemini-3-flash 5, unknown→5) + `minimum_delay_ms(model)` = ceil(60000/rpm)+100; `enforce_rate_limit_for(model)` keyed per-model (chain fallback beda model tidak throttle silang), hanya provider google/gemini, no-op bila `rateLimitingEnabled` off. Sebelumnya spacing fixed 1000ms global. Smoke: 2 proses beruntun, warn kedua ~6s setelah pertama (delay 6100ms untuk flash-lite). 3 unit test baru.
- [x] ~~`ai/provider.ts` — dukungan provider native~~ — **dibatalkan (keputusan scope)**: Anthropic/Google/OpenAI/OpenRouter cukup lewat satu jalur OpenAI-compatible di `generate_with_provider`; Bedrock SigV4 ditunda sampai ada kebutuhan nyata. Tidak ada jalur native terpisah di Rust.
- [x] `ai/opencode-bridge.ts` — jembatan generate via host OpenCode sebagai jalur utama daemon: ported ke `ai.rs` — `OpenCodeBridgeConfig`, `create_opencode_bridge()`, dan `bridge_generate_text()` (mirror `createOpenCodeBridge` & `bridgeGenerateText` dari upstream). Unit test `opencode_bridge_stub_test` sukses.
- [x] `ai/errors.ts` — taksonomi error AI terstruktur: ported sebagai enum `AiError` terpisah di `crates/open-mem-core/src/errors.rs` (`AiError` dengan Display, `is_retryable`, `is_config_error`). Di-export di `lib.rs`. 2 unit test lolos.

### Search lanjutan

- [x] `search/registry.ts`, `search/strategies/filter-only.ts`, `semantic.ts`, `hybrid.ts`, `types.ts` — search strategy split: ported `SearchStrategyRegistry` / `SearchStrategyContext` ke `search.rs` (registry in-memory untuk executor kueri pencarian). Item strategi terpisah (`filter-only`, `semantic`, `hybrid`) dan modul filter/graph/reranker/sqlite-vec menyusul di K2.
- [x] `search/graph.ts` — graph-augmented search: ported `extract_entity_candidates` dan `graph_augmented_search` ke `search.rs`, serta method pendukung `EntityRepo` (`find_by_name`, `get_relations_for`, `traverse_relations`, `get_observations_for_entity`) ke `repos.rs`. Ditambah unit test `extract_entity_candidates_test`.
- [x] `search/reranker.ts` — LLM reranker: ported `LLMReranker` (`ai.rs`) dengan prompt `build_reranking_prompt` & parser `parse_reranking_response` (`prompts.rs`), mirror `reranker.ts`.
- [ ] `search/filters.ts` — modul filter mandiri (sekarang post-filter inline di engine)
- [ ] `search/embeddings.ts` — embedding semantik asli via sqlite-vec; sekarang hash lokal FNV (`local_embed`) di `search.rs`

### Context

- [x] `context/progressive.ts` — konteks progresif multi-level: ported ke `context.rs` (`buildProgressiveContext`, `ProgressiveContext`) bersama scoring relevansi (`context/relevance.ts`: `scoreObservation`, `sortByRelevance`, `ScoringContext`). Ditambah unit test `relevance_scoring_test`.

## Kategori 3 — Data, Runtime & Infra

Persistensi user, supervisi daemon, util dan fondasi internal.

### User memory DB

- [x] `db/user-memory.ts` — database user terpisah (`~/.config/open-mem/user-memory.db`) + `save(scope: "user")`: ported ke `user_memory.rs` dan di-wire ke `DefaultMemoryEngine::save` di `engine.rs`.

### Daemon supervision — N/A (dibatalkan)

Keputusan OpenCode-only: supervision manager/pid/reaper/worker hanya melayani `platform-worker` non-OpenCode. Daemon menyatu di `open-mem-daemon` (ticker + HTTP), shim V2 auto-start sudah cukup — tidak perlu pidfile/reaper.

- [x] ~~`daemon/manager.ts`, `daemon/pid.ts`, `daemon/reaper.ts`, `daemon/worker.ts`, `daemon.ts`~~ — N/A, dibatalkan (keputusan scope)

### Util & fondasi

- [x] `utils/retention.ts` — pruning berdasarkan `retentionDays`/`maxDatabaseSizeMb`: ported ke `utils.rs` (`enforce_retention`, memanggil `ObservationRepo::delete_older_than` dan `PendingRepo::delete_completed_older_than`).
- [x] `utils/worktree.ts` — deteksi project path via git worktree: ported ke `utils.rs` (`resolve_worktree_root`).
- [x] ~~`utils/bun-path.ts`~~ — N/A: port Rust tidak butuh resolusi binary bun (keputusan scope)
- [x] `db/advisory-lock.ts` — lock file antar-proses: ported ke `advisory_lock.rs` (`acquire_write_lock`, reentrant/exclusive file creation, timeout & retry handling). Ditambah unit test `test_advisory_lock_acquire_release`.
- [x] `config/store.ts` — audit config penuh + rollback: di-cover oleh mekanisme `apply_patch` / `ConfigAuditRepo` yang sudah ada di Rust (`repos.rs` ConfigAuditRepo + `config.rs`).
- [x] `modes/loader.ts`, `resolver.ts` — mode `code|research`: ported ke `modes.rs` (`ModeResolver`, `default_code_mode`).
- [ ] `store/ports.ts`, `store/sqlite/adapters.ts` — lapisan ports eksplisit setara TS (Rust menyatu di `repos.rs`)
- [x] `events/bus.ts` — event bus internal: ported ke `modes.rs` (`MemoryEventBus`).

## Kategori 4 — Surface, Dashboard & Quality

HTTP/dashboard penuh, operasional CLI/services, dan pengujian.

### Dashboard & HTTP

- [ ] `dashboard/` React (App.tsx, pages/, components/, hooks/, lib/) — build ke `dashboard-dist/`; saat ini daemon hanya serve static bila folder ada, tanpa UI yang ter-build dari repo ini
- [ ] `adapters/http/server.ts` (Hono, 40+ route `/v1/*`, `/api/config/*`) — Rust `http_api.rs` baru sebagian (health, context, ingest, process, tools, memory/*, config/effective, maintenance)
- [ ] `adapters/http/sse.ts` — Server-Sent Events `/v1/events` belum ada di Rust
- [ ] `adapters/http/loopback.ts` — guard loopback-only setara (saat ini bind 127.0.0.1 implisit)

### Operasional: CLI & services

- [x] `doctor.ts` — diagnostics lengkap: ditingkatkan di `open-mem-cli/src/main.rs` untuk memeriksa status API key provider, liveness daemon HTTP, integritas SQLite, dan WAL checkpoint.
- [ ] `services/readiness.ts`, `services/setup-diagnostics.ts` — readiness probe & diagnostik setup
- [ ] `runtime/metrics.ts`, `runtime/queue-runtime.ts` — metrik runtime terstruktur (sekarang endpoint metrics minimal + ticker sederhana)
- [ ] `maintenance.ts` — perintah maintenance standalone di luar tool `mem-maintenance`
- [ ] `mcp.ts` — entrypoint MCP alternatif bila berbeda dari `adapters/mcp/server.ts` (yang sudah ter-port ke `open-mem-mcp`)

### Tes & kualitas

- [ ] Port suite `test/` TS (integration + unit) ke Rust — sekarang hanya 8 unit test inline
- [ ] Uji kompatibilitas DB dua arah: buka DB buatan TS di Rust dan sebaliknya, verifikasi FTS5 trigger + lineage
- [ ] Uji e2e shim V2 dengan binary `ocd` asli di lingkungan bersih (selama ini terverifikasi load + tool call di sesi berjalan)
- [ ] Hilangkan warning unused dependency di `crates/open-mem-core/Cargo.toml` (`async-trait`, `thiserror`, `tracing-subscriber`)
