#!/usr/bin/env bash
# Back up a YAPP server: its Postgres database and its data directory (uploaded files
# and pictures). Consistent enough to restore while the server runs: the database dump is
# one snapshot, and files are only ever added before the row that names them commits, so
# at worst the backup holds a few files no row names yet (swept after a day).
#
#   DATABASE_URL=postgres://... YAPP_DATA_DIR=/var/lib/yapp scripts/backup.sh /backups/2026-12-14
#
# Writes db.dump (pg_dump custom format), files.tar.gz and SHA256SUMS into the directory,
# which must not exist yet. Needs pg_dump of the server's major version or newer; set
# YAPP_PG_CONTAINER to run it in that Docker container instead (DATABASE_URL then as the
# container sees it).
set -euo pipefail

out=${1:?usage: scripts/backup.sh OUT_DIR}
: "${DATABASE_URL:?set DATABASE_URL}"
: "${YAPP_DATA_DIR:?set YAPP_DATA_DIR}"
[ -d "$YAPP_DATA_DIR" ] || { echo "no data directory at $YAPP_DATA_DIR" >&2; exit 1; }
[ ! -e "$out" ] || { echo "$out already exists" >&2; exit 1; }

pg() {
    if [ -n "${YAPP_PG_CONTAINER:-}" ]; then docker exec -i "$YAPP_PG_CONTAINER" "$@"; else "$@"; fi
}

mkdir -p "$out"
umask 077
pg pg_dump --format=custom --no-owner --no-privileges --dbname="$DATABASE_URL" > "$out/db.dump"
tar -C "$YAPP_DATA_DIR" -czf "$out/files.tar.gz" .
(cd "$out" && shasum -a 256 db.dump files.tar.gz > SHA256SUMS)
echo "backed up to $out ($(du -sh "$out" | cut -f1))"
