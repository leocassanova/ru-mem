# ru-mem

Portingan **open-mem** ke Rust + shim OpenCode V2.
Arsitektur mengikuti original: ports-and-adapters dengan core contract `MemoryEngine`.

## Struktur

| Path | Isi |
|---|---|
| `crates/open-mem-core` | Engine: types, config, privacy, db (SQLite+FTS5), repos, hybrid search (RRF), prompts/parser, AI client, context builder, `DefaultMemoryEngine`, tools dispatch, HTTP API loopback |
| `crates/open-mem-daemon` | Binary daemon: HTTP `127.0.0.1:3738` + queue worker |
| `crates/open-mem-mcp` | Binary MCP server stdio JSON-RPC (protocol 2024-11-05 s/d 2025-11-25) |
| `crates/open-mem-cli` | Binary `open-mem`: setup/doctor/maintenance |
| `plugin/` | Shim TypeScript OpenCode V2 (`Plugin.define`) → delegasi HTTP ke daemon |

## Build

```bash
cargo build --release
cargo test
```

Binary hasil build: `target/release/open-mem-daemon`, `open-mem-mcp`, `open-mem`.

## Install ke OpenCode (V2)

`~/.opencode/opencode.json`:

```json
{"plugins": [{"package": "/home/tux/ru-mem/plugin", "options": {"modelRef": "omnilb/auto/reasoning"}}]}
```

Shim auto-start daemon dari: env `OPEN_MEM_BIN`, PATH, `<repo>/target/release/open-mem-daemon`, `~/.local/bin/open-mem-daemon`.

## MCP

Tambahkan di `~/.config/opencode/opencode.json`:

```json
"mcp": {"servers": {"open-mem": {
  "type": "local",
  "command": ["/home/tux/.local/bin/open-mem-mcp", "--project", "/home/tux/ru-mem"],
  "enabled": true
}}}
```

## Tools

10 tool: `mem-find`, `mem-history`, `mem-get`, `mem-create`, `mem-revise`,
`mem-remove`, `mem-export`, `mem-import`, `mem-maintenance`, `mem-help`.

## Compression model

Default shim: `ctx.experimental.generate.text` dengan `options.modelRef`
(`"provider/model-id"`, atau env `OPEN_MEM_MODEL`). Default kode:
`opencode/deepseek-v4.1-flash-free`. Mesin ini memakai `omnilb/auto/reasoning`.
Gagal generate → fallback ingest ke daemon (observation judul generik).

Detail: lihat `docs/rust.md`.
