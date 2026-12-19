#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Offline tests for scripts/backup.sh as the pre-deploy backup uses it: uploads still
# arriving (objects/incoming, storage.rs) and the two-step key stay out, GNU tar's
# "file changed" (exit 1) is a warning, and its errors (2) fail the backup.
cd "$(dirname "$0")/.." || exit 1
# shellcheck source=lib.sh
. tests/lib.sh
backup=$(cd ../.. && pwd)/scripts/backup.sh
fake pg_dump
data="$scratch/data"
mkdir -p "$data/objects/ab" "$data/objects/incoming"
echo kept > "$data/objects/ab/cdef"; echo arriving > "$data/objects/incoming/x.part"
echo key > "$data/two-factor.key"
run() { DATABASE_URL=postgres:///test YAPP_DATA_DIR="$data" "$backup" "$1"; }

run "$scratch/b1" >/dev/null
listing=$(tar -tzf "$scratch/b1/files.tar.gz")
expect_has "uploads are kept" "objects/ab/cdef" "$listing"
expect_lacks "uploads still arriving are left out" "incoming" "$listing"
expect_lacks "the two-step key is left out" "two-factor.key" "$listing"

# A tar that says it's GNU's, writes its archive, and exits with $FAKE_TAR_RC.
cat > "$scratch/bin/tar" <<'FAKE'
#!/usr/bin/env bash
[ "$1" = --version ] && { echo "tar (GNU tar) 1.35"; exit 0; }
while [ $# -gt 0 ]; do [ "$1" = -czf ] && : > "$2"; shift; done
exit "${FAKE_TAR_RC:-0}"
FAKE
chmod +x "$scratch/bin/tar"
if ! FAKE_TAR_RC=1 run "$scratch/b2" >/dev/null 2>&1; then expect "a changed file only warns" kept failed; fi
if FAKE_TAR_RC=2 run "$scratch/b3" >/dev/null 2>&1; then expect "a tar error fails the backup" failed kept; fi

[ "$fail" = 0 ] && echo "scripts/backup.sh: ok"
exit "$fail"
