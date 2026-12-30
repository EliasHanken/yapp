#!/usr/bin/env bash
# Takes the old YAPP backups away: 14 daily and 8 weekly archives stay (threat model T49).
# Run once a week (prune-reminder.ics puts it in your calendar): then no archive is older
# than 11 weeks, plus as long as the server's backups were down. Runs ONLY on the founder's
# Mac, with the management key that never lives on a server: the servers' keys are append-only
# and can't prune (storagebox-authorized-keys.sh). That is on purpose, so somebody who breaks
# into the server can't take the backups away, and it's why no timer there does this.
#
#   BORG_REPO=ssh://u12345-sub1@u12345.your-storagebox.de:23/./yapp-borg \
#   deployment/hetzner/prune-backups.sh ~/.ssh/yapp-borg-admin
#
# It asks for the repository's passphrase (from the password manager) once.
#
# **`borg compact` makes final whatever a hacked server deleted or overwrote**, which until
# then Borg can bring back. So everything is looked at before it:
# 1. prune-look.py finds archives that are missing (also compared with what the last clearing
#    left, kept in $YAPP_PRUNE_LEFT on this computer), double, or from the future. What a
#    backup that was cut off left behind goes once a later one is whole.
# 2. You see which go, and exactly those are deleted, not whatever Borg would choose by then.
# 3. `borg check --verify-data` reads all that stays, down to the last byte, on this computer:
#    a minute and a half for each GB at 100 Mbit/s. You needn't sit there.
# 4. The repository's `transactions` file, where Borg writes a line for each change made with
#    a server's key, says whether anything was written while that went on: a piece already
#    read could have been overwritten, and no list shows it. The newest archive has to be in
#    it: if not, the Storage Box no longer holds that key to adding.
# If anything changed or can't be read, it stops before anything is final. What stays open is
# the second or so between the last look and Borg's own lock.
#
# If a server may have been compromised, don't prune: follow Borg's append-only recovery
# notes instead (https://borgbackup.readthedocs.io/en/stable/usage/notes.html).
set -euo pipefail

[ $# = 1 ] || { echo "usage: prune-backups.sh ADMIN_PRIVATE_KEY" >&2; exit 2; }
admin_key=$1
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
stop() { echo "stopped: $*" >&2; exit 1; }
so_far="Nothing was deleted"
# Borg's own list leaves out what a backup that was cut off made.
list() { borg list --json --consider-checkpoints > "$tmp/now"; }
# What was written with a server's key, into file $1. Only Borg on the Storage Box writes it.
transactions() {
    [[ $BORG_REPO =~ ^ssh://([^/:]+):([0-9]+)/(.+)$ ]] || stop "BORG_REPO isn't like ssh://user@host:23/./path. $so_far"
    scp -q -P "${BASH_REMATCH[2]}" -i "$admin_key" -o IdentitiesOnly=yes \
        "${BASH_REMATCH[1]}:${BASH_REMATCH[3]}/transactions" "$1" \
        || stop "couldn't read the repository's transactions file. $so_far"
    look written "$1" < "$tmp/now" || stop "the Storage Box may no longer hold the server's key to adding (README, 7.7). $so_far"
}

echo "==> the archives"
list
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

list
look still "$plan" all < "$tmp/now" || stop "that isn't what you looked at any more. $so_far"
transactions "$tmp/before"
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
so_far="Not compacted, so Borg can still bring everything back"
echo "==> read all that stays, before anything is final"
quiet_borg check --verify-data || stop "the check found something. $so_far"
list
look still "$plan" left < "$tmp/now" || stop "something else changed. $so_far"
transactions "$tmp/after"
cmp -s "$tmp/before" "$tmp/after" || stop "something was written while this read. $so_far. If that was only the nightly backup, run this again"
# Without a threshold Borg leaves deleted data where little of it lies together.
echo "==> compact (now it's really gone)"
quiet_borg compact --threshold 0
echo "done. Again in a week."
