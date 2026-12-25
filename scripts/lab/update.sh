#!/usr/bin/env bash
# Practise a server update while people are in a call, before a release does it for real: the
# server that's live now, with the app that's out and the one we're building in a call on it,
# is backed up, stopped and replaced by this checkout's. Then once more with the new server on
# both sides, as the update after this one will be. In the end it goes back.
#
# It says who lost the server, the call or somebody's voice, and for how long, and fails if a
# release would break what we promise: from one new server to the next, nobody on this
# checkout's app loses the call. Everyone in it is made up and says a tone: no microphone, no
# speakers. Listens on this machine only.
#
# Usage: scripts/lab/update.sh [server tag] [app tag]
#        (default: the newest server-v* and desktop-v* tags)
#
# The first run builds both older releases, which takes a while; they stay in
# target/yapp_update/old. Needs docker, python3 and the dev database (docs/development.md).
#
# Settings (environment):
#   YAPP_UPDATE_PORT      the server's port (default 7325); calls use the three after it
#   YAPP_UPDATE_MESSAGES  how many messages the database has (default 200000)
#   YAPP_BUILT=1          use the programs that are built
#   YAPP_PG_CONTAINER, YAPP_PG_PORT  another Postgres than the dev one
set -euo pipefail
cd "$(dirname "$0")/../.."

usage_wanted="${1:-}"
name=update
port="${YAPP_UPDATE_PORT:-7325}"
db=yapp_update
dir="target/$db"
media="yapp-update-media-$port"
media_port=$((port + 1))
# shellcheck source=scripts/lib/throwaway.sh
source scripts/lib/throwaway.sh
# shellcheck source=scripts/lib/media.sh
source scripts/lib/media.sh
case "$usage_wanted" in -*) usage "$0"; exit 1 ;; esac

newest() { git tag --list "$1" --sort=-version:refname | head -n 1; }
server_tag="${1:-$(newest 'server-v*')}"
app_tag="${2:-$(newest 'desktop-v*')}"
old="$dir/old"
messages="${YAPP_UPDATE_MESSAGES:-200000}"
callers="$dir/callers"

# ---- the programs -----------------------------------------------------------------------

# The files of release $1, beside the others.
tree() {
  [[ ! -d "$old/$1" ]] || return 0
  mkdir -p "$old/$1.new"
  git archive "$1" | tar -xf - -C "$old/$1.new"
  mv "$old/$1.new" "$old/$1"
}

build_old() {
  mkdir -p "$old"
  if [[ -z "${YAPP_BUILT:-}" || ! -x "$old/bin/yapp-server" || ! -x "$old/bin/in_call" ]]; then
    doing "building $server_tag's server and $app_tag's app"
    tree "$server_tag"
    tree "$app_tag"
    # The same made-up people, on that release's app.
    mkdir -p "$old/$app_tag/crates/media-livekit/examples" "$old/bin"
    cp crates/media-livekit/examples/in_call.rs "$old/$app_tag/crates/media-livekit/examples/"
    # Ours, or 260 MB come down once more. Another version is only downloaded if it needs one.
    [[ -e "$old/$app_tag/.libwebrtc" ]] || ln -s "$here/.libwebrtc" "$old/$app_tag/.libwebrtc"
    (cd "$old/$app_tag" && scripts/libwebrtc.sh >/dev/null)
    (cd "$old/$server_tag" && CARGO_TARGET_DIR="$here/$old/target" cargo build -q -p yapp-server)
    (cd "$old/$app_tag" && CARGO_TARGET_DIR="$here/$old/target" \
      cargo build -q -p yapp-media-livekit --example in_call)
    cp "$old/target/debug/yapp-server" "$old/target/debug/examples/in_call" "$old/bin/"
  fi
}

build_new() {
  [[ -z "${YAPP_BUILT:-}" ]] || return 0
  doing "building this checkout's"
  cargo build -q -p yapp-server -p yapp-lab
  cargo build -q -p yapp-media-livekit --example in_call
}

# ---- the clock --------------------------------------------------------------------------

now() { python3 -c 'import time; print(int(time.time() * 1000))'; }
mark() { echo "$(now) $1" >>"$dir/marks"; }

# ---- the server -------------------------------------------------------------------------

sql() { docker exec -i "$pg" psql -q -U yapp -d "${2:-$db}" -v ON_ERROR_STOP=1 -tA -c "$1"; }

# Start server program $1 as systemd does, on database $2 and data folder $3.
serve() {
  DATABASE_URL="${DATABASE_URL%/*}/$2" with_media start server "$1" serve --migrate \
    --bind "127.0.0.1:$port" --data-dir "$3"
  # Or bash tells of each one that it stopped.
  disown -a
}

# Wait until it answers; false if it ended.
answers() {
  until curl -fs --max-time 1 "$server/healthz" >/dev/null 2>&1; do
    [[ -n "$(running_pid "$dir/server.pid")" ]] || return 1
    sleep 0.02
  done
}

# As systemd and Docker stop it: ask, and wait until it's done.
stop_server() {
  local pid
  pid="$(running_pid "$dir/server.pid")" || return 0
  kill -TERM "$pid"
  while running_pid "$dir/server.pid" >/dev/null; do sleep 0.02; done
  rm -f "$dir/server.pid"
}

# Stop it and start this checkout's, as round $1.
update() {
  mark "stop$1"
  stop_server
  mark "stopped$1"
  serve target/debug/yapp-server "$db" "$dir/data"
  answers || fail "the new server didn't start (log $dir/server.log)"
  mark "up$1"
}

# ---- what's in the database -------------------------------------------------------------

# Far more than a server of friends has, copied from what the lab's people said.
fill() {
  doing "writing $messages messages"
  sql "
    INSERT INTO users (id, username, display_name, password_hash)
      SELECT gen_random_uuid(), 'filler' || n, 'Filler ' || n, '-' FROM generate_series(1, 2000) n;
    INSERT INTO messages (id, channel_id, author_id, client_message_id, seq, body, created_at)
      SELECT gen_random_uuid(), c.id, u.id, gen_random_uuid(), c.last_seq + n,
             'Message number ' || n || ' says nothing much, at some length.',
             now() - interval '300 days' + n * interval '1 minute'
      FROM generate_series(1, $messages) n,
           (SELECT id, last_seq FROM channels WHERE name = 'kitchen') c,
           (SELECT id FROM users WHERE username = 'kofi') u;
    UPDATE channels SET last_seq = last_seq + $messages WHERE name = 'kitchen';
    INSERT INTO audit_log (workspace_id, actor_id, action, target_user_id, created_at)
      SELECT w.id, u.id, 'role_changed', u.id, now()
      FROM generate_series(1, $messages / 4) n, (SELECT id FROM workspaces LIMIT 1) w,
           (SELECT id FROM users WHERE username = 'mira') u;
    ANALYZE;"
}

# ---- the people -------------------------------------------------------------------------

# $1 is the program, $2 what its log is called, then the people.
call() {
  local program="$1" as="$2"
  shift 2
  start "$as" "$program" "$server" "$callers" campfire "$@"
}

everyone_is_in() {
  for _ in $(seq 400); do
    if (($(cat "$dir"/app-*.log | grep -c "call Connected") >= $1)); then return 0; fi
    sleep 0.1
  done
  tail -n 5 "$dir"/app-*.log >&2
  fail "not everyone came into the call"
}

# As a moderator would: nobody hears $1 until they're let speak again.
mute_for_everyone() {
  local token
  token="$(curl -fs "$server/v1/sessions" --json '{"username":"mira","password":"password-mira-dev"}' |
    sed -n 's/.*"token":"\([^"]*\)".*/\1/p')"
  curl -fs -X PUT "$server/v1/workspaces/$(sql "SELECT id FROM workspaces LIMIT 1")/voice-mutes/$(
    sql "SELECT id FROM users WHERE username = '$1'")" \
    -H @<(echo "Authorization: Bearer $token") -H 'yapp-features: voice.host.v1' --json '{"minutes":60}' -o /dev/null
}

# ---- all of it --------------------------------------------------------------------------

end() {
  mkdir -p "$callers"
  touch "$callers/end"
  sleep 1
  stop "$dir/app-old.pid" >/dev/null
  stop "$dir/app-new.pid" >/dev/null
  stop_server
  stop_media >/dev/null
  drop_database
  docker exec "$pg" dropdb -U yapp --if-exists --force "${db}_back"
}

one_at_a_time
start_postgres
only_ours
trap 'end; rm -f "$dir.lock"' EXIT
drop_database
find "$dir" -mindepth 1 -maxdepth 1 ! -name old -exec rm -rf {} +
mkdir -p "$callers"
build_old
build_new
make_database
docker exec "$pg" createdb -U yapp "${db}_back"

doing "starting $server_tag"
start_media
serve "$old/bin/yapp-server" "$db" "$dir/data"
answers || fail "the old server didn't start (log $dir/server.log)"
"$old/bin/yapp-server" admin create-user --admin --username mira \
  <<<"password-mira-dev" >/dev/null
target/debug/yapp-lab --server "$server" seed
fill
before="$(sql 'SELECT max(version) FROM _sqlx_migrations')"

doing "seven people in Campfire, and two with only the app open"
call "$old/bin/in_call" app-old kofi:500 rosa:800 pavel:1100:muted silas:1400:out
call target/debug/examples/in_call app-new tamsin:1700 ines:2000 bram:2300 wren:2600:muted lumi:2900:out
everyone_is_in 7
mute_for_everyone bram
sleep 5

doing "backing up, as deploy.sh does before it stops anything"
mark backup
YAPP_PG_CONTAINER="$pg" DATABASE_URL="postgres://yapp:yapp-dev-only@127.0.0.1:5432/$db" \
  YAPP_DATA_DIR="$dir/data" scripts/backup.sh "$dir/backup" >/dev/null
mark backed-up

doing "round 1: $server_tag stops, this checkout's starts"
update 1
sleep 40
mark again1
touch "$callers/again"
sleep 8
rm "$callers/again"

doing "round 2: the same with the new server on both sides"
update 2
sleep 40
mark again2
touch "$callers/again"
sleep 8
rm "$callers/again"

doing "going back: $server_tag on the database as it is now"
mark stop3
stop_server
mark stopped3
cp "$dir/server.log" "$dir/new-server.log"
serve "$old/bin/yapp-server" "$db" "$dir/data"
if answers; then
  echo "Without the backup $server_tag starts on the new database: look what it does to it." >>"$dir/facts"
else
  echo "Without the backup $server_tag doesn't start: $(tail -n 1 "$dir/server.log")" >>"$dir/facts"
fi
stop_server

doing "going back: the backup from before"
YAPP_PG_CONTAINER="$pg" DATABASE_URL="postgres://yapp:yapp-dev-only@127.0.0.1:5432/${db}_back" \
  YAPP_DATA_DIR="$dir/data-back" scripts/restore.sh "$dir/backup" >/dev/null
serve "$old/bin/yapp-server" "${db}_back" "$dir/data-back"
answers || fail "the old server didn't start on the backup (log $dir/server.log)"
mark up3
sleep 25
mark again3
touch "$callers/again"
sleep 8
{
  echo "The database: $(sql "SELECT pg_size_pretty(pg_database_size('$db'))"), $(sql 'SELECT count(*) FROM users') accounts, $(sql 'SELECT count(*) FROM audit_log') lines in the audit log"
  echo "Messages after going back: $(sql 'SELECT count(*) FROM messages' "${db}_back") of $(sql 'SELECT count(*) FROM messages')"
  echo "Migrations: $(sql "SELECT string_agg(version || ' in ' || round(execution_time / 1e6, 1) || ' ms',
    ', ' ORDER BY version) FROM _sqlx_migrations WHERE version > $before")"
} >>"$dir/facts"

python3 scripts/lab/update-report.py "$dir" "$server_tag" "$app_tag"
