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
# objects/incoming holds uploads still arriving (the server's storage.rs stages them
# there): not files yet, so left out. So is two-factor.key, should one be in the data
# directory (this server keeps it in /var/lib/yapp instead): it opens the two-step
# secrets in the dump, so it's kept apart (README.md, step 6). Borg exits 1 for
# warnings, such as a file that
# changed while it was read, and still commits the archive; 2 and up are errors
# (https://borgbackup.readthedocs.io/en/stable/usage/general.html, "Return codes").
rc=0
borg create --compression zstd,6 --stats --exclude "$data/objects/incoming" \
    --exclude "$data/two-factor.key" \
    "::yapp-{utcnow:%Y-%m-%dT%H%M}" db.dump "$data" || rc=$?
if [ "$rc" = 1 ]; then
    echo "warning: borg finished with warnings (above); the archive is kept" >&2
elif [ "$rc" != 0 ]; then
    exit "$rc"
fi

# The person who prunes may have forgotten. With a prune a week no archive gets older than
# 11 weeks (prune-backups.sh), so an older one means what people deleted is still in there
# (or that nights are missing: each one lets the oldest live a day longer). So does the part
# that a backup leaves when it's cut off, which Borg only lists when asked.
limit=$(date -u -d '77 days ago' +%Y-%m-%d 2>/dev/null || date -u -v-77d +%Y-%m-%d)   # GNU, then BSD
nightly='^yapp-[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{4}(\.checkpoint(\.[0-9]+)?)?$'
oldest=$(borg list --short --consider-checkpoints --first 1) || oldest=     # tonight's archive is made either way
if ! [[ $oldest =~ $nightly ]]; then
    echo "warning: couldn't tell how old the oldest archive is" >&2
elif [[ ${oldest#yapp-} < $limit ]]; then
    echo "warning: $oldest is older than 11 weeks: run prune-backups.sh on the founder's Mac" >&2
fi
