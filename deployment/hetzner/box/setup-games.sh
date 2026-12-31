#!/usr/bin/env bash
# Makes a place for the word about web games (box/games-word.py): its user, the folder apps
# read it from, and its timer. box/setup.sh runs it; on a server set up before it, run it once
# by hand, as root, from the first release that has it (README, "Games: on and off"). Safe to
# run again, and to be run again when a release changes the units.
set -euo pipefail

[ "$(id -u)" = 0 ] || { echo "run as root (sudo)" >&2; exit 1; }
here=$(cd "$(dirname "$0")/.." && pwd)        # deployment/hetzner

id yapp-games >/dev/null 2>&1 \
    || useradd --system --user-group --no-create-home --shell /usr/sbin/nologin yapp-games
# Beside the updates, on each address that has them. Only this one folder is its own.
for updates in /srv/yapp-updates /srv/yapp-updates-domain; do
    [ ! -d "$updates" ] || install -d -o yapp-games -g yapp-games -m 0755 "$updates/games"
done
for unit in yapp-games-word.service yapp-games-word.timer; do
    install -m 0644 "$here/systemd/$unit" "/etc/systemd/system/$unit"
done
systemctl daemon-reload
systemctl enable --now yapp-games-word.timer
# The unit runs the current release's program: a new machine has no release until its first
# deploy, and an older release hasn't got the program.
if [ ! -x "${YAPP_CURRENT:-/opt/yapp/current}/deployment/hetzner/box/games-word.py" ]; then
    echo "No release here that can make the word about web games: it comes within about an hour after the first deploy of one that can."
    exit 0
fi
systemctl start yapp-games-word.service
"$here/box/games-word.py" show
