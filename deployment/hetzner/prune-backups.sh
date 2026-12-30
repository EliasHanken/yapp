#!/usr/bin/env bash
# Takes the old YAPP backups away: 14 daily and 8 weekly archives stay (threat model T49).
# Run once a week (prune-reminder.ics puts it in your calendar): then no archive is older
# than 11 weeks. Runs ONLY on the founder's Mac, with the management key that never lives
# on a server: the servers' keys are append-only and can't prune
# (storagebox-authorized-keys.sh). That is on purpose, so somebody who breaks into the
# server can't take the backups away, and it's why no timer there does this.
#
#   BORG_REPO=ssh://u12345-sub1@u12345.your-storagebox.de:23/./yapp-borg \
#   deployment/hetzner/prune-backups.sh ~/.ssh/yapp-borg-admin
#
# Borg asks for the repository's passphrase (from the password manager). Pruning in
# normal mode makes permanent anything a hacked server marked deleted in append-only
# mode, and by which archives there are, a hacked server could steer which ones go. So
# first: `borg check`, then the archives are looked through for nights that are missing,
# double or yet to come (prune-look.py), you see what would go, and you confirm it. If a
# server may have been compromised, don't prune: follow Borg's append-only recovery notes
# instead (https://borgbackup.readthedocs.io/en/stable/usage/notes.html).
set -euo pipefail

admin_key=${1:?usage: prune-backups.sh ADMIN_PRIVATE_KEY}
: "${BORG_REPO:?set BORG_REPO=ssh://<sub-account>@<box>.your-storagebox.de:23/./yapp-borg}"
export BORG_REPO
[ ! -d /etc/yapp ] || { echo "this is a YAPP server: prune only from the founder's Mac" >&2; exit 1; }
mode=$(stat -c %a "$admin_key" 2>/dev/null || stat -f %Lp "$admin_key")   # GNU, then BSD
[ "$mode" = 600 ] || { echo "$admin_key must be 0600 (is $mode)" >&2; exit 1; }
export BORG_RSH="ssh -i $admin_key -o IdentitiesOnly=yes"
export BORG_REMOTE_PATH=${BORG_REMOTE_PATH:-borg-1.2}
look() { python3 "$(dirname "$0")/prune-look.py"; }
prune() { borg prune --list --keep-daily 14 --keep-weekly 8 --glob-archives 'yapp-*' "$@"; }

echo "==> check (this reads every segment; it can take a while)"
borg check
echo "==> the archives"
yes=yes
archives=$(borg list --json)
look <<<"$archives" || yes="prune anyway"
echo "==> what would go"
prune --dry-run
# Never by itself when something looks odd.
if [ "${YAPP_PRUNE_YES:-}" != yes ] || [ "$yes" != yes ]; then
    read -r -p "Does this look right? Type $yes to prune: " answer
    [ "$answer" = "$yes" ] || { echo "nothing pruned"; exit 1; }
fi
echo "==> prune: 14 daily, 8 weekly"
prune
# Without a threshold Borg leaves deleted data where little of it lies together.
echo "==> compact (now it's really gone)"
borg compact --threshold 0
echo "done. Again in a week."
