#!/usr/bin/env bash
# The test lab: a throwaway YAPP with a community that looks lived in (ten made-up people,
# two weeks of messages, YAPP's own bots) and a pretend machine in Docker running a game
# server that can be broken, with a bot in #control-room that watches it
# (examples/server-watch). For trying what a small demo can't show, and what watches over a
# machine. See docs/testing-on-screen.md.
#
# Usage:
#   scripts/lab.sh up                      build and start all of it; the first time, seed
#   scripts/lab.sh app [person]            open the app as mira (the owner) or someone else
#   scripts/lab.sh look <steps> <folder> [person]
#                                          do a file of steps in the app without a window,
#                                          and leave its pictures in the folder
#   scripts/lab.sh status                  what's running, and how the machine is
#   scripts/lab.sh break crash|hang|disk   the game server stops, hangs, or fills its disk
#   scripts/lab.sh mend                    the machine is well again
#   scripts/lab.sh down                    stop all of it; the next up goes on from there
#   scripts/lab.sh reset                   down, then delete its database and files
#
# Everyone's password is password-<name>-dev. It never meets the sandbox (7292) or the
# everyday server (7171), listens on this machine only, and downloads nothing: the machine
# runs on the dev database's image.
#
# Settings (environment):
#   YAPP_LAB_PORT       its server's port (default 7295); the machine's greenhouse answers
#                       on the next one
#   YAPP_LAB_DB         its database (default yapp_lab)
#   YAPP_LAB_MACHINE    the machine's name in Docker (default yapp-lab-machine)
#   YAPP_DISPLAY        which display the app opens on, counting from 1
#   YAPP_PG_CONTAINER   the dev Postgres container (default yapp-dev-postgres-1), and
#   YAPP_PG_PORT        its port (default 55532)
set -euo pipefail
cd "$(dirname "$0")/.."

name=lab
port="${YAPP_LAB_PORT:-7295}"
db="${YAPP_LAB_DB:-yapp_lab}"
machine="${YAPP_LAB_MACHINE:-yapp-lab-machine}"
dir="target/$db"
[[ "$port" != 7292 ]] || { echo "lab: 7292 is the sandbox's port" >&2; exit 1; }
[[ "$db" != yapp_sandbox ]] || { echo "lab: yapp_sandbox is the sandbox's database" >&2; exit 1; }
# shellcheck source=scripts/lib/throwaway.sh
source scripts/lib/throwaway.sh

image=postgres:18
greenhouse_port=$((port + 1))

lab() { target/debug/yapp-lab --server "$server" "$@"; }

# ---- the community ----------------------------------------------------------------------

# The very first account is the one thing only the server's operator can make.
seed() {
  local owner
  owner="$(lab owner)"
  target/debug/yapp-server admin create-user --admin --username "$owner" \
    <<<"password-$owner-dev" >/dev/null
  lab seed --utc-offset "$(date +%z)"
}

start_bots() {
  stop "$dir/bots.pid" yapp-server
  start bots target/debug/yapp-server bots --bots-key-file "$dir/bots.key"
}

# ---- the machine ------------------------------------------------------------------------

machine_runs() { [[ "$(docker container inspect -f '{{.State.Running}}' "$machine" 2>/dev/null)" == true ]]; }

on_machine() { docker exec "$machine" /opt/mossgate/mossgate "$@"; }

# Nothing of this computer is in it but a copy of its own programs, which it can't change;
# it has no rights, little memory, and what it writes is gone when it stops.
start_machine() {
  ! machine_runs || return 0
  docker image inspect "$image" >/dev/null 2>&1 ||
    fail "there's no $image here: start the dev database first (docs/development.md)"
  rm -rf "$dir/machine"
  mkdir -p "$dir/machine"
  cp scripts/lab/machine/* "$dir/machine/"
  local own="uid=65534,gid=65534"
  docker run --detach --rm --pull never --name "$machine" --hostname game-box \
    --memory 256m --memory-swap 256m --cpus 1 --pids-limit 64 \
    --read-only --cap-drop ALL --security-opt no-new-privileges --user 65534:65534 \
    --tmpfs "/srv/mossgate:size=32m,$own" --tmpfs "/run/mossgate:size=1m,$own" \
    --tmpfs "/var/lib/postgresql:size=1m" \
    --volume "$PWD/$dir/machine:/opt/mossgate:ro" \
    --publish "127.0.0.1:$greenhouse_port:8080" \
    --entrypoint /opt/mossgate/mossgate "$image" keep >/dev/null
  for _ in $(seq 40); do
    [[ "$(on_machine status 2>/dev/null)" != *'"up"'* ]] || return 0
    sleep 0.25
  done
  docker logs "$machine" >&2 || true
  fail "the machine didn't start"
}

# ---- the bot that watches it ------------------------------------------------------------

watch="$dir/server-watch"

# It runs beside the machine, not in it: we have no way to build it for Linux here.
install_watch() {
  mkdir -p "$watch"
  cp examples/server-watch/yapp-app.toml "$watch/"
  cat >"$watch/server-watch.toml" <<EOF
every = 10
admins = ["$(lab owner)"]

[[watch]]
id = "mossgate"
name = "Mossgate"
command = ["$(command -v docker)", "exec", "$machine", "/opt/mossgate/mossgate", "status"]
tell = ["$(lab owner)"]

[[watch]]
id = "greenhouse"
name = "The greenhouse"
url = "http://127.0.0.1:$greenhouse_port"
EOF
  sign_in "$(lab owner)"
  target/debug/yapp-cli --server "$server" --data-dir "$dir/$(lab owner)" \
    app install "$(lab place)" --dir "$watch" >"$dir/install.log"
}

start_watch() {
  stop "$dir/server-watch.pid" yapp-server-watch
  YAPP_SERVER="$server" YAPP_BOT_TOKEN_FILE="$watch/.yapp/bot-token" \
    SERVER_WATCH_CONFIG="$watch/server-watch.toml" \
    start server-watch target/debug/yapp-server-watch
}

put_up() {
  lab use --app dev.yapp.server-watch --channel control-room watch "$1"
}

stop_machine() {
  if machine_runs; then
    docker stop "$machine" >/dev/null
    echo "lab: stopped $machine"
  fi
}

# ---- all of it --------------------------------------------------------------------------

down() {
  stop_apps
  # Before the machine, or it would say that it lost it.
  stop "$dir/server-watch.pid" yapp-server-watch
  stop "$dir/bots.pid" yapp-server
  stop "$dir/server.pid" yapp-server
  stop_machine
}

reset() {
  down
  drop_database
  rm -rf "$dir"
}

up() {
  cargo build -q -p yapp-server -p yapp-cli -p yapp-lab -p yapp-server-watch
  # Seeded by halves is worse than not at all: start over.
  if [[ ! -f "$dir/seeded" ]]; then
    reset >/dev/null
    mkdir -p "$dir"
  fi
  make_database
  start_server --bots-key-file "$dir/bots.key"
  start_bots
  start_machine
  if [[ -f "$dir/seeded" ]]; then
    start_watch
  else
    seed
    lab bots
    install_watch
    start_watch
    put_up mossgate
    put_up greenhouse
    touch "$dir/seeded"
  fi
  status
  echo "lab: open it with scripts/lab.sh app, break it with scripts/lab.sh break crash"
}

say() { printf '%-13s %s\n' "$1" "$2"; }

status() {
  if [[ -n "$(running_pid "$dir/server.pid" yapp-server)" ]]; then
    say server "$server, database $db (log $dir/server.log)"
  else
    say server "not running"
  fi
  if [[ -n "$(running_pid "$dir/bots.pid" yapp-server)" ]]; then
    say bots "running (log $dir/bots.log)"
  else
    say bots "not running"
  fi
  if [[ -n "$(running_pid "$dir/server-watch.pid" yapp-server-watch)" ]]; then
    say server-watch "running, in #control-room (log $dir/server-watch.log)"
  else
    say server-watch "not running"
  fi
  if machine_runs; then
    say machine "$machine: $(on_machine status)"
    say greenhouse "http://127.0.0.1:$greenhouse_port"
  else
    say machine "not running"
  fi
}

case "${1:-}" in
  up | down | status) "$1" ;;
  reset)
    reset
    echo "lab: database $db and $dir deleted"
    ;;
  break | mend)
    machine_runs || fail "the machine isn't running: scripts/lab.sh up"
    on_machine "$@"
    ;;
  app)
    [[ -f "$dir/seeded" ]] || fail "nothing is seeded yet: scripts/lab.sh up"
    cargo build -q -p yapp-gpui
    open_app "${2:-$(lab owner)}"
    ;;
  look)
    [[ -f "$dir/seeded" ]] || fail "nothing is seeded yet: scripts/lab.sh up"
    look "${2:-}" "${3:-}" "${4:-$(lab owner)}"
    ;;
  *)
    usage "$0"
    exit 1
    ;;
esac
