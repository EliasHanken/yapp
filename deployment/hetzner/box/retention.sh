# shellcheck shell=bash
# Which encrypted backups to delete (threat model T49): keep the 14 newest, plus the
# newest backup of each of the 8 newest calendar weeks (Monday to Sunday) before
# those. Pure: names in on stdin, names to delete out, no dates read from the clock, so
# it is tested offline (deployment/hetzner/tests/retention-test.sh).
#
# Names look like yapp-2026-12-17.tar.age; anything else is never deleted.
#
#   . box/retention.sh; printf '%s\n' "${names[@]}" | backups_to_delete

KEEP_DAILY=${KEEP_DAILY:-14}
KEEP_WEEKLY=${KEEP_WEEKLY:-8}

# Days since 1970-01-01 for a Gregorian date (civil-from-days, integer only).
days_from_civil() {
    local y=$((10#$1)) m=$((10#$2)) d=$((10#$3))
    ((m <= 2)) && y=$((y - 1))
    local era=$(((y >= 0 ? y : y - 399) / 400))
    local yoe=$((y - era * 400))
    local mp=$(((m + 9) % 12))
    local doy=$(((153 * mp + 2) / 5 + d - 1))
    local doe=$((yoe * 365 + yoe / 4 - yoe / 100 + doy))
    echo $((era * 146097 + doe - 719468))
}

backups_to_delete() {
    local names=() name
    while IFS= read -r name; do
        [[ $name =~ ^yapp-[0-9]{4}-[0-9]{2}-[0-9]{2}\.tar\.age$ ]] && names+=("$name")
    done
    ((${#names[@]})) || return 0
    # Newest first; the date in the name sorts as text. (No mapfile: macOS's bash 3.2
    # runs the offline tests.)
    local sorted=()
    while IFS= read -r name; do sorted+=("$name"); done < <(printf '%s\n' "${names[@]}" | sort -r)
    names=("${sorted[@]}")
    local i week seen_weeks=" " weeks_kept=0 y m d days
    for i in "${!names[@]}"; do
        name=${names[$i]}
        if ((i < KEEP_DAILY)); then
            continue
        fi
        y=${name:5:4} m=${name:10:2} d=${name:13:2}
        days=$(days_from_civil "$y" "$m" "$d")
        # 1970-01-01 was a Thursday; +3 makes weeks start on Monday.
        week=$(((days + 3) / 7))
        if [[ $seen_weeks != *" $week "* ]] && ((weeks_kept < KEEP_WEEKLY)); then
            seen_weeks+="$week "
            weeks_kept=$((weeks_kept + 1))
            continue
        fi
        echo "$name"
    done
}
