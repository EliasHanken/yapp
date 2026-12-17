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
# reading. Borg streams the archive as `yapp-backup` (`extract --stdout`, `export-tar`)
# straight into scripts/backup.sh's layout, in a directory only root writes: nothing
# from the archive ever lands as a path root would follow. scripts/restore.sh then
# restores it as `yapp`, so the checks for an empty database and data directory stay
# in one place.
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

# Root's alone (mktemp: 0700); `yapp` gets read access to layout/ and scripts/ below.
safe=$(mktemp -d /var/tmp/yapp-restore.XXXXXX)
trap 'rm -rf "$safe"' EXIT
layout="$safe/layout"
mkdir "$layout"
as_backup() { (cd / && runuser -u yapp-backup -- "$here/borg.sh" "$@"); }

echo "==> read $archive"
as_backup extract --stdout "::$archive" db.dump > "$layout/db.dump"
# The archive holds the uploads as var/lib/yapp/data/… (Borg drops the leading /).
as_backup export-tar --strip-components 4 "::$archive" - var/lib/yapp/data \
    | gzip > "$layout/files.tar.gz"
[ -s "$layout/db.dump" ] || { echo "$archive has no db.dump" >&2; exit 1; }
# Borg checked every chunk it read; these sums are only for restore.sh's own check.
(cd "$layout" && sha256sum db.dump files.tar.gz > SHA256SUMS)
chown root:yapp "$layout" "$layout"/*
chmod 0750 "$layout"
chmod 0640 "$layout"/*

# restore.sh runs as `yapp`, from a root-owned copy it can read wherever the original is.
install -d -m 0755 "$safe/scripts" "$safe/scripts/lib"
install -m 0755 "$scripts/restore.sh" "$safe/scripts/restore.sh"
install -m 0644 "$scripts/lib/pg.sh" "$safe/scripts/lib/pg.sh"
chmod 0711 "$safe"      # `yapp` may pass through to layout/ and scripts/, not list

echo "==> restore"
(cd / && runuser -u yapp -- env DATABASE_URL='postgres:///yapp?host=/var/run/postgresql' \
    YAPP_DATA_DIR=/var/lib/yapp/data "$safe/scripts/restore.sh" "$layout")
# The backup user reads the data directory through its group (box/setup.sh).
chgrp -R yapp-backup /var/lib/yapp/data
chmod -R g+rX,g-w,o-rwx /var/lib/yapp/data
find /var/lib/yapp/data -type d -exec chmod g+s {} +
echo "restored $archive. Start the server: systemctl start yapp-server"
