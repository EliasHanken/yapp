#!/usr/bin/env bash
# M0 end-to-end demo: two CLI clients, a hard server kill and restart, and a check that
# the receiving client ends up with exactly seqs 1..=20, each once.
#
# Uses a throwaway database in the dev Postgres container and a throwaway data dir, so
# it never touches your dev data. Needs docker, curl and jq. Prints PASS or FAIL.
set -euo pipefail
cd "$(dirname "$0")/.."

PORT="${YAPP_DEMO_PORT:-7181}"
SERVER="http://127.0.0.1:${PORT}"
PG_CONTAINER="${YAPP_PG_CONTAINER:-yapp-dev-postgres-1}"
DB="yapp_demo_$$"
export DATABASE_URL="postgres://yapp:yapp-dev-only@127.0.0.1:55532/${DB}"
WORK="$(mktemp -d)"
CHANNEL="Dev Collective/general"
SERVER_PID=""
TAIL_PID=""

log() { printf '[demo %s] %s\n' "$(date +%H:%M:%S)" "$*"; }

cleanup() {
  [[ -n "$TAIL_PID" ]] && kill "$TAIL_PID" 2>/dev/null || true
  [[ -n "$SERVER_PID" ]] && kill "$SERVER_PID" 2>/dev/null || true
  wait 2>/dev/null || true
  docker exec "$PG_CONTAINER" dropdb -U yapp --if-exists "$DB" >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT

fail() { log "FAIL: $*"; echo "--- server log (tail)"; tail -n 20 "$WORK/server.log" || true; echo FAIL; exit 1; }

start_server() {
  ./target/debug/yapp-server serve --bind "127.0.0.1:${PORT}" --migrate >>"$WORK/server.log" 2>&1 &
  SERVER_PID=$!
  for _ in $(seq 1 100); do
    curl -fsS "${SERVER}/healthz" >/dev/null 2>&1 && return 0
    sleep 0.1
  done
  fail "server did not become healthy"
}

cli() { local who="$1"; shift; ./target/debug/yapp-cli --server "$SERVER" --data-dir "$WORK/$who" "$@"; }

log "postgres up"
docker compose -f deployment/compose.dev.yaml up -d --wait >/dev/null
docker exec "$PG_CONTAINER" createdb -U yapp "$DB"

log "build"
cargo build -q -p yapp-server -p yapp-cli

log "serve on ${SERVER}, seed demo data"
start_server
./target/debug/yapp-server seed --profile demo

log "log in alice and bob (separate data dirs)"
YAPP_PASSWORD=password-alice-dev cli alice login alice
YAPP_PASSWORD=password-bob-dev cli bob login bob

log "bob tails ${CHANNEL}"
cli bob tail "$CHANNEL" >"$WORK/tail.out" 2>"$WORK/tail.err" &
TAIL_PID=$!
sleep 1

log "alice sends 10"
for i in $(seq 1 10); do cli alice send "$CHANNEL" "before restart ${i}" >/dev/null || fail "send ${i}"; done

log "kill -9 the server and restart it on the same port"
kill -9 "$SERVER_PID"; wait "$SERVER_PID" 2>/dev/null || true
start_server

log "alice sends 10 more"
for i in $(seq 1 10); do cli alice send "$CHANNEL" "after restart ${i}" >/dev/null || fail "send after ${i}"; done

log "wait for bob's tail to show 20 messages"
for _ in $(seq 1 150); do
  [[ "$(wc -l <"$WORK/tail.out")" -ge 20 ]] && break
  sleep 0.1
done
kill -TERM "$TAIL_PID"; wait "$TAIL_PID" 2>/dev/null || true; TAIL_PID=""
tail_seqs="$(awk '{print $1}' "$WORK/tail.out" | sort -n | uniq | tr '\n' ' ')"
log "tail saw seqs: ${tail_seqs}"
log "tail connection log: $(tr '\n' ' ' <"$WORK/tail.err")"

log "bob history --json"
cli bob history "$CHANNEL" --json >"$WORK/history.json"
jq -e '[.[].seq] == [range(1;21)] and ([.[] | select(.state == "sent")] | length) == 20' \
  "$WORK/history.json" >/dev/null || { cat "$WORK/history.json"; fail "bob's history is not exactly seqs 1..=20"; }
[[ "$(awk '{print $1}' "$WORK/tail.out" | sort -n | uniq -d | wc -l)" -eq 0 ]] || fail "tail printed a seq twice"
[[ "$tail_seqs" == "$(seq 1 20 | tr '\n' ' ')" ]] || fail "live tail missed messages across the restart"

log "bob has seqs 1..=20 exactly once, live and from history"
echo PASS
