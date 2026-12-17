#!/usr/bin/env bash
# Offline tests for box/retention.sh (run by deployment/hetzner/check.sh).
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=../box/retention.sh
. box/retention.sh

fail=0
expect() { # name, expected, actual
    if [ "$2" != "$3" ]; then
        printf 'FAIL %s\n  expected: %s\n  actual:   %s\n' "$1" "$2" "$3"
        fail=1
    fi
}

# Weekdays: 1970-01-01 was a Thursday, 2026-12-17 is a Thursday.
expect "epoch" 0 "$(days_from_civil 1970 01 01)"
expect "a known day" 20804 "$(days_from_civil 2026 12 17)"
expect "a leap day" 19782 "$(days_from_civil 2024 02 29)"

# Fewer than 14: nothing goes.
names=$(for d in 01 02 03; do echo "yapp-2026-12-$d.tar.age"; done)
expect "few" "" "$(echo "$names" | backups_to_delete)"

# 60 nights in a row, 2026-10-19 (a Monday) to 2026-12-17: the 14 newest stay
# (2026-12-04 to 2026-12-17), then the newest left in each week before them: 12-03
# (its week runs Mon 11-30 to Sun 12-06), then the Sundays 11-29 back to 10-25. That
# is 7 weeks, fewer than the 8 allowed, so every older night goes.
all=$(python3 -c "import datetime as d; [print((d.date(2026,10,19)+d.timedelta(i)).strftime('yapp-%Y-%m-%d.tar.age')) for i in range(60)]")
kept=$(comm -23 <(echo "$all" | sort) <(echo "$all" | backups_to_delete | sort) | sed 's/yapp-//; s/.tar.age//' | tr '\n' ' ')
expect "sixty nights" \
    "2026-10-25 2026-11-01 2026-11-08 2026-11-15 2026-11-22 2026-11-29 2026-12-03 2026-12-04 2026-12-05 2026-12-06 2026-12-07 2026-12-08 2026-12-09 2026-12-10 2026-12-11 2026-12-12 2026-12-13 2026-12-14 2026-12-15 2026-12-16 2026-12-17 " \
    "$kept"

# 120 nights: still only 14 daily and 8 weekly.
many=$(python3 -c "import datetime as d; [print((d.date(2026,8,20)+d.timedelta(i)).strftime('yapp-%Y-%m-%d.tar.age')) for i in range(120)]")
gone=$(echo "$many" | backups_to_delete | wc -l | tr -d ' ')
expect "at most 22 kept" 98 "$gone"

# Anything not named like a backup is never deleted, whatever its age.
expect "strangers" "" "$(printf '%s\n' notes.txt yapp-latest.tar.age 'sftp> ls -1 yapp' | backups_to_delete)"

[ "$fail" = 0 ] && echo "retention: ok"
exit "$fail"
