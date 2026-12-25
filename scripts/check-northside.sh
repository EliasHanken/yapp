#!/usr/bin/env bash
# Checks Northside, the showcase's pretend machine (scripts/showcase/machine/northside), in
# Docker, where its disk is small and can really be full: breaks and mends it each way, and
# looks that nobody who followed a log is left in it. A machine of its own, so a showcase
# you have open stays as it is. The rest is tested without Docker, by examples/machine.
#
# Needs docker and the image of the dev database. Prints PASS or FAIL.
set -euo pipefail
cd "$(dirname "$0")/.."

name=check-northside
dir=target/check-northside
northside=yapp-check-northside
mkdir -p "$dir"
# shellcheck source=scripts/lib/box.sh
source scripts/lib/box.sh
# shellcheck source=scripts/lib/northside.sh
source scripts/lib/northside.sh

log() { printf '[%s %s] %s\n' "$name" "$(date +%H:%M:%S)" "$*"; }
fail() { log "FAIL: $*"; exit 1; }
trap 'docker rm --force "$northside" >/dev/null 2>&1; rm -rf "$dir"' EXIT
# Fail unless "$2" has "$1" in it.
has() { [[ "$2" == *"$1"* ]] || fail "expected '$1' in: $2"; }

docker rm --force "$northside" >/dev/null 2>&1 || true
start_northside
has '"pretend":true' "$(on_northside state)"

has 'used up its memory' "$(on_northside break memory)"
on_northside mend >/dev/null
has 'It ended by itself' "$(on_northside break crash)"
on_northside mend >/dev/null
has "it doesn't answer" "$(on_northside break hang)"
on_northside mend >/dev/null
log "its game runs out of memory, crashes and hangs, and is mended"

full="$(on_northside break disk)"
has "the world isn't being saved" "$full"
has '"began"' "$(on_northside "do" backup nightly-backup)"
for _ in $(seq 40); do
  failed="$(on_northside state)"
  [[ "$failed" != *"there's no new backup"* ]] || break
  sleep 0.5
done
has "there's no new backup" "$failed"
has 'nothing new is kept' "$failed"
well="$(on_northside mend)"
[[ "$well" != *'"trouble"'* ]] || fail "still in trouble: $well"
log "its disk fills up and is mended"

has 'orders fail since version 1.8.2' "$(on_northside break deploy)"
has '"version":"1.8.1"' "$(on_northside mend)"
has '"restarting"' "$(on_northside break letters)"
on_northside mend >/dev/null
log "a bad version goes back, and a container stops restarting"

# Killed, as when a bot stops: nothing tells the machine but its closed input.
sleep 30 | docker exec -i "$northside" /opt/northside/northside follow shop 5 >"$dir/followed" &
sleep 4
following() { docker exec "$northside" ps -eo args | grep -c '[n]orthside follow' || true; }
[[ "$(following)" == 1 ]] || fail "nobody follows the log"
# An empty line, five old ones, and then the new.
[[ "$(wc -l <"$dir/followed")" -gt 6 ]] || fail "no new lines came"
pkill -f "docker exec -i $northside" || true
for _ in $(seq 20); do [[ "$(following)" != 0 ]] || break; sleep 0.5; done
[[ "$(following)" == 0 ]] || fail "somebody still follows the log"
log "following a log leaves nobody behind"

log "it uses $(docker stats --no-stream --format '{{.MemUsage}}, {{.CPUPerc}} of a processor' "$northside")"
log PASS
