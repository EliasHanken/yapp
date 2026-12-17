#!/usr/bin/env bash
# Goes back to the release before the last deploy (ADR-0017 §6). Run as root:
#
#   sudo deployment/hetzner/box/rollback.sh             # switch the binary back
#   sudo deployment/hetzner/box/rollback.sh --restore   # and restore the pre-deploy backup
#
# Without --restore it only switches the binary. That is enough when the release that
# failed added no migration. If it did, the older binary refuses the newer database, and
# you need --restore: it stops the server, moves the current database and data aside
# (kept, never deleted here), and restores the backup box/deploy.sh took just before.
set -euo pipefail

[ "$(id -u)" = 0 ] || { echo "run as root (sudo)" >&2; exit 1; }
previous=$(readlink /opt/yapp/previous 2>/dev/null) \
    || { echo "no previous release recorded" >&2; exit 1; }
failed=$(readlink /opt/yapp/current)

if [ "${1:-}" = --restore ]; then
    backup=$(find /var/lib/yapp/pre-deploy -mindepth 1 -maxdepth 1 -type d | sort | tail -n1)
    [ -n "$backup" ] || { echo "no pre-deploy backup in /var/lib/yapp/pre-deploy" >&2; exit 1; }
    # Only a backup made under the release we go back to fits its schema.
    made_under=$(cat "$backup/RELEASE" 2>/dev/null || echo unknown)
    [ "$made_under" = "$(basename "$previous")" ] || {
        echo "$backup was made under $made_under, not $(basename "$previous"): not restoring it" >&2
        exit 1; }
    stamp=$(date -u +%Y%m%dT%H%M%SZ)
    echo "==> stop, and keep the failed state as yapp_failed_$stamp"
    systemctl stop yapp-server
    runuser -u postgres -- psql -c "ALTER DATABASE yapp RENAME TO yapp_failed_$stamp"
    runuser -u postgres -- createdb --owner yapp yapp
    mv /var/lib/yapp/data "/var/lib/yapp/data.failed-$stamp"
    install -d -o yapp -g yapp-backup -m 2750 /var/lib/yapp/data
    echo "==> restore $backup"
    runuser -u yapp -- env DATABASE_URL='postgres:///yapp?host=/var/run/postgresql' \
        YAPP_DATA_DIR=/var/lib/yapp/data "$previous/scripts/restore.sh" "$backup"
    # The backup user reads the data directory through its group (box/setup.sh).
    chgrp -R yapp-backup /var/lib/yapp/data
    chmod -R g+rX,g-w,o-rwx /var/lib/yapp/data
    find /var/lib/yapp/data -type d -exec chmod g+s {} +
fi

echo "==> back to $previous (from $failed)"
ln -sfn "$previous" /opt/yapp/current
systemctl restart yapp-server
for _ in $(seq 1 30); do
    curl -fsS --max-time 2 http://127.0.0.1:7171/healthz >/dev/null 2>&1 && {
        echo "running $previous"; exit 0; }
    sleep 1
done
echo "still not healthy: journalctl -u yapp-server -n 100" >&2
exit 1
