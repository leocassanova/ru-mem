#!/usr/bin/env bash
set -e
cargo build --release >/dev/null 2>&1

DB="/tmp/om-bench.db"
rm -f "$DB"*
PROJ="/tmp/om-bench-proj"
mkdir -p "$PROJ/.open-mem"

echo "Starting ru-mem daemon..."
OPEN_MEM_DB_PATH="$DB" ./target/release/open-mem-daemon --project "$PROJ" --port 3740 >/dev/null 2>&1 &
DPID=$!
sleep 1

# Health check
curl -s localhost:3740/v1/health >/dev/null

echo "Benchmarking 100 ingest requests..."
START=$(date +%s%N)
for i in {1..100}; do
    curl -s -XPOST localhost:3740/v1/ingest \
        -H "Content-Type: application/json" \
        -d "{\"sessionId\":\"s-bench\",\"toolName\":\"Read\",\"output\":\"This is benchmark output iteration number $i with enough length to pass min output length requirement of fifty characters easily.\",\"callId\":\"c-$i\"}" >/dev/null
done
END=$(date +%s%N)
DURATION_INGEST=$(( (END - START) / 1000000 ))

echo "Benchmarking process pending..."
START=$(date +%s%N)
curl -s -XPOST localhost:3740/v1/process \
    -H "Content-Type: application/json" \
    -d '{"sessionId":"s-bench"}' >/dev/null
END=$(date +%s%N)
DURATION_PROCESS=$(( (END - START) / 1000000 ))

echo "Benchmarking 50 search requests..."
START=$(date +%s%N)
for i in {1..50}; do
    curl -s "localhost:3740/v1/memory/search?q=iteration" >/dev/null
done
END=$(date +%s%N)
DURATION_SEARCH=$(( (END - START) / 1000000 ))

kill $DPID 2>/dev/null || true
wait $DPID 2>/dev/null || true

echo "=== ru-mem (Rust) Benchmark Results ==="
echo "100 Ingest requests: ${DURATION_INGEST}ms"
echo "Process pending (queue flush): ${DURATION_PROCESS}ms"
echo "50 Search requests: ${DURATION_SEARCH}ms"
