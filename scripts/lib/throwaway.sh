# shellcheck shell=bash
# Shared by sandbox.sh and lab.sh: a throwaway YAPP with its own database, port and data
# folder. Source it from the repository's root once these are set:
#
#   name     what it's called in what it prints ("sandbox")
#   port     its server's port, on this machine only
#   db       its database, in the dev Postgres container
#   dir      its folder: logs, pid files, accounts, files people upload
#
# YAPP_PG_CONTAINER and YAPP_PG_PORT name another Postgres than the dev one. YAPP_PG_BIN is for
# one that runs without Docker: the folder with its programs, such as psql. With YAPP_BUILT=1
# the programs that are there are used as they are, without asking cargo.

# Said here once: a name forgotten above stops at this line.
: "${name:?}" "${port:?}" "${db:?}" "${dir:?}"

pg="${YAPP_PG_CONTAINER:-yapp-dev-postgres-1}"
server="http://127.0.0.1:$port"
# This folder, however it was reached.
here="$(pwd -P)"
cli=target/debug/yapp-cli
export DATABASE_URL="postgres://yapp:yapp-dev-only@127.0.0.1:${YAPP_PG_PORT:-55532}/$db"

fail() { echo "$name: $*" >&2; exit 1; }
# What's being done now, for whoever waits.
doing() { echo "$name: $*…"; }

# What isn't a throwaway: the everyday server's port, and databases others use.
[[ "$port" != 7171 ]] || fail "7171 is the everyday server's port"
[[ "$db" =~ ^[a-z_][a-z0-9_]*$ ]] || fail "a database's name is small letters, digits and _"
case "$db" in yapp | yapp_shared | postgres | template*) fail "$db isn't a throwaway database" ;; esac
mkdir -p "$dir"

# What process $1 was started as, letters like ë included.
command_of() {
  local letters=C.UTF-8 words=()
  # Git Bash's ps can't say it, and its /proc has the program itself as D:\a\b.exe there,
  # but as /d/a/b in a file of its own.
  if [[ "$(uname)" == MINGW* || "$(uname)" == MSYS* ]]; then
    [[ -n "$1" && -r "/proc/$1/cmdline" ]] || return 1
    mapfile -d '' -t words <"/proc/$1/cmdline"
    words[0]="$(cat "/proc/$1/exename")"
    echo "${words[*]}"
    return
  fi
  [[ "$(uname)" != Darwin ]] || letters=en_US.UTF-8
  LC_ALL="$letters" ps -ww -o command= -p "$1" 2>/dev/null
}

# The pid in file $1, if it's still what we started: the number may be another program's by
# now, and that may be another YAPP. So the file's second line is the whole command.
running_pid() {
  local pid='' started=''
  [[ -f "$1" ]] || return 1
  { read -r pid && read -r started; } <"$1" || return 1
  [[ "$(command_of "$pid")" == "$started" ]] && echo "$pid"
}

# Stop what pid file $1 names, and wait until it's gone.
stop() {
  local pid
  if pid="$(running_pid "$1")"; then
    kill "$pid" 2>/dev/null || true
    # A server takes up to 15 seconds.
    for _ in $(seq 80); do running_pid "$1" >/dev/null || break; sleep 0.25; done
    ! running_pid "$1" >/dev/null || fail "$(basename "$1" .pid) ($pid) doesn't stop"
    echo "$name: stopped $(basename "$1" .pid) ($pid)"
  elif [[ -f "$1" && "$(wc -l <"$1")" -lt 2 && "$(command_of "$(cat "$1")")" == target/debug/yapp-* ]]; then
    # Before the second line there was only the number.
    fail "process $(cat "$1") is still there from an older version of this script. Stop it with kill, then try again."
  fi
  rm -f "$1"
}

# Run program $2 of this folder with the rest beside this script, as $1: its pid in
# $dir/$1.pid, what it prints in $dir/$1.log.
start() {
  local as="$1" program="$here/$2"
  shift 2
  nohup "$program" "$@" >"$dir/$as.log" 2>&1 &
  printf '%s\n' "$!" "$program $*" >"$dir/$as.pid"
}

# ---- whose it is ------------------------------------------------------------------------

# Another folder with this repository has the same names for the database, the port and the
# containers. Before anything is started, stopped or deleted, stop here if they're its.
only_ours() {
  local whose
  if curl -s -o /dev/null --max-time 2 "$server/healthz" &&
    ! running_pid "$dir/server.pid" >/dev/null; then
    fail "port $port is taken by a server this folder doesn't know. Stop it where it was started, or take another port and database. lsof -nP -iTCP:$port -sTCP:LISTEN says which one it is."
  fi
  whose="$(sql_of_all "SELECT shobj_description(oid, 'pg_database') FROM pg_database WHERE datname = '$db'" 2>/dev/null)" ||
    return 0 # no Postgres, so no database either
  if [[ -n "$whose" && -d "$whose" && ! "$whose" -ef "$here" ]]; then
    fail "database $db belongs to $whose. Reset it there, or take another port and database."
  fi
}

# One at a time: one that fills the database and one that deletes it don't go together.
# Until this script ends.
one_at_a_time() {
  local lock="$dir.lock" pid
  # The link names the process that made it, and there's no such file.
  if ! ln -s "$$" "$lock" 2>/dev/null; then
    pid="$(readlink "$lock")"
    [[ "$(command_of "$pid")" != *"$(basename "$0")"* ]] ||
      fail "it's being started or deleted already (process $pid)"
    # Left by one that was killed.
    rm -f "$lock"
    ln -s "$$" "$lock"
  fi
  trap 'rm -f "$dir.lock"' EXIT
}

# Build these programs, each the only one of the package it's named after.
build() {
  local program packages=() missing=0
  for program in "$@"; do
    packages+=(-p "$program")
    [[ -x "target/debug/$program" ]] || missing=1
  done
  [[ -z "${YAPP_BUILT:-}" || "$missing" == 1 ]] || return 0
  doing "building $*, which takes a few minutes the first time"
  cargo build -q "${packages[@]}"
}

# Run Postgres' own program $1 with the rest, as yapp.
postgres() {
  local program="$1"
  shift
  if [[ -n "${YAPP_PG_BIN:-}" ]]; then
    PGPASSWORD=yapp-dev-only "$YAPP_PG_BIN/$program" -h 127.0.0.1 -p "${YAPP_PG_PORT:-55532}" \
      -U yapp "$@"
  else
    docker exec --env PGOPTIONS "$pg" "$program" -U yapp "$@"
  fi
}

# After a restart of the computer the dev database is there, but stopped.
start_postgres() {
  if [[ -n "${YAPP_PG_BIN:-}" ]]; then
    postgres pg_isready -q || fail "no Postgres answers on port ${YAPP_PG_PORT:-55532}"
    return
  fi
  local why
  why="$(docker info 2>&1 >/dev/null)" || case "$why" in
    *"permission denied"*) fail "Docker doesn't let you in: see Linux in docs/development.md." ;;
    *) fail "Docker isn't running. Start it, wait until it says it runs, and try again." ;;
  esac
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

sql_of_all() { postgres psql -d postgres -tAc "$1"; }

has_database() { sql_of_all "SELECT 1 FROM pg_database WHERE datname = '$db'" | grep -q 1; }

make_database() {
  start_postgres
  only_ours
  has_database || postgres createdb "$db"
  # Whose it is, for [only_ours].
  sql_of_all "COMMENT ON DATABASE $db IS '$(sed "s/'/''/g" <<<"$here")'" >/dev/null
}

drop_database() {
  start_postgres
  only_ours
  PGOPTIONS=--client-min-messages=warning postgres dropdb --if-exists --force "$db"
}

# Start the server, with "$@" beside what every throwaway has, and wait until it answers.
start_server() {
  stop "$dir/server.pid"
  ! curl -s -o /dev/null "$server/healthz" || fail "something else answers on port $port"
  local klipy=()
  [[ -f "$HOME/.config/yapp/klipy.key" ]] && klipy=(--klipy-key-file "$HOME/.config/yapp/klipy.key")
  # Docs are off unless a server is told; one from before them takes no notice.
  YAPP_DOCS=1 start server target/debug/yapp-server serve --migrate --bind "127.0.0.1:$port" \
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
  stop "$dir/app-$user.pid"
  YAPP_TOKEN_STORE=file YAPP_DATA_DIR="$dir/$user" YAPP_SERVER="$server" RUST_LOG=yapp_gpui=info \
    start "app-$user" "$(app_binary)"
  for _ in $(seq 40); do
    grep -q "YAPP_MARK interactive" "$dir/app-$user.log" && break
    sleep 0.5
  done
  local pid
  pid="$(running_pid "$dir/app-$user.pid")" ||
    fail "the app didn't stay open (log $dir/app-$user.log)"
  echo "$name: app open as $user (pid $pid, log $dir/app-$user.log)"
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
    if [[ -f "$f" ]]; then stop "$f"; fi
  done
}

# The comment at the top of script $1, as its help.
usage() { sed -n '2,/^[^#]/p' "$1" | sed -n 's/^# \{0,1\}//p'; }
