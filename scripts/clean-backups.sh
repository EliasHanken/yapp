#!/usr/bin/env bash
# Deletes old backups made by scripts/backup.sh, one folder each in a folder of their own.
# What people delete stays in a backup, so backups need an end. Run it every night after the
# backup, and on every machine you copy the backups to:
#
#   scripts/clean-backups.sh /var/backups/yapp [DAYS]     # 70 days if you don't say
#
# It deletes nothing unless a whole backup from the last 3 days is there, checksums and all:
# if the nightly one breaks without anybody noticing, the last good one must not go. A folder
# with anything in it that isn't backup.sh's, or whose name begins with a dot, stays and is
# named. It goes by when db.dump was
# written, so copy backups with their times (rsync -a).
set -euo pipefail
shopt -s nullglob dotglob

dir=${1:?usage: scripts/clean-backups.sh BACKUPS_DIR [DAYS]}
days=${2:-70}
[[ $days =~ ^[1-9][0-9]*$ ]] && [ "$days" -ge 7 ] || { echo "DAYS is a number, 7 or more" >&2; exit 1; }
cd -- "$dir"

# dump FOLDER TESTS...: whether its db.dump passes find's tests. With -P a link is no folder.
dump() { [ -n "$(find -P "$1" -maxdepth 1 -type f -name db.dump "${@:2}")" ]; }
sha256() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
# Whether both files are there and SHA256SUMS says of them, and only them, what's true.
whole() {
    local sums
    sums=$(cd "$1" && sha256 db.dump files.tar.gz 2>/dev/null) && [ "$sums" = "$(cat "$1/SHA256SUMS")" ]
}

fresh=
for folder in ./*/; do
    folder=${folder%/}
    if dump "$folder" -mtime -3 ! -newermt now && whole "$folder"; then fresh=yes; break; fi
done
[ -n "$fresh" ] || { echo "no whole backup from the last 3 days in $dir: nothing deleted" >&2; exit 1; }

rc=0
for folder in ./*/; do
    folder=${folder%/}
    dump "$folder" -mtime +$((days - 1)) || continue      # more than N whole days
    if [[ $folder == ./.* ]]; then
        printf 'left alone, as its name begins with a dot: %q\n' "$folder" >&2; rc=1
    elif [ -n "$(find "$folder" -mindepth 1 ! -name db.dump ! -name files.tar.gz ! -name SHA256SUMS)" ]; then
        printf 'left alone, as something else is in it: %q\n' "$folder" >&2; rc=1
    # db.dump last: the folder is found by it, should this stop half-way.
    elif rm -f -- "$folder/files.tar.gz" "$folder/SHA256SUMS" && rm -f -- "$folder/db.dump" \
        && rmdir -- "$folder"; then
        printf 'deleted %q\n' "$folder"
    else
        printf "couldn't delete all of %q\n" "$folder" >&2; rc=1
    fi
done
exit "$rc"
