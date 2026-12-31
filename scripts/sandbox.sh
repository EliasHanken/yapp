#!/usr/bin/env bash
# A throwaway YAPP for testing by hand (or by Claude, see docs/testing-on-screen.md):
# its own database, its own server on its own port, demo accounts, and a desktop app
# already signed in. Nothing touches your everyday server, data or keychain.
#
# Usage:
#   scripts/sandbox.sh up [user]     build, start the server, seed, open the app as
#                                    user (alice, bob or carol; default alice)
#   scripts/sandbox.sh app [user]    rebuild the app and (re)open it as user
#   scripts/sandbox.sh serve         all of `up` but the app: nothing opens on screen
#   scripts/sandbox.sh look <steps> <folder> [user]
#                                    do what a file of steps says in the app without a
#                                    window, and leave its pictures in the folder
#   scripts/sandbox.sh say <user> <channel> <words>
#                                    write a message as somebody else
#   scripts/sandbox.sh panels        add made-up panels to look at: #panels,
#                                    #panels-with-lines, #panels-live, #panels-that-move,
#                                    #panels-without-a-page and the private
#                                    #panels-to-add, and the bot that answers Game
#                                    night's buttons (the server must be up)
#   scripts/sandbox.sh panel-goes [title]
#                                    take a panel out of #panels while you look at it
#                                    (default Thursday)
#   scripts/sandbox.sh offline       stop the server under the open app
#   scripts/sandbox.sh online        and start it again
#   scripts/sandbox.sh down          stop the sandbox's app(s) and server
#   scripts/sandbox.sh reset         down, then delete its database and data
#
# Settings (environment):
#   YAPP_SANDBOX_PORT     server port (default 7292; 7171 is the everyday server's)
#   YAPP_SANDBOX_DB       database name (default yapp_sandbox)
#   YAPP_DISPLAY          which display the app opens on, counting from 1
#   YAPP_PG_CONTAINER     the dev Postgres container (default yapp-dev-postgres-1)
#   YAPP_BUILT            1 runs the programs that are in target/debug as they are, without
#                         building: for downloaded ones (docs/testing-on-screen.md)
# GIF search works when ~/.config/yapp/klipy.key exists (never commit a key).
set -euo pipefail
cd "$(dirname "$0")/.."

name=sandbox
port="${YAPP_SANDBOX_PORT:-7292}"
db="${YAPP_SANDBOX_DB:-yapp_sandbox}"
dir="target/sandbox"
# shellcheck source=scripts/lib/throwaway.sh
source scripts/lib/throwaway.sh

is_someone() { case "$1" in alice | bob | carol) ;; *) fail "user is alice, bob or carol" ;; esac; }

serve() {
  make_database
  # shellcheck disable=SC2119 # nothing beside what every throwaway has
  start_server
  target/debug/yapp-server seed --profile demo >/dev/null
  echo "sandbox: server on $server, database $db (log $dir/server.log)"
}

start_panels_bot() {
  stop "$dir/panels-bot.pid"
  start panels-bot target/debug/yapp-lab --server "$server" panels-bot
}

case "${1:-}" in
  up)
    is_someone "${2:-alice}"
    build yapp-server yapp-cli yapp-gpui
    serve
    open_app "${2:-alice}"
    ;;
  serve)
    build yapp-server yapp-cli
    serve
    ;;
  app)
    is_someone "${2:-alice}"
    build yapp-gpui
    open_app "${2:-alice}"
    ;;
  look)
    is_someone "${4:-alice}"
    look "${2:-}" "${3:-}" "${4:-alice}"
    ;;
  say)
    is_someone "${2:-}"
    [[ -n "${3:-}" && -n "${4:-}" ]] || fail "say <user> <channel> <words>"
    sign_in "$2"
    "$cli" --server "$server" --data-dir "$dir/$2" send "Dev Collective/$3" "$4" >/dev/null
    ;;
  panels)
    cargo build -q -p yapp-lab
    target/debug/yapp-lab --server "$server" panels
    start_panels_bot
    ;;
  panel-goes)
    target/debug/yapp-lab --server "$server" remove-panel "${2:-Thursday}"
    ;;
  offline) stop "$dir/server.pid" ;;
  online)
    # shellcheck disable=SC2119
    start_server
    echo "sandbox: server on $server again"
    ;;
  down)
    stop_apps
    stop "$dir/panels-bot.pid"
    stop "$dir/server.pid"
    ;;
  reset)
    stop_apps
    stop "$dir/panels-bot.pid"
    stop "$dir/server.pid"
    drop_database
    rm -rf "$dir"
    echo "sandbox: database $db and $dir deleted"
    ;;
  *)
    usage "$0"
    exit 1
    ;;
esac
