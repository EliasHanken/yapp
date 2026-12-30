#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Deletes what nothing else deletes, 14 days after it was last written (threat model T49,
# T54). Run every day as root by yapp-clean-old.timer; safe to run by hand.
#
# - The copies box/deploy.sh makes before an update: everybody's data, readable here. The
#   number of the migration each ended with stays beside them.
# - With YAPP_CLEAN_LOGS=yes, which box/setup-cleaning.sh --machine-logs sets: PostgreSQL's
#   and rsyslog's own log files, from before that sent both to journald. logrotate would keep them for weeks, and for good once nothing is written
#   to them any more, as it counts files and not days.
#
# For the offline tests, these may be set: YAPP_PREDEPLOY, YAPP_LOGS.
set -euo pipefail
# shellcheck source=predeploy.sh
. "$(dirname "$0")/predeploy.sh"
logs=${YAPP_LOGS:-/var/log}
old=(-mtime +13)        # 14 whole days or more
rsyslogs=(-name 'syslog*' -o -name 'auth.log*' -o -name 'kern.log*' -o -name 'user.log*'
    -o -name 'mail.log*' -o -name 'cron.log*')

# One at a time: the timer and somebody by hand would stumble over each other's files.
exec 9< "$0"
flock -n 9 || { echo "it's already running"; exit 0; }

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
