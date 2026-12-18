#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Offline tests for storagebox-authorized-keys.sh: servers append-only, the admin not.
cd "$(dirname "$0")/.." || exit 1
# shellcheck source=lib.sh
. tests/lib.sh
key admin founder > "$scratch/admin.pub"
key server1 yapp-1 > "$scratch/s1.pub"
key server2 yapp-restore > "$scratch/s2.pub"

out=$(./storagebox-authorized-keys.sh "$scratch/admin.pub" "$scratch/s1.pub" "$scratch/s2.pub")
expect "three lines" 3 "$(wc -l <<<"$out" | tr -d ' ')"
expect "a server is forced to append-only Borg" \
    "command=\"borg-1.2 serve --append-only --restrict-to-repository yapp-borg\",restrict $(key server1 yapp-1)" \
    "$(sed -n 1p <<<"$out")"
expect_has "every server" "--append-only --restrict-to-repository yapp-borg\",restrict $(key server2 yapp-restore)" "$out"
expect "the admin last, unrestricted" "$(key admin founder)" "$(sed -n 3p <<<"$out")"

if ./storagebox-authorized-keys.sh "$scratch/admin.pub" "$scratch/admin.pub" >/dev/null 2>&1; then
    expect "the admin key as a server key is refused" refused accepted
fi
echo "ssh-rsa AAAAB3 old" > "$scratch/rsa.pub"
if ./storagebox-authorized-keys.sh "$scratch/admin.pub" "$scratch/rsa.pub" >/dev/null 2>&1; then
    expect "only ed25519 keys" refused accepted
fi
if BORG_REMOTE='borg-1.2; rm -rf x' ./storagebox-authorized-keys.sh "$scratch/admin.pub" "$scratch/s1.pub" >/dev/null 2>&1; then
    expect "no shell in the forced command" refused accepted
fi

[ "$fail" = 0 ] && echo "authorized_keys: ok"
exit "$fail"
