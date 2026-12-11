# open-mem — Rust rebuild + OpenCode V2

Rust workspace mirrors original TS architecture (ports-and-adapters):
`crates/open-mem-core` (engine, SQLite repos, FTS5, hybrid search, AI compression,
context builder, privacy, agents-md) + transports:

- `crates/open-mem-daemon` — loopback HTTP daemon (`127.0.0.1:3738`), queue worker.
- `crates/open-mem-mcp` — stdio JSON-RPC MCP server (10 `mem-*` tools).
- `crates/open-mem-cli` — `open-mem setup|daemon|doctor|maintenance|version`.
- `plugin/` — thin TS OpenCode **V2** shim (Rust cannot be loaded by V2 JS loader).

## Build

```sh
cargo build --release
cargo test
```

## OpenCode V2 install

`opencode.json(c)`:

```jsonc
{
  "$schema": "https://opencode.ai/config.json",
  "plugins": [{ "package": "./plugin" }]
}
```

atau copy `plugin/` ke `.opencode/plugins/open-mem/`.
Shim spawn daemon otomatis (`OPEN_MEM_DAEMON_AUTOSTART=false` untuk disable;
`OPEN_MEM_BIN=/path/open-mem-daemon`, `OPEN_MEM_DAEMON_URL=http://127.0.0.1:3738`).

## MCP

```jsonc
{ "mcp": { "servers": { "open-mem": { "command": ["open-mem-mcp"] } } } }
```

## Config / env

Sama seperti TS: `.open-mem/config.json` + `OPEN_MEM_*` env
(`OPEN_MEM_DB_PATH`, `OPEN_MEM_PROVIDER`, `OPEN_MEM_MODEL`, `OPEN_MEM_DAEMON_PORT`, …).
DB SQLite `.open-mem/memory.db` — skema kompatibel TS (FTS5, lineage superseded/tombstone).

## Smoke test (tanpa opencode)

```sh
OPEN_MEM_DB_PATH=/tmp/om-test.db ./target/release/open-mem-daemon --project /tmp/om-proj &
curl localhost:3738/v1/health
curl -XPOST localhost:3738/v1/ingest -d '{"sessionId":"s1","toolName":"Read","output":"<50+ chars>","callId":"c1"}'
curl -XPOST localhost:3738/v1/process -d '{"sessionId":"s1"}'
curl localhost:3738/v1/context
```
