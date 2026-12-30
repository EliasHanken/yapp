#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Offline tests for scripts/clean-backups.sh: old ones go, but never while none is fresh.
cd "$(dirname "$0")/.." || exit 1
# shellcheck source=lib.sh
. tests/lib.sh
clean=$(cd ../.. && pwd)/scripts/clean-backups.sh
dir="$scratch/backups"
backup() { # name, days old, "unfinished" if so
    mkdir -p "$dir/$1"
    echo x > "$dir/$1/db.dump"
    : > "$dir/$1/SHA256SUMS"          # as backup.sh has it while it still counts
    [ "${3:-}" = unfinished ] || echo sums > "$dir/$1/SHA256SUMS"
    python3 -c 'import os, sys, time
t = time.time() - float(sys.argv[1]) * 86400
for p in sys.argv[2:]: os.utime(p, (t, t))' "$2" "$dir/$1/db.dump" "$dir/$1/SHA256SUMS" "$dir/$1"
}
left() { (cd "$dir" && printf '%s ' *); }
backup old 70.1; backup stopped-half-way 80 unfinished; backup kept 69.9
mkdir "$dir/mine"; echo x > "$dir/mine/notes"
backup last 3.1; backup tonight 0.1 unfinished
if "$clean" "$dir" >/dev/null 2>&1; then expect "the nightly backup stopped: it says so" failed passed; fi
expect "and nothing goes, the last good one least of all" "kept last mine old stopped-half-way tonight " "$(left)"
backup tonight 0.1
"$clean" "$dir" >/dev/null
expect "with a finished one from tonight, the old ones go" "kept last mine tonight " "$(left)"
"$clean" "$dir" 60 >/dev/null
expect "or those older than you say" "last mine tonight " "$(left)"
if "$clean" "$dir" 0 >/dev/null 2>&1; then expect "0 days is refused" failed passed; fi
expect "and does nothing" "last mine tonight " "$(left)"

[ "$fail" = 0 ] && echo "scripts/clean-backups.sh: ok"
exit "$fail"
