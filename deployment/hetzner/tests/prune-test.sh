#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Offline tests for prune-backups.sh: check and look first, then prune 14 daily and 8 weekly,
# then compact, all with the admin key.
cd "$(dirname "$0")/.." || exit 1
# shellcheck source=lib.sh
. tests/lib.sh
key admin founder > "$scratch/admin"
chmod 600 "$scratch/admin"
export BORG_REPO=ssh://u1-sub1@u1.your-storagebox.de:23/./yapp-borg
fake borg
# What it answers to `list`: see archives.
sed -i.bak "s|^exit|[ \"\$1\" != list ] \|\| cat '$scratch/list'\n&|" "$scratch/bin/borg"
archives() { # NAME DAYS...: one of that name from each so many days ago
    python3 -c 'import datetime, json, sys
now = datetime.datetime.now()
print(json.dumps({"archives": [{"name": sys.argv[1],
    "time": (now - datetime.timedelta(days=int(d))).isoformat()} for d in sys.argv[2:]]}))' "$@" > "$scratch/list"
}
ran() { cut -d'|' -f2 "$calls" | sed 's/--glob.*//; s/ --.*dry-run/ dry-run/; s/ --.*//' | tr '\n' ' ' | sed 's/  */ /g; s/ $//'; }
dailies=$(seq 0 13)

# What is left after a prune: every night of two weeks, and one a week before that.
# shellcheck disable=SC2086  # a word each
archives yapp-x 68 61 54 47 40 33 26 19 $dailies
YAPP_PRUNE_YES=yes ./prune-backups.sh "$scratch/admin" >/dev/null
expect "the order" "check list prune prune compact" "$(ran)"
expect_has "first only what would go" "|prune --list --keep-daily 14 --keep-weekly 8 --glob-archives yapp-* --dry-run|" "$(sed -n 3p "$calls")"
expect_has "14 daily, 8 weekly, only YAPP's archives" \
    "|prune --list --keep-daily 14 --keep-weekly 8 --glob-archives yapp-*|" "$(sed -n 4p "$calls")"
expect_has "nothing deleted is left lying" "|compact --threshold 0|" "$(cat "$calls")"
expect_has "with the admin key" "rsh=ssh -i $scratch/admin -o IdentitiesOnly=yes" "$(cat "$calls")"

: > "$calls"
echo no | ./prune-backups.sh "$scratch/admin" >/dev/null 2>&1 || true
expect "without a yes, nothing goes" "check list prune" "$(ran)"
expect_has "it only showed what would" "--dry-run" "$(sed -n 3p "$calls")"

odd() { # what, then the archives as above: it takes more than the usual yes
    local what=$1; shift
    archives "$@"
    : > "$calls"
    echo yes | YAPP_PRUNE_YES=yes ./prune-backups.sh "$scratch/admin" >/dev/null 2>&1 || true
    expect "$what" "check list prune" "$(ran)"
}
# shellcheck disable=SC2086
{
    odd "one from the future" yapp-x $dailies -2
    odd "two in one night" yapp-x $dailies 3
    odd "a night missing" yapp-x 0 1 2 4 5 6
    odd "none for two weeks, long ago" yapp-x $dailies 20 35
    odd "none lately" yapp-x 3 4 5
    odd "one that isn't ours" other $dailies
}
echo "prune anyway" | ./prune-backups.sh "$scratch/admin" >/dev/null 2>&1
expect "somebody who can explain it still can" "check list prune check list prune prune compact" "$(ran)"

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
