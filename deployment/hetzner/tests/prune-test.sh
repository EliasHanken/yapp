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
echo "transaction 101, UTC time 2027-01-01T03:15:00.000000" > "$REPO.transactions"
# A Borg that has archives ($REPO, in UTC), lists and deletes them, and with $MEANWHILE=N runs
# $scratch/meanwhile before its Nth list.
cat > "$scratch/says" <<'SAYS'
case "$1" in
    list)
        echo x >> "$REPO.lists"
        [ "$(wc -l < "$REPO.lists" | tr -d ' ')" != "${MEANWHILE:-0}" ] || python3 "$REPO.meanwhile"
        # As Borg does, in the zone of whoever asks, without saying which.
        python3 -c 'import datetime, json, os
r = json.load(open(os.environ["REPO"]))
for a in r["archives"]:
    t = datetime.datetime.fromisoformat(a["time"]).replace(tzinfo=datetime.timezone.utc)
    a["time"] = t.astimezone().replace(tzinfo=None).isoformat()
print(json.dumps(r))' ;;
    check) [ -z "${WRITES:-}" ] || echo "transaction 102" >> "$REPO.transactions"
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
if CHECK_FAILS=yes prune >/dev/null; then expect "a check that finds something stops it" stopped "went on"; fi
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
expect_lacks "before anything is final" "compact" "$(ran)"
expect_has "it says the way out" "take the server's key off" "$(cat "$scratch/said")"
again
SCP_FAILS=yes YAPP_PRUNE_YES=yes ./prune-backups.sh "$scratch/admin" --server-key-off >/dev/null 2>&1 < /dev/null || true
expect "with the server's key off it goes on without that file" "list list check list compact" "$(ran)"
if ./prune-backups.sh "$scratch/admin" --server-key-of >/dev/null 2>&1 < /dev/null; then expect "a misspelt option is refused" failed passed; fi
expect "it reads the repository's own file, with the admin key" \
    "scp|-q -P 23 -i $scratch/admin -o IdentitiesOnly=yes u1-sub1@u1.your-storagebox.de:./yapp-borg/transactions" \
    "$(sed 's/ [^ ]*|$//' "$REPO.scp")"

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
# Stopped half-way, what was to go is still there: that isn't news.
settled
FAKE_EXIT_borg=0 CHECK_FAILS=yes prune >/dev/null || true
cp "$scratch/settled/repo.json" "$REPO"; again
expect_lacks "a clearing that stopped can be run again" "ODD" "$(prune)"

# An odd one is taken away by itself, and only an odd one.
remove() { ./prune-backups.sh "$scratch/admin" --remove "$1" 2>&1; }
id_of() { python3 -c 'import json, os, sys
print([a["id"][:8] for a in json.load(open(os.environ["REPO"]))["archives"]][int(sys.argv[1])])' "$1"; }
settled
change 'add(3, "--force x\x1b[2K")'
echo "prune anyway" | ./prune-backups.sh "$scratch/admin" >/dev/null 2>&1
odd_id=$(id_of -1) good_id=$(id_of 0)
again
echo no | remove "$odd_id" >/dev/null || true
echo yes | remove "$good_id" >/dev/null || true
echo yes | remove "" >/dev/null || true
expect "nothing goes without a yes, nor a good one, nor without an id" "list list list" "$(ran)"
before=$(count)
# A name that goes on after a NUL byte would reach Borg as the name before it.
good=$(python3 -c 'import json, os; print(json.load(open(os.environ["REPO"]))["archives"][0]["name"])')
change "add(2, '$good' + chr(0) + 'x'); add(4, 'l' * 70 + ' the end')"
nul_id=$(id_of -2) long_id=$(id_of -1)
said=$(echo yes | remove "$nul_id" || true)
expect_has "a name with a NUL byte is refused, with what to do" "borg delete --glob-archives" "$said"
expect "and nothing goes" $((before + 2)) "$(count)"
real_python=$(command -v python3)
cat > "$scratch/bin/python3" <<PYTHON
#!/usr/bin/env bash
case "\$*" in *"prune-look.py pick"*) printf '%s\0x\0' "$good" ;; *) exec "$real_python" "\$@" ;; esac
PYTHON
chmod +x "$scratch/bin/python3"
said=$(echo yes | remove "$nul_id" || true)
rm "$scratch/bin/python3"
expect "nor if only the shell notices" $((before + 2)) "$(count)"
expect_has "a long name is shown to its end" "the end'" "$(echo no | remove "$long_id" || true)"
change "del r['archives'][-2:]"
said=$(echo yes | remove "$odd_id")
expect_has "it shows which" "'--force x\x1b[2K'" "$said"
expect "one goes" $((before - 1)) "$(count)"
expect_lacks "and the next clearing has nothing odd" "ODD" "$(prune)"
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
