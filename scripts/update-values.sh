#!/usr/bin/env bash
# Prints the values an app is built with for its updates, as NAME=value lines, from
# packaging/update-values.env: the one place they are in. The file is read, never run, and it is
# taken only if it holds exactly the four values, in their order and of the right shape;
# otherwise this prints none of them and fails, so the build stops.
#
#   scripts/update-values.sh [--team | --trial] [<file>]
#
# Without a flag: the update source and the two keys (Windows and Linux). --team adds the Apple
# team, for a macOS release. --trial adds a team that nobody has: an app that is never released.
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=scripts/lib/update-env.sh
. scripts/lib/update-env.sh

team=no
case "${1:-}" in --team | --trial) team=${1#--}; shift ;; esac
file=${1:-packaging/update-values.env}
[ $# -le 1 ] && [[ $file != -* ]] || { echo "usage: scripts/update-values.sh [--team | --trial] [<file>]" >&2; exit 2; }
refuse() { echo "::error::$file: $*" >&2; exit 1; }
[ -f "$file" ] || refuse "no such file"

names=(YAPP_UPDATE_SOURCE YAPP_UPDATE_KEY YAPP_UPDATE_NEXT_KEY YAPP_TEAM_ID)
shapes=("$update_source_re" "$update_key_re" "$update_key_re" "$update_team_re")
what=("an https URL ending in /" "a public key (base64, 44 characters)" "a public key (base64, 44 characters)" \
    "an Apple team ID (ten capital letters or digits)")
values=()
while IFS= read -r line || [ -n "$line" ]; do
    line=${line%$'\r'} # a checkout on Windows may have them
    case "$line" in '' | '#'*) continue ;; esac
    at=${#values[@]}
    [ "$at" -lt 4 ] || refuse "a line too many after the four values"
    [[ $line == "${names[at]}="* ]] || refuse "value $((at + 1)) must be ${names[at]}=…"
    value=${line#*=}
    [[ $value =~ ^[A-Za-z0-9+/=:._-]+$ && $value =~ ${shapes[at]} ]] || refuse "${names[at]}: not ${what[at]}"
    values+=("$value")
done < "$file"
[ ${#values[@]} -eq 4 ] || refuse "no ${names[${#values[@]}]}"
[ "${values[1]}" != "${values[2]}" ] || refuse "the next key is the current one"

for at in 0 1 2; do echo "${names[at]}=${values[at]}"; done
case "$team" in
    team) echo "YAPP_TEAM_ID=${values[3]}" ;;
    trial) echo "YAPP_TEAM_ID=TRIAL00000" ;;
esac
