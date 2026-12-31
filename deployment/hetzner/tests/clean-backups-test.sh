#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Offline tests for scripts/clean-backups.sh: old ones go, but never while none is fresh.
cd "$(dirname "$0")/.." || exit 1
# shellcheck source=lib.sh
. tests/lib.sh
clean=$(cd ../.. && pwd)/scripts/clean-backups.sh
dir="$scratch/backups"
sums() { (cd "$dir/$1" && shasum -a 256 db.dump files.tar.gz > SHA256SUMS); }    # as backup.sh does
backup() { # name, days old
    mkdir -p "$dir/$1"
    echo "dump $1" > "$dir/$1/db.dump"; echo "files $1" > "$dir/$1/files.tar.gz"
    sums "$1"; aged "$1" "$2"
}
aged() { python3 -c 'import os, sys, time
t = time.time() - float(sys.argv[2]) * 86400
for f in os.listdir(sys.argv[1]): os.utime(os.path.join(sys.argv[1], f), (t, t))' "$dir/$1" "$2"; }
export LC_ALL=C      # one order everywhere
left() { (cd "$dir" && printf '%s ' *); }
refused() { # what: with these, nothing goes
    if "$clean" "$dir" >"$scratch/said" 2>&1; then expect "$1: it says so" failed passed; fi
    expect_has "$1: and why" "nothing deleted" "$(cat "$scratch/said")"
    expect "$1: nothing goes" "kept last old tonight unfinished " "$(left)"
}
backup old 70.1; backup kept 69.9; backup last 3.1
backup unfinished 80; rm "$dir/unfinished/files.tar.gz" "$dir/unfinished/SHA256SUMS"

# What may lie there after a night that went wrong, none of it a backup to rely on.
backup tonight 0.1; rm "$dir/tonight/SHA256SUMS"; refused "still being made"
backup tonight 0.1; rm "$dir/tonight/db.dump" "$dir/tonight/files.tar.gz"; refused "only the checksums came yet"
backup tonight 0.1; rm "$dir/tonight/files.tar.gz"; refused "no files yet"
backup tonight 0.1; rm "$dir/tonight/files.tar.gz"
(cd "$dir/tonight" && shasum -a 256 db.dump > SHA256SUMS); refused "checksums that leave out what's missing"
backup tonight 0.1; echo half > "$dir/tonight/db.dump"; refused "a broken dump"
backup tonight 0.1; echo half > "$dir/tonight/files.tar.gz"; refused "broken files"
backup tonight 0.1; cp "$dir/last/SHA256SUMS" "$dir/tonight/"; refused "another one's checksums"
backup tonight -1; refused "a date ahead"

backup tonight 0.1
"$clean" "$dir" >/dev/null
expect "with a whole one from tonight, the old ones go" "kept last tonight " "$(left)"
"$clean" "$dir" 60 >/dev/null
expect "or those older than you say" "last tonight " "$(left)"

# Somebody's own folder stays as it is, and doesn't keep the next one.
backup a-project 90; echo mine > "$dir/a-project/notes"
backup broken-off 90
mkdir "$scratch/elsewhere"; echo x > "$scratch/elsewhere/db.dump"
ln -s "$scratch/elsewhere" "$dir/link"
python3 -c 'import os, sys; os.utime(sys.argv[1], (0, 0))' "$scratch/elsewhere/db.dump"
if "$clean" "$dir" >"$scratch/said" 2>&1; then expect "what stays too long is said" failed passed; fi
expect "one with something else in it stays, the next goes" "a-project last link tonight " "$(left)"
expect "all of it" "SHA256SUMS db.dump files.tar.gz notes " "$(cd "$dir/a-project" && printf '%s ' *)"
expect_has "it says which" "a-project" "$(cat "$scratch/said")"
expect "nothing goes through a link" "x" "$(cat "$scratch/elsewhere/db.dump")"
rm -r "$dir/a-project" "$dir/link"

# Nor is one whose name begins with a dot passed over in silence.
backup .hidden 90
if "$clean" "$dir" >"$scratch/said" 2>&1; then expect "a hidden one is said" failed passed; fi
expect_has "by its name" ".hidden" "$(cat "$scratch/said")"
expect "and stays" "yes" "$([ -s "$dir/.hidden/db.dump" ] && echo yes)"
rm -r "$dir/.hidden"

# A folder is found by its dump, so that goes last: what's left half-way is found again.
backup half-way 90
mkdir "$scratch/broken"
cat > "$scratch/broken/rm" <<'RM'
#!/usr/bin/env bash
# As the real one: what it can't delete stays, the rest goes.
rc=0
for file in "${@:3}"; do case $file in */files.tar.gz) rc=1 ;; *) /bin/rm -f -- "$file" ;; esac; done
exit "$rc"
RM
chmod +x "$scratch/broken/rm"
PATH="$scratch/broken:$PATH" "$clean" "$dir" >/dev/null 2>&1 || true
"$clean" "$dir" >/dev/null
expect "what was left half-way goes the next time" "last tonight " "$(left)"

# A name with a line break is one name. `rm` only writes down what it's asked to delete, one
# argument in brackets each: a script that gets this wrong must not delete anything here.
mkdir "$scratch/noted"
cat > "$scratch/noted/rm" <<'RM'
#!/usr/bin/env bash
printf '[%s]' "$@" >> "$NOTES"
RM
chmod +x "$scratch/noted/rm"
export NOTES="$scratch/notes"
backup $'broken\nname' 80
(cd "$scratch" && PATH="$scratch/noted:$PATH" "$clean" "$dir" >/dev/null 2>&1) || true
b=$'./broken\nname'
expect "a name with a line break is one name" "[-f][--][$b/files.tar.gz][$b/SHA256SUMS][-f][--][$b/db.dump]" "$(cat "$NOTES")"

if "$clean" "$dir" 0 >/dev/null 2>&1; then expect "0 days is refused" failed passed; fi
expect "and does nothing" $'broken\nname last tonight ' "$(left)"

[ "$fail" = 0 ] && echo "scripts/clean-backups.sh: ok"
exit "$fail"
