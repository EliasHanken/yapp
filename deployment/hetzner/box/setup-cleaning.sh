#!/usr/bin/env bash
# Makes old copies and logs go by themselves (threat model T49, T54). box/setup.sh runs it;
# on a server set up before, run it once by hand, as root, after the first deploy of a
# release that has it (README, "Routine"). Safe to run again. It restarts neither the
# server nor PostgreSQL.
#
#   box/setup-cleaning.sh                   a daily look for old copies (box/clean-old.sh)
#   box/setup-cleaning.sh --machine-logs    and every log into journald, which keeps 14 days
#
# --machine-logs is for a machine that is YAPP's alone: it changes how long the logs of
# every program on it are kept, and turns rsyslog off. Without it a later run changes
# nothing that this once set.
set -euo pipefail

case "${1:-}" in
    '') machine_logs=no ;;
    --machine-logs) machine_logs=yes ;;
    *) echo "usage: box/setup-cleaning.sh [--machine-logs]" >&2; exit 2 ;;
esac
[ "$(id -u)" = 0 ] || { echo "run as root (sudo)" >&2; exit 1; }
here=$(cd "$(dirname "$0")/.." && pwd)        # deployment/hetzner

root=${YAPP_ROOT:-}                            # for the offline tests

# Everything is looked for before anything changes.
pg_confs=()
if [ "$machine_logs" = yes ]; then
    # One for each PostgreSQL version and cluster on the machine.
    pg_confs=("$root"/etc/postgresql/*/*/conf.d)
    [ -d "${pg_confs[0]}" ] || { echo "no Postgres conf.d directory found: nothing was changed" >&2; exit 1; }
fi

for unit in yapp-clean-old.service yapp-clean-old.timer; do
    install -m 0644 "$here/systemd/$unit" "$root/etc/systemd/system/$unit"
done

if [ "$machine_logs" = yes ]; then
    install -d -m 0755 "$root/etc/systemd/journald.conf.d" "$root/etc/systemd/system/yapp-clean-old.service.d"
    install -m 0644 "$here/systemd/journald-yapp.conf" "$root/etc/systemd/journald.conf.d/10-yapp.conf"
    systemctl restart systemd-journald

    # rsyslog writes everything in the journal a second time, into /var/log/syslog, and
    # logrotate keeps that for more than 4 weeks (Ubuntu's defaults, to verify). Nothing here
    # reads it. Not every image has it.
    for unit in syslog.socket rsyslog.service; do
        if systemctl cat "$unit" >/dev/null 2>&1; then systemctl mask --now "$unit"; fi
    done

    # PostgreSQL's log can quote what somebody wrote (a refused row, say). It goes to journald
    # through syslog(3); its file gets only the first lines of a start.
    # https://www.postgresql.org/docs/16/runtime-config-logging.html
    for pg_conf in "${pg_confs[@]}"; do
        printf '%s\n' "# Written by box/setup-cleaning.sh: into journald, which keeps 14 days." \
            "log_destination = 'syslog'" > "$pg_conf/20-yapp-logs.conf"
        chmod 0644 "$pg_conf/20-yapp-logs.conf"
    done
    systemctl reload postgresql

    # And what both wrote before goes too.
    printf '[Service]\nEnvironment=YAPP_CLEAN_LOGS=yes\nReadWritePaths=/var/log\n' \
        > "$root/etc/systemd/system/yapp-clean-old.service.d/logs.conf"
fi

systemctl daemon-reload
systemctl enable --now yapp-clean-old.timer
