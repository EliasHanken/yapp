#!/usr/bin/env bash
# For a job of the checks: which tests of these parts the changed files in $FILES can break
# (scripts/affected-tests.sh), as TESTS and LEFT_OUT for its later steps, and TESTS as its
# output. Empty means none.
#
#   scripts/tests-to-run.sh <part…>
set -euo pipefail
cd "$(dirname "$0")/.."

tests="$(scripts/affected-tests.sh "$@" <<<"$FILES" | xargs)"
# What makes a machine's database ready is a test program too.
if [ -n "$tests" ]; then tests="$tests --test new_databases"; fi
echo "TESTS=$tests" | tee -a "$GITHUB_ENV"
echo "LEFT_OUT=$(scripts/affected-tests.sh --left-out <<<"$FILES" | xargs)" | tee -a "$GITHUB_ENV"
echo "tests=$tests" >> "$GITHUB_OUTPUT"
