#!/usr/bin/env bash
# A throwaway YAPP for testing by hand (or by Claude, see docs/testing-on-screen.md):
# its own database, its own server on its own port, demo accounts, and a desktop app
# already signed in. Nothing touches your everyday server, data or keychain.
#
# Usage:
#   scripts/sandbox.sh up [user]     build, start the server, seed, open the app as
#                                    user (alice, bob or carol; default alice)
#   scripts/sandbox.sh app [user]    rebuild the app and (re)open it as user
#   scripts/sandbox.sh down          stop the sandbox's app(s) and server
#   scripts/sandbox.sh reset         down, then delete its database and data
#
# Settings (environment):
#   YAPP_SANDBOX_PORT     server port (default 7292; 7171 is the everyday server's)
#   YAPP_SANDBOX_DB       database name (default yapp_sandbox)
#   YAPP_DISPLAY          which display the app opens on, counting from 1
#   YAPP_PG_CONTAINER     the dev Postgres container (default yapp-dev-postgres-1)
#   YAPP_SANDBOX_BIN      a folder with yapp-gpui, yapp-server and yapp-cli to run as they
#                         are, instead of building (docs/testing-on-screen.md)
# GIF search works when ~/.config/yapp/klipy.key exists (never commit a key).
set -euo pipefail
cd "$(dirname "$0")/.."

port="${YAPP_SANDBOX_PORT:-7292}"
db="${YAPP_SANDBOX_DB:-yapp_sandbox}"
pg="${YAPP_PG_CONTAINER:-yapp-dev-postgres-1}"
dir="target/sandbox"
bin="${YAPP_SANDBOX_BIN:-target/debug}"
server="http://127.0.0.1:$port"
export DATABASE_URL="postgres://yapp:yapp-dev-only@127.0.0.1:55532/$db"

[[ "$port" != 7171 ]] || { echo "sandbox: 7171 is the everyday server's port" >&2; exit 1; }
mkdir -p "$dir"

# Build the named programs, or check that the given folder has them.
programs() {
  local name args=()
  for name in "$@"; do
    if [[ -z "${YAPP_SANDBOX_BIN:-}" ]]; then
      args+=(-p "$name")
    elif [[ ! -f "$bin/$name" && ! -f "$bin/$name.exe" ]]; then
      echo "sandbox: there's no $name in YAPP_SANDBOX_BIN ($bin)" >&2
      exit 1
    fi
  done
  [[ -n "${YAPP_SANDBOX_BIN:-}" ]] || cargo build -q "${args[@]}"
}

# Stop what a pid file names, if it's still running.
stop() {
  local f="$1"
  [[ -f "$f" ]] || return 0
  local pid
  pid="$(cat "$f")"
  kill "$pid" 2>/dev/null && echo "sandbox: stopped $(basename "$f" .pid) ($pid)"
  rm -f "$f"
}

app_binary() {
  if [[ "$(uname)" == Darwin && -z "${YAPP_SANDBOX_BIN:-}" ]]; then
    # A bundle, so macOS (and accessibility and screen-capture tools) see an app.
    scripts/dev-app.sh --no-build >/dev/null
    echo "target/debug/YAPP Dev.app/Contents/MacOS/yapp-gpui"
  else
    echo "$bin/yapp-gpui"
  fi
}

open_app() {
  local user="$1"
  case "$user" in alice | bob | carol) ;; *) echo "sandbox: user is alice, bob or carol" >&2; exit 1 ;; esac
  local data="$dir/$user"
  if [[ ! -d "$data" ]]; then
    # Sign in once with the CLI; the app reads the same session file.
    YAPP_PASSWORD="password-$user-dev" "$bin/yapp-cli" --server "$server" \
      --data-dir "$data" login "$user" >/dev/null
  fi
  stop "$dir/app-$user.pid"
  YAPP_TOKEN_STORE=file YAPP_DATA_DIR="$data" YAPP_SERVER="$server" RUST_LOG=yapp_gpui=info \
    nohup "$(app_binary)" >"$dir/app-$user.log" 2>&1 &
  echo $! >"$dir/app-$user.pid"
  for _ in $(seq 40); do
    grep -q "YAPP_MARK interactive" "$dir/app-$user.log" && break
    sleep 0.5
  done
  echo "sandbox: app open as $user (pid $(cat "$dir/app-$user.pid"), log $dir/app-$user.log)"
}

case "${1:-}" in
  up)
    programs yapp-server yapp-cli yapp-gpui
    docker exec "$pg" psql -U yapp -d postgres -tc "SELECT 1 FROM pg_database WHERE datname = '$db'" |
      grep -q 1 || docker exec "$pg" createdb -U yapp "$db"
    stop "$dir/server.pid"
    klipy=()
    [[ -f "$HOME/.config/yapp/klipy.key" ]] && klipy=(--klipy-key-file "$HOME/.config/yapp/klipy.key")
    nohup "$bin/yapp-server" serve --migrate --bind "127.0.0.1:$port" ${klipy[@]+"${klipy[@]}"} \
      >"$dir/server.log" 2>&1 &
    echo $! >"$dir/server.pid"
    for _ in $(seq 40); do
      curl -fs "$server/healthz" >/dev/null 2>&1 && break
      sleep 0.25
    done
    "$bin/yapp-server" seed --profile demo >/dev/null
    echo "sandbox: server on $server, database $db (log $dir/server.log)"
    open_app "${2:-alice}"
    ;;
  app)
    programs yapp-gpui
    open_app "${2:-alice}"
    ;;
  down)
    for f in "$dir"/app-*.pid "$dir/server.pid"; do stop "$f"; done
    ;;
  reset)
    for f in "$dir"/app-*.pid "$dir/server.pid"; do stop "$f"; done
    docker exec "$pg" dropdb -U yapp --if-exists "$db"
    rm -rf "$dir"
    echo "sandbox: database $db and $dir deleted"
    ;;
  *)
    sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'
    exit 1
    ;;
esac
