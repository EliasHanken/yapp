# shellcheck shell=bash
# Borg's settings for the YAPP backup (threat model T49), sourced by backup-nightly.sh,
# borg.sh and restore-backup.sh. Everything it reads belongs to the `yapp-backup` user
# (0700 directory, 0600 files), which the YAPP server's process can't read
# (yapp-server.service: InaccessiblePaths).
#
# In YAPP_BACKUP_CONF (default /etc/yapp/backup):
#   backup.env          BORG_REPO=ssh://<sub-account>@<box>.your-storagebox.de:23/./yapp-borg
#   storagebox_ed25519  this server's key: append-only on the Storage Box
#   known_hosts         the Storage Box's host key
#   borg-passphrase     the repository's passphrase (the founder keeps a copy)
#
# Environment variables used: BORG_REPO, BORG_REMOTE_PATH, BORG_RSH, BORG_PASSCOMMAND,
# BORG_BASE_DIR (https://borgbackup.readthedocs.io/en/stable/usage/general.html,
# "Environment Variables"). Port 23 and `--remote-path=borg-<version>` are Hetzner's
# (https://docs.hetzner.com/storage/storage-box/access/access-ssh-rsync-borg/).

backup_conf=${YAPP_BACKUP_CONF:-/etc/yapp/backup}
backup_work=${YAPP_BACKUP_WORK:-/var/lib/yapp-backup}

for f in backup.env storagebox_ed25519 known_hosts borg-passphrase; do
    [ -f "$backup_conf/$f" ] || { echo "missing $backup_conf/$f" >&2; exit 1; }
done
for f in storagebox_ed25519 borg-passphrase; do
    m=$(stat -c %a "$backup_conf/$f" 2>/dev/null || stat -f %Lp "$backup_conf/$f")
    [ "$m" = 600 ] || { echo "$backup_conf/$f must be 0600 (is $m)" >&2; exit 1; }
done

# shellcheck source=/dev/null
. "$backup_conf/backup.env"
: "${BORG_REPO:?$backup_conf/backup.env must set BORG_REPO}"
export BORG_REPO
# The Storage Box's Borg, matching Ubuntu 24.04's client (both to verify).
export BORG_REMOTE_PATH=${BORG_REMOTE_PATH:-borg-1.2}
export BORG_RSH="ssh -i $backup_conf/storagebox_ed25519 -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile=$backup_conf/known_hosts -o BatchMode=yes"
export BORG_PASSCOMMAND="cat $backup_conf/borg-passphrase"
export BORG_BASE_DIR=$backup_work/borg
