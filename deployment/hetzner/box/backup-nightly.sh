#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# The nightly backup (threat model T49, ADR-0017 §5), run by yapp-backup.service as the
# `yapp-backup` user: a Postgres dump through its read-only role, and the data
# directory, into one Borg archive on the Storage Box, encrypted by Borg
# (repokey-blake2) and deduplicated against earlier nights.
#
# It never prunes, deletes or compacts (check.sh enforces that), and couldn't for good
# anyway: this server's key is append-only on the Storage Box. Pruning is the
# founder's, from their Mac (prune-backups.sh).
#
# For the offline tests, these may be set: YAPP_BACKUP_CONF, YAPP_BACKUP_WORK,
# YAPP_DATA_DIR, YAPP_BACKUP_DB.
set -euo pipefail
# shellcheck source=borg-env.sh
. "$(dirname "$0")/borg-env.sh"

data=${YAPP_DATA_DIR:-/var/lib/yapp/data}
db=${YAPP_BACKUP_DB:-postgresql:///yapp?host=/var/run/postgresql}
[ -d "$data" ] || { echo "no data directory at $data" >&2; exit 1; }
stage="$backup_work/stage"
rm -rf "$stage"
mkdir -m 0700 "$stage"
trap 'rm -rf "$stage"' EXIT

# Uncompressed, so Borg deduplicates it against last night's (Borg compresses it).
# Peer authentication: the OS user `yapp-backup` is the role "yapp-backup", which may
# only read (pg_read_all_data; box/setup.sh).
pg_dump --format=custom --compress=0 --no-owner --no-privileges --dbname="$db" \
    > "$stage/db.dump"

cd "$stage"
borg create --compression zstd,6 --stats \
    "::yapp-{utcnow:%Y-%m-%dT%H%M}" db.dump "$data"
