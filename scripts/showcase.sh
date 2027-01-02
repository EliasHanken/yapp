#!/usr/bin/env bash
# The showcase: a throwaway YAPP with five made-up places to walk through, and bots in them
# that really do something. A club with a game server you can break, a small company, people
# who build a rocket, friends who play games, and friends who run machines. Everyone in it is
# made up, and so is the rocket. Its bots are in examples/, to copy. See docs/testing-on-screen.md.
#
# Usage:
#   scripts/showcase.sh                    up, then app
#   scripts/showcase.sh up                 build and start all of it; the first time, seed.
#                                          A place or a room that's new since then is added,
#                                          and those that are there stay as they are
#   scripts/showcase.sh build              only build all of it, the app too: with YAPP_BUILT=1
#                                          the others then start without cargo
#   scripts/showcase.sh app [person]       open the app as mira (who owns all five places) or
#                                          someone else, for a second person in a call
#   scripts/showcase.sh look <steps> <folder> [person]
#                                          do a file of steps in the app without a window,
#                                          and leave its pictures in the folder
#   scripts/showcase.sh people on|off      whether the made-up people talk and press buttons
#                                          while the app is open (they do, without a sound)
#   scripts/showcase.sh status             what's running, and how the machine is
#   scripts/showcase.sh break crash|hang|disk
#                                          Mossgate, the club's game server, stops, hangs, or
#                                          fills its disk
#   scripts/showcase.sh mend               that machine is well again
#   scripts/showcase.sh break northside memory|crash|hang|disk|deploy|letters
#                                          Northside's game runs out of memory, stops or hangs,
#                                          the disk fills up, the shop gets a bad version, or
#                                          the program that sends its letters keeps restarting
#   scripts/showcase.sh mend northside     that machine is well again
#   scripts/showcase.sh down               stop all of it; the next up goes on from there
#   scripts/showcase.sh reset              down, then delete its database and files
#
# Everyone's password is password-<name>-dev. It listens on this machine only, downloads
# nothing, and never meets the sandbox (7292), the lab (7295) or the everyday server (7171).
#
# Settings (environment):
#   YAPP_SHOWCASE_GAMES  a folder with web games to play, each in a folder of its own with its
#                        yapp-game.toml (docs/self-hosting.md). None is in this repository.
#   YAPP_BUILT=1         use the programs that are built, and build only what's missing
#   YAPP_SHOWCASE_COMMAND  what you type to start this script, for what it tells people to
#                        type (default scripts/showcase.sh)
#   YAPP_SHOWCASE_PEOPLE=always  the made-up people are there without an app open too, for
#                        pictures; read when they start (up, people on)
#   YAPP_SHOWCASE_PORT   its server's port (default 7305); the machine's greenhouse answers
#                        on the next one, and calls use the three after that
#   YAPP_SHOWCASE_DB     its database (default yapp_showcase)
#   YAPP_DISPLAY         which display the app opens on, counting from 1
#   YAPP_PG_CONTAINER    the dev Postgres container (default yapp-dev-postgres-1), and
#   YAPP_PG_PORT         its port (default 55532)
set -euo pipefail
cd "$(dirname "$0")/.."

name=showcase
command="${YAPP_SHOWCASE_COMMAND:-scripts/showcase.sh}"
port="${YAPP_SHOWCASE_PORT:-7305}"
db="${YAPP_SHOWCASE_DB:-yapp_showcase}"
dir="target/$db"
machine="yapp-showcase-machine-$port"
machine_port=$((port + 1))
northside="yapp-showcase-northside-$port"
media="yapp-showcase-media-$port"
media_port=$((port + 2))
case "$port" in 7292 | 7295) echo "showcase: $port is the sandbox's or the lab's" >&2; exit 1 ;; esac
case "$db" in yapp_sandbox | yapp_lab) echo "showcase: $db isn't the showcase's" >&2; exit 1 ;; esac
# shellcheck source=scripts/lib/throwaway.sh
source scripts/lib/throwaway.sh
# shellcheck source=scripts/lib/community.sh
source scripts/lib/community.sh
# shellcheck source=scripts/lib/northside.sh
source scripts/lib/northside.sh
# shellcheck source=scripts/lib/media.sh
source scripts/lib/media.sh

# ---- the bots of examples/ --------------------------------------------------------------

# The stories whose places there are, in the order they're made.
stories="club dev workplace arcade northside"
# Each on a line: its folder in examples/, the story whose place it's in, and the channel its
# panels go in.
# Read on a descriptor of its own, or the programs started meanwhile would share it.
bots="
tour club general
mission-control dev launch-pad
workshop dev workshop
build-line dev builds
front-desk workplace front-desk
minecraft northside server-room
harbor northside harbor
"

# Those of the places of these stories.
install_examples() {
  local bot story channel id
  while read -r -u 3 bot story channel; do
    [[ -n "$bot" && " $* " == *" $story "* ]] || continue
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
  export MINECRAFT_CONFIG="$dir/minecraft.toml" HARBOR_CONFIG="$dir/harbor.toml"
  northside_settings "Minecraft on Bo's machine" "" minecraft >"$MINECRAFT_CONFIG"
  northside_settings harbor deploy shop database letters nightly-backup >"$HARBOR_CONFIG"
  while read -r -u 3 bot _; do
    # A place that was made by halves may be without its own.
    [[ ! -f "$dir/$bot/.yapp/bot-token" ]] || start_bot "$bot" "yapp-$bot" "$dir/$bot"
  done 3<<<"$bots"
}

stop_examples() {
  local bot
  while read -r -u 3 bot _; do
    [[ -z "$bot" ]] || stop "$dir/$bot.pid"
  done 3<<<"$bots"
}

# Let everyone in Northside's rooms follow the logs there, once: whoever closes one again has
# it stay closed. A showcase from before logs came live gets it with its next start.
open_logs() {
  [[ ! -f "$dir/logs-open" && -f "$dir/places" ]] || return 0
  grep -qx northside "$dir/places" || return 0
  if lab --story northside open-logs --app dev.yapp.minecraft --channel server-room &&
    lab --story northside open-logs --app dev.yapp.harbor --channel harbor; then
    touch "$dir/logs-open"
  else
    echo "$name: not everyone can watch Northside's logs yet. The rest is fine, and the next" \
      "\"$command up\" tries again" >&2
  fi
}

# ---- the small panels -------------------------------------------------------------------

# Each on a line: its folder in examples/panels, whose place it's in, its channel, its name on
# the tab, which is one word, and its bot's. They're made as people make their own, and
# yapp-panel runs them.
panels="
football northside football Saturday Team sheet
printers northside printers Printers Print room
code northside code Changes Reviewer
night-bus northside night-bus Songs Night bus
greenhouse northside greenhouse Greenhouse Plant sitter
roof northside roof Sky Roof station
shop northside shop Stock Shopkeeper
"

# Run the panel in folder $1, linked before, or with what follows.
start_panel() {
  local folder="$1"
  shift
  stop "$dir/panel-$folder.pid"
  mkdir -p "$dir/panels/$folder"
  cp "examples/panels/$folder"/panel.* "$dir/panels/$folder/"
  start "panel-$folder" target/debug/yapp-panel run "$dir/panels/$folder" "$@"
}

# Those that were made. yapp-panel keeps what a folder is linked to in it, and the token elsewhere.
start_panels() {
  local folder
  while read -r -u 3 folder _; do
    [[ ! -f "$dir/panels/$folder/.yapp/link.toml" ]] || start_panel "$folder"
  done 3<<<"$panels"
}

# Make each whose channel is one of the rooms $2 of story $1, once.
make_panels() {
  local folder story channel title bot code
  while read -r -u 3 folder story channel title bot; do
    [[ -n "$folder" && "$story" == "$1" && " $2 " == *" $channel "* ]] || continue
    code="$(lab --story "$story" make-panel --channel "$channel" --bot "$bot" "$title")"
    start_panel "$folder" --server "$server" --link "$code"
    lab --story "$story" show-panel --channel "$channel" "$title"
  done 3<<<"$panels"
}

stop_panels() {
  local folder
  while read -r -u 3 folder _; do
    [[ -z "$folder" ]] || stop "$dir/panel-$folder.pid"
  done 3<<<"$panels"
}

# ---- games ------------------------------------------------------------------------------

# Add the game in the folder $1. What follows goes to `games add` too.
add_game() {
  target/debug/yapp-server admin games add "$@" --data-dir "$dir/server-data" >"$dir/games.log" ||
    fail "couldn't add the game in $1 (log $dir/games.log)"
}

# The games in $YAPP_SHOWCASE_GAMES, and a line in the tour for each. Without the folder there
# are none but our own, and the tour doesn't speak of them.
add_games() {
  local about game
  sed "s|{showcase}|$command|" scripts/showcase/tour.toml >"$dir/tour.toml"
  # The server makes it with its first file, and there's none yet.
  mkdir -p "$dir/server-data/objects"
  add_game examples/lantern
  for about in "${YAPP_SHOWCASE_GAMES:-/nowhere}"/*/yapp-game.toml; do
    [[ -f "$about" ]] || continue
    # Downloaded as they are, some with files that no page can use.
    add_game "$(dirname "$about")" --leave-out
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
    build yapp-game
    build yapp-play
  else
    echo "$name: games need macOS 15 or later, so they're left out here"
  fi
}

# ---- the people -------------------------------------------------------------------------

start_people() {
  [[ ! -f "$dir/people-off" ]] || return 0
  stop "$dir/people.pid"
  local always=()
  [[ "${YAPP_SHOWCASE_PEOPLE:-}" != always ]] || always=(--always)
  start people target/debug/yapp-lab --server "$server" people ${always[@]+"${always[@]}"} "$dir"
}

people() {
  case "$1" in
    on)
      rm -f "$dir/people-off"
      start_people
      ;;
    off)
      touch "$dir/people-off"
      stop "$dir/people.pid"
      ;;
    *) fail "people on, or people off" ;;
  esac
}

# ---- the places -------------------------------------------------------------------------

# $dir/places names the stories whose places are made, and $dir/making those that are being made.
# Before there were four, all three were made at once.
missing_places() {
  local story there="club dev workplace"
  [[ ! -f "$dir/places" ]] || there="$(tr '\n' ' ' <"$dir/places")"
  [[ -f "$dir/seeded" ]] || there=""
  for story in $stories; do
    [[ " $there " == *" $story "* ]] || echo "$story"
  done
}

# Make the places of these stories, with their people and bots. What's there stays as it is.
make_places() {
  local games="" arcade=""
  if [[ ! -f "$dir/seeded" ]]; then
    create_owner
  elif [[ ! -f "$dir/places" ]]; then
    printf '%s\n' club dev workplace >"$dir/places"
  fi
  printf '%s\n' "$@" >"$dir/making"
  seed "$@"
  if [[ " $* " == *" club "* ]]; then
    lab bots
    lab add-panels --app yapp.game-night --channel mossgate
    # They play for a while: meanwhile the rest goes on.
    lab games --utc-offset "$(date +%z)" &
    games=$!
    install_watch
    start_watch
    put_up mossgate
    put_up greenhouse
  fi
  if [[ " $* " == *" arcade "* ]]; then
    lab --story arcade bots --only yapp.game-night --only yapp.chess
    lab --story arcade add-panels --app yapp.game-night --channel games
    lab --story arcade games --utc-offset "$(date +%z)" &
    arcade=$!
  fi
  install_examples "$@"
  start_examples
  if [[ " $* " == *" northside "* ]]; then
    make_panels northside "$(all_rooms)"
    all_rooms >"$dir/rooms"
  fi
  if [[ " $* " == *" workplace "* ]]; then lab --story workplace requests; fi
  if [[ -n "$games" ]]; then wait "$games"; fi
  if [[ -n "$arcade" ]]; then wait "$arcade"; fi
  cat "$dir/making" >>"$dir/places"
  rm "$dir/making"
  touch "$dir/seeded"
}

# Northside's, on one line.
all_rooms() { lab --story northside rooms | paste -sd ' ' -; }

# $dir/rooms names the rooms of Northside that were made, whatever they're called now. Before
# there were more, it had four.
missing_rooms() {
  local room there="general hangout server-room harbor"
  [[ -f "$dir/places" ]] && grep -qx northside "$dir/places" || return 0
  [[ ! -f "$dir/rooms" ]] || there="$(<"$dir/rooms")"
  for room in $(all_rooms); do
    [[ " $there " == *" $room "* ]] || echo "$room"
  done
}

# Add these rooms to Northside, with their people and panels.
make_rooms() {
  local made
  # The rooms' panels are Python programs. Looked for first, so that nothing is begun that
  # can't be finished.
  if ! command -v python3 >/dev/null; then
    echo "$name: Northside's new rooms wait: their panels need python3, which isn't here." \
      "Nothing was changed; \"$command up\" adds them once it is" >&2
    return 0
  fi
  echo "Northside's new rooms" >"$dir/making"
  # Not one whose name was taken: that's somebody's own.
  made="$(lab --story northside add-rooms --utc-offset "$(date +%z)" "$@" | paste -sd ' ' -)"
  echo "$name: new in Northside: ${made:-nothing}"
  make_panels northside "$made"
  all_rooms >"$dir/rooms"
  rm "$dir/making"
}

# The rooms of Northside whose panel came after the room was made: the room is there, and its
# panel was never linked, or a try at it stopped halfway. A room of your own that had the name
# first counts as there too.
late_panels() {
  local folder story channel there
  [[ -f "$dir/rooms" ]] || return 0
  there="$(<"$dir/rooms")"
  while read -r -u 3 folder story channel _; do
    [[ -n "$folder" && "$story" == northside && " $there " == *" $channel "* ]] || continue
    if [[ -f "$dir/panel-$folder.late" || ! -f "$dir/panels/$folder/.yapp/link.toml" ]]; then
      echo "$channel"
    fi
  done 3<<<"$panels"
}

# Give each of these rooms of Northside its panel. What a try before this one got done is
# kept: a folder that's linked is only shown. Fails at the first that doesn't work.
make_late_panels() {
  local folder story channel title bot code
  if ! command -v python3 >/dev/null; then
    echo "$name: they need python3, which isn't here" >&2
    return 1
  fi
  while read -r -u 3 folder story channel title bot; do
    [[ -n "$folder" && "$story" == northside && " $* " == *" $channel "* ]] || continue
    : >"$dir/panel-$folder.late"
    if [[ ! -f "$dir/panels/$folder/.yapp/link.toml" ]]; then
      code="$(lab --story northside make-panel --channel "$channel" --bot "$bot" "$title")" ||
        return 1
      start_panel "$folder" --server "$server" --link "$code" || return 1
    fi
    lab --story northside show-panel --channel "$channel" "$title" || return 1
    rm "$dir/panel-$folder.late"
  done 3<<<"$panels"
}

# ---- all of it --------------------------------------------------------------------------

down() {
  only_ours
  stop_apps
  stop "$dir/people.pid"
  stop_examples
  stop_panels
  # Before the machine, or it would say that it lost it.
  stop "$dir/server-watch.pid"
  stop "$dir/bots.pid"
  stop "$dir/server.pid"
  stop_machine
  stop_box "$northside"
  stop_media
}

reset() {
  down
  drop_database
  rm -rf "$dir"
}

build_servers() {
  build yapp-server yapp-cli yapp-lab yapp-server-watch \
    yapp-tour yapp-mission-control yapp-workshop yapp-build-line yapp-front-desk \
    yapp-minecraft yapp-harbor yapp-panel
  build_games
}

build_app() { build yapp-gpui yapp-term; }

build_all() {
  build_servers
  build_app
  app_binary >/dev/null
  echo "$name: built"
}

up() {
  one_at_a_time
  start_postgres
  only_ours
  build_servers
  # Seeded by halves, or without its database, is worse than not at all: start over.
  if [[ ! -f "$dir/seeded" ]] || ! has_database; then
    reset >/dev/null
    mkdir -p "$dir"
  fi
  make_database
  doing "starting calls and the server"
  start_media
  with_media start_server --bots-key-file "$dir/bots.key"
  doing "starting the bots and the game server they watch"
  start_bots
  start_machine
  start_new_northside
  add_games
  local new rooms late half=""
  new="$(missing_places)"
  rooms="$(missing_rooms)"
  if [[ -f "$dir/making" ]]; then
    half=yes
    echo "$name: $(paste -sd ' ' "$dir/making"): only half made, so it's left as it is." \
      "The rest is fine." >&2
    if grep -q 'new rooms' "$dir/making"; then
      # Rooms that are there are skipped by name, so trying again loses nothing.
      echo "$name: to try again, delete $dir/making and run \"$command up\"." \
        "\"$command reset\" starts all of it over, and what's in it is gone" >&2
    else
      echo "$name: \"$command reset\" starts all of it over" >&2
    fi
    new="" rooms=""
  fi
  if [[ -f "$dir/seeded" ]]; then start_watch; fi
  if [[ -n "$new" ]]; then
    doing "making a place with its people for each of $(paste -sd ' ' - <<<"$new"), only this once"
    # shellcheck disable=SC2086 # each a word of its own
    make_places $new
  else
    start_examples
  fi
  start_panels
  if [[ -n "$rooms" ]]; then
    doing "adding new rooms to Northside, only this once"
    # shellcheck disable=SC2086 # each a word of its own
    make_rooms $rooms
  fi
  # After the rooms, whose own panels were made with them.
  late="$(late_panels | paste -sd ' ' -)"
  if [[ -z "$half" && -n "$late" ]]; then
    doing "adding new panels to Northside's rooms, only this once"
    # shellcheck disable=SC2086 # each a word of its own
    make_late_panels $late || echo "$name: a new panel of Northside isn't there yet." \
      "The rest is fine, and the next \"$command up\" tries again" >&2
  fi
  open_logs
  start_people
  status
  echo "$name: open it with $command app"
}

# Northside's machine, anew if its program is another one than when it started. Its bots wait
# meanwhile, or they'd say that it's gone.
start_new_northside() {
  if box_runs "$northside" && ! diff -rq scripts/showcase/machine "$dir/$northside" >/dev/null; then
    stop "$dir/minecraft.pid"
    stop "$dir/harbor.pid"
    stop_box "$northside"
  fi
  start_northside
}

is_seeded() { [[ -f "$dir/seeded" ]] || fail "nothing is seeded yet: $command up"; }

app() {
  is_seeded
  build_app
  doing "opening YAPP"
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
  say_running bots
  say_running server-watch "in #control-room, "
  local bot channel
  while read -r -u 3 bot _ channel; do
    [[ -z "$bot" ]] || say_running "$bot" "in #$channel, "
  done 3<<<"$bots"
  while read -r -u 3 bot _ channel _; do
    [[ -z "$bot" ]] || say_running "panel-$bot" "in #$channel, "
  done 3<<<"$panels"
  say_running people "while an app is open, "
  say_machine
  if box_runs "$northside"; then
    say northside "$northside, a pretend game server and mug shop"
  else
    say northside "not running"
  fi
}

case "${1:-}" in
  "")
    up
    app
    ;;
  up | down | status) "$1" ;;
  build) build_all ;;
  reset)
    one_at_a_time
    reset
    echo "showcase: database $db and $dir deleted"
    ;;
  break | mend)
    if [[ "${2:-}" == northside ]]; then
      box_runs "$northside" || fail "Northside's machine isn't running: $command up"
      on_northside "$1" "${@:3}"
    else
      machine_runs || fail "the machine isn't running: $command up"
      on_machine "$@"
    fi
    ;;
  app) app "${2:-}" ;;
  people)
    is_seeded
    people "${2:-}"
    ;;
  look)
    is_seeded
    look "${2:-}" "${3:-}" "${4:-$(lab owner)}"
    ;;
  *)
    usage "$0"
    exit 1
    ;;
esac
