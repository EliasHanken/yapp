#!/usr/bin/env bash
# Which tests a change can break: reads the changed files (one a line, from the
# repository's root) and prints the arguments that make `cargo test --workspace` run
# them. CI uses it for pull requests; what's on main always runs everything.
#
#   git diff --name-only origin/main... | scripts/affected-tests.sh [part…]
#
# Every test, unless every file is documentation or belongs to a crate. Cargo.lock,
# .cargo, third_party, scripts, workflows and whatever else is outside the crates can
# change any of them. No files at all means every test too.
#
# Otherwise it leaves out integration tests (tests/) of crates that neither changed nor
# depend, however indirectly, on one that did; dev-dependencies count, so a change to the
# server still runs the client's tests against it. Unit tests are always built, all of them:
# cargo can't pick them by crate without building the dependencies again (`-p` resolves
# their features differently than `--workspace`). They also run, but for one crate's.
#
#   git diff --name-only origin/main... | scripts/affected-tests.sh --left-out
#
# prints the crates whose unit tests needn't run: the call engine's, by the same rule, as they
# take seven minutes. They read no file outside their crate. scripts/run-tests-but.sh leaves
# them out.
#
# CI runs the parts beside each other, each on a machine of its own:
#   media   the call engine's tests, and every library's unit tests: cargo can't pick
#           those by crate. Most of their time is the call engine's (its calls through
#           LiveKit) and the app's (yapp-gpui is a library)
#   server  the server's and the client's
#   app     every other crate's, and the programs' unit tests: a new crate is in here.
#           Without yapp-desktop: it only starts the app, and `--bins` would link all of it
#           again for no tests, whatever its Cargo.toml says
# Without a part it prints all three, and `--parts` prints their names. A part that prints nothing has nothing to run.
# Tests in documentation can't be named beside others: CI runs those in a step.
set -euo pipefail
cd "$(dirname "$0")/.."

all_parts=(media server app)
if [ "${1:-}" = --parts ]; then printf '%s\n' "${all_parts[@]}"; exit; fi
left_out=false
if [ "${1:-}" = --left-out ]; then left_out=true; shift; fi
[ $# -gt 0 ] || set -- "${all_parts[@]}"
for part in "$@"; do
    case " ${all_parts[*]} " in
        *" $part "*) ;;
        *) echo "affected-tests.sh: there is no part \"$part\"" >&2; exit 2 ;;
    esac
done

files="$(cat)"
# One stream, not arguments or extra files: Windows' jq takes neither long nor from bash.
{ cargo metadata --format-version 1 --no-deps --locked && jq -Rs . <<<"$files" && jq -Rs . <<<"$*" && echo $left_out; } | jq -rs '
    (.[0].workspace_root | gsub("\\\\"; "/")) as $root
    | (.[2] | rtrimstr("\n") | split(" ")) as $parts
    | [.[0].packages[] | {
        name,
        dir: (.manifest_path | gsub("\\\\"; "/") | ltrimstr($root + "/") | rtrimstr("Cargo.toml")),
        part: (if .name == "yapp-media-livekit" then "media"
               elif .name | IN("yapp-server", "yapp-client-core") then "server"
               else "app" end),
        uses: [.dependencies[].name],
        # Not those with `test = false`: scripts/one-test.sh builds them, for one file at a time.
        tests: [.targets[] | select(.kind == ["test"] and .test) | .name]
      }] as $crates
    # The crate each changed file is in; none for a file outside them all.
    | [.[1] | split("\n")[] | select(. != "")
        | select((startswith("docs/") or test("^[^/]*\\.md$")) | not)
        | . as $file | [$crates[] | .dir as $dir | select($file | startswith($dir)) | .name]] as $owners
    | def and_dependents:
        . as $known
        | ([$crates[] | select(any(.uses[]; IN($known[]))) | .name] + $known | unique)
        | if . == $known then . else and_dependents end;
    ($owners == [] or any($owners[]; . == [])) as $everything
    | (if $everything then [$crates[].name] else $owners | add | unique | and_dependents end) as $affected
    | if .[3] then "yapp-media-livekit" | select(IN($affected[]) | not) else
      (if any($parts[]; . == "media") then "--lib" else empty end),
      (if any($parts[]; . == "app") then "--bins", "--exclude", "yapp-desktop", (if $everything then "--examples" else empty end)
       else empty end),
      ([$crates[] | select((.name | IN($affected[])) and (.part | IN($parts[]))) | .tests[]]
        | unique[] | "--test", .) end' | tr -d '\r'
