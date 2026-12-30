#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Offline tests for prune-backups.sh: it looks first, deletes exactly what it showed, and
# looks again before compacting, which makes final what somebody else deleted too.
cd "$(dirname "$0")/.." || exit 1
# shellcheck source=lib.sh
. tests/lib.sh
key admin founder > "$scratch/admin"
chmod 600 "$scratch/admin"
export BORG_REPO=ssh://u1-sub1@u1.your-storagebox.de:23/./yapp-borg
export YAPP_PRUNE_LEFT="$scratch/state/left.json" REPO="$scratch/repo.json"
fake borg
# The repository's record of what a server's key wrote.
cat > "$scratch/bin/scp" <<'SCP'
#!/usr/bin/env bash
echo "scp|$*|" >> "$REPO.scp"
[ -z "${SCP_FAILS:-}" ] && cp "$REPO.transactions" "${@: -1}"
SCP
chmod +x "$scratch/bin/scp"
# last DAY TIME [NUMBER]: its last line, from so many days ago.
last() { python3 -c 'import datetime, sys
day = datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(days=int(sys.argv[1]))
print(f"transaction {sys.argv[3]}, UTC time {day:%Y-%m-%d}T{sys.argv[2]}:00.123456")' "$1" "$2" "${3:-101}" >> "$REPO.transactions"; }
export -f last
# A Borg that has archives ($REPO, in UTC), lists and deletes them, and with $MEANWHILE=N runs
# $scratch/meanwhile before its Nth list.
cat > "$scratch/says" <<'SAYS'
case "$1" in
    list)
        echo x >> "$REPO.lists"
        [ "$(wc -l < "$REPO.lists" | tr -d ' ')" != "${MEANWHILE:-0}" ] || python3 "$REPO.meanwhile"
        # As Borg does, in the zone of whoever asks, without saying which.
        python3 -c 'import datetime, json, os, sys
r = json.load(open(os.environ["REPO"]))
# Nor does it say that it left out what a cut-off backup made.
r["archives"] = [a for a in r["archives"] if ".checkpoint" not in a["name"] or "--consider-checkpoints" in sys.argv]
for a in r["archives"]:
    t = datetime.datetime.fromisoformat(a["time"]).replace(tzinfo=datetime.timezone.utc)
    a["time"] = t.astimezone().replace(tzinfo=None).isoformat()
print(json.dumps(r))' "$@" ;;
    check) [ -z "${WRITES:-}" ] || last 0 00:06 102
        printf '%b' "${CHECK_SAYS:-}"; [ -z "${CHECK_FAILS:-}" ] || exit 1 ;;
    delete) shift; python3 -c 'import json, os, sys
r = json.load(open(os.environ["REPO"])); gone = {n.removeprefix("::") if n[:2] == "::" else n for n in sys.argv[1:]}
if "--" in sys.argv: gone = set(sys.argv[sys.argv.index("--") + 2:])
r["archives"] = [a for a in r["archives"] if a["name"] not in gone]
json.dump(r, open(os.environ["REPO"], "w"))' "$@" ;;
esac
SAYS
sed -i.bak "/^printf/r $scratch/says" "$scratch/bin/borg"
# change CODE: runs it on `r`, the repository, with `add(days ago, name)`.
cat > "$scratch/edit.py" <<'EDIT'
import datetime, hashlib, json, os, sys
r = json.load(open(os.environ["REPO"]))
now = datetime.datetime.now(datetime.timezone.utc).replace(hour=0, minute=1, second=7, tzinfo=None)
def add(days, name=None, minutes=0):
    t = now - datetime.timedelta(days=days, minutes=-minutes)
    name = name or f"yapp-{t:%Y-%m-%dT%H%M}"
    r["archives"].append({"name": name, "time": t.isoformat(),
                          "id": hashlib.sha256(f"{name}{days}".encode()).hexdigest()})
def drop(days):
    day = (now - datetime.timedelta(days=days)).date().isoformat()
    r["archives"] = [a for a in r["archives"] if a["time"][:10] != day]
exec(open(sys.argv[1]).read())
json.dump(r, open(os.environ["REPO"], "w"))
EDIT
change() { echo "$1" > "$scratch/code"; python3 "$scratch/edit.py" "$scratch/code"; }
# A server whose backups began 107 days ago, cleared a week ago, seven nights since.
settled() {
    : > "$REPO.transactions"; last 0 00:02
    if [ -d "$scratch/settled" ]; then        # made once: it takes a while
        cp "$scratch/settled/repo.json" "$REPO"
        cp "$scratch/settled/left.json" "$YAPP_PRUNE_LEFT"
        again; return
    fi
    echo '{"repository": {"id": "r1"}, "archives": []}' > "$REPO"
    change 'for d in range(107, 6, -1): add(d)'
    echo "prune anyway" | ./prune-backups.sh "$scratch/admin" >/dev/null 2>&1
    change 'for d in range(6, -1, -1): add(d)'
    mkdir "$scratch/settled"
    cp "$REPO" "$YAPP_PRUNE_LEFT" "$scratch/settled/"
    again
}
again() { : > "$calls"; rm -f "$REPO.lists"; }
ran() { cut -d'|' -f2 "$calls" | cut -d' ' -f1 | tr '\n' ' ' | sed 's/ $//'; }
prune() { YAPP_PRUNE_YES=yes ./prune-backups.sh "$scratch/admin" 2>&1 < /dev/null; }
count() { python3 -c 'import json, os; print(len(json.load(open(os.environ["REPO"]))["archives"]))'; }

settled
expect "the first clearing leaves 14 nights and 8 weeks, and seven came since" 29 "$(count)"
said=$(prune)
expect_lacks "nothing is odd" "ODD" "$said"
expect "looked at before and after, compact last" "list list delete check list compact" "$(ran)"
expect "14 nights and 8 weeks are left" 22 "$(count)"
expect "exactly what it said goes went" "$(grep 'GOES ' <<<"$said" | grep -o "yapp-[0-9T-]*")" \
    "$(grep '^borg|delete' "$calls" | cut -d'|' -f2 | tr ' ' '\n' | grep -o "yapp-[0-9T-]*")"
expect_has "everything that stays is read" "|check --verify-data|" "$(cat "$calls")"
expect_has "nothing deleted is left lying" "|compact --threshold 0|" "$(cat "$calls")"
expect_has "with the admin key" "rsh=ssh -i $scratch/admin -o IdentitiesOnly=yes" "$(cat "$calls")"
again
prune >/dev/null
expect "with nothing to go, nothing is deleted" "list list check list compact" "$(ran)"

settled
echo no | ./prune-backups.sh "$scratch/admin" >/dev/null 2>&1 || true
expect "without a yes, nothing goes" "list" "$(ran)"
again
if CHECK_FAILS=yes prune >"$scratch/said"; then expect "a check that finds something stops it" stopped "went on"; fi
expect_has "and it no longer says that nothing was deleted" "Not compacted" "$(cat "$scratch/said")"
expect "before anything is final" "list list delete check" "$(ran)"

# The list says nothing about a piece overwritten while the check reads.
settled
if WRITES=yes prune >"$scratch/said"; then expect "something written during the check stops it" stopped "went on"; fi
expect "before anything is final" "list list delete check list" "$(ran)"
again
prune >/dev/null
expect "and running it again goes on" "list list check list compact" "$(ran)"
settled; : > "$REPO.scp"
if SCP_FAILS=yes prune >"$scratch/said"; then expect "not knowing stops it" stopped "went on"; fi
expect "before anything is deleted" "list list" "$(ran)"
expect_has "and it says so" "couldn't read the repository's transactions file. Nothing was deleted" "$(cat "$scratch/said")"
expect "it reads the repository's own file, with the admin key" \
    "scp|-q -P 23 -i $scratch/admin -o IdentitiesOnly=yes u1-sub1@u1.your-storagebox.de:./yapp-borg/transactions" \
    "$(sed 's/ [^ ]*|$//' "$REPO.scp")"

# A record that doesn't grow any more says nothing: the newest archive, from 00:01, is in it.
settled; : > "$REPO.transactions"; last 1 23:05
expect_has "an hour apart is fine" "compact" "$(prune >/dev/null; ran)"
silent() { # what: with this record, it stops before it deletes
    again
    if prune >"$scratch/said"; then expect "$1 stops it" stopped "went on"; fi
    expect "$1: nothing is deleted" "list list" "$(ran)"
    expect_has "$1: it says so" "transactions file" "$(cat "$scratch/said")"
    expect_has "$1: and what it means" "may no longer hold the server's key to adding" "$(cat "$scratch/said")"
    expect_has "$1: and that nothing happened" "othing was deleted" "$(cat "$scratch/said")"
}
settled; : > "$REPO.transactions"; last 1 22:55; silent "a record older than the newest archive"
settled; last -2 00:02; silent "a record from the future"
settled; echo "transaction 102, UTC time soon" >> "$REPO.transactions"; silent "a time it can't read"
settled; : > "$REPO.transactions"; silent "an empty record"
again
./prune-backups.sh "$scratch/admin" --anything >/dev/null 2>&1 < /dev/null || true
expect "an option it doesn't know is refused" "" "$(ran)"

odd() { # what, the word it says, a change: it takes more than the usual yes
    settled
    change "$3"
    local said
    said=$(echo yes | YAPP_PRUNE_YES=yes ./prune-backups.sh "$scratch/admin" 2>&1) || true
    expect "$1" "list" "$(ran)"
    expect_has "$1: it says so" "ODD: $2" "$said"
}
odd "one from the future" "from the future" 'add(-2)'
odd "two in one night" "more than one from" 'add(3, minutes=5)'
odd "a night missing" "none between" 'drop(3)'
odd "none lately" "none between" 'drop(0); drop(1)'
odd "the oldest gone, all else whole" "gone or changed since the last clearing" 'r["archives"].pop(0)'
odd "only the last nights left" "gone or changed since the last clearing" 'r["archives"] = r["archives"][-7:]'
odd "the same name on another archive" "gone or changed since the last clearing" 'r["archives"][2]["id"] = "0" * 64'
odd "a time that was changed, in the name too" "gone or changed since the last clearing" \
    'a = r["archives"][2]; a["time"] = a["time"].replace("00:01", "00:31"); a["name"] = a["name"][:-2] + "31"'
odd "only its time was changed" "gone or changed since the last clearing" \
    'a = r["archives"][2]; a["time"] = a["time"].replace("00:01", "00:31")'
odd "a new one whose time isn't the one in its name" "its time isn't the one in its name" \
    'a = r["archives"][-3]; a["time"] = a["time"].replace("T00:01", "T02:01")'
odd "one made up later, dated back" "it wasn't there at the last clearing" 'add(30, minutes=1000)'
odd "another repository" "this isn't the repository" 'r["repository"]["id"] = "r2"'
odd "a name that only starts like ours" "not a nightly one" 'add(3, "yapp-2031-02-02T0315-x")'
# Borg never gives two archives one id.
settled
change 'add(0, minutes=5); r["archives"][-1]["id"] = r["archives"][-9]["id"]'
said=$(echo "prune anyway" | ./prune-backups.sh "$scratch/admin" 2>&1) || true
expect "one archive's id on another: not even prune anyway goes on" "list" "$(ran)"
expect_has "and it says why" "two archives have the same id" "$said"
# Stopped half-way, what was to go is still there: that isn't news.
settled
FAKE_EXIT_borg=0 CHECK_FAILS=yes prune >/dev/null || true
cp "$scratch/settled/repo.json" "$REPO"; again
expect_lacks "a clearing that stopped can be run again" "ODD" "$(prune)"

# A backup that was cut off leaves a part of itself, which Borg's list keeps quiet about. It
# goes once a later night is whole, and is no night itself.
names() { python3 -c 'import json, os; print(*sorted(a["name"] for a in json.load(open(os.environ["REPO"]))["archives"]))'; }
settled
want=$(prune >/dev/null || true; names)
settled
change 'n = f"yapp-{now - datetime.timedelta(days=3):%Y-%m-%d}T0001.checkpoint"; add(3, n); add(3, n + ".12")
n = f"yapp-{now - datetime.timedelta(days=60):%Y-%m-%d}T0001.checkpoint"; add(60, n)'
said=$(prune) || true
expect_lacks "what a cut-off backup left isn't odd" "ODD" "$said"
expect "it goes, and the same nights stay as without it" "$want" "$(names)"
expect "each is shown" 3 "$(grep -c "GOES .*checkpoint" <<<"$said" || true)"
settled
: > "$REPO.transactions"; last 1 23:05
change 'add(0, f"yapp-{now:%Y-%m-%d}T0031.checkpoint", minutes=30)'
said=$(prune) || true
expect_has "tonight's part stays while no later night is whole" "stays  $(date -u +%a)" "$(grep checkpoint <<<"$said" || true)"
expect_has "and the record isn't measured by it" "compact" "$(ran)"
again
change 'add(0, minutes=40)'; : > "$REPO.transactions"; last 0 00:41
said=$(echo "prune anyway" | ./prune-backups.sh "$scratch/admin" 2>&1) || true
expect_lacks "it isn't missed or called made up" "checkpoint" "$(grep ODD <<<"$said" || true)"
expect_lacks "and goes when one is" "checkpoint" "$(names)"
odd "a night with nothing but a part" "none between" \
    'drop(3); add(3, f"yapp-{now - datetime.timedelta(days=3):%Y-%m-%d}T0001.checkpoint")'
odd "a part from the future" "from the future" \
    'add(-2, f"yapp-{now + datetime.timedelta(days=2):%Y-%m-%d}T0001.checkpoint")'
odd "a part whose time isn't the one in its name" "its time isn't the one in its name" 'add(3, "yapp-2026-01-01T0001.checkpoint")'
odd "a part of something else" "not a nightly one" 'add(3, "mine.checkpoint")'

# One with a name of your own stays, and isn't missed once you took it away.
settled
change 'add(3, "before-the-move")'
said=$(echo "prune anyway" | ./prune-backups.sh "$scratch/admin" 2>&1)
expect_has "it says where to read on" "README" "$(grep "name of your own" <<<"$said")"
expect "it stayed" 23 "$(count)"
change 'r["archives"].pop()'
expect_lacks "without it nothing is odd" "ODD" "$(prune)"
settled
rm "$YAPP_PRUNE_LEFT"
said=$(prune) || true
expect_has "a computer that knows no last clearing asks when the backups began" "The oldest is from" "$said"

# Only the last nights, on a computer that knows nothing: no gap shows it, so it asks.
echo '{"repository": {"id": "r1"}, "archives": []}' > "$REPO"
change 'for d in range(6, -1, -1): add(d)'; again
prune >/dev/null || true
expect "a short history alone is never fine" "list" "$(ran)"
echo "prune anyway" | ./prune-backups.sh "$scratch/admin" >/dev/null 2>&1
expect_has "somebody who can explain it still can" "compact" "$(ran)"
again
prune >/dev/null
expect_has "and is asked once" "compact" "$(ran)"

# A name can't hide a line or move the cursor, neither in our words nor in Borg's.
settled
change 'add(3, "yapp-2031-02-02T0315\x1b[2K\x1b[1A\r\x07\u202e")'
said=$(CHECK_SAYS='found \033[2Kit\n' prune) || true
expect "only plain characters reach the terminal" "" "$(LC_ALL=C tr -d '\n\40-\176' <<<"$said")"
expect_has "a name shows what's in it" '\x1b[2K' "$said"

# The computer's own zone changes nothing, and nor does moving to another.
settled
expect_lacks "a computer that has moved since" "ODD" "$(TZ=Pacific/Kiritimati prune)"

# What changes after the look: before the yes counts (list 2), and before compact (list 3).
meanwhile() { # what, before which list, a change, what ran
    settled
    [ -z "${RECORD:-}" ] || cp "$RECORD" "$REPO.transactions"
    echo "$3" > "$scratch/code"
    echo "import subprocess; subprocess.run(['python3', '$scratch/edit.py', '$scratch/code'], check=True)" > "$REPO.meanwhile"
    MEANWHILE=$2 prune >/dev/null || true
    expect "$1" "$4" "$(ran)"
}
stays='r["archives"].pop()'
meanwhile "one gone after the look: nothing is deleted" 2 "$stays" "list list"
meanwhile "one swapped after the look: nothing is deleted" 2 'r["archives"][0]["id"] = "0" * 64' "list list"
meanwhile "a time that changed after the look: nothing is deleted" 2 \
    'a = r["archives"][0]; a["time"] = a["time"].replace("00:01", "00:31")' "list list"
meanwhile "an odd one that came after the look: nothing is deleted" 2 'add(-3)' "list list"
meanwhile "one gone before compact: nothing is final" 3 "$stays" "list list delete check list"
meanwhile "tonight's may come before it reads" 2 'add(0, minutes=5)' "list list delete check list compact"
# Nor may the record have stopped growing meanwhile.
settled; : > "$REPO.transactions"; last 1 23:05
cp "$REPO.transactions" "$scratch/old-record"
RECORD="$scratch/old-record" meanwhile "one that came without a line in the record: nothing is final" 3 \
    'add(0, minutes=30)' "list list delete check list"

settled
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
