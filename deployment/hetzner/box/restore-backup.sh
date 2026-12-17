#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Restores a Borg archive from the Storage Box (threat model T49) into this server's
# EMPTY database and data directory: the restore rehearsal on a throwaway server, or a
# real restore onto a new one. Run as root, after box/setup.sh, with this server's
# backup credentials in /etc/yapp/backup (README, "Backups") and the server stopped:
#
#   sudo -u yapp-backup deployment/hetzner/box/borg.sh list --last 5
#   sudo deployment/hetzner/box/restore-backup.sh yapp-2026-12-17T0315
#
# Reading needs only this server's append-only key: append-only forbids deleting, not
# reading. The archive is unpacked as `yapp-backup`, reshaped into scripts/backup.sh's
# layout, and restored by scripts/restore.sh as `yapp`, so the checks for an empty
# database and data directory stay in one place.
set -euo pipefail

archive=${1:?usage: box/restore-backup.sh ARCHIVE (see: borg.sh list)}
[[ $archive =~ ^yapp-[0-9T-]+$ ]] || { echo "an archive is named like yapp-2026-12-17T0315" >&2; exit 1; }
[ "$(id -u)" = 0 ] || { echo "run as root (sudo)" >&2; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
# The running release's scripts, or (before the first deploy) the ones next to this one.
if [ -L /opt/yapp/current ]; then scripts=/opt/yapp/current/scripts
else scripts=$(cd "$here/../../.." && pwd)/scripts; fi
[ -f "$scripts/restore.sh" ] && [ -f "$scripts/lib/pg.sh" ] \
    || { echo "no scripts/restore.sh and lib/pg.sh at $scripts" >&2; exit 1; }
if systemctl is-active --quiet yapp-server; then
    echo "stop the server first: systemctl stop yapp-server" >&2
    exit 1
fi

# Not under /var/lib/yapp-backup (0700): `yapp` must reach the reshaped copy below.
tmp=$(mktemp -d /var/tmp/yapp-restore.XXXXXX)
trap 'rm -rf "$tmp"' EXIT
chown yapp-backup:yapp-backup "$tmp"
echo "==> extract $archive"
(cd "$tmp" && runuser -u yapp-backup -- "$here/borg.sh" extract "::$archive")
[ -f "$tmp/db.dump" ] && [ -d "$tmp/var/lib/yapp/data" ] \
    || { echo "$archive doesn't hold db.dump and var/lib/yapp/data" >&2; exit 1; }

# scripts/backup.sh's layout: db.dump, files.tar.gz, SHA256SUMS. Borg already checked
# every chunk it read; these sums are only for restore.sh's own check.
layout="$tmp/layout"
mkdir "$layout"
mv "$tmp/db.dump" "$layout/db.dump"
tar -C "$tmp/var/lib/yapp/data" -czf "$layout/files.tar.gz" .
(cd "$layout" && sha256sum db.dump files.tar.gz > SHA256SUMS)
chown -R yapp:yapp "$layout"
# restore.sh runs as `yapp`, from a root-owned copy it can read wherever the original is.
install -d -m 0755 "$tmp/scripts" "$tmp/scripts/lib"
install -m 0755 "$scripts/restore.sh" "$tmp/scripts/restore.sh"
install -m 0644 "$scripts/lib/pg.sh" "$tmp/scripts/lib/pg.sh"
chmod 0711 "$tmp"      # `yapp` may pass through to $layout and scripts, not list the rest

echo "==> restore"
runuser -u yapp -- env DATABASE_URL='postgres:///yapp?host=/var/run/postgresql' \
    YAPP_DATA_DIR=/var/lib/yapp/data "$tmp/scripts/restore.sh" "$layout"
# The backup user reads the data directory through its group (box/setup.sh).
chgrp -R yapp-backup /var/lib/yapp/data
chmod -R g+rX,g-w,o-rwx /var/lib/yapp/data
find /var/lib/yapp/data -type d -exec chmod g+s {} +
echo "restored $archive. Start the server: systemctl start yapp-server"
