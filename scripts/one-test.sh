#!/usr/bin/env bash
# Runs one file of the server's or the client's tests as a small program of its own: after a
# change it answers in seconds, where the program with every file takes the better part of a
# minute to build. For while you work. What counts is the whole program, which CI runs.
#
#   scripts/one-test.sh server custom_emoji                 # apps/server/tests/custom_emoji.rs
#   scripts/one-test.sh client inbox mentions_inbox         # two files of crates/client-core/tests
#   scripts/one-test.sh server doing -- away --nocapture    # what follows -- is for the tests
#   scripts/one-test.sh server --list                       # the files there are
#
# A file that uses another one gets it too. One that is a program already (a [[test]] in
# Cargo.toml) is run as that. Docker has to run: without a DATABASE_URL of yours the tests get a
# Postgres for this folder alone (scripts/test-postgres.sh).
set -euo pipefail
cd "$(dirname "$0")/.."

usage() { sed -n '6,9s/^# *//p' "$0" >&2; exit 2; }
[ $# -ge 2 ] || usage
asked=("$@")
case "$1" in
    server) package=yapp-server dir=apps/server ;;
    client) package=yapp-client-core dir=crates/client-core ;;
    *) usage ;;
esac
shift

if [ "$1" = --list ]; then
    for file in "$dir"/tests/*.rs; do name=$(basename "$file" .rs); [ "$name" = all ] || echo "$name"; done
    exit
fi

files=()
while [ $# -gt 0 ] && [ "$1" != -- ]; do
    name=${1%.rs} name=${name##*/}
    if [ "$name" = all ] || [ ! -f "$dir/tests/$name.rs" ]; then
        echo "one-test.sh: there is no $dir/tests/$name.rs (--list shows what there is)" >&2
        exit 2
    fi
    files+=("$name")
    shift
done
[ ${#files[@]} -gt 0 ] || usage
[ $# -eq 0 ] || shift # the --
[ -n "${DATABASE_URL:-}" ] || exec scripts/test-postgres.sh scripts/one-test.sh "${asked[@]}"

own_program() { tr -d '\r' <"$dir/Cargo.toml" | grep -x "path = \"tests/$1.rs\"" >/dev/null; }
# A folder's path as the compiler takes it: C:/dev/yapp where Git Bash says /c/dev/yapp.
path() { (cd "$1" && { pwd -W 2>/dev/null || pwd; }); }

# The files that go in, each once, with those they name as `super::other::`.
together=()
add() {
    local other
    case " ${together[*]-} " in *" $1 "*) return ;; esac
    together+=("$1")
    # shellcheck disable=SC2013 # each is one word
    for other in $(grep -ohE 'super::[a-z_0-9]+' "$dir/tests/$1.rs" | sed 's/super:://' | sort -u); do
        if [ -f "$dir/tests/$other.rs" ] && ! grep -qE "^ *(pub )?mod $other\b" "$dir/tests/$1.rs"; then
            add "$other"
        fi
    done
}
failed=0
for name in "${files[@]}"; do
    if own_program "$name"; then
        cargo test -p "$package" --test "$name" -- "$@" || failed=1
    else
        add "$name"
    fi
done

if [ ${#together[@]} -gt 0 ]; then
    lists="${CARGO_TARGET_DIR:-$PWD/target}/one-test"
    mkdir -p "$lists"
    lists=$(path "$lists") here=$(path .)
    # A list for each choice of files. Cargo builds again when its name or what's in it
    # changes, and it isn't written when it's the same, or everything would count as changed.
    list="$lists/$package-$(printf '%s+' "${together[@]}" | cksum | cut -d' ' -f1).rs"
    # The folder is in the name, as sqlx calls a test's database after the test's whole name:
    # the same test run from two folders at once would take the other one's away.
    text="#[path = \"$here/$dir/tests\"]
mod in_$(printf '%s' "$here" | cksum | cut -d' ' -f1) {
$(printf '    mod %s;\n' "${together[@]}")
}"
    [ "$(cat "$list" 2>/dev/null)" = "$text" ] || printf '%s\n' "$text" >"$list"
    YAPP_ONE_TEST="$list" cargo test -p "$package" --test one -- "$@" || failed=1
fi
exit $failed
