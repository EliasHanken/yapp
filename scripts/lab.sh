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
machine_port=$((port + 1))
dir="target/$db"
[[ "$port" != 7292 ]] || { echo "lab: 7292 is the sandbox's port" >&2; exit 1; }
[[ "$db" != yapp_sandbox ]] || { echo "lab: yapp_sandbox is the sandbox's database" >&2; exit 1; }
# shellcheck source=scripts/lib/throwaway.sh
source scripts/lib/throwaway.sh

# shellcheck source=scripts/lib/community.sh
source scripts/lib/community.sh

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
    create_owner
    seed club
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

status() {
  say_server
  say_running bots yapp-server
  say_running server-watch yapp-server-watch "in #control-room, "
  say_machine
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
