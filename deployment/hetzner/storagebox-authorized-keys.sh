#!/usr/bin/env bash
# Writes the Storage Box's .ssh/authorized_keys for the YAPP backup sub-account (threat
# model T49, ADR-0017 §5). Runs on the founder's Mac; reads nothing from the network.
#
#   deployment/hetzner/storagebox-authorized-keys.sh ADMIN_PUB SERVER_PUB [SERVER_PUB...] > authorized_keys
#
# - SERVER_PUB: each server's backup key (yapp-1's, and a throwaway restore server's
#   while a rehearsal runs). Each gets a forced `borg serve --append-only`: whatever the
#   server asks, the Storage Box runs only Borg, and Borg never deletes or overwrites
#   committed data for it. A hacked server can add archives, and mark archives deleted,
#   but can't remove anything for good (https://borgbackup.readthedocs.io/en/stable/usage/notes.html,
#   "append-only mode"). `restrict` also turns off forwarding and ptys.
# - ADMIN_PUB: the founder's management key, which never lives on a server. No forced
#   command: it prunes (prune-backups.sh) and replaces this file.
#
# Hetzner documents keys in .ssh/authorized_keys in one-line OpenSSH format on port 23,
# Borg's `--remote-path=borg-<version>`, and that append-only mode exists
# (https://docs.hetzner.com/storage/storage-box/access/access-ssh-rsync-borg/,
# https://docs.hetzner.com/storage/storage-box/ssh-keys/add-ssh-keys). That the Storage
# Box honours `command="…"` and `restrict` on a key is NOT documented there: to verify
# (README, "Backups", the sftp check) before trusting it.
set -euo pipefail

BORG_REMOTE=${BORG_REMOTE:-borg-1.2}     # the Storage Box's Borg, matching Ubuntu 24.04's client (to verify)
REPO_PATH=${REPO_PATH:-yapp-borg}        # relative to the sub-account's home (to verify)

admin=${1:?usage: storagebox-authorized-keys.sh ADMIN_PUB SERVER_PUB [SERVER_PUB...]}
shift
(($#)) || { echo "name at least one server key" >&2; exit 1; }

key_re='^ssh-ed25519 [A-Za-z0-9+/=]+( [^"\\]*)?$'
one_key() { # file -> the key line, checked
    local line
    line=$(head -n1 "$1")
    [[ $line =~ $key_re ]] || { echo "$1 isn't one ssh-ed25519 public key" >&2; exit 1; }
    printf '%s' "$line"
}
[[ $BORG_REMOTE =~ ^borg-[0-9]+\.[0-9]+$ ]] || { echo "BORG_REMOTE looks like borg-1.2" >&2; exit 1; }
[[ $REPO_PATH =~ ^[A-Za-z0-9._/-]+$ ]] || { echo "REPO_PATH: plain path characters only" >&2; exit 1; }

admin_line=$(one_key "$admin")
for server in "$@"; do
    line=$(one_key "$server")
    # The same key both ways would give the server the admin's powers.
    [ "$(cut -d' ' -f2 <<<"$line")" != "$(cut -d' ' -f2 <<<"$admin_line")" ] \
        || { echo "$server is the admin key: a server must never hold it" >&2; exit 1; }
    printf 'command="%s serve --append-only --restrict-to-repository %s",restrict %s\n' \
        "$BORG_REMOTE" "$REPO_PATH" "$line"
done
printf '%s\n' "$admin_line"
