#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Deletes what nothing else deletes, 14 days after it was last written (threat model T49,
# T54). Run every day as root by yapp-clean-old.timer; safe to run by hand.
#
# - The copies box/deploy.sh makes before an update: everybody's data, readable here. The
#   number of the migration each ended with stays beside them.
# - With YAPP_CLEAN_LOGS=yes, which box/setup-cleaning.sh --machine-logs sets: PostgreSQL's
#   and rsyslog's own log files, from before that sent both to journald. logrotate would keep
#   them for weeks, and for good once nothing is written to them any more, as it counts files
#   and not days.
#
# For the offline tests, these may be set: YAPP_PREDEPLOY, YAPP_LOGS, YAPP_CLEAN_LOCK.
set -euo pipefail
# shellcheck source=predeploy.sh
. "$(dirname "$0")/predeploy.sh"
logs=${YAPP_LOGS:-/var/log}
old=(-mtime +13)        # 14 whole days or more
rsyslogs=(-name 'syslog*' -o -name 'auth.log*' -o -name 'kern.log*' -o -name 'user.log*'
    -o -name 'mail.log*' -o -name 'cron.log*')

# One at a time: the timer and somebody by hand would stumble over each other's files. The
# lock is a folder only root can open, as whoever can open it can hold it.
lock=${YAPP_CLEAN_LOCK:-/run/yapp-clean-old}
install -d -m 0700 "$lock"
exec 9< "$lock"
flock -w 600 9 || { echo "another run held the lock for 10 minutes: nothing was deleted" >&2; exit 1; }

# What can't be deleted in one place doesn't keep the rest.
rc=0
if [ "${YAPP_CLEAN_LOGS:-}" = yes ]; then
    find "$logs" -maxdepth 1 -type f "${old[@]}" \( "${rsyslogs[@]}" \) -print -delete || rc=1
fi
if [ "${YAPP_CLEAN_LOGS:-}" = yes ] && [ -d "$logs/postgresql" ]; then
    find "$logs/postgresql" -maxdepth 1 -type f "${old[@]}" -print -delete || rc=1
fi
if [ -d "$predeploy" ]; then
    predeploy_dir_is_roots
    # A copy's folder is written once, when it's made: its time is the copy's.
    find "$predeploy" -mindepth 1 -maxdepth 1 -type d "${old[@]}" -print -exec rm -rf -- {} + || rc=1
fi
exit "$rc"
