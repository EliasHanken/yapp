#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Deploys a server release built by CI (.github/workflows/server-release.yml) on the
# public server (ADR-0017 §6). Run as root on the server:
#
#   sudo deployment/hetzner/box/deploy.sh server-v0.0.2 <sha256 from the release's CI run>
#
# The expected SHA-256 comes from you, copied from the CI run's summary, not from the
# same place as the download: a file swapped on the release page fails the check.
#
# Order: download, check, unpack as root's, back up, switch (binary and unit), restart, check /healthz. Migrations only go
# forward, so if the new release fails after migrating, rolling back means restoring the
# backup taken here (README, "Rollback"). The previous release stays in
# /opt/yapp/releases for box/rollback.sh.
set -euo pipefail

tag=${1:?usage: box/deploy.sh TAG SHA256}
want=${2:?usage: box/deploy.sh TAG SHA256}
[ "$(id -u)" = 0 ] || { echo "run as root (sudo)" >&2; exit 1; }
[[ $tag =~ ^server-v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || {
    echo "a tag looks like server-v0.0.2" >&2; exit 1; }
[[ $want =~ ^[0-9a-f]{64}$ ]] || { echo "the SHA-256 is 64 hex characters" >&2; exit 1; }

repo=${YAPP_RELEASE_REPO:-EliasHanken/yapp}
releases=${YAPP_RELEASES:-/opt/yapp/releases}
arch=$(uname -m)
asset="yapp-server-${tag#server-v}-$arch-linux.tar.gz"
dest="$releases/$tag"
current=$(readlink /opt/yapp/current 2>/dev/null || true)
tmp='' new_backup=''
trap 'rm -rf ${tmp:+"$tmp"} ${new_backup:+"$new_backup"}' EXIT

if [ -d "$dest" ]; then
    # Already here from an earlier run: only if it was unpacked from the same bytes.
    [ "$(cat "$dest/.sha256" 2>/dev/null || true)" = "$want" ] || {
        echo "$dest exists but wasn't unpacked from $want: remove it, or check the SHA-256" >&2
        exit 1; }
else
    # Unpacked next to its final place and moved in only when complete, so a failed
    # run never leaves a half-unpacked release that a later run would trust.
    tmp=$(mktemp -d "$releases/.incoming.XXXXXX")
    echo "==> download $asset"
    curl -fsSL -o "$tmp/$asset" "https://github.com/$repo/releases/download/$tag/$asset"
    echo "$want  $tmp/$asset" | sha256sum -c --quiet \
        || { echo "checksum mismatch: not deploying" >&2; exit 1; }
    mkdir "$tmp/tree"
    # Root's files, whatever the archive says: root runs some of these scripts, so no
    # other user may own or write them (the CI runner's uid means someone else here).
    tar -C "$tmp/tree" --no-same-owner --no-same-permissions -xzf "$tmp/$asset"
    chown -R root:root "$tmp/tree"
    chmod -R u=rwX,go=rX "$tmp/tree"
    [ -x "$tmp/tree/yapp-server" ] || { echo "$asset has no yapp-server" >&2; exit 1; }
    echo "$want" > "$tmp/tree/.sha256"
    mv "$tmp/tree" "$dest"
fi

# Back up whenever the database has tables, whether or not the server is running, so a
# rollback never restores an older copy. A failed backup stops the deploy.
tables=$(runuser -u postgres -- psql -d yapp -tAc \
    "SELECT count(*) FROM information_schema.tables WHERE table_schema = 'public'")
if [ -n "$current" ] && [ "$current" = "$dest" ]; then
    # Deploying the release that is already current (after a failed start, say): the
    # database may already be migrated, so a backup now would hold the new schema.
    # The backup from before it, made under the previous release, is kept as it is.
    echo "==> $tag is already current: keeping the existing pre-deploy backup"
elif [ "$tables" != 0 ]; then
    stamp=$(date -u +%Y%m%dT%H%M%SZ)
    under=${current:+$(basename "$current")}
    under=${under:-none}
    [[ $under =~ ^(none|server-v[0-9A-Za-z.-]+)$ ]] || { echo "odd release name: $under" >&2; exit 1; }
    echo "==> backup before deploying ($stamp, made under $under)"
    # A plain local copy on this server (the database is here anyway): what a rollback
    # across a migration restores. Kept per release, in $predeploy/<release it was made
    # under>; box/rollback.sh restores only the one named for the release it goes back
    # to. The old copy stays until the new one is complete.
    #
    # In root's directory, which the server's process can't see or write (T50): root
    # never deletes or writes where `yapp` could plant a link. The backup itself runs as
    # `yapp-backup` (read-only database role, uploads through its group) in a fresh
    # directory, which becomes root's, with no links in it, before root writes there.
    # shellcheck source=predeploy.sh
    . "$(dirname "$0")/predeploy.sh"
    predeploy_dir_is_roots
    # Left over from an interrupted run: never a finished backup.
    find "$predeploy" -mindepth 1 -maxdepth 1 -name '.new.*' -exec rm -rf -- {} +
    new_backup=$(mktemp -d "$predeploy/.new.XXXXXX")
    chown yapp-backup:yapp-backup "$new_backup"
    scripts=${current:-$dest}/scripts
    (cd / && runuser -u yapp-backup -- env DATABASE_URL='postgres:///yapp?host=/var/run/postgresql' \
        YAPP_DATA_DIR=/var/lib/yapp/data "$scripts/backup.sh" "$new_backup/backup")
    chown -R root:root "$new_backup"
    chmod -R go-rwx "$new_backup"
    predeploy_has_no_links "$new_backup"
    printf '%s\n' "$under" | install -o root -g root -m 0600 /dev/stdin "$new_backup/RELEASE"
    printf '%s\n' "$stamp" | install -o root -g root -m 0600 /dev/stdin "$new_backup/MADE"
    # Complete: it replaces the old copy for the same release.
    rm -rf -- "${predeploy:?}/$under"
    mv "$new_backup" "$predeploy/$under"
    new_backup=''
    # Which migration the copy ends with, beside it: that stays when the copy goes after 14
    # days (clean-old.sh), so going back can still tell whether the database changed since.
    if newest=$(runuser -u postgres -- psql -d yapp -tAc 'SELECT max(version) FROM _sqlx_migrations WHERE success'); then
        # Not with `install /dev/stdin`: Ubuntu 26.04's fails on that when the file is there already.
        (umask 077 && printf '%s\n' "$newest" > "$predeploy/$under.migration")
    fi
    # Keep the copies a rollback could still use: this one, and the previous release's.
    keep_previous=$(basename "$(readlink /opt/yapp/previous 2>/dev/null || echo none)")
    find "$predeploy" -mindepth 1 -maxdepth 1 ! -name "$under" ! -name "$keep_previous" \
        ! -name "$under.migration" ! -name "$keep_previous.migration" -exec rm -rf -- {} +
fi

# shellcheck source=unit.sh
. "$(dirname "$0")/unit.sh"
echo "==> switch to $tag"
install_server_unit "$dest"
install_bots_unit "$dest"
[ -n "$current" ] && [ "$current" != "$dest" ] && ln -sfn "$current" /opt/yapp/previous
ln -sfn "$dest" /opt/yapp/current
ln -sfn /opt/yapp/current/yapp-server /usr/local/bin/yapp-server
systemctl restart yapp-server

echo "==> health"
for _ in $(seq 1 30); do
    if curl -fsS --max-time 2 http://127.0.0.1:7171/healthz >/dev/null 2>&1; then
        echo "deployed $tag; previous: ${current:-none}"
        exit 0
    fi
    sleep 1
done
echo "the server didn't answer /healthz in 30 s. See: journalctl -u yapp-server -n 100" >&2
echo "To go back: sudo deployment/hetzner/box/rollback.sh (README, \"Rollback\")" >&2
exit 1
