# shellcheck shell=bash
# Shared by sandbox.sh and lab.sh: a throwaway YAPP with its own database, port and data
# folder. Source it from the repository's root once these are set:
#
#   name     what it's called in what it prints ("sandbox")
#   port     its server's port, on this machine only
#   db       its database, in the dev Postgres container
#   dir      its folder: logs, pid files, accounts, files people upload
#
# YAPP_PG_CONTAINER and YAPP_PG_PORT name another Postgres than the dev one. With YAPP_BUILT=1
# the programs that are there are used as they are, without asking cargo.

# Said here once: a name forgotten above stops at this line.
: "${name:?}" "${port:?}" "${db:?}" "${dir:?}"

pg="${YAPP_PG_CONTAINER:-yapp-dev-postgres-1}"
server="http://127.0.0.1:$port"
cli=target/debug/yapp-cli
export DATABASE_URL="postgres://yapp:yapp-dev-only@127.0.0.1:${YAPP_PG_PORT:-55532}/$db"

fail() { echo "$name: $*" >&2; exit 1; }
# What's being done now, for whoever waits.
doing() { echo "$name: $*…"; }

# What isn't a throwaway: the everyday server's port, and databases others use.
[[ "$port" != 7171 ]] || fail "7171 is the everyday server's port"
[[ "$db" =~ ^[a-z0-9_]+$ ]] || fail "a database's name is small letters, digits and _"
case "$db" in yapp | yapp_shared | postgres | template*) fail "$db isn't a throwaway database" ;; esac
mkdir -p "$dir"

# Whether process $1 is program $2, which started it: after a restart of the computer the
# number in an old pid file may be anyone's.
is_running() { ps -o command= -p "$1" 2>/dev/null | grep -qF -- "$2"; }

# The pid in file $1, if it's still running program $2.
running_pid() {
  local pid
  pid="$(cat "$1" 2>/dev/null)" && is_running "$pid" "$2" && echo "$pid"
}

# Stop what pid file $1 names, if it's still program $2, and wait until it's gone.
stop() {
  local pid
  if pid="$(running_pid "$1" "$2")"; then
    kill "$pid" 2>/dev/null || true
    for _ in $(seq 60); do is_running "$pid" "$2" || break; sleep 0.25; done
    echo "$name: stopped $(basename "$1" .pid) ($pid)"
  fi
  rm -f "$1"
}

# Run "$@" beside this script, as $1: its pid in $dir/$1.pid, what it prints in $dir/$1.log.
start() {
  local as="$1"
  shift
  nohup "$@" >"$dir/$as.log" 2>&1 &
  echo $! >"$dir/$as.pid"
}

# Build these programs, each the only one of the package it's named after.
build() {
  local program packages=() missing=0
  for program in "$@"; do
    packages+=(-p "$program")
    [[ -x "target/debug/$program" ]] || missing=1
  done
  [[ -z "${YAPP_BUILT:-}" || "$missing" == 1 ]] || return 0
  [[ "$missing" == 0 ]] || doing "building $*, which takes a few minutes the first time"
  cargo build -q "${packages[@]}"
}

# After a restart of the computer the dev database is there, but stopped.
start_postgres() {
  docker info >/dev/null 2>&1 ||
    fail "Docker isn't running. Start it, wait until it says it runs, and try again."
  case "$(docker container inspect -f '{{.State.Running}}' "$pg" 2>/dev/null)" in
    true) ;;
    false)
      doing "starting the database"
      docker start "$pg" >/dev/null
      ;;
    *) fail "there's no $pg here: make the dev database first (docs/development.md)" ;;
  esac
  for _ in $(seq 120); do
    ! docker exec "$pg" pg_isready -q -U yapp -h 127.0.0.1 || return 0
    sleep 0.25
  done
  fail "the database didn't start (docker logs $pg)"
}

has_database() {
  docker exec "$pg" psql -U yapp -d postgres -tAc \
    "SELECT 1 FROM pg_database WHERE datname = '$db'" | grep -q 1
}

make_database() {
  start_postgres
  has_database || docker exec "$pg" createdb -U yapp "$db"
}

drop_database() {
  start_postgres
  docker exec --env PGOPTIONS=--client-min-messages=warning "$pg" \
    dropdb -U yapp --if-exists --force "$db"
}

# Start the server, with "$@" beside what every throwaway has, and wait until it answers.
start_server() {
  stop "$dir/server.pid" yapp-server
  ! curl -s -o /dev/null "$server/healthz" || fail "something else answers on port $port"
  local klipy=()
  [[ -f "$HOME/.config/yapp/klipy.key" ]] && klipy=(--klipy-key-file "$HOME/.config/yapp/klipy.key")
  start server target/debug/yapp-server serve --migrate --bind "127.0.0.1:$port" \
    --data-dir "$dir/server-data" ${klipy[@]+"${klipy[@]}"} "$@"
  for _ in $(seq 120); do
    curl -fs "$server/healthz" >/dev/null 2>&1 && return
    sleep 0.25
  done
  tail -n 5 "$dir/server.log" >&2
  fail "the server didn't start (log $dir/server.log)"
}

app_binary() {
  if [[ "$(uname)" == Darwin ]]; then
    # A bundle, so macOS (and accessibility and screen-capture tools) see an app. Made again
    # only for new programs: one may be open.
    local bundled="target/debug/YAPP Dev.app/Contents/MacOS/yapp-gpui" program
    for program in yapp-gpui yapp-term yapp-game; do
      if [[ ! -f "$bundled" || "target/debug/$program" -nt "$bundled" ]]; then
        scripts/dev-app.sh --no-build >/dev/null
        break
      fi
    done
    echo "$bundled"
  else
    echo "target/debug/yapp-gpui"
  fi
}

# Sign $1 in with the CLI, unless they are: the app reads the same session file. $2 is the
# folder, if it isn't the one their app has.
sign_in() {
  local data="${2:-$dir/$1}"
  # It lasts a week.
  [[ ! -d "$data" || -n "$(find "$data.signed-in" -mtime +5 2>/dev/null)" ]] || return 0
  YAPP_PASSWORD="password-$1-dev" "$cli" --server "$server" --data-dir "$data" login "$1" >/dev/null
  # As a first install notes it (install.sh), or the app takes the folder for an older
  # version's and opens What's new over everything.
  sed -n 's/^version = "\(.*\)"$/\1/p' apps/desktop-gpui/Cargo.toml >"$data/whats-new-seen"
  touch "$data.signed-in"
}

# Open the desktop app, signed in as $1.
open_app() {
  local user="$1"
  sign_in "$user"
  stop "$dir/app-$user.pid" yapp-gpui
  YAPP_TOKEN_STORE=file YAPP_DATA_DIR="$dir/$user" YAPP_SERVER="$server" RUST_LOG=yapp_gpui=info \
    start "app-$user" "$(app_binary)"
  for _ in $(seq 40); do
    grep -q "YAPP_MARK interactive" "$dir/app-$user.log" && break
    sleep 0.5
  done
  [[ -n "$(running_pid "$dir/app-$user.pid" yapp-gpui)" ]] ||
    fail "the app didn't stay open (log $dir/app-$user.log)"
  echo "$name: app open as $user (pid $(cat "$dir/app-$user.pid"), log $dir/app-$user.log)"
}

# Do the steps in file $1 as $3 in the app without a window, with its pictures in folder $2
# (docs/testing-on-screen.md). It's a device of its own, so their app may be open too.
look() {
  [[ -n "$1" && -n "$2" ]] || fail "look <steps file> <folder for the pictures> [who]"
  cargo build -q -p yapp-gpui --features drawing-bench --bin yapp-look
  sign_in "$3" "$dir/look-$3"
  YAPP_DATA_DIR="$dir/look-$3" YAPP_SERVER="$server" target/debug/yapp-look "$1" "$2"
}

stop_apps() {
  local f
  for f in "$dir"/app-*.pid; do
    if [[ -f "$f" ]]; then stop "$f" yapp-gpui; fi
  done
}

# The comment at the top of script $1, as its help.
usage() { sed -n '2,/^[^#]/p' "$1" | sed -n 's/^# \{0,1\}//p'; }
