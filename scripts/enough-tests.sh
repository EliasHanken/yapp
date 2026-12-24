#!/usr/bin/env bash
# Fails unless a library's own tests are in what `cargo test` runs, and are as many as they
# should be: a run that finds none passes too, for instance after they moved to another target.
#
#   scripts/enough-tests.sh <library> <at least> <cargo test's arguments…>
#   scripts/enough-tests.sh yapp_gpui 2000 -p yapp-gpui --lib
#
# With the arguments of a build that's done, it builds nothing more.
set -euo pipefail
cd "$(dirname "$0")/.."

[ $# -ge 3 ] || { echo "usage: scripts/enough-tests.sh <library> <at least> <cargo test's arguments…>" >&2; exit 2; }
library=$1 least=$2
shift 2
# Windows' jq ends lines its own way.
program=$(cargo test "$@" --no-run --message-format=json | tr -d '\r' | jq -r --arg name "$library" '
    select(.reason == "compiler-artifact" and .profile.test and .target.name == $name
        and any(.target.kind[]; . == "lib")) | .executable' | tr -d '\r')
[ -n "$program" ] || { echo "enough-tests.sh: $library's tests aren't among these" >&2; exit 1; }
found=$("$program" --list --format terse | tr -d '\r' | grep -c ': test$' || true)
echo "$library: $found tests, at least $least wanted"
[ "$found" -ge "$least" ] || { echo "enough-tests.sh: too few. If they were taken out on purpose, lower the number where this is called" >&2; exit 1; }
