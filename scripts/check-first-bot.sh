#!/usr/bin/env bash
# Checks docs/guides/first-bot.md by running its commands, as written there, against a
# throwaway server: its own database, the demo seed, then `yapp-cli login`, `app new`,
# `app install` and `app dev`. Then bob uses /hello and presses the answer's button
# (over HTTP, as the app would), and the bot's answer must be in #general.
#
# Then the guide's TypeScript and Python templates, each made with `app new --template`
# as a further app: their own tests, install, the webhook pointed at the bot, and bob's
# /hello answered by a signed webhook with a button. Each runs only if its language is
# on the machine (Node 22.18 or newer; Python 3.9 or newer) and is skipped, saying so,
# otherwise: this script never installs anything.
#
# Needs docker, curl and jq. The first run builds the new bot project (a few minutes).
# Never prints a token: they stay in files and shell variables.
#
#   scripts/check-first-bot.sh          prints PASS or FAIL
#   YAPP_FIRST_BOT_KEEP=1 ...           keeps the work folder to look at
#   YAPP_FIRST_BOT_PORT, YAPP_FIRST_BOT_TS_PORT, YAPP_FIRST_BOT_PY_PORT
#                                       the server's and the webhook bots' ports
#                                       (7183, 18788, 18789)
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT="$PWD"

PORT="${YAPP_FIRST_BOT_PORT:-7183}"
TS_PORT="${YAPP_FIRST_BOT_TS_PORT:-18788}"
PY_PORT="${YAPP_FIRST_BOT_PY_PORT:-18789}"
PG="${YAPP_PG_CONTAINER:-yapp-dev-postgres-1}"
DB="yapp_first_bot_$$"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
WORK="$(mktemp -d)"
SERVER_PID=""
BOT_PID=""
WEBHOOK_PIDS=()
export DATABASE_URL="postgres://yapp:yapp-dev-only@127.0.0.1:55532/$DB"

log() { printf '[first-bot %s] %s\n' "$(date +%H:%M:%S)" "$*"; }

# Stop process `$1` and everything it started, children first (so none is orphaned
# before it's found), and nothing else.
kill_tree() {
  local child
  for child in $(pgrep -P "$1" 2>/dev/null); do kill_tree "$child"; done
  kill "$1" 2>/dev/null || true
}

cleanup() {
  # `app dev` runs cargo, which runs the bot: stop all three.
  [[ -n "$BOT_PID" ]] && kill_tree "$BOT_PID"
  for pid in ${WEBHOOK_PIDS[@]+"${WEBHOOK_PIDS[@]}"}; do kill "$pid" 2>/dev/null || true; done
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
# Development webhooks: the TypeScript and Python bots listen on 127.0.0.1, plain http.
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
  jq -r '.commands[] | select(.name == "hello" and .bot.username == "hello-bot-bot") | .installation_id')"
[[ -n "$installation" ]] || fail "/hello isn't offered in #general"

answered=""
for _ in 1 2 3 4 5; do  # The bot may still be connecting; an interaction lasts 3 s.
  curl -fsS -o /dev/null "$YAPP_SERVER/v1/channels/$general/interactions" \
    -H "authorization: Bearer $bob_token" -H 'content-type: application/json' \
    -d "{\"type\":\"command\",\"installation_id\":\"$installation\",\"name\":\"hello\",\"text\":\"\"}"
  sleep 3
  answered="$(curl -fsS "$YAPP_SERVER/v1/channels/$general/messages?limit=20" \
    -H "authorization: Bearer $bob_token" |
    jq -r '.messages[] | select(.body == "Hello, Bob!" and .author.username == "hello-bot-bot") | .id' |
    tail -n 1)"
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

# The guide's "TypeScript or Python" steps for the template `$1`, as a bot named `$2`
# listening on port `$3`, started with `$5` after its tests ran with `$4`.
webhook_bot() {
  local template="$1" name="$2" port="$3" test_cmd="$4" start_cmd="$5"
  log "the $template template: make it, test it, install it, point its webhook at it"
  cd "$WORK"
  yapp-cli app new "$name" --template "$template"
  cd "$name"
  $test_cmd >"$WORK/$name-test.log" 2>&1 || { cat "$WORK/$name-test.log"; fail "the $template template's tests failed"; }
  yapp-cli app install "Dev Collective" >/dev/null
  local session app
  session="$(curl -fsS "$YAPP_SERVER/v1/sessions" -H 'content-type: application/json' \
    -d '{"username":"alice","password":"password-alice-dev"}' | jq -r .token)"
  app="$(curl -fsS "$YAPP_SERVER/v1/apps" -H "authorization: Bearer $session" |
    jq -r --arg id "alice.$name" '.apps[] | select(.manifest.id == $id) | .id')"
  [[ -n "$app" ]] || fail "alice.$name wasn't registered"
  curl -fsS -o /dev/null -X PUT "$YAPP_SERVER/v1/apps/$app/webhook" \
    -H "authorization: Bearer $session" -H 'content-type: application/json' \
    -d "{\"url\":\"http://127.0.0.1:$port/\"}"
  PORT="$port" $start_cmd >"$WORK/$name.log" 2>&1 &
  WEBHOOK_PIDS+=($!)
  for _ in $(seq 50); do
    grep -q "is listening" "$WORK/$name.log" && break
    sleep 0.1
  done
  grep -q "is listening" "$WORK/$name.log" || { cat "$WORK/$name.log"; fail "the $template bot didn't start"; }

  local bot="$name-bot" offered answered=""
  offered="$(curl -fsS "$YAPP_SERVER/v1/channels/$general/commands" -H "authorization: Bearer $bob_token" |
    jq -r --arg bot "$bot" '.commands[] | select(.name == "hello" and .bot.username == $bot) | .installation_id')"
  [[ -n "$offered" ]] || fail "the $template bot's /hello isn't offered"
  for _ in 1 2 3; do
    curl -fsS -o /dev/null "$YAPP_SERVER/v1/channels/$general/interactions" \
      -H "authorization: Bearer $bob_token" -H 'content-type: application/json' \
      -d "{\"type\":\"command\",\"installation_id\":\"$offered\",\"name\":\"hello\",\"text\":\"\"}"
    sleep 3
    answered="$(curl -fsS "$YAPP_SERVER/v1/channels/$general/messages?limit=20" \
      -H "authorization: Bearer $bob_token" |
      jq -r --arg bot "$bot" '.messages[] | select(.body == "Hello, Bob!" and .author.username == $bot) |
        .components | length' | tail -n 1)"
    [[ -n "$answered" ]] && break
  done
  [[ "$answered" == 1 ]] || { tail -n 20 "$WORK/$name.log"; fail "the $template bot didn't answer /hello with a button"; }
  grep -q "refused a webhook" "$WORK/$name.log" && fail "the $template bot refused a genuine webhook"
  grep -q yapp_b_ "$WORK/$name.log" && fail "the $template bot's output holds the token"
  log "the $template template answered /hello"
}

if ! command -v node >/dev/null; then
  log "SKIPPED the TypeScript template: no \`node\` on this machine (it needs Node 22.18 or newer)"
elif ! node -e 'const [a, b] = process.versions.node.split(".").map(Number); process.exit(a > 22 || (a === 22 && b >= 18) ? 0 : 1)'; then
  log "SKIPPED the TypeScript template: it needs Node 22.18 or newer, and this is $(node --version)"
else
  webhook_bot typescript hello-ts "$TS_PORT" "node --test verify.test.ts" "node bot.ts"
fi

if ! command -v python3 >/dev/null; then
  log "SKIPPED the Python template: no \`python3\` on this machine (it needs Python 3.9 or newer)"
elif ! python3 -c 'import sys; sys.exit(sys.version_info < (3, 9))'; then
  log "SKIPPED the Python template: it needs Python 3.9 or newer, and this is $(python3 --version 2>&1)"
else
  webhook_bot python hello-py "$PY_PORT" "python3 -m unittest" "python3 bot.py"
fi

log "PASS"
echo PASS
