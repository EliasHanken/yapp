# shellcheck shell=bash
# Shared by lab.sh and showcase.sh: communities of made-up people, YAPP's own bots, and a
# pretend machine in Docker with the bot that watches it (examples/server-watch). Source it
# after lib/throwaway.sh, once these are set too:
#
#   machine       the machine's name in Docker
#   machine_port  where its greenhouse answers, on this machine only

: "${name:?}" "${dir:?}" "${server:?}" "${cli:?}" "${machine:?}" "${machine_port:?}"

image=postgres:18
watch="$dir/server-watch"

lab() { target/debug/yapp-lab --server "$server" "$@"; }

# ---- the community ----------------------------------------------------------------------

# The very first account is the one thing only the server's operator can make.
create_owner() {
  local owner
  owner="$(lab owner)"
  target/debug/yapp-server admin create-user --admin --username "$owner" \
    <<<"password-$owner-dev" >/dev/null
}

# Make the places of these stories, with everyone in them.
seed() {
  local story
  for story in "$@"; do lab --story "$story" seed --utc-offset "$(date +%z)"; done
}

start_bots() {
  stop "$dir/bots.pid" yapp-server
  start bots target/debug/yapp-server bots --bots-key-file "$dir/bots.key"
}

# Install the bot whose yapp-app.toml is in folder $2 in the place of story $1, as its owner
# would. Its token is $2/.yapp/bot-token.
install_bot() {
  local owner
  owner="$(lab owner)"
  sign_in "$owner"
  "$cli" --server "$server" --data-dir "$dir/$owner" \
    app install "$(lab --story "$1" place)" --dir "$2" >"$dir/install.log"
}

# Start program $2 as $1, with the token of the bot in folder $3.
start_bot() {
  stop "$dir/$1.pid" "$2"
  YAPP_SERVER="$server" YAPP_BOT_TOKEN_FILE="$3/.yapp/bot-token" start "$1" "target/debug/$2"
}

# ---- the machine ------------------------------------------------------------------------

machine_runs() { [[ "$(docker container inspect -f '{{.State.Running}}' "$machine" 2>/dev/null)" == true ]]; }

on_machine() { docker exec "$machine" /opt/mossgate/mossgate "$@"; }

# Nothing of this computer is in it but a copy of its own programs, which it can't change;
# it has no rights, little memory, and what it writes is gone when it stops.
start_machine() {
  ! machine_runs || return 0
  docker rm --force "$machine" >/dev/null 2>&1 || true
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
    --publish "127.0.0.1:$machine_port:8080" \
    --entrypoint /opt/mossgate/mossgate "$image" keep >/dev/null
  for _ in $(seq 40); do
    [[ "$(on_machine status 2>/dev/null)" != *'"up"'* ]] || return 0
    sleep 0.25
  done
  docker logs "$machine" >&2 || true
  fail "the machine didn't start"
}

stop_machine() {
  if machine_runs; then
    docker stop "$machine" >/dev/null
    echo "$name: stopped $machine"
  fi
}

# ---- the bot that watches it ------------------------------------------------------------

# It runs beside the machine, not in it: we have no way to build it for Linux here.
install_watch() {
  mkdir -p "$watch"
  cp examples/server-watch/yapp-app.toml "$watch/"
  cat >"$watch/server-watch.toml" <<TOML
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
url = "http://127.0.0.1:$machine_port"
TOML
  install_bot club "$watch"
}

start_watch() {
  SERVER_WATCH_CONFIG="$watch/server-watch.toml" \
    start_bot server-watch yapp-server-watch "$watch"
}

put_up() {
  lab use --app dev.yapp.server-watch --channel control-room watch "$1"
}

# ---- what's running ---------------------------------------------------------------------

say() { printf '%-15s %s\n' "$1" "$2"; }

say_server() {
  if [[ -n "$(running_pid "$dir/server.pid" yapp-server)" ]]; then
    say server "$server, database $db (log $dir/server.log)"
  else
    say server "not running"
  fi
}

# Whether program $2, started as $1, runs; $3 is said about it if it does.
say_running() {
  if [[ -n "$(running_pid "$dir/$1.pid" "$2")" ]]; then
    say "$1" "running, ${3:-}log $dir/$1.log"
  else
    say "$1" "not running"
  fi
}

say_machine() {
  if machine_runs; then
    say machine "$machine: $(on_machine status)"
    say greenhouse "http://127.0.0.1:$machine_port"
  else
    say machine "not running"
  fi
}
