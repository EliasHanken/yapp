#!/usr/bin/env bash
# box/unit.sh: a deploy brings an existing server the release's units, and reloads systemd
# only when they changed; and the official bots' unit never gets in a deploy's way.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail() { echo "unit-test: $*" >&2; exit 1; }

release="$tmp/release"
mkdir -p "$release/deployment/hetzner/systemd" "$tmp/units"
cp systemd/yapp-server.service "$release/deployment/hetzner/systemd/"
echo "an older unit" > "$tmp/units/yapp-server.service"
reloads=0
systemctl() { [ "$*" = daemon-reload ] || fail "systemctl $*"; reloads=$((reloads + 1)); }
export YAPP_UNITS="$tmp/units"
# shellcheck source=../box/unit.sh
. box/unit.sh

install_server_unit "$release" >/dev/null
cmp -s systemd/yapp-server.service "$tmp/units/yapp-server.service" || fail "the unit wasn't installed"
[ "$reloads" = 1 ] || fail "systemd wasn't told"
install_server_unit "$release" >/dev/null
[ "$reloads" = 1 ] || fail "reloaded for the same unit"
rm "$release/deployment/hetzner/systemd/yapp-server.service"
if install_server_unit "$release" 2>/dev/null; then fail "a release without a unit was accepted"; fi

# The bots' unit, with systemctl's calls written down and their user made or not.
calls="$tmp/calls" has_user=no
systemctl() { echo "$*" >> "$calls"; }
id() { [ "$1" = yapp-bots ] && [ "$has_user" = yes ]; }
bots="$tmp/units/yapp-bots.service"
said() { local got; got=$(cat "$calls" 2>/dev/null || true); rm -f "$calls"; [ "$got" = "$1" ] || fail "systemctl was told: $got"; }

install_bots_unit "$release" || fail "a release without bots stopped the deploy"
said ""
cp systemd/yapp-bots.service "$release/deployment/hetzner/systemd/"
install_bots_unit "$release" 2>/dev/null || fail "a server with no place for bots stopped the deploy"
[ ! -e "$bots" ] || fail "installed a unit whose user doesn't exist"
said ""
has_user=yes
install_bots_unit "$release" >/dev/null
cmp -s systemd/yapp-bots.service "$bots" || fail "the bots' unit wasn't installed"
said "daemon-reload
enable yapp-bots"
install_bots_unit "$release" >/dev/null
said "enable yapp-bots"
# Back to a release from before them.
rm "$release/deployment/hetzner/systemd/yapp-bots.service"
install_bots_unit "$release" >/dev/null
[ ! -e "$bots" ] || fail "the bots' unit outlived its release"
said "disable --now yapp-bots
daemon-reload"
systemctl() { return 1; }
cp systemd/yapp-bots.service "$release/deployment/hetzner/systemd/"
install_bots_unit "$release" >/dev/null 2>&1 || fail "bots that can't be set up stopped the deploy"
echo "unit: ok"
