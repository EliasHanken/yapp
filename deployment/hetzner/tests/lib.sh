# shellcheck shell=bash disable=SC2034  # fail, calls and scratch are read by the tests that source this
# Shared by the offline tests: a scratch directory, fake commands that record how they
# were called, and `expect`.
set -euo pipefail
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
fail=0
calls="$scratch/calls"
: > "$calls"
mkdir "$scratch/bin"
# fake NAME: a command on PATH that appends its name, arguments and the Borg variables
# it was given to $calls, and exits with $FAKE_EXIT_<NAME> (default 0).
fake() {
    cat > "$scratch/bin/$1" <<FAKE
#!/usr/bin/env bash
printf '%s|%s|rsh=%s|remote=%s|pass=%s\n' "$1" "\$*" "\${BORG_RSH:-}" "\${BORG_REMOTE_PATH:-}" "\${BORG_PASSCOMMAND:-}" >> "$calls"
exit "\${FAKE_EXIT_$1:-0}"
FAKE
    chmod +x "$scratch/bin/$1"
}
export PATH="$scratch/bin:$PATH"
expect() { # what, expected, actual
    if [ "$2" != "$3" ]; then
        printf 'FAIL %s\n  expected: %s\n  actual:   %s\n' "$1" "$2" "$3"
        fail=1
    fi
}
expect_has() { # what, needle, haystack
    case "$3" in *"$2"*) ;; *) printf 'FAIL %s\n  missing: %s\n  in: %s\n' "$1" "$2" "$3"; fail=1 ;; esac
}
expect_lacks() { # what, needle, haystack
    case "$3" in *"$2"*) printf 'FAIL %s\n  found: %s\n' "$1" "$2"; fail=1 ;; esac
}
key() { # a made-up ed25519 public key with this body
    echo "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI$1 $2"
}
