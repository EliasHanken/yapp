#!/usr/bin/env bash
# Restore a backup made by scripts/backup.sh into an empty database and an empty (or
# missing) data directory. Stop the server first; start it afterwards as usual (it
# refuses to start if the backup is from an older version until you pass --migrate).
#
#   DATABASE_URL=postgres://.../yapp YAPP_DATA_DIR=/var/lib/yapp scripts/restore.sh /backups/2026-12-14
#
# Needs pg_restore (or YAPP_PG_CONTAINER, as for backup.sh).
set -euo pipefail

from=${1:?usage: scripts/restore.sh BACKUP_DIR}
: "${DATABASE_URL:?set DATABASE_URL}"
: "${YAPP_DATA_DIR:?set YAPP_DATA_DIR}"

# shellcheck source=lib/pg.sh
. "$(dirname "$0")/lib/pg.sh"
pg_use_url "$DATABASE_URL"

(cd "$from" && shasum -a 256 -c SHA256SUMS >/dev/null) || {
    echo "the backup in $from is damaged (checksums don't match)" >&2
    exit 1
}
if [ -d "$YAPP_DATA_DIR" ] && [ -n "$(ls -A "$YAPP_DATA_DIR")" ]; then
    echo "$YAPP_DATA_DIR isn't empty; restore into an empty directory" >&2
    exit 1
fi
tables=$(pg psql --dbname="$PG_URL" --tuples-only --no-align \
    -c "SELECT count(*) FROM pg_tables WHERE schemaname = 'public'")
[ "$tables" = "0" ] || {
    echo "the database already has tables; restore into an empty one" >&2
    exit 1
}

pg pg_restore --no-owner --no-privileges --exit-on-error --dbname="$PG_URL" < "$from/db.dump"
# What a bot asked before the backup, and a yes it didn't fetch, may have been answered or used since
# (ADR-0016, "What ends an ask"). A role that was taken away since is back: whoever isn't the owner
# waits a day before they can say yes to a bot. A backup from before asks has none of this.
pg psql --dbname="$PG_URL" --quiet -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
DO $$ BEGIN
    IF to_regclass('public.app_asks') IS NOT NULL THEN
        UPDATE app_asks SET state = CASE state WHEN 'open' THEN 'stopped' ELSE 'void' END,
            over_at = clock_timestamp(), untold = true WHERE state IN ('open', 'yes');
        UPDATE memberships SET role_since = clock_timestamp() WHERE role <> 'owner';
    END IF;
END $$;
SQL
mkdir -p "$YAPP_DATA_DIR"
tar -C "$YAPP_DATA_DIR" -xzf "$from/files.tar.gz"
echo "restored $from"
