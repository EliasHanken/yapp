# shellcheck shell=bash
# Northside's machine (scripts/showcase/machine/northside): a pretend game server and a
# pretend mug shop. Source it after lib/box.sh, once this is set too:
#
#   northside   the machine's name in Docker

: "${northside:?}"

on_northside() { docker exec "$northside" /opt/northside/northside "$@"; }

# It has no network at all: whoever wants to know something asks it through Docker.
start_northside() {
  ! box_runs "$northside" || return 0
  # Its logs tell the time as the clock beside whoever reads them does.
  local zone
  zone="$(readlink /etc/localtime | sed -n 's|.*zoneinfo/||p')" || true
  run_box "$northside" northside scripts/showcase/machine northside --network none \
    --env "TZ=${zone:-UTC}"
  box_says "$northside" '"running"' /opt/northside/northside state
}

# The settings of a bot (examples/minecraft, examples/harbor) that's about it: what people call
# what it shows, which of its programs, and which logs besides theirs people can follow.
northside_settings() {
  local called="$1" more="$2" programs logs
  shift 2
  programs="$(printf '"%s", ' "$@")"
  logs="$programs${more:+\"$more\"}"
  cat <<TOML
name = "$called"
command = ["$(command -v docker)", "exec", "--interactive", "$northside", "/opt/northside/northside"]
every = 3
programs = [${programs%, }]
logs = [${logs%, }]
# Ada and Mira run the place. Bo only has the machine.
admins = ["ada", "mira"]
TOML
}
