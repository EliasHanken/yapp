#!/usr/bin/env bash
# Deploys a server release built by CI (.github/workflows/server-release.yml) on the
# public server (ADR-0017 §6). Run as root on the server:
#
#   sudo deployment/hetzner/box/deploy.sh server-v0.0.2 <sha256 from the release's CI run>
#
# The expected SHA-256 comes from you, copied from the CI run's summary, not from the
# same place as the download: a file swapped on the release page fails the check.
#
# Order: download, check, back up, switch, restart, check /healthz. Migrations only go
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
arch=$(uname -m)
asset="yapp-server-${tag#server-v}-$arch-linux.tar.gz"
dest="/opt/yapp/releases/$tag"
current=$(readlink /opt/yapp/current 2>/dev/null || true)

if [ ! -d "$dest" ]; then
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    echo "==> download $asset"
    curl -fsSL -o "$tmp/$asset" "https://github.com/$repo/releases/download/$tag/$asset"
    echo "$want  $tmp/$asset" | sha256sum -c --quiet \
        || { echo "checksum mismatch: not deploying" >&2; exit 1; }
    install -d -m 0755 "$dest"
    tar -C "$dest" -xzf "$tmp/$asset"
fi

if [ -n "$current" ] && systemctl is-active --quiet yapp-server; then
    stamp=$(date -u +%Y%m%dT%H%M%SZ)
    echo "==> backup before deploying ($stamp)"
    # A plain local copy on this server (the database is here anyway), kept until the
    # next deploy: what a rollback across a migration restores.
    rm -rf /var/lib/yapp-backup/pre-deploy-*
    runuser -u yapp -- env DATABASE_URL='postgres:///yapp?host=/var/run/postgresql' \
        YAPP_DATA_DIR=/var/lib/yapp/data \
        "$current/scripts/backup.sh" "/var/lib/yapp-backup/pre-deploy-$stamp"
fi

echo "==> switch to $tag"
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
