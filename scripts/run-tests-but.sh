#!/usr/bin/env bash
# `cargo test` that builds everything it's asked for and runs all but some crates' tests:
#
#   scripts/run-tests-but.sh "<crate…>" <cargo test's arguments…>
#
# Naming the others to cargo instead would build their dependencies again
# (scripts/affected-tests.sh says why). Cargo starts each test program through this script,
# with the crate's name in CARGO_PKG_NAME. What's left out says so in the output.
set -euo pipefail

if [ "${1:-}" = --program ]; then
    case " $LEFT_OUT " in
        *" $CARGO_PKG_NAME "*) echo "left out: the change can't break the tests of $CARGO_PKG_NAME"; exit ;;
    esac
    shift
    exec "$@"
fi

[ $# -ge 2 ] || { echo "usage: scripts/run-tests-but.sh \"<crate…>\" <cargo test's arguments…>" >&2; exit 2; }
export LEFT_OUT=$1
shift
[ -n "${LEFT_OUT// /}" ] || exec cargo test "$@"
here="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")" bash=$BASH
# Cargo is a Windows program there.
if command -v cygpath >/dev/null; then here=$(cygpath -m "$here") bash=$(cygpath -m "$bash"); fi
exec cargo test --config "target.'cfg(all())'.runner = [\"$bash\", \"$here\", \"--program\"]" "$@"
