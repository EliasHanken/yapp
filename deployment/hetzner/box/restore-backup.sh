#!/usr/bin/env bash
# Restores an encrypted nightly backup (threat model T49) into this server's EMPTY
# database and data directory: the restore rehearsal on a throwaway server, or a real
# restore onto a new one. Run as root, after box/setup.sh and with no deploy started:
#
#   sudo deployment/hetzner/box/restore-backup.sh yapp-2026-12-17.tar.age /root/yapp-backup.key
#
# The identity file is the founder's private age key, copied here over Tailscale for
# this restore only (mode 0600). This script deletes it when it ends, whatever happens,
# and never prints it.
set -euo pipefail

archive=${1:?usage: box/restore-backup.sh BACKUP.tar.age IDENTITY_FILE}
identity=${2:?usage: box/restore-backup.sh BACKUP.tar.age IDENTITY_FILE}
[ "$(id -u)" = 0 ] || { echo "run as root (sudo)" >&2; exit 1; }
trap 'shred -u "$identity" 2>/dev/null || rm -f "$identity"; rm -rf "${tmp:-}"' EXIT
mode=$(stat -c %a "$identity")
[ "$mode" = 600 ] || { echo "$identity must be 0600 (is $mode)" >&2; exit 1; }
release=$(readlink -f /opt/yapp/current 2>/dev/null || true)
scripts=${release:+$release/scripts}
scripts=${scripts:-$(cd "$(dirname "$0")/../../.." && pwd)/scripts}
[ -x "$scripts/restore.sh" ] || { echo "no scripts/restore.sh at $scripts" >&2; exit 1; }
systemctl is-active --quiet yapp-server && {
    echo "stop the server first: systemctl stop yapp-server" >&2; exit 1; }

tmp=$(mktemp -d /var/lib/yapp-backup/restore.XXXXXX)
age -d -i "$identity" "$archive" | tar -C "$tmp" -xf -
dump=$(find "$tmp" -mindepth 1 -maxdepth 1 -type d -name 'dump-*' | head -n1)
[ -n "$dump" ] || { echo "no dump in $archive" >&2; exit 1; }
chown -R yapp:yapp "$tmp"
runuser -u yapp -- env DATABASE_URL='postgres:///yapp?host=/var/run/postgresql' \
    YAPP_DATA_DIR=/var/lib/yapp/data "$scripts/restore.sh" "$dump"
echo "restored $(basename "$archive"). Start the server: systemctl start yapp-server"
