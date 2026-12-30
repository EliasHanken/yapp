#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Offline tests for box/clean-old.sh: what is 14 days old goes, and nothing else.
cd "$(dirname "$0")/.." || exit 1
# shellcheck source=lib.sh
. tests/lib.sh
# Says what it was asked to lock: the folder behind descriptor 9.
cat > "$scratch/bin/flock" <<'FLOCK'
#!/usr/bin/env bash
python3 -c 'import os; s = os.fstat(9); print(oct(s.st_mode), s.st_ino)' > "$LOCKED"
exit "${FAKE_EXIT_flock:-0}"
FLOCK
chmod +x "$scratch/bin/flock"
export LOCKED="$scratch/locked" YAPP_CLEAN_LOCK="$scratch/lock"
real=$(cd -P "$scratch" && pwd -P)     # macOS's /var and /tmp are links themselves
YAPP_PREDEPLOY_OWNERS="0 $(id -u)"
export YAPP_PREDEPLOY_OWNERS YAPP_PREDEPLOY="$real/predeploy" YAPP_LOGS="$real/log" YAPP_CLEAN_LOGS=yes
aged() { # days, path: that long ago it was last written
    python3 -c 'import os, sys, time
t = time.time() - float(sys.argv[1]) * 86400
os.utime(sys.argv[2], (t, t))' "$1" "$2"
}
mkdir -p "$YAPP_LOGS/postgresql" "$YAPP_LOGS/caddy"
mkdir -m 0711 "$YAPP_PREDEPLOY"
for days in 13.9 14.1; do
    for file in syslog.$days auth.log.$days dpkg.log.$days postgresql/main.log.$days caddy/yapp.log.$days; do
        echo x > "$YAPP_LOGS/$file"
        aged $days "$YAPP_LOGS/$file"
    done
    mkdir -p "$YAPP_PREDEPLOY/server-v$days/backup"
    echo x > "$YAPP_PREDEPLOY/server-v$days/backup/db.dump"
    # Its files' times say nothing: only when the copy was made does.
    aged 1 "$YAPP_PREDEPLOY/server-v$days/backup/db.dump"
    aged $days "$YAPP_PREDEPLOY/server-v$days"
    echo 112 > "$YAPP_PREDEPLOY/server-v$days.migration"
    aged $days "$YAPP_PREDEPLOY/server-v$days.migration"
done
left() { (cd "$real" && find log predeploy -type f | sort | tr '\n' ' '); }
logs() { left | tr ' ' '\n' | grep -c '^log/'; }
before=$(left)
if FAKE_EXIT_flock=1 box/clean-old.sh > "$scratch/said" 2>&1; then expect "a run that can't have its turn fails" failed passed; fi
expect "and deletes nothing" "$before" "$(left)"
expect_has "and says so" "nothing was deleted" "$(cat "$scratch/said")"
expect "the lock is a folder nobody else can open" \
    "$(python3 -c 'import os, sys
print("0o40700", os.stat(sys.argv[1]).st_ino if os.path.exists(sys.argv[1]) else "missing")' "$YAPP_CLEAN_LOCK")" "$(cat "$LOCKED")"
YAPP_CLEAN_LOGS='' box/clean-old.sh > "$scratch/said"
expect "the machine's logs stay unless asked for" 10 "$(logs)"
expect_has "it says what it deleted" "server-v14.1" "$(cat "$scratch/said")"
# caddy/ and dpkg.log aren't this script's, and a copy's migration outlives it.
want="log/auth.log.13.9 log/caddy/yapp.log.13.9 log/caddy/yapp.log.14.1 log/dpkg.log.13.9 \
log/dpkg.log.14.1 log/postgresql/main.log.13.9 log/syslog.13.9 predeploy/server-v13.9.migration predeploy/server-v13.9/backup/db.dump \
predeploy/server-v14.1.migration "
box/clean-old.sh >/dev/null
expect "what was written 14 days ago goes" "$want" "$(left)"
expect "a second time there's nothing to do" "" "$(box/clean-old.sh)"
expect "and nothing more goes" "$want" "$(left)"

aged 20 "$YAPP_PREDEPLOY/server-v13.9"
chmod 0777 "$YAPP_PREDEPLOY"
if box/clean-old.sh >/dev/null 2>&1; then expect "copies where anyone may write are refused" refused ran; fi
expect "and stay" "$want" "$(left)"
chmod 0711 "$YAPP_PREDEPLOY"

[ "$fail" = 0 ] && echo "clean-old: ok"
exit "$fail"
