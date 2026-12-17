#!/usr/bin/env bash
# The nightly backup (threat model T49, ADR-0017 §5), run by yapp-backup.service as
# `yapp`: dump with scripts/backup.sh, pack, encrypt with `age` to the founder's public
# key, upload to the Storage Box, delete what retention.sh says. The server can write
# backups but never read one back: the private key isn't here.
#
# /etc/yapp/backup.env (owner yapp, 0600) sets:
#   BACKUP_TARGET=u12345-sub1@u12345.your-storagebox.de   # Storage Box (sub-)account
#   BACKUP_DIR=yapp                                        # folder there
# and these files sit in /etc/yapp/backup/ (owner yapp, 0600):
#   recipients.txt   the founder's age public key(s), one per line (not secret)
#   storagebox_ed25519   the SSH key for the Storage Box account
#   known_hosts      the Storage Box's host key, checked against Hetzner's published one
#
# Hetzner facts, from https://docs.hetzner.com/storage/storage-box/access/access-ssh-rsync-borg/:
# SSH, SFTP and rsync on port 23, as uXXXXX@uXXXXX.your-storagebox.de.
set -euo pipefail

: "${BACKUP_TARGET:?set in /etc/yapp/backup.env}"
: "${BACKUP_DIR:?set in /etc/yapp/backup.env}"
conf=/etc/yapp/backup
release=/opt/yapp/current
work=/var/lib/yapp-backup
for f in recipients.txt storagebox_ed25519 known_hosts; do
    [ -f "$conf/$f" ] || { echo "missing $conf/$f" >&2; exit 1; }
done
mode=$(stat -c %a "$conf/storagebox_ed25519")
[ "$mode" = 600 ] || { echo "$conf/storagebox_ed25519 must be 0600 (is $mode)" >&2; exit 1; }

opts=(-i "$conf/storagebox_ed25519" -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes
    -o "UserKnownHostsFile=$conf/known_hosts" -o BatchMode=yes)
storagebox_sftp() { sftp -q -b - -P 23 "${opts[@]}" "$BACKUP_TARGET"; }

day=$(date -u +%F)
name="yapp-$day.tar.age"
dump="$work/dump-$day"
rm -rf "$dump" "$work/$name"
trap 'rm -rf "$dump"' EXIT

DATABASE_URL='postgres:///yapp?host=/var/run/postgresql' YAPP_DATA_DIR=/var/lib/yapp/data \
    "$release/scripts/backup.sh" "$dump"
tar -C "$work" -cf - "dump-$day" | age -R "$conf/recipients.txt" -o "$work/$name"
rm -rf "$dump"

rsync -e "ssh -p 23 ${opts[*]}" --chmod=F600 "$work/$name" "$BACKUP_TARGET:$BACKUP_DIR/$name"
echo "uploaded $name ($(du -h "$work/$name" | cut -f1))"
# Keep only tonight's on this server, for a quick look; older ones are on the Storage Box.
find "$work" -maxdepth 1 -name 'yapp-*.tar.age' ! -name "$name" -delete

# shellcheck source=retention.sh
. "$(dirname "$0")/retention.sh"
old=$(echo "ls -1 $BACKUP_DIR" | storagebox_sftp | sed 's#.*/##' | backups_to_delete)
if [ -n "$old" ]; then
    while IFS= read -r f; do
        printf 'rm %s/%s\n' "$BACKUP_DIR" "$f"
    done <<<"$old" | storagebox_sftp
    echo "deleted: $(echo "$old" | tr '\n' ' ')"
fi
