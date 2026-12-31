#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Goes back to the release before the last deploy (ADR-0017 §6). Run as root:
#
#   sudo deployment/hetzner/box/rollback.sh             # switch the binary back
#   sudo deployment/hetzner/box/rollback.sh --restore   # and restore the pre-deploy backup
#
# Without --restore it only switches the binary and its unit. That is enough when the release that
# failed added no migration. If it did, the older binary refuses the newer database, and
# you need --restore: it stops the server, moves the current database and data aside
# (kept, never deleted here), and restores the backup box/deploy.sh took just before.
set -euo pipefail

[ "$(id -u)" = 0 ] || { echo "run as root (sudo)" >&2; exit 1; }
previous=$(readlink /opt/yapp/previous 2>/dev/null) \
    || { echo "no previous release recorded" >&2; exit 1; }
failed=$(readlink /opt/yapp/current)
# However it ends: remove the temporary copy, start the backup timer again.
copy='' restart_timer=no
on_exit() {
    [ -z "$copy" ] || rm -rf "$copy"
    [ "$restart_timer" = no ] || systemctl start yapp-backup.timer || true
}
trap on_exit EXIT

if [ "${1:-}" = --restore ]; then
    # shellcheck source=predeploy.sh
    . "$(dirname "$0")/predeploy.sh"
    predeploy_dir_is_roots
    # The copy box/deploy.sh made under the release we go back to.
    backup="$predeploy/$(basename "$previous")"
    [ -d "$backup" ] && [ ! -L "$backup" ] \
        || { echo "no pre-deploy backup for $(basename "$previous") in $predeploy (kept 14 days): see README, \"Rollback\"" >&2; exit 1; }
    predeploy_has_no_links "$backup"
    # Only a backup made under the release we go back to fits its schema.
    made_under=$(cat "$backup/RELEASE" 2>/dev/null || echo unknown)
    [ "$made_under" = "$(basename "$previous")" ] || {
        echo "$backup was made under $made_under, not $(basename "$previous"): not restoring it" >&2
        exit 1; }
    sql() { runuser -u postgres -- psql -tAc "$1"; }
    sessions() { # on the yapp database, from users not in the SQL list $1
        sql "SELECT count(*) FROM pg_stat_activity WHERE datname = 'yapp' AND usename NOT IN ($1)"
    }
    # The database can only be renamed with nobody connected. Before stopping anything:
    # refuse while someone other than the server or the backup is connected (an
    # operator's psql), since that is theirs to close.
    others=$(sessions "'yapp', 'yapp-backup'")
    [ "$others" = 0 ] || {
        echo "$others other session(s) on the yapp database (an operator's psql?):" >&2
        sql "SELECT usename, application_name, client_addr FROM pg_stat_activity WHERE datname = 'yapp'" >&2
        echo "close them and run this again; nothing was stopped" >&2
        exit 1; }
    # No backup may start or run meanwhile. Units in /etc/systemd/system can't be
    # masked (to verify), so the timer is stopped, and started again however this ends.
    timer_was=$(systemctl is-active yapp-backup.timer || true)
    systemctl stop yapp-backup.timer yapp-backup.service
    [ "$timer_was" != active ] || restart_timer=yes

    stamp=$(date -u +%Y%m%dT%H%M%SZ)
    echo "==> stop, and keep the failed state as yapp_failed_$stamp"
    systemctl stop yapp-server
    for _ in $(seq 1 10); do
        [ "$(sessions "''")" = 0 ] && break
        sleep 1
    done
    [ "$(sessions "''")" = 0 ] || {
        echo "sessions on the yapp database remain after stopping the server; starting it again" >&2
        systemctl start yapp-server
        exit 1; }
    runuser -u postgres -- psql -c "ALTER DATABASE yapp RENAME TO yapp_failed_$stamp"
    runuser -u postgres -- createdb --owner yapp yapp
    mv /var/lib/yapp/data "/var/lib/yapp/data.failed-$stamp"
    install -d -o yapp -g yapp-backup -m 2750 /var/lib/yapp/data
    echo "==> restore $backup"
    # restore.sh runs as `yapp`, from a copy it may read but not change.
    copy=$(mktemp -d /var/tmp/yapp-rollback.XXXXXX)
    install -o root -g yapp -m 0640 "$backup"/backup/{db.dump,files.tar.gz,SHA256SUMS} "$copy/"
    chgrp yapp "$copy" && chmod 0750 "$copy"
    (cd / && runuser -u yapp -- env DATABASE_URL='postgres:///yapp?host=/var/run/postgresql' \
        YAPP_DATA_DIR=/var/lib/yapp/data "$previous/scripts/restore.sh" "$copy")
    # The backup user reads the data directory through its group (box/setup.sh).
    chgrp -R yapp-backup /var/lib/yapp/data
    chmod -R g+rX,g-w,o-rwx /var/lib/yapp/data
    find /var/lib/yapp/data -type d -exec chmod g+s {} +
fi

# shellcheck source=unit.sh
. "$(dirname "$0")/unit.sh"
echo "==> back to $previous (from $failed)"
# Going back matters more than its limits: without a unit there, the one here stays.
install_server_unit "$previous" || echo "kept yapp-server.service as it is" >&2
install_bots_unit "$previous"
ln -sfn "$previous" /opt/yapp/current
systemctl restart yapp-server
for _ in $(seq 1 30); do
    curl -fsS --max-time 2 http://127.0.0.1:7171/healthz >/dev/null 2>&1 && {
        echo "running $previous"; exit 0; }
    sleep 1
done
echo "still not healthy: journalctl -u yapp-server -n 100" >&2
exit 1
