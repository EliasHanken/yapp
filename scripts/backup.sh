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

# shellcheck source=lib/pg.sh
. "$(dirname "$0")/lib/pg.sh"
pg_use_url "$DATABASE_URL"

mkdir -p "$out"
umask 077
pg pg_dump --format=custom --no-owner --no-privileges --dbname="$PG_URL" > "$out/db.dump"
# objects/incoming holds uploads still arriving (storage.rs stages them there and
# renames them into place when done), so it's left out: nothing there is a file yet.
# two-factor.key (two_factor/sealed.rs) is left out on purpose: it opens the two-step
# secrets in the dump, so it's backed up once, somewhere else (docs/self-hosting.md).
# Files still change while the server runs; GNU tar says so with exit 1 and still
# writes a usable archive, so that is a warning. Anything else is an error.
tar_rc=0
tar -C "$YAPP_DATA_DIR" --exclude=./objects/incoming --exclude=./two-factor.key \
    -czf "$out/files.tar.gz" . || tar_rc=$?
if [ "$tar_rc" = 1 ] && grep -q 'GNU tar' <<<"$(tar --version 2>/dev/null)"; then
    echo "warning: a file changed while it was read (tar exit 1); the backup is kept" >&2
elif [ "$tar_rc" != 0 ]; then
    echo "tar failed (exit $tar_rc): no backup" >&2
    exit "$tar_rc"
fi
(cd "$out" && shasum -a 256 db.dump files.tar.gz > SHA256SUMS)
echo "backed up to $out ($(du -sh "$out" | cut -f1))"
