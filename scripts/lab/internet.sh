#!/usr/bin/env bash
# Practise bad internet: four made-up people in one call, two of them behind an internet that
# gets worse and goes away for a while, and then the server behind one. It says what each
# person hears, what their app shows and what the others' tiles say of their connection. No
# microphone, no speakers. Listens on this machine only.
#
# Usage: scripts/lab/internet.sh
#
# It takes twelve minutes. Needs docker, python3 and the dev database (docs/development.md).
# What was seen stays in target/yapp_internet.
#
# Settings (environment):
#   YAPP_INTERNET_PORT  the server's port (default 7325). Calls use the three after it, and
#                       the bad internet the same four, 500 higher
#   YAPP_BUILT=1        use the programs that are built
#   YAPP_PG_CONTAINER, YAPP_PG_PORT  another Postgres than the dev one
set -euo pipefail
cd "$(dirname "$0")/../.."

usage_wanted="${1:-}"
name=internet
port="${YAPP_INTERNET_PORT:-7325}"
db=yapp_internet
dir="target/$db"
media="yapp-internet-media-$port"
media_port=$((port + 1))
bad_port=$((port + 500))
# shellcheck source=scripts/lib/throwaway.sh
source scripts/lib/throwaway.sh
# shellcheck source=scripts/lib/media.sh
source scripts/lib/media.sh
[[ -z "$usage_wanted" ]] || { usage "$0"; exit 1; }

people="$dir/people"
fine="0 0 0"
relay=

mark() { echo "$(python3 -c 'import time; print(int(time.time() * 1000))') $*" >>"$dir/marks"; }

# $1 is what their log is called, $2 the server's address for them, then the people.
call() {
  local as="$1" at="$2"
  shift 2
  mkdir -p "$people"
  start "$as" target/debug/examples/in_call "$at" "$people" campfire "$@"
}

everyone_is_in() {
  for _ in $(seq 300); do
    if (($(cat "$@" | grep -c "call Connected") >= 4)); then return 0; fi
    sleep 0.1
  done
  tail -n 5 "$@" >&2
  fail "not everyone came into the call"
}

everyone_leaves() {
  mkdir -p "$people"
  touch "$people/end"
  sleep 2
  stop_apps >/dev/null
  rm -rf "$people"
}

# The internet is as $2 says for $3 seconds, and then fine again or as $5 says; look on for $4
# more. $1 says what that is.
try() {
  doing "$1, for $3 s"
  mark "$1"
  echo "$2" >"$dir/internet"
  sleep "$3"
  echo "${5:-$fine}" >"$dir/internet"
  mark over
  sleep "$4"
}

end() {
  everyone_leaves
  [[ -z "$relay" ]] || kill "$relay" 2>/dev/null || true
  stop "$dir/server.pid" >/dev/null
  stop_media >/dev/null
  drop_database
}

one_at_a_time
start_postgres
only_ours
trap 'end; rm -f "$dir.lock"' EXIT
drop_database
find "$dir" -mindepth 1 -delete
build yapp-server yapp-lab
[[ -n "${YAPP_BUILT:-}" ]] || cargo build -q -p yapp-media-livekit --example in_call
make_database

doing "starting the server"
start_media
# LiveKit finds the apps' own addresses, and sound would go there past the bad internet: it may
# only answer whoever comes to its ports.
docker run --rm --pull never --network "container:$media" --cap-add NET_ADMIN --user 0 \
  --entrypoint ip "$(docker inspect -f '{{.Config.Image}}' "$media")" route del default
with_media start_server
target/debug/yapp-server admin create-user --admin --username mira <<<"password-mira-dev" >/dev/null
target/debug/yapp-lab --server "$server" seed
echo "$fine" >"$dir/internet"
python3 scripts/lab/relay.py "$bad_port" "$port" "$dir/internet" >"$dir/relay.log" 2>&1 &
relay=$!
# Or bash tells that it was stopped.
disown "$relay"
sleep 1

doing "kofi and rosa, who is muted, are behind the bad internet"
call app-bad "http://127.0.0.1:$bad_port" kofi:500 rosa:800:muted
call app-fine "$server" tamsin:1100 ines:1400
everyone_is_in "$dir/app-bad.log" "$dir/app-fine.log"
sleep 5
try "nothing wrong" "$fine" 20 1
try "2 % lost, 40 ms uneven" "0.02 10 40" 30 10
try "3 % lost" "0.03 0 0" 30 10
try "a phone's 200 ms" "0.005 90 20" 30 10
try "gone for 2 s" "0 0 0 gone" 2 30
try "gone for 10 s" "0 0 0 gone" 10 45
try "gone for 40 s" "0 0 0 gone" 40 60
try "the router starts anew" "0 0 0 gone" 5 60 "0 0 0 anew"
everyone_leaves

doing "now the server is behind it: everyone is"
mark "# the server"
call app-all "http://127.0.0.1:$bad_port" kofi:500 rosa:800:muted tamsin:1100 ines:1400
everyone_is_in "$dir/app-all.log"
sleep 5
try "2 % lost, 40 ms uneven" "0.02 10 40" 30 10
try "gone for 2 s" "0 0 0 gone" 2 30
try "gone for 10 s" "0 0 0 gone" 10 45
try "gone for 40 s" "0 0 0 gone" 40 60

python3 scripts/lab/internet-report.py "$dir"
