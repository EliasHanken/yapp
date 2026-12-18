#!/usr/bin/env bash
# Creates the YAPP backup repository on the Storage Box, once (threat model T49). Runs
# on the founder's Mac with the admin key, after storagebox-authorized-keys.sh's file is
# uploaded (README, "Backups"):
#
#   BORG_REPO=ssh://u12345-sub1@u12345.your-storagebox.de:23/./yapp-borg \
#   deployment/hetzner/init-backup-repo.sh ~/.ssh/yapp-borg-admin
#
# Borg asks for the new passphrase (from the password manager) twice. repokey-blake2
# keeps the key in the repository, protected by the passphrase; the exported copy is
# for the password manager, in case the repository's own copy is ever damaged. The
# `borg init --encryption=repokey` form and port 23 are Hetzner's
# (https://docs.hetzner.com/storage/storage-box/access/access-ssh-rsync-borg/). The
# Mac's Borg should be 1.2, like the Storage Box's `borg-1.2` (installing it: to verify).
set -euo pipefail

admin_key=${1:?usage: init-backup-repo.sh ADMIN_PRIVATE_KEY}
: "${BORG_REPO:?set BORG_REPO=ssh://<sub-account>@<box>.your-storagebox.de:23/./yapp-borg}"
export BORG_REPO
[ ! -d /etc/yapp ] || { echo "this is a YAPP server: create the repository from the founder's Mac" >&2; exit 1; }
mode=$(stat -c %a "$admin_key" 2>/dev/null || stat -f %Lp "$admin_key")   # GNU, then BSD
[ "$mode" = 600 ] || { echo "$admin_key must be 0600 (is $mode)" >&2; exit 1; }
export BORG_RSH="ssh -i $admin_key -o IdentitiesOnly=yes"
export BORG_REMOTE_PATH=${BORG_REMOTE_PATH:-borg-1.2}
out=${YAPP_KEY_EXPORT:-$HOME/.config/yapp-deploy/yapp-borg-key.txt}

echo "==> init (Borg asks for the new passphrase)"
borg init --encryption=repokey-blake2
umask 077
mkdir -p "$(dirname "$out")"
borg key export "$BORG_REPO" "$out"
echo "key exported to $out: put it in the password manager next to the passphrase, then delete it"
