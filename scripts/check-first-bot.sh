#!/usr/bin/env bash
# Checks docs/guides/first-bot.md by running its commands, as written there, against a
# throwaway server: its own database, the demo seed, then `yapp-cli login`, `app new`,
# `app install` and `app dev`. Then bob uses /hello and presses the answer's button
# (over HTTP, as the app would), and the bot's answer must be in #general.
#
# With Node 22.18 or newer it also runs the guide's TypeScript webhook example
# (examples/typescript-webhook) as a second app: bob uses its /roll 2d6, the server
# signs a webhook, and the answer must be in #general.
#
# Needs docker, curl and jq. The first run builds the new bot project (a few minutes).
# Never prints a token: they stay in files and shell variables.
#
#   scripts/check-first-bot.sh          prints PASS or FAIL
#   YAPP_FIRST_BOT_KEEP=1 ...           keeps the work folder to look at
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT="$PWD"

PORT="${YAPP_FIRST_BOT_PORT:-7183}"
PG="${YAPP_PG_CONTAINER:-yapp-dev-postgres-1}"
DB="yapp_first_bot_$$"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
WORK="$(mktemp -d)"
SERVER_PID=""
BOT_PID=""
TS_PID=""
export DATABASE_URL="postgres://yapp:yapp-dev-only@127.0.0.1:55532/$DB"

log() { printf '[first-bot %s] %s\n' "$(date +%H:%M:%S)" "$*"; }

cleanup() {
  # `app dev` runs cargo, which runs the bot: stop all three.
  [[ -n "$BOT_PID" ]] && kill "$BOT_PID" 2>/dev/null || true
  pkill -f "$TARGET/debug/hello-bot" 2>/dev/null || true
  [[ -n "$TS_PID" ]] && kill "$TS_PID" 2>/dev/null || true
  [[ -n "$SERVER_PID" ]] && kill "$SERVER_PID" 2>/dev/null || true
  wait 2>/dev/null || true
  docker exec "$PG" dropdb -U yapp --if-exists "$DB" >/dev/null 2>&1 || true
  if [[ -n "${YAPP_FIRST_BOT_KEEP:-}" ]]; then echo "kept $WORK"; else rm -rf "$WORK"; fi
}
trap cleanup EXIT

fail() {
  log "FAIL: $*"
  echo "--- server log (tail)"; tail -n 20 "$WORK/server.log" 2>/dev/null || true
  echo "--- bot log (tail)"; tail -n 30 "$WORK/bot.log" 2>/dev/null || true
  echo FAIL
  exit 1
}

log "postgres and a throwaway database"
docker compose -f deployment/compose.dev.yaml up -d --wait >/dev/null
docker exec "$PG" createdb -U yapp "$DB"

log "build the server and the CLI"
cargo build -q -p yapp-server -p yapp-cli

log "serve on 127.0.0.1:$PORT and seed the demo data"
# Development webhooks: the TypeScript example listens on 127.0.0.1, plain http.
"$TARGET/debug/yapp-server" serve --bind "127.0.0.1:$PORT" --migrate --data-dir "$WORK/data" \
  --dev-webhooks \
  >"$WORK/server.log" 2>&1 &
SERVER_PID=$!
for _ in $(seq 100); do
  curl -fsS "http://127.0.0.1:$PORT/healthz" >/dev/null 2>&1 && break
  sleep 0.1
done
"$TARGET/debug/yapp-server" seed --profile demo >/dev/null

# The guide's commands from here on, as written there: `yapp-cli` on the PATH, talking
# to the server in YAPP_SERVER.
yapp-cli() { "$TARGET/debug/yapp-cli" "$@"; }
export YAPP_SERVER="http://127.0.0.1:$PORT"
export YAPP_DATA_DIR="$WORK/cli"

log "guide step 2: log in"
YAPP_PASSWORD=password-alice-dev yapp-cli login alice

log "guide step 3: make a bot"
cd "$WORK"
yapp-cli app new hello-bot
cd hello-bot
[[ -f yapp-app.toml && -f src/main.rs && -f README.md ]] || fail "app new didn't make the project"

log "guide step 4: install it"
yapp-cli app install "Dev Collective" | tee "$WORK/install.log"
[[ "$(stat -f %Lp .yapp/bot-token 2>/dev/null || stat -c %a .yapp/bot-token)" == 600 ]] ||
  fail "the token file isn't 0600"
grep -q yapp_b_ "$WORK/install.log" && fail "app install printed the token"

log "guide step 5: run it (builds the project the first time)"
yapp-cli app dev >"$WORK/bot.log" 2>&1 &
BOT_PID=$!
for _ in $(seq 900); do
  grep -q "is running" "$WORK/bot.log" && break
  kill -0 "$BOT_PID" 2>/dev/null || fail "app dev stopped"
  sleep 1
done
grep -q "is running" "$WORK/bot.log" || fail "the bot didn't start"
grep -q yapp_b_ "$WORK/bot.log" && fail "the bot's output holds the token"

log "guide step 6: bob types /hello in #general"
bob_token="$(curl -fsS "$YAPP_SERVER/v1/sessions" -H 'content-type: application/json' \
  -d '{"username":"bob","password":"password-bob-dev"}' | jq -r .token)"
general="$(curl -fsS "$YAPP_SERVER/v1/workspaces" -H "authorization: Bearer $bob_token" |
  jq -r '.workspaces[] | select(.name == "Dev Collective") | .channels[] | select(.name == "general") | .id')"
installation="$(curl -fsS "$YAPP_SERVER/v1/channels/$general/commands" -H "authorization: Bearer $bob_token" |
  jq -r '.commands[] | select(.name == "hello") | .installation_id')"
[[ -n "$installation" ]] || fail "/hello isn't offered in #general"

answered=""
for _ in 1 2 3 4 5; do  # The bot may still be connecting; an interaction lasts 3 s.
  curl -fsS -o /dev/null "$YAPP_SERVER/v1/channels/$general/interactions" \
    -H "authorization: Bearer $bob_token" -H 'content-type: application/json' \
    -d "{\"type\":\"command\",\"installation_id\":\"$installation\",\"name\":\"hello\",\"text\":\"\"}"
  sleep 3
  answered="$(curl -fsS "$YAPP_SERVER/v1/channels/$general/messages?limit=20" \
    -H "authorization: Bearer $bob_token" |
    jq -r '.messages[] | select(.body == "Hello, Bob!") | .id' | tail -n 1)"
  [[ -n "$answered" ]] && break
done
[[ -n "$answered" ]] || fail "no answer to /hello"
yapp-cli history "Dev Collective/general" | grep -q "Hello, Bob!" ||
  fail "alice doesn't see the answer"

log "guide step 6: bob presses Wave back (an answer only he sees)"
status="$(curl -sS -o /dev/null -w '%{http_code}' "$YAPP_SERVER/v1/channels/$general/interactions" \
  -H "authorization: Bearer $bob_token" -H 'content-type: application/json' \
  -d "{\"type\":\"button\",\"message_id\":\"$answered\",\"custom_id\":\"wave\"}")"
[[ "$status" == 202 ]] || fail "pressing Wave back gave HTTP $status"

if ! node -e 'process.exit(+process.versions.node.split(".")[0] >= 23 || process.versions.node >= "22.18" ? 0 : 1)' 2>/dev/null; then
  log "no Node 22.18 or newer: the TypeScript example wasn't checked"
  log "PASS"; echo PASS; exit 0
fi

log "the TypeScript example: install it as a second app, point its webhook at it"
cp -R "$ROOT/examples/typescript-webhook" "$WORK/ts-roll"
cd "$WORK/ts-roll"
yapp-cli app install "Dev Collective" >/dev/null
alice_token="$(curl -fsS "$YAPP_SERVER/v1/sessions" -H 'content-type: application/json' \
  -d '{"username":"alice","password":"password-alice-dev"}' | jq -r .token)"
ts_app="$(curl -fsS "$YAPP_SERVER/v1/apps" -H "authorization: Bearer $alice_token" |
  jq -r '.apps[] | select(.manifest.id == "dev.yapp.ts-roll") | .id')"
curl -fsS -o /dev/null -X PUT "$YAPP_SERVER/v1/apps/$ts_app/webhook" \
  -H "authorization: Bearer $alice_token" -H 'content-type: application/json' \
  -d '{"url":"http://127.0.0.1:18788/"}'
PORT=18788 node bot.ts >"$WORK/ts.log" 2>&1 &
TS_PID=$!
sleep 1
ts_installation="$(curl -fsS "$YAPP_SERVER/v1/channels/$general/commands" -H "authorization: Bearer $bob_token" |
  jq -r '.commands[] | select(.name == "roll") | .installation_id')"
[[ -n "$ts_installation" ]] || fail "the TypeScript app's /roll isn't offered"

rolled=""
for _ in 1 2 3; do
  curl -fsS -o /dev/null "$YAPP_SERVER/v1/channels/$general/interactions" \
    -H "authorization: Bearer $bob_token" -H 'content-type: application/json' \
    -d "{\"type\":\"command\",\"installation_id\":\"$ts_installation\",\"name\":\"roll\",\"text\":\"2d6\"}"
  sleep 3
  rolled="$(curl -fsS "$YAPP_SERVER/v1/channels/$general/messages?limit=20" \
    -H "authorization: Bearer $bob_token" |
    jq -r '.messages[] | select(.body | startswith("Bob rolled 2d6: ")) | .components | length' | tail -n 1)"
  [[ -n "$rolled" ]] && break
done
[[ "$rolled" == 2 ]] || { tail -n 20 "$WORK/ts.log"; fail "the TypeScript bot didn't answer /roll 2d6 with two buttons"; }
grep -q "refused a webhook" "$WORK/ts.log" && fail "the TypeScript bot refused a genuine webhook"

log "PASS"
echo PASS
