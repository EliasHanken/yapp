#!/usr/bin/env bash
# Makes old logs and copies go by themselves (threat model T49, T54): every log into
# journald, which keeps 14 days, and a daily look for what's left (box/clean-old.sh).
# box/setup.sh runs it; on a server set up before, run it once by hand, as root, after
# the first deploy of a release that has it (README, "Routine"). Safe to run again. It
# restarts neither the server nor PostgreSQL.
set -euo pipefail

[ "$(id -u)" = 0 ] || { echo "run as root (sudo)" >&2; exit 1; }
here=$(cd "$(dirname "$0")/.." && pwd)        # deployment/hetzner

install -d -m 0755 /etc/systemd/journald.conf.d
install -m 0644 "$here/systemd/journald-yapp.conf" /etc/systemd/journald.conf.d/10-yapp.conf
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
pg_conf=$(find /etc/postgresql -maxdepth 3 -type d -name conf.d | head -n1)
[ -n "$pg_conf" ] || { echo "no Postgres conf.d directory found" >&2; exit 1; }
printf '%s\n' "# Written by box/setup-cleaning.sh: into journald, which keeps 14 days." \
    "log_destination = 'syslog'" > "$pg_conf/20-yapp-logs.conf"
chmod 0644 "$pg_conf/20-yapp-logs.conf"
systemctl reload postgresql

for unit in yapp-clean-old.service yapp-clean-old.timer; do
    install -m 0644 "$here/systemd/$unit" "/etc/systemd/system/$unit"
done
systemctl daemon-reload
systemctl enable --now yapp-clean-old.timer
