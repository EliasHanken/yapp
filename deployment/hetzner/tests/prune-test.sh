#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Offline tests for prune-backups.sh: check first, then prune 14 daily and 8 weekly,
# then compact, all with the admin key.
cd "$(dirname "$0")/.." || exit 1
# shellcheck source=lib.sh
. tests/lib.sh
fake borg
key admin founder > "$scratch/admin"
chmod 600 "$scratch/admin"
export BORG_REPO=ssh://u1-sub1@u1.your-storagebox.de:23/./yapp-borg

YAPP_PRUNE_YES=yes ./prune-backups.sh "$scratch/admin" >/dev/null
expect "the order" "check list prune compact" "$(cut -d'|' -f2 "$calls" | cut -d' ' -f1 | tr '\n' ' ' | sed 's/ $//')"
expect_has "14 daily, 8 weekly, only YAPP's archives" \
    "prune --list --keep-daily 14 --keep-weekly 8 --glob-archives yapp-*" "$(cat "$calls")"
expect_has "with the admin key" "rsh=ssh -i $scratch/admin -o IdentitiesOnly=yes" "$(cat "$calls")"

: > "$calls"
echo no | ./prune-backups.sh "$scratch/admin" >/dev/null 2>&1 || true
expect "without a yes, only check and list" "check list" "$(cut -d'|' -f2 "$calls" | cut -d' ' -f1 | tr '\n' ' ' | sed 's/ $//')"

: > "$calls"
chmod 644 "$scratch/admin"
YAPP_PRUNE_YES=yes ./prune-backups.sh "$scratch/admin" >/dev/null 2>&1 || true
expect "a readable admin key is refused" "" "$(cat "$calls")"

# init-backup-repo.sh, the other admin-key script: init, then export the key, 0600.
: > "$calls"
if YAPP_KEY_EXPORT="$scratch/export/key.txt" ./init-backup-repo.sh "$scratch/admin" >/dev/null 2>&1; then
    expect "init refuses a readable admin key" refused ran
fi
chmod 600 "$scratch/admin"
: > "$calls"
YAPP_KEY_EXPORT="$scratch/export/key.txt" ./init-backup-repo.sh "$scratch/admin" >/dev/null
expect "init, then export" "init key" "$(cut -d'|' -f2 "$calls" | cut -d' ' -f1 | tr '\n' ' ' | sed 's/ $//')"
expect_has "authenticated encryption, key in the repository" "init --encryption=repokey-blake2|" "$(cat "$calls")"
expect_has "exported where asked" "key export $BORG_REPO $scratch/export/key.txt|" "$(cat "$calls")"

[ "$fail" = 0 ] && echo "prune and init: ok"
exit "$fail"
