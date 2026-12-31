#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Offline tests for box/backup-nightly.sh: what it runs, with fakes for pg_dump and borg.
cd "$(dirname "$0")/.." || exit 1
# shellcheck source=lib.sh
. tests/lib.sh
fake pg_dump
fake borg

conf="$scratch/conf"; work="$scratch/work"; data="$scratch/data"
mkdir -p "$conf" "$work" "$data"; echo hello > "$data/file"
echo 'BORG_REPO=ssh://u1-sub1@u1.your-storagebox.de:23/./yapp-borg' > "$conf/backup.env"
key server box > "$conf/storagebox_ed25519"; echo host > "$conf/known_hosts"
echo passphrase > "$conf/borg-passphrase"
chmod 600 "$conf"/*
run() { YAPP_BACKUP_CONF="$conf" YAPP_BACKUP_WORK="$work" YAPP_DATA_DIR="$data" \
    YAPP_BACKUP_DB=postgresql:///test box/backup-nightly.sh; }

run >/dev/null
log=$(cat "$calls")
expect_has "an uncompressed custom dump, without owners" \
    "pg_dump|--format=custom --compress=0 --no-owner --no-privileges --dbname=postgresql:///test|" "$log"
expect_has "one archive a run, named for the time" \
    "borg|create --compression zstd,6 --stats --exclude $data/objects/incoming --exclude $data/two-factor.key ::yapp-{utcnow:%Y-%m-%dT%H%M} db.dump $data|" "$log"
expect_has "through this server's key, checking the host" \
    "rsh=ssh -i $conf/storagebox_ed25519 -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes" "$log"
expect_has "the Storage Box's Borg" "remote=borg-1.2|" "$log"
expect_has "the passphrase from its file, never in the environment" "pass=cat $conf/borg-passphrase" "$log"
for word in prune delete compact; do
    expect_lacks "never $word" "borg|$word" "$log"
done
expect "the stage is gone" "" "$(find "$work" -mindepth 1 -maxdepth 1 ! -name borg)"

: > "$calls"
chmod 644 "$conf/storagebox_ed25519"
if run >/dev/null 2>&1; then expect "a readable key is refused" refused ran; fi
expect "nothing ran with a readable key" "" "$(cat "$calls")"

chmod 600 "$conf/storagebox_ed25519"
# Borg's warnings (exit 1) keep the night's archive; its errors (2) fail the run.
if ! FAKE_EXIT_borg=1 run >/dev/null 2>&1; then expect "a borg warning passes" passed failed; fi
if FAKE_EXIT_borg=2 run >/dev/null 2>&1; then expect "a borg error fails" failed passed; fi

# Whoever prunes is reminded once the oldest archive is past its 11 weeks.
days_ago() { date -u -d "$1 days ago" +%Y-%m-%dT0315 2>/dev/null || date -u -v-"$1"d +%Y-%m-%dT0315; }
sed -i.bak "s|^exit|[ \"\$1\" != list ] \|\| echo \"yapp-\$OLDEST\"\n&|" "$scratch/bin/borg"
expect_lacks "11 weeks are fine" "prune-backups.sh" "$(OLDEST=$(days_ago 77) run 2>&1)"
expect_has "a day more isn't" "prune-backups.sh" "$(OLDEST=$(days_ago 78) run 2>&1)"
expect_has "nor for the part a cut-off one left" "prune-backups.sh" "$(OLDEST=$(days_ago 78).checkpoint.2 run 2>&1)"
expect_has "which Borg only lists when asked" "borg|list --short --consider-checkpoints --first 1|" "$(cat "$calls")"
expect_has "a name that isn't ours isn't believed" "couldn't tell" "$(OLDEST=2099-x run 2>&1)"

[ "$fail" = 0 ] && echo "backup-nightly: ok"
exit "$fail"
