#!/usr/bin/env bash
# Prunes the YAPP backups: 14 daily and 8 weekly archives kept (threat model T49). Runs
# ONLY on the founder's Mac, with the management key that never lives on a server: the
# servers' keys are append-only and can't prune (storagebox-authorized-keys.sh).
#
#   BORG_REPO=ssh://u12345-sub1@u12345.your-storagebox.de:23/./yapp-borg \
#   deployment/hetzner/prune-backups.sh ~/.ssh/yapp-borg-admin
#
# Borg asks for the repository's passphrase (from the password manager). Pruning in
# normal mode makes permanent anything a hacked server marked deleted in append-only
# mode, so first: `borg check`, then the newest archives are listed, and you confirm
# they look right before anything is removed. If a server may have been compromised,
# don't prune: follow Borg's append-only recovery notes instead
# (https://borgbackup.readthedocs.io/en/stable/usage/notes.html).
set -euo pipefail

admin_key=${1:?usage: prune-backups.sh ADMIN_PRIVATE_KEY}
: "${BORG_REPO:?set BORG_REPO=ssh://<sub-account>@<box>.your-storagebox.de:23/./yapp-borg}"
export BORG_REPO
[ ! -d /etc/yapp ] || { echo "this is a YAPP server: prune only from the founder's Mac" >&2; exit 1; }
mode=$(stat -c %a "$admin_key" 2>/dev/null || stat -f %Lp "$admin_key")   # GNU, then BSD
[ "$mode" = 600 ] || { echo "$admin_key must be 0600 (is $mode)" >&2; exit 1; }
export BORG_RSH="ssh -i $admin_key -o IdentitiesOnly=yes"
export BORG_REMOTE_PATH=${BORG_REMOTE_PATH:-borg-1.2}

echo "==> check (this reads every segment; it can take a while)"
borg check
echo "==> the newest archives"
borg list --last 20
if [ "${YAPP_PRUNE_YES:-}" != yes ]; then
    read -r -p "Do these look right (one a night, none missing)? Type yes to prune: " answer
    [ "$answer" = yes ] || { echo "nothing pruned"; exit 1; }
fi
echo "==> prune: 14 daily, 8 weekly"
borg prune --list --keep-daily 14 --keep-weekly 8 --glob-archives 'yapp-*'
echo "==> compact (frees the space)"
borg compact
