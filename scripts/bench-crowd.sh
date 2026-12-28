#!/usr/bin/env bash
# How many people one small server carries: everything a rented server runs (Postgres, Caddy
# with TLS, LiveKit and the YAPP server) in one container with a small machine's processors
# and memory, and made-up people on the other processors (yapp-load's `crowd`).
# Results and what they mean: docs/benchmarks/crowd.md. Linux only: the container runs the
# server built here, and each made-up person has a loopback address of their own.
#
#   scripts/bench-crowd.sh                       # 25 to 1,000 people, 30 s each
#   PEOPLE="100 300" PACE=4 scripts/bench-crowd.sh
#   KEEP=1 scripts/bench-crowd.sh                # leave the machine running afterwards
#
# Settings (environment):
#   PEOPLE     how many are online, one run each, every run on a new database
#   PACE       how many times as lively as crowd.rs says (default 1)
#   DURATION   of each evening (default 30s)
#   BOX_CPUS   the machine's processors (default 0,1), and LOAD_CPUS the people's (2,3)
#   BOX_SHARE  how much of its processors the machine gets, in processors (default 2)
#   BOX_MEMORY (default 4g)
#   OUT        where the results go (default benchmarks/out/crowd)
#
# Nothing here is reached from outside: all of it listens on this computer only.
set -euo pipefail
cd "$(dirname "$0")/.."

PEOPLE="${PEOPLE:-25 50 100 200 300 500 700 1000}"
PACE="${PACE:-1}"
DURATION="${DURATION:-30s}"
BOX_CPUS="${BOX_CPUS:-0,1}"
LOAD_CPUS="${LOAD_CPUS:-2,3}"
BOX_SHARE="${BOX_SHARE:-2}"
BOX_MEMORY="${BOX_MEMORY:-4g}"
OUT="${OUT:-benchmarks/out/crowd}"
box=yapp-crowd-box
pg_port=55541
port=7391
tls_port=7392
media_port=17890
work="$(mktemp -d)"
chmod 755 "$work" # Postgres in the container has a user of its own.

[[ "$(uname -s)" == Linux ]] || { echo "crowd: Linux only" >&2; exit 1; }
log() { printf '[crowd %s] %s\n' "$(date +%H:%M:%S)" "$*"; }
in_box() { docker exec -e DATABASE_URL="$db_url" "$box" "$@"; }

cleanup() {
  [[ -n "${KEEP:-}" ]] || docker rm --force "$box" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT
ulimit -n "$(ulimit -Hn)"

log "build"
cargo build -q --release -p yapp-server -p yapp-load
docker build -q -t yapp-crowd-box - >/dev/null <<'EOF'
FROM caddy:2.10.2 AS caddy
FROM livekit/livekit-server:v1.14.0 AS livekit
FROM postgres:18
COPY --from=caddy /usr/bin/caddy /usr/local/bin/caddy
COPY --from=livekit /livekit-server /usr/local/bin/livekit-server
EOF

secret="$(openssl rand -hex 32)"
password="$(openssl rand -hex 16)"
db_url="postgres://postgres:$password@127.0.0.1:$pg_port/crowd"
cat >"$work/Caddyfile" <<EOF
{
	admin off
	skip_install_trust
	auto_https disable_redirects
	http_port 7394
	default_bind 127.0.0.1
}
https://localhost:$tls_port {
	tls internal
	log {
		output file /tmp/caddy.log
	}
	reverse_proxy 127.0.0.1:$port
}
EOF
# As on the public server, but on this computer only.
sed -e "s/^port: .*/port: $media_port/" -e 's/^  tcp_port: .*/  tcp_port: 17881/' \
  deployment/hetzner/livekit.yaml >"$work/livekit.yaml"
printf 'bind_addresses: ["127.0.0.1"]\nkeys:\n  crowd: %s\n' "$secret" >>"$work/livekit.yaml"
mkdir "$work/game"
printf 'name = "Crowd"\nmaker = "YAPP"\nversion = "1"\nlicence = "AGPL-3.0-only"\nby_keyboard = true\n' \
  >"$work/game/yapp-game.toml"
echo '<!doctype html><title>Crowd</title>' >"$work/game/index.html"
chmod -R a+rX "$work"

docker rm --force "$box" >/dev/null 2>&1 || true
docker run --detach --name "$box" --network host \
  --cpuset-cpus "$BOX_CPUS" --cpus "$BOX_SHARE" --memory "$BOX_MEMORY" --memory-swap "$BOX_MEMORY" \
  --shm-size 256m -e POSTGRES_PASSWORD="$password" \
  -v "$PWD/target/release/yapp-server:/usr/local/bin/yapp-server:ro" -v "$work:/crowd:ro" \
  yapp-crowd-box -p "$pg_port" -c listen_addresses=127.0.0.1 >/dev/null
docker exec -d -e XDG_DATA_HOME=/data "$box" caddy run --config /crowd/Caddyfile
docker exec -d "$box" livekit-server --config /crowd/livekit.yaml --node-ip 127.0.0.1

wait_for() {
  for _ in $(seq 300); do
    "$@" >/dev/null 2>&1 && return
    sleep 0.1
  done
  echo "crowd: gave up waiting for: $*" >&2
  exit 1
}
wait_for in_box psql -h 127.0.0.1 -p "$pg_port" -U postgres -c 'select 1' "postgres://postgres:$password@127.0.0.1:$pg_port/postgres"
wait_for docker exec "$box" test -f /data/caddy/pki/authorities/local/root.crt

mkdir -p "$OUT"
{
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "commit: $(git rev-parse HEAD)$(git diff --quiet || echo ' (dirty)')"
  echo "machine: processors $BOX_CPUS, $BOX_SHARE of them, $BOX_MEMORY; people on $LOAD_CPUS"
  echo "host: $(nproc) x $(sed -n 's/^model name[^:]*: //p' /proc/cpuinfo | head -1)"
  docker exec "$box" sh -c 'postgres --version; caddy version; livekit-server --version'
  rustc -Vv
  uname -sr
} >"$OUT/environment.txt"

for people in $PEOPLE; do
  docker exec "$box" pkill -x yapp-server || true
  wait_for sh -c "! curl -fs --noproxy '*' http://127.0.0.1:$port/healthz"
  admin="postgres://postgres:$password@127.0.0.1:$pg_port/postgres"
  in_box psql -q "$admin" -c 'SET client_min_messages = warning' -c 'DROP DATABASE IF EXISTS crowd WITH (FORCE)' -c 'CREATE DATABASE crowd'
  docker exec "$box" sh -c "rm -rf /tmp/data && mkdir -p /tmp/data/objects"
  in_box yapp-server seed --profile load --users "$people" --emit-tokens /tmp/tokens >/dev/null
  docker cp -q "$box:/tmp/tokens" "$work/tokens"
  docker exec -d -e DATABASE_URL="$db_url" -e YAPP_MEDIA_API_SECRET="$secret" -e RUST_LOG=warn "$box" \
    sh -c "exec yapp-server serve --bind 127.0.0.1:$port --trusted-proxy 127.0.0.1 --migrate \
      --data-dir /tmp/data --no-official-bots --no-link-cards \
      --media-url ws://127.0.0.1:$media_port --media-api-url http://127.0.0.1:$media_port \
      --media-api-key crowd >/tmp/server.log 2>&1"
  wait_for curl -fs --noproxy '*' "http://127.0.0.1:$port/healthz"
  in_box yapp-server admin games --data-dir /tmp/data add /crowd/game >/dev/null
  docker cp -q "$box:/data/caddy/pki/authorities/local/root.crt" "$work/ca.crt"
  file="$OUT/crowd-$people-pace$PACE.json"
  rm -f "$file"
  taskset -c "$LOAD_CPUS" ./target/release/yapp-load --server "https://localhost:$tls_port" \
    --ca "$work/ca.crt" --tokens "$work/tokens" --scenario crowd --connections "$people" \
    --pace "$PACE" --duration "$DURATION" --watch yapp-server,postgres,caddy,livekit-server,yapp-load \
    --out "$file" >/dev/null || log "$people people: FAILED (see above)"
  # All of the machine's memory but its disk cache, as docker counts it, right after.
  memory="$(docker stats --no-stream --format '{{.MemUsage}}' "$box")"
  [[ -f "$file" ]] || continue
  jq --arg memory "$memory" '. + {machine_memory: $memory}' "$file" >"$work/with-memory"
  cp "$work/with-memory" "$file"
  log "$people people: $(jq -c '{per_s: (.messages_per_s*10|round/10),
    to_everyone_p95: .evening.send_to_everyone.p95_ms, ack_p95: .evening.times.send_ack.p95_ms,
    open_p95: .evening.times.open.p95_ms, cpu: (.evening_cpu_pct|map_values(round)), machine_memory,
    all_back_ms: (.all_back_ms|round), missing, wrong: .evening.wrong, back_wrong: .coming_back.wrong}' "$file")"
done
log "done: $OUT"
