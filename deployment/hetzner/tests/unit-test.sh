#!/usr/bin/env bash
# box/unit.sh: a deploy brings an existing server the release's unit, and reloads systemd
# only when it changed.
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
echo "unit: ok"
