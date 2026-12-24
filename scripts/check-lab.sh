#!/usr/bin/env bash
# Checks the test lab (scripts/lab.sh) by using it, under names of its own so a lab you have
# open stays as it is: starts it, breaks and mends the machine each way, stops it, starts it
# again, and deletes it.
#
# Needs docker, curl and the dev database (docs/development.md). Prints PASS or FAIL.
#
#   YAPP_LAB_CHECK_PORT     the server's port (7297; the greenhouse has the next one)
set -euo pipefail
cd "$(dirname "$0")/.."

export YAPP_LAB_PORT="${YAPP_LAB_CHECK_PORT:-7297}"
export YAPP_LAB_DB=yapp_lab_check
export YAPP_LAB_MACHINE=yapp-lab-check-machine

log() { printf '[check-lab %s] %s\n' "$(date +%H:%M:%S)" "$*"; }
fail() { log "FAIL: $*"; exit 1; }
trap 'scripts/lab.sh reset >/dev/null' EXIT

# Fail unless "$2" has "$1" in it.
has() { [[ "$2" == *"$1"* ]] || fail "expected '$1' in: $2"; }

# Wait until the newest messages in #control-room, as mira's own client reads them, have
# "$1" in them.
shows() {
  local said
  for _ in $(seq 30); do
    said="$(target/debug/yapp-cli --server "http://127.0.0.1:$YAPP_LAB_PORT" \
      --data-dir "target/$YAPP_LAB_DB/mira" history "Tin Kettle Club/control-room" | tail -n 8)"
    [[ "$said" != *"$1"* ]] || return 0
    sleep 1
  done
  fail "the bot never said '$1': $said"
}

scripts/lab.sh reset >/dev/null
began=$SECONDS
up="$(scripts/lab.sh up)"
log "up in $((SECONDS - began)) s, building included"
has "10 people" "$up"
has "bots:" "$up"
has '"state":"up"' "$up"

shows "Mossgate** is up."
shows "The greenhouse** is up."

has '"state":"down"' "$(scripts/lab.sh break crash)"
has "It stopped by itself" "$(scripts/lab.sh status)"
shows "Mossgate** is down."
has '"state":"up"' "$(scripts/lab.sh mend)"
shows "Mossgate** is up."
has "doesn't answer" "$(scripts/lab.sh break hang)"
has '"state":"up"' "$(scripts/lab.sh mend)"
has '"state":"trouble"' "$(scripts/lab.sh break disk)"
shows "Mossgate** is up, but something's wrong."
has '"state":"up"' "$(scripts/lab.sh mend)"
has "Warmth" "$(curl -fsS "http://127.0.0.1:$((YAPP_LAB_PORT + 1))")"
log "the machine breaks and mends, and the bot says so"

# Only this computer reaches it.
for port in "$YAPP_LAB_PORT" "$((YAPP_LAB_PORT + 1))"; do
  open="$(lsof -nP -iTCP:"$port" -sTCP:LISTEN 2>/dev/null | awk 'NR > 1 { print $9 }')"
  [[ -n "$open" ]] || fail "nobody listens on $port"
  ! grep -qv '^127\.0\.0\.1:' <<<"$open" || fail "port $port is open to others: $open"
done

scripts/lab.sh down >/dev/null
gone="$(scripts/lab.sh status)"
[[ "$(grep -c "not running" <<<"$gone")" == 4 ]] || fail "still running: $gone"
again="$(scripts/lab.sh up)"
[[ "$again" != *"10 people"* ]] || fail "seeded twice"
has '"state":"up"' "$again"
shows "Mossgate** is up."
log "it goes on from where it was"
echo PASS
