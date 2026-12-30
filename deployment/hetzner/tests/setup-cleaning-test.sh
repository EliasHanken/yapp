#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Offline tests for box/setup-cleaning.sh, in a made-up root: the machine's logs change only
# when asked for, for every PostgreSQL there is, and nothing changes if there is none.
cd "$(dirname "$0")/.." || exit 1
# shellcheck source=lib.sh
. tests/lib.sh
fake systemctl
printf '#!/usr/bin/env bash\necho 0\n' > "$scratch/bin/id"; chmod +x "$scratch/bin/id"
export YAPP_ROOT="$scratch/root"
etc="$YAPP_ROOT/etc"
mkdir -p "$etc/systemd/system"
files() { (cd "$etc" && find . -type f | sort | tr '\n' ' '); }
units="./systemd/system/yapp-clean-old.service ./systemd/system/yapp-clean-old.timer "

if box/setup-cleaning.sh --machine-logs >/dev/null 2>&1; then expect "without PostgreSQL it stops" stopped "went on"; fi
expect "before anything changed" "|" "$(files)|$(cat "$calls")"

mkdir -p "$etc/postgresql/16/main/conf.d" "$etc/postgresql/18/main/conf.d"
box/setup-cleaning.sh
expect "by itself, only the daily look for old copies" "$units" "$(files)"
expect "and nobody's logs" "daemon-reload enable --now yapp-clean-old.timer " "$(cut -d'|' -f2 "$calls" | tr '\n' ' ')"

: > "$calls"
box/setup-cleaning.sh --machine-logs
expect "asked for, the logs too, for both versions" \
    "./postgresql/16/main/conf.d/20-yapp-logs.conf ./postgresql/18/main/conf.d/20-yapp-logs.conf \
./systemd/journald.conf.d/10-yapp.conf ./systemd/system/yapp-clean-old.service \
./systemd/system/yapp-clean-old.service.d/logs.conf ./systemd/system/yapp-clean-old.timer " "$(files)"
expect_has "PostgreSQL hears of it" "systemctl|reload postgresql|" "$(cat "$calls")"
expect_has "then the cleaning may write there" "ReadWritePaths=/var/log" "$(cat "$etc/systemd/system/yapp-clean-old.service.d/logs.conf")"

[ "$fail" = 0 ] && echo "setup-cleaning: ok"
exit "$fail"
