#!/usr/bin/env bash
# The showcase: a throwaway YAPP with three made-up places to walk through, and bots in them
# that really do something. A club with a game server you can break, a small company, and
# people who build a rocket. Everyone in it is made up, and so is the rocket. Its bots are in
# examples/, to copy. See docs/testing-on-screen.md.
#
# Usage:
#   scripts/showcase.sh                    up, then app
#   scripts/showcase.sh up                 build and start all of it; the first time, seed
#   scripts/showcase.sh app [person]       open the app as mira (who owns all three places) or
#                                          someone else, for a second person in a call
#   scripts/showcase.sh look <steps> <folder> [person]
#                                          do a file of steps in the app without a window,
#                                          and leave its pictures in the folder
#   scripts/showcase.sh people on|off      whether the made-up people talk and press buttons
#                                          while the app is open (they do, without a sound)
#   scripts/showcase.sh status             what's running, and how the machine is
#   scripts/showcase.sh break crash|hang|disk
#                                          the game server stops, hangs, or fills its disk
#   scripts/showcase.sh mend               the machine is well again
#   scripts/showcase.sh down               stop all of it; the next up goes on from there
#   scripts/showcase.sh reset              down, then delete its database and files
#
# Everyone's password is password-<name>-dev. It listens on this machine only, downloads
# nothing, and never meets the sandbox (7292), the lab (7295) or the everyday server (7171).
#
# Settings (environment):
#   YAPP_SHOWCASE_GAMES  a folder with web games to play, each in a folder of its own with its
#                        yapp-game.toml (docs/self-hosting.md). None is in this repository.
#   YAPP_SHOWCASE_PORT   its server's port (default 7305); the machine's greenhouse answers
#                        on the next one, and calls use the three after that
#   YAPP_SHOWCASE_DB     its database (default yapp_showcase)
#   YAPP_DISPLAY         which display the app opens on, counting from 1
#   YAPP_PG_CONTAINER    the dev Postgres container (default yapp-dev-postgres-1), and
#   YAPP_PG_PORT         its port (default 55532)
set -euo pipefail
cd "$(dirname "$0")/.."

name=showcase
port="${YAPP_SHOWCASE_PORT:-7305}"
db="${YAPP_SHOWCASE_DB:-yapp_showcase}"
dir="target/$db"
machine="yapp-showcase-machine-$port"
machine_port=$((port + 1))
media="yapp-showcase-media-$port"
media_port=$((port + 2))
case "$port" in 7292 | 7295) echo "showcase: $port is the sandbox's or the lab's" >&2; exit 1 ;; esac
case "$db" in yapp_sandbox | yapp_lab) echo "showcase: $db isn't the showcase's" >&2; exit 1 ;; esac
# shellcheck source=scripts/lib/throwaway.sh
source scripts/lib/throwaway.sh
# shellcheck source=scripts/lib/community.sh
source scripts/lib/community.sh

# ---- the bots of examples/ --------------------------------------------------------------

# Each on a line: its folder in examples/, the story whose place it's in, and the channel its
# panels go in.
# Read on a descriptor of its own, or the programs started meanwhile would share it.
bots="
tour club general
mission-control dev launch-pad
workshop dev workshop
build-line dev builds
front-desk workplace front-desk
"

install_examples() {
  local bot story channel id
  while read -r -u 3 bot story channel; do
    [[ -n "$bot" ]] || continue
    mkdir -p "$dir/$bot"
    cp "examples/$bot/yapp-app.toml" "$dir/$bot/"
    install_bot "$story" "$dir/$bot"
    id="$(sed -n 's/^id = "\(.*\)"$/\1/p' "$dir/$bot/yapp-app.toml" | head -n 1)"
    lab --story "$story" add-panels --app "$id" --channel "$channel"
  done 3<<<"$bots"
}

start_examples() {
  local bot
  export TOUR_FILE="$dir/tour.toml"
  while read -r -u 3 bot _; do
    [[ -z "$bot" ]] || start_bot "$bot" "yapp-$bot" "$dir/$bot"
  done 3<<<"$bots"
}

stop_examples() {
  local bot
  while read -r -u 3 bot _; do
    [[ -z "$bot" ]] || stop "$dir/$bot.pid" "yapp-$bot"
  done 3<<<"$bots"
}

# ---- calls ------------------------------------------------------------------------------

stop_media() {
  if docker container inspect "$media" >/dev/null 2>&1; then
    docker stop --time 2 "$media" >/dev/null
    echo "$name: stopped $media"
  fi
}

# A LiveKit of its own, set up as for the tests but with keys made just now. Sets $media_key
# and $media_secret for the server.
start_media() {
  local livekit=livekit/livekit-server:v1.14.0
  local tcp=$((media_port + 1)) udp=$((media_port + 2))
  docker image inspect "$livekit" >/dev/null 2>&1 ||
    fail "there's no $livekit here: docker pull it first (docs/running.md)"
  stop_media
  media_key="showcase-$(openssl rand -hex 4)"
  media_secret="$(openssl rand -hex 32)"
  mkdir -p "$dir/media"
  (
    umask 077
    sed -e "s/tcp_port: .*/tcp_port: $tcp/" -e "s/udp_port: .*/udp_port: $udp/" \
      crates/media-livekit/tests/livekit.yaml >"$dir/media/livekit.yaml"
    printf 'keys:\n  %s: %s\n' "$media_key" "$media_secret" >>"$dir/media/livekit.yaml"
  )
  docker run --detach --rm --pull never --name "$media" --memory 512m \
    --publish "127.0.0.1:$media_port:7880/tcp" \
    --publish "127.0.0.1:$tcp:$tcp/tcp" --publish "127.0.0.1:$udp:$udp/udp" \
    --volume "$PWD/$dir/media/livekit.yaml:/livekit.yaml:ro" \
    "$livekit" --config /livekit.yaml --node-ip 127.0.0.1 >/dev/null
  for _ in $(seq 60); do
    curl -fs "http://127.0.0.1:$media_port" >/dev/null 2>&1 && return
    sleep 0.25
  done
  fail "calls didn't start (docker logs $media)"
}

# ---- games ------------------------------------------------------------------------------

add_game() {
  target/debug/yapp-server admin games add "$1" --data-dir "$dir/server-data" >"$dir/games.log" ||
    fail "couldn't add the game in $1 (log $dir/games.log)"
}

# The games in $YAPP_SHOWCASE_GAMES, and a line in the tour for each. Without the folder there
# are none but our own, and the tour doesn't speak of them.
add_games() {
  local about game
  cp scripts/showcase/tour.toml "$dir/tour.toml"
  # The server makes it with its first file, and there's none yet.
  mkdir -p "$dir/server-data/objects"
  add_game examples/lantern
  for about in "${YAPP_SHOWCASE_GAMES:-/nowhere}"/*/yapp-game.toml; do
    [[ -f "$about" ]] || continue
    add_game "$(dirname "$about")"
    game="$(sed -n 's/^name = "\(.*\)"$/\1/p' "$about")"
    printf '\n[[things]]\nid = "play-%s"\ntitle = "Play %s with someone in the call"\nnote = "%s"\n' \
      "$(tr -cd '[:alnum:]' <<<"$game")" "$game" \
      "Join a room together, then Command K, Play a game" >>"$dir/tour.toml"
  done
}

# Web games open in a window of a program of their own, which so far only macOS 15 and later
# has. The box for downloaded games is macOS only too.
build_games() {
  if [[ "$(uname)" == Darwin ]] && (($(sw_vers -productVersion | cut -d . -f 1) >= 15)); then
    # By itself, as in scripts/dev-app.sh.
    cargo build -q -p yapp-game
    cargo build -q -p yapp-play
  else
    echo "$name: games need macOS 15 or later, so they're left out here"
  fi
}

# ---- the people -------------------------------------------------------------------------

start_people() {
  [[ ! -f "$dir/people-off" ]] || return 0
  stop "$dir/people.pid" yapp-lab
  start people target/debug/yapp-lab --server "$server" people "$dir"
}

people() {
  case "$1" in
    on)
      rm -f "$dir/people-off"
      start_people
      ;;
    off)
      touch "$dir/people-off"
      stop "$dir/people.pid" yapp-lab
      ;;
    *) fail "people on, or people off" ;;
  esac
}

# ---- all of it --------------------------------------------------------------------------

down() {
  stop_apps
  stop "$dir/people.pid" yapp-lab
  stop_examples
  # Before the machine, or it would say that it lost it.
  stop "$dir/server-watch.pid" yapp-server-watch
  stop "$dir/bots.pid" yapp-server
  stop "$dir/server.pid" yapp-server
  stop_machine
  stop_media
}

reset() {
  down
  drop_database
  rm -rf "$dir"
}

up() {
  cargo build -q -p yapp-server -p yapp-cli -p yapp-lab -p yapp-server-watch \
    -p yapp-tour -p yapp-mission-control -p yapp-workshop -p yapp-build-line -p yapp-front-desk
  build_games
  # Seeded by halves is worse than not at all: start over.
  if [[ ! -f "$dir/seeded" ]]; then
    reset >/dev/null
    mkdir -p "$dir"
  fi
  make_database
  start_media
  YAPP_MEDIA_URL="ws://127.0.0.1:$media_port" YAPP_MEDIA_API_URL="http://127.0.0.1:$media_port" \
    YAPP_MEDIA_API_KEY="$media_key" YAPP_MEDIA_API_SECRET="$media_secret" \
    start_server --bots-key-file "$dir/bots.key"
  start_bots
  start_machine
  add_games
  if [[ -f "$dir/seeded" ]]; then
    start_watch
    start_examples
  else
    create_owner
    seed club dev workplace
    lab bots
    lab add-panels --app yapp.game-night --channel mossgate
    install_watch
    start_watch
    put_up mossgate
    put_up greenhouse
    install_examples
    start_examples
    lab --story workplace requests
    touch "$dir/seeded"
  fi
  start_people
  status
  echo "$name: open it with scripts/showcase.sh app"
}

app() {
  [[ -f "$dir/seeded" ]] || fail "nothing is seeded yet: scripts/showcase.sh up"
  cargo build -q -p yapp-gpui -p yapp-term
  local box="$PWD/target/debug/yapp-play"
  if [[ -f "$box" ]]; then export YAPP_PLAY_BOX="$box"; fi
  open_app "${1:-$(lab owner)}"
}

status() {
  say_server
  if docker container inspect "$media" >/dev/null 2>&1; then
    say calls "ws://127.0.0.1:$media_port ($media)"
  else
    say calls "not running"
  fi
  say_running bots yapp-server
  say_running server-watch yapp-server-watch "in #control-room, "
  local bot channel
  while read -r -u 3 bot _ channel; do
    [[ -z "$bot" ]] || say_running "$bot" "yapp-$bot" "in #$channel, "
  done 3<<<"$bots"
  say_running people yapp-lab "while an app is open, "
  say_machine
}

case "${1:-}" in
  "")
    up
    app
    ;;
  up | down | status) "$1" ;;
  reset)
    reset
    echo "showcase: database $db and $dir deleted"
    ;;
  break | mend)
    machine_runs || fail "the machine isn't running: scripts/showcase.sh up"
    on_machine "$@"
    ;;
  app) app "${2:-}" ;;
  people)
    [[ -f "$dir/seeded" ]] || fail "nothing is seeded yet: scripts/showcase.sh up"
    people "${2:-}"
    ;;
  look)
    [[ -f "$dir/seeded" ]] || fail "nothing is seeded yet: scripts/showcase.sh up"
    look "${2:-}" "${3:-}" "${4:-$(lab owner)}"
    ;;
  *)
    usage "$0"
    exit 1
    ;;
esac
