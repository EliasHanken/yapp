#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Offline tests for box/predeploy.sh: root only writes where nobody else could plant a link.
cd "$(dirname "$0")/.." || exit 1
# shellcheck source=lib.sh
. tests/lib.sh
real=$(cd -P "$scratch" && pwd -P)     # macOS's /var and /tmp are links themselves
YAPP_PREDEPLOY_OWNERS="0 $(id -u)"; export YAPP_PREDEPLOY_OWNERS
check() { # dir -> "ok" or "refused"
    (YAPP_PREDEPLOY="$1"; . box/predeploy.sh; predeploy_dir_is_roots) >/dev/null 2>&1 \
        && echo ok || echo refused
}
links() { # dir -> "ok" or "refused"
    (. box/predeploy.sh; predeploy_has_no_links "$1") >/dev/null 2>&1 && echo ok || echo refused
}

mkdir -m 0711 "$real/predeploy"
expect "a real directory of ours" ok "$(check "$real/predeploy")"
ln -s "$real/predeploy" "$real/link"
expect "a link to it" refused "$(check "$real/link")"
mkdir -m 0755 "$real/open"; chmod 0777 "$real/open"; mkdir -m 0711 "$real/open/predeploy"
expect "under a directory anyone may write" refused "$(check "$real/open/predeploy")"
expect "a missing directory" refused "$(check "$real/missing")"
expect "someone else's" refused "$(YAPP_PREDEPLOY_OWNERS=12345678 check "$real/predeploy")"

mkdir -p "$real/predeploy/b/backup"; echo x > "$real/predeploy/b/backup/db.dump"
expect "plain files" ok "$(links "$real/predeploy/b")"
ln -s /etc/passwd "$real/predeploy/b/backup/files.tar.gz"
expect "a planted link" refused "$(links "$real/predeploy/b")"

[ "$fail" = 0 ] && echo "pre-deploy directory: ok"
exit "$fail"
