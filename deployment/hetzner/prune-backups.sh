#!/usr/bin/env bash
# Takes the old YAPP backups away: 14 daily and 8 weekly archives stay (threat model T49).
# Run once a week (prune-reminder.ics puts it in your calendar): then no archive is older
# than 11 weeks, plus as long as the server's backups were down. Runs ONLY on the founder's Mac, with the management key that never lives
# on a server: the servers' keys are append-only and can't prune
# (storagebox-authorized-keys.sh). That is on purpose, so somebody who breaks into the
# server can't take the backups away, and it's why no timer there does this.
#
#   BORG_REPO=ssh://u12345-sub1@u12345.your-storagebox.de:23/./yapp-borg \
#   deployment/hetzner/prune-backups.sh ~/.ssh/yapp-borg-admin
#
# It asks for the repository's passphrase (from the password manager) once.
#
# **`borg compact` makes final whatever a hacked server deleted or overwrote**, which until
# then Borg can bring back. So everything is looked at before it:
# 1. prune-look.py finds archives that are missing (also compared with what the last clearing
#    left, kept in $YAPP_PRUNE_LEFT on this computer), double, or from the future.
# 2. You see which go, and exactly those are deleted, not whatever Borg would choose by then.
# 3. `borg check --verify-data` reads all that stays, down to the last byte, on this computer:
#    a minute and a half for each GB at 100 Mbit/s. You needn't sit there.
# 4. The repository's `transactions` file, where Borg writes a line for each change made with
#    a server's key, says whether anything was written while that went on: a piece already
#    read could have been overwritten, and no list shows it.
# If anything changed or can't be read, it stops before anything is final. What stays open is
# the second or so between the last look and Borg's own lock.
#
# If that file can't be read, take the server's key out of the Storage Box's authorized_keys
# first, and run this with `--server-key-off` at the end: then it isn't looked at (README, 7.7).
#
# An archive that is odd by its name or time stays, and is odd each time. To take one away:
#   deployment/hetzner/prune-backups.sh ~/.ssh/yapp-borg-admin --remove <start of its id>
#
# If a server may have been compromised, don't prune: follow Borg's append-only recovery
# notes instead (https://borgbackup.readthedocs.io/en/stable/usage/notes.html).
set -euo pipefail

usage="usage: prune-backups.sh ADMIN_PRIVATE_KEY [--server-key-off | --remove ID]"
admin_key=${1:?$usage}
[ "$*" = "$1" ] || [ "${*:2}" = --server-key-off ] || { [ $# = 3 ] && [ "$2" = --remove ]; } || { echo "$usage" >&2; exit 2; }
: "${BORG_REPO:?set BORG_REPO=ssh://<sub-account>@<box>.your-storagebox.de:23/./yapp-borg}"
export BORG_REPO
[ ! -d /etc/yapp ] || { echo "this is a YAPP server: prune only from the founder's Mac" >&2; exit 1; }
mode=$(stat -c %a "$admin_key" 2>/dev/null || stat -f %Lp "$admin_key")   # GNU, then BSD
[ "$mode" = 600 ] || { echo "$admin_key must be 0600 (is $mode)" >&2; exit 1; }
export BORG_RSH="ssh -i $admin_key -o IdentitiesOnly=yes"
export BORG_REMOTE_PATH=${BORG_REMOTE_PATH:-borg-1.2}
export TZ=UTC      # as the archives are named
if [ -t 0 ] && [ -z "${BORG_PASSPHRASE+set}${BORG_PASSCOMMAND+set}" ]; then
    read -rsp "The repository's passphrase: " BORG_PASSPHRASE; echo
    export BORG_PASSPHRASE
fi
left=${YAPP_PRUNE_LEFT:-$HOME/.config/yapp-deploy/backups-left.json}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
look() { python3 "$here/prune-look.py" "$@"; }
here=$(cd "$(dirname "$0")" && pwd)
plan="$tmp/plan"
# An archive's name can hold what a terminal obeys, and Borg prints it as it is.
quiet_borg() { borg "$@" 2>&1 | look plain; }
[ "${2:-}" != --server-key-off ] || server_key_off=yes
stop() { echo "stopped: $*" >&2; exit 1; }
not_final="Not compacted, so Borg can still bring everything back"
# What was written with a server's key, into file $1: only Borg on the Storage Box writes it.
transactions() {
    [ "${server_key_off:-}" != yes ] || { : > "$1"; return; }
    [[ $BORG_REPO =~ ^ssh://([^/:]+):([0-9]+)/(.+)$ ]] || stop "BORG_REPO isn't like ssh://user@host:23/./path. $not_final"
    scp -q -P "${BASH_REMATCH[2]}" -i "$admin_key" -o IdentitiesOnly=yes \
        "${BASH_REMATCH[1]}:${BASH_REMATCH[3]}/transactions" "$1" && [ -s "$1" ] \
        || stop "couldn't read what was written meanwhile (the repository's transactions file). $not_final. The way out: take the server's key off the Storage Box, then run this with --server-key-off (README, 7.7)"
}

if [ "${2:-}" = --remove ]; then
    borg list --json > "$tmp/now"
    look pick "$3" < "$tmp/now" > "$tmp/name"
    IFS= read -r -d '' name < "$tmp/name"
    # The shell ends a name at a NUL byte: it has to be all of what was shown.
    printf '%s\0' "$name" | cmp -s - "$tmp/name" || stop "that name can't be given to Borg. Nothing was deleted"
    read -r -p "Delete this one? Type yes: " answer
    [ "$answer" = yes ] || { echo "nothing deleted"; exit 1; }
    # Without a name this would mean the whole repository.
    quiet_borg delete -- "$BORG_REPO" "${name:?}"
    echo "deleted. The next clearing makes it final."
    exit 0
fi

echo "==> the archives"
borg list --json > "$tmp/now"
yes=yes rc=0
look look "$left" "$plan" < "$tmp/now" || rc=$?
case $rc in
    0) ;;
    3) yes="prune anyway" ;;
    *) stop "couldn't read the list of archives" ;;
esac
# Never by itself when something looks odd.
if [ "${YAPP_PRUNE_YES:-}" != yes ] || [ "$yes" != yes ]; then
    read -r -p "Does this look right? Type $yes to delete those that say GOES: " answer
    [ "$answer" = "$yes" ] || { echo "nothing pruned"; exit 1; }
fi

borg list --json > "$tmp/now"
look still "$plan" all < "$tmp/now" || stop "that isn't what you looked at any more. Nothing was deleted"
# Remembered before it's done: what is left half-way isn't missed the next time.
( umask 077; mkdir -p "$(dirname "$left")" )
look keep "$plan" "$left"
names=()
look names "$plan" > "$tmp/names"
while IFS= read -r name; do names+=("$name"); done < "$tmp/names"
if [ "${#names[@]}" != 0 ]; then
    echo "==> delete ${#names[@]}"
    # Borg 1 deletes by name, and a name is one archive's alone. The first goes with `::`:
    # without any name this would mean the whole repository.
    quiet_borg delete "::${names[0]:?}" "${names[@]:1}"
fi
echo "==> read all that stays, before anything is final"
transactions "$tmp/before"
quiet_borg check --verify-data || stop "the check found something. $not_final"
borg list --json > "$tmp/now"
look still "$plan" left < "$tmp/now" || stop "something else changed. $not_final"
transactions "$tmp/after"
cmp -s "$tmp/before" "$tmp/after" || stop "something was written while this read. $not_final. If that was only the nightly backup, run this again"
# Without a threshold Borg leaves deleted data where little of it lies together.
echo "==> compact (now it's really gone)"
quiet_borg compact --threshold 0
echo "done. Again in a week."
