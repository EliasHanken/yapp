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
  run_box "$northside" northside scripts/showcase/machine northside --network none
  box_says "$northside" '"running"' /opt/northside/northside state
}
