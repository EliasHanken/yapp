#!/usr/bin/env bash
# Deletes old backups made by scripts/backup.sh, one folder each in a folder of their own.
# What people delete stays in a backup, so backups need an end. Run it every night after the
# backup, and on every machine you copy the backups to:
#
#   scripts/clean-backups.sh /var/backups/yapp [DAYS]     # 70 days if you don't say
#
# It deletes nothing unless a finished backup from the last 3 days is there: if the nightly
# one stops without anybody noticing, the last good one must not go. backup.sh writes
# SHA256SUMS last, so a backup without it isn't finished. It goes by when the files were
# written, so copy them with their times (rsync -a). Only folders with a db.dump are touched.
set -euo pipefail

dir=${1:?usage: scripts/clean-backups.sh BACKUPS_DIR [DAYS]}
days=${2:-70}
[ -d "$dir" ] || { echo "no folder at $dir" >&2; exit 1; }
[[ $days =~ ^[1-9][0-9]*$ ]] && [ "$days" -ge 7 ] || { echo "DAYS is a number, 7 or more" >&2; exit 1; }

cd -- "$dir"
fresh=$(find . -mindepth 2 -maxdepth 2 -type f -name SHA256SUMS -size +0 -mtime -3)
[ -n "$fresh" ] || {
    echo "no finished backup from the last 3 days in $dir: nothing deleted. Is the backup still running?" >&2
    exit 1; }
# `-mtime +N`: more than N whole days.
find . -mindepth 2 -maxdepth 2 -type f -name db.dump -mtime +$((days - 1)) -print0 | while IFS= read -r -d '' dump; do
    old=${dump%/db.dump}
    name=${old#./}
    # Only a real folder right in this one, whatever its name holds.
    if [ "$old" != "./$name" ] || [[ $name == */* || $name == .. ]] || [ -L "$old" ] || [ ! -d "$old" ]; then
        printf 'stopped: not a backup right in %q: %q\n' "$dir" "$old" >&2
        exit 1
    fi
    printf 'deleting %q\n' "$name"
    rm -rf -- "$old"
done
