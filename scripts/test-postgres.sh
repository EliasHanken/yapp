#!/usr/bin/env bash
# Runs a command with a Postgres for this folder's tests alone, as CI has one for each job.
#
#   scripts/test-postgres.sh cargo test -p yapp-server     # the command gets its DATABASE_URL
#   scripts/test-postgres.sh --stop                        # ends this folder's now
#
# sqlx calls a test's database after the test alone, so the same test run from two folders on
# one Postgres takes the other one's away. And a database is only deleted once everything
# that was written is on the disk, which makes everybody wait when several runs share one.
# Here the files are in memory, and new databases start out with this folder's migrations
# (apps/server/tests/new_databases.rs). It stays as long as the command runs, and is gone by
# itself 15 minutes after the last one.
set -euo pipefail
cd "$(dirname "$0")/.."
# Git Bash would take /var/lib/postgresql for a folder of Git's.
export MSYS_NO_PATHCONV=1

[ $# -gt 0 ] || { sed -n '4,5s/^# *//p' "$0" >&2; exit 2; }
here=$(pwd -P)
# Ends what this script made for this folder, of that name or any: nothing without its label.
end() {
    docker ps -aq --filter "label=yapp-test-postgres=$here" ${1:+--filter "name=^$1\$"} |
        while read -r id; do docker rm -fv "$id" >/dev/null 2>&1 || true; done
}
if [ "$1" = --stop ]; then end; exit; fi
# Other migrations, another Postgres: one that has a migration this folder lacks fails every
# test. The one before is gone when nothing uses it any more.
name=yapp-test-pg-$(printf '%s' "$here" | cksum | cut -d' ' -f1)-$(cat apps/server/migrations/*.sql | cksum | cut -d' ' -f1)

# One at a time makes it. Whoever held this and is gone doesn't count.
mkdir -p target
lock=target/test-postgres.lock nameless=0
until mkdir "$lock" 2>/dev/null; do
    if holder=$(cat "$lock/pid" 2>/dev/null) && [ -n "$holder" ]; then
        kill -0 "$holder" 2>/dev/null || rm -rf "$lock"
    elif [ $((nameless += 1)) -gt 120 ]; then
        echo "test-postgres.sh: somebody was stopped while they held $here/$lock: remove that folder" >&2
        exit 1
    fi
    sleep 1
done
echo $$ >"$lock/pid"
trap 'rm -rf "$lock"' EXIT

if ! docker exec "$name" test -e /ready 2>/dev/null; then
    end "$name"
    image=$(sed -n 's/^ *image: \(postgres:[^ ]*\).*/\1/p' deployment/compose.dev.yaml | tr -d '\r')
    # Sessions are counted, so that a test shorter than a minute counts too.
    # shellcheck disable=SC2016 # for the shell in there
    docker run -d --rm --init --name "$name" --label "yapp-test-postgres=$here" --tmpfs /var/lib/postgresql -p 127.0.0.1::5432 \
        -e POSTGRES_USER=yapp -e POSTGRES_PASSWORD=yapp-dev-only -e POSTGRES_DB=yapp \
        --entrypoint bash "$image" -c '
            docker-entrypoint.sh postgres "$@" &
            quiet=0 before=
            while [ $quiet -lt 15 ]; do
                sleep 60
                now=$(psql -U yapp -d postgres -Atc "select (select sum(sessions) from pg_stat_database
                    where datname <> '\''postgres'\''), (select count(*) from pg_stat_activity
                    where datname <> '\''postgres'\'')") || exit 1
                if [ "$now" = "$before" ] && [ "${now#*|}" = 0 ]; then quiet=$((quiet + 1)); else quiet=0; fi
                before=$now
            done' test-postgres -c max_connections=400 -c fsync=off -c synchronous_commit=off \
        -c full_page_writes=off -c wal_level=minimal -c max_wal_senders=0 -c max_wal_size=256MB >/dev/null
    for _ in $(seq 120); do
        ! docker exec "$name" pg_isready -q -h 127.0.0.1 -U yapp -d yapp 2>/dev/null || break
        sleep 0.25
    done
    made=1
fi
# A connection for as long as the command lives: it has the other end of this pipe, as has
# all it starts, and when the last of them is gone, however it ended, so is the connection.
# Else a long build would be 15 minutes without a test, and then there'd be no server.
exec 3> >(exec docker exec -i "$name" psql -q -U yapp -d yapp >/dev/null 2>&1)
port=$(docker port "$name" 5432/tcp | head -1 | sed 's/.*://' | tr -d '\r')
export DATABASE_URL="postgres://yapp:yapp-dev-only@127.0.0.1:$port/yapp"
if [ -n "${made:-}" ]; then
    cargo test -q -p yapp-server --test new_databases -- --ignored >&2
    docker exec "$name" touch /ready
fi
rm -rf "$lock"
trap - EXIT
unset MSYS_NO_PATHCONV
exec "$@"
