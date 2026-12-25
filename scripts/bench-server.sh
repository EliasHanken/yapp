#!/usr/bin/env bash
# M0 server load benchmark (plan Task 15): every yapp-load scenario against a release
# server on loopback, with a throwaway database in the dev Postgres container.
#
#   scripts/bench-server.sh                 # all scenarios, 60 s each
#   DURATION=20s scripts/bench-server.sh    # shorter
#   SCENARIOS="hot restart" scripts/bench-server.sh
#
# Writes docs/benchmarks/raw/<machine>/<date>-load-<scenario>.json and an environment
# file. Session tokens live in a 0600 temp file that is deleted on exit.
set -euo pipefail
cd "$(dirname "$0")/.."

MACHINE="${MACHINE:-mac-m5pro}"
DURATION="${DURATION:-60s}"
PORT="${YAPP_LOAD_PORT:-7191}"
SERVER="http://127.0.0.1:${PORT}"
PG_CONTAINER="${YAPP_PG_CONTAINER:-yapp-dev-postgres-1}"
DB="yapp_load_$$"
export DATABASE_URL="postgres://yapp:yapp-dev-only@127.0.0.1:55532/${DB}"
DATE="$(date +%Y-%m-%d)"
OUT="docs/benchmarks/raw/$MACHINE"
WORK="$(mktemp -d)"
chmod 700 "$WORK"
PIDFILE="$WORK/server.pid"
ROOT="$PWD"

log() { printf '[load %s] %s\n' "$(date +%H:%M:%S)" "$*"; }

cleanup() {
  [[ -f "$PIDFILE" ]] && kill "$(cat "$PIDFILE")" 2>/dev/null || true
  wait 2>/dev/null || true
  docker exec "$PG_CONTAINER" dropdb -U yapp --if-exists "$DB" >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT

ulimit -n 65536

# Restart helper for the `restart` scenario: SIGKILL, start again, wait for health.
cat >"$WORK/start.sh" <<EOF
#!/usr/bin/env bash
set -euo pipefail
cd "$ROOT"
export DATABASE_URL="$DATABASE_URL"
RUST_LOG=warn ./target/release/yapp-server serve --bind 127.0.0.1:${PORT} --migrate >>"$WORK/server.log" 2>&1 &
echo \$! >"$PIDFILE"
for _ in \$(seq 1 200); do
  curl -fsS "${SERVER}/healthz" >/dev/null 2>&1 && exit 0
  sleep 0.05
done
echo "server did not become healthy" >&2; exit 1
EOF
cat >"$WORK/restart.sh" <<EOF
#!/usr/bin/env bash
kill -9 "\$(cat "$PIDFILE")" 2>/dev/null || true
sleep 0.2
exec "$WORK/start.sh"
EOF
chmod 700 "$WORK/start.sh" "$WORK/restart.sh"

log "postgres up; throwaway database $DB"
docker compose -f deployment/compose.dev.yaml up -d --wait >/dev/null
docker exec "$PG_CONTAINER" createdb -U yapp "$DB"

log "build (release)"
cargo build -q --release -p yapp-server -p yapp-load

log "seed 1000 users"
./target/release/yapp-server seed --profile load --users 1000 --emit-tokens "$WORK/tokens"
chmod 600 "$WORK/tokens"

log "serve on $SERVER"
"$WORK/start.sh"

mkdir -p "$OUT"
{
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "commit: $(git rev-parse HEAD)$(git diff --quiet || echo ' (dirty)')"
  echo "duration per scenario: $DURATION"
  echo "ulimit -n: $(ulimit -n)"
  echo "kern.ipc.somaxconn: $(sysctl -n kern.ipc.somaxconn 2>/dev/null || echo n/a)"
  echo "docker: $(docker info --format '{{.NCPU}} CPUs, {{.MemTotal}} bytes memory, {{.OperatingSystem}}')"
  echo "postgres: $(docker exec "$PG_CONTAINER" postgres --version)"
  echo "topology: load generator, server and Postgres (Docker VM) share this host; loopback, RTT ~0"
  rustc -Vv
  sw_vers 2>/dev/null || uname -a
} >"$OUT/$DATE-load-environment.txt"

run() { # scenario extra-args...
  local s="$1"; shift
  log "scenario $s ($DURATION)"
  ./target/release/yapp-load --server "$SERVER" --tokens "$WORK/tokens" --scenario "$s" \
    --duration "$DURATION" --server-pid-file "$PIDFILE" --out "$OUT/$DATE-load-$s.json" "$@" >/dev/null \
    || { log "  FAILED (exit $?; see the error above)"; [ "${KEEP_GOING:-1}" = 1 ] || exit 1; return; }
  log "  $(jq -c '{throughput_msg_s, deliveries_per_s, lost, duplicates, post_ack_p95: .post_ack.p95_ms, delivery_p95: .send_to_delivery.p95_ms, revoke_leaks, revoke_close_p95: .revoke_to_close.p95_ms, revoke_p95: .revoke_to_unavailable.p95_ms, presence_missing, presence_ack_p95: .presence_ack.p95_ms, presence_p95: .presence_to_delivery.p95_ms, panel_fetch_p95: .fetch.p95_ms, panel_shown_p95: .sent_to_shown.p95_ms}' "$OUT/$DATE-load-$s.json")"
}

SCENARIOS="${SCENARIOS:-small hot slow_consumer reconnect_burst restart revoke presence_friends panel}"
for s in $SCENARIOS; do
  case "$s" in
    slow_consumer) run "$s" --baseline "$OUT/$DATE-load-small.json" ;;
    restart) run "$s" --restart-cmd "$WORK/restart.sh" ;;
    panel) run "$s" --connections 200 ;;
    *) run "$s" ;;
  esac
done
log "done: $OUT/$DATE-load-*.json"
