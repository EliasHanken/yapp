#!/usr/bin/env bash
# Prove a backup restores (M1 slice 10): seed a server, back it up, restore it into a new
# database and data directory, check every table and file came back, then start a server
# on the copy and sign in.
#
#   DATABASE_URL=postgres://yapp:yapp-dev-only@127.0.0.1:55532/yapp \
#   YAPP_PG_CONTAINER=yapp-dev-postgres-1 scripts/restore-test.sh
#
# DATABASE_URL names any database on a Postgres where its user may create databases; two
# scratch databases are made and dropped. With YAPP_PG_CONTAINER, the Postgres tools run
# in that container and reach the server on its port 5432.
set -euo pipefail
cd "$(dirname "$0")/.."

: "${DATABASE_URL:?set DATABASE_URL}"
host_base=${DATABASE_URL%/*}
if [ -n "${YAPP_PG_CONTAINER:-}" ]; then
    creds=${host_base#postgres://}; creds=${creds%@*}
    tool_base="postgres://$creds@127.0.0.1:5432"
else
    tool_base=$host_base
fi
# shellcheck source=lib/pg.sh
. scripts/lib/pg.sh
pg_use_url "$tool_base/postgres"
tool_base_nopw=${PG_URL%/*}
sql() { pg psql --dbname="$tool_base_nopw/$1" --tuples-only --no-align -v ON_ERROR_STOP=1 -c "$2"; }

src="yapp_restore_src_$$"
dst="yapp_restore_dst_$$"
work=$(mktemp -d)
server_pid=""
cleanup() {
    [ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null && wait "$server_pid" 2>/dev/null
    sql postgres "DROP DATABASE IF EXISTS $src" >/dev/null || true
    sql postgres "DROP DATABASE IF EXISTS $dst" >/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT

echo "== building the server"
cargo build -q -p yapp-server
server=target/debug/yapp-server

echo "== seeding a server to back up"
sql postgres "CREATE DATABASE $src" >/dev/null
sql postgres "CREATE DATABASE $dst" >/dev/null
DATABASE_URL="$host_base/$src" "$server" seed --profile demo >/dev/null
# A bot's ask that is open, and one with a yes that the bot didn't fetch.
sql "$src" "WITH said AS (INSERT INTO messages (id, channel_id, seq, author_id, client_message_id, body)
    SELECT gen_random_uuid(), p.channel, n, p.author, gen_random_uuid(), 'Asks for a yes'
    FROM (SELECT c.id AS channel, r.user_id AS author FROM channels c
      JOIN memberships r ON r.workspace_id = c.workspace_id LIMIT 1) p, generate_series(1, 2) n
    RETURNING id, channel_id, seq, author_id)
  INSERT INTO app_asks (id, message_id, channel_id, workspace_id, app_id, installation_id, client_ask_id,
    action, action_title, card, fingerprint, until, state, answer, answered_by, answered_at)
  SELECT m.id, m.id, m.channel_id, c.workspace_id, m.id, m.id, m.id,
    'a', 'A', '{}', '', now() + interval '1 day',
    CASE WHEN m.seq = 1 THEN 'open' ELSE 'yes' END, CASE WHEN m.seq = 2 THEN 'yes' END,
    CASE WHEN m.seq = 2 THEN m.author_id END, CASE WHEN m.seq = 2 THEN now() END
  FROM said m JOIN channels c ON c.id = m.channel_id" >/dev/null
[ "$(sql "$src" "SELECT count(*) FROM app_asks")" = 2 ] || { echo "no asks to back up" >&2; exit 1; }
mkdir -p "$work/src-data"
head -c 200000 /dev/urandom > "$work/src-data/0193f0aa-upload"
printf 'a picture' > "$work/src-data/0193f0ab-avatar"

echo "== backing up"
DATABASE_URL="$tool_base/$src" YAPP_DATA_DIR="$work/src-data" scripts/backup.sh "$work/backup"

echo "== restoring into a new database and directory"
DATABASE_URL="$tool_base/$dst" YAPP_DATA_DIR="$work/dst-data" scripts/restore.sh "$work/backup"

echo "== comparing"
counts() {
    local db=$1 t out=""
    for t in $(sql "$db" "SELECT tablename FROM pg_tables WHERE schemaname = 'public' ORDER BY 1"); do
        out+="$t $(sql "$db" "SELECT count(*) FROM \"$t\"")"$'\n'
    done
    printf '%s' "$out"
}
counts "$src" > "$work/src.counts"
counts "$dst" > "$work/dst.counts"
diff "$work/src.counts" "$work/dst.counts"
[ "$(wc -l < "$work/src.counts")" -gt 10 ] || { echo "suspiciously few tables" >&2; exit 1; }
diff -r "$work/src-data" "$work/dst-data"

echo "== no ask outlived it, and only the owners may answer one today"
over=$(sql "$dst" "SELECT string_agg(state, ' ' ORDER BY state) FROM app_asks")
[ "$over" = "stopped void" ] || { echo "asks after the restore: $over" >&2; exit 1; }
early=$(sql "$dst" "SELECT count(*) FROM memberships WHERE role <> 'owner' AND role_since < now() - interval '1 hour'")
[ "$early" = 0 ] || { echo "$early people kept their role's age" >&2; exit 1; }

echo "== starting a server on the copy and signing in"
port=$((20000 + $$ % 20000))
DATABASE_URL="$host_base/$dst" YAPP_DATA_DIR="$work/dst-data" \
    "$server" serve --bind "127.0.0.1:$port" > "$work/server.log" 2>&1 &
server_pid=$!
for _ in $(seq 1 50); do
    curl -fsS "http://127.0.0.1:$port/healthz" >/dev/null 2>&1 && break
    sleep 0.2
done
token=$(curl -fsS "http://127.0.0.1:$port/v1/sessions" -H 'content-type: application/json' \
    -d '{"username":"alice","password":"password-alice-dev"}' | sed -n 's/.*"token":"\([^"]*\)".*/\1/p')
[ -n "$token" ] || { echo "couldn't sign in on the restored server" >&2; cat "$work/server.log" >&2; exit 1; }
curl -fsS "http://127.0.0.1:$port/v1/workspaces" -H "authorization: Bearer $token" | grep -q '"name"' || {
    echo "the restored server lists no workspaces" >&2
    exit 1
}
echo "restore test passed: $(wc -l < "$work/src.counts" | tr -d ' ') tables and every file came back; the copy serves"
