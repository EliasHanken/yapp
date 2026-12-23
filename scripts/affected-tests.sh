#!/usr/bin/env bash
# Which tests a change can break: reads the changed files (one a line, from the
# repository's root) and prints the arguments that make `cargo test --workspace` run
# them. CI uses it for pull requests; what's on main always runs everything.
#
#   git diff --name-only origin/main... | scripts/affected-tests.sh
#
# Prints nothing, so everything runs, unless every file is documentation or belongs to a
# crate. Cargo.lock, .cargo, third_party, scripts, workflows and whatever else is outside
# the crates can change any of them.
#
# Otherwise it leaves out integration tests (tests/) of crates that neither changed nor
# depend, however indirectly, on one that did; dev-dependencies count, so a change to the
# server still runs the client's tests against it. Unit tests always run, all of them:
# they take seconds, and cargo can't pick them by crate without building the
# dependencies again (`-p` resolves their features differently than `--workspace`).
set -euo pipefail
cd "$(dirname "$0")/.."

files="$(cat)"
# One stream, not arguments or extra files: Windows' jq takes neither long nor from bash.
{ cargo metadata --format-version 1 --no-deps --locked && jq -Rs . <<<"$files"; } | jq -rs '
    (.[0].workspace_root | gsub("\\\\"; "/")) as $root
    | [.[0].packages[] | {
        name,
        dir: (.manifest_path | gsub("\\\\"; "/") | ltrimstr($root + "/") | rtrimstr("Cargo.toml")),
        uses: [.dependencies[].name],
        tests: [.targets[] | select(.kind == ["test"]) | .name]
      }] as $crates
    # The crate each changed file is in; none for a file outside them all.
    | [.[1] | split("\n")[] | select(. != "")
        | select((startswith("docs/") or test("^[^/]*\\.md$")) | not)
        | . as $file | [$crates[] | .dir as $dir | select($file | startswith($dir)) | .name]] as $owners
    | def and_dependents:
        . as $known
        | ([$crates[] | select(any(.uses[]; IN($known[]))) | .name] + $known | unique)
        | if . == $known then . else and_dependents end;
    if $owners == [] or any($owners[]; . == []) then empty
    else ($owners | add | unique | and_dependents) as $affected
        | "--lib", "--bins",
          ([$crates[] | select(.name | IN($affected[])) | .tests[]] | unique[] | "--test", .)
    end' | tr -d '\r'
