#!/usr/bin/env bash
# Makes a place for YAPP's official bots: their user, and the folder the server leaves
# their key in. box/setup.sh runs it; on a server set up before there were bots, run it
# once by hand, as root, then deploy again (README, "Official bots"). Safe to run again.
set -euo pipefail

[ "$(id -u)" = 0 ] || { echo "run as root (sudo)" >&2; exit 1; }
here=$(cd "$(dirname "$0")/.." && pwd)        # deployment/hetzner

# A user of its own, in no other group: it reads the key, and nothing of the server's.
id yapp-bots >/dev/null 2>&1 \
    || useradd --system --user-group --no-create-home --shell /usr/sbin/nologin yapp-bots
install -m 0644 "$here/systemd/yapp-bots.conf" /etc/tmpfiles.d/yapp-bots.conf
systemd-tmpfiles --create /etc/tmpfiles.d/yapp-bots.conf
