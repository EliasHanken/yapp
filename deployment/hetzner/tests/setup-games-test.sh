#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# box/setup-games.sh: on an empty machine, before the first deploy, or with a release older than
# the word, there is nothing for its unit to run. That must not stop box/setup.sh half-way.
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=lib.sh
. tests/lib.sh

# The script beside a stand-in for games-word.py, with every command that would change the
# machine written down instead.
mkdir -p "$scratch/setup/box" "$scratch/setup/systemd"
cp box/setup-games.sh "$scratch/setup/box/"
printf '#!/bin/sh\necho "word $*" >> "%s"\n' "$calls" > "$scratch/setup/box/games-word.py"
chmod +x "$scratch/setup/box/games-word.py"
fake useradd
fake install
fake systemctl
printf '#!/bin/sh\necho 0\n' > "$scratch/bin/id"
chmod +x "$scratch/bin/id"
export YAPP_CURRENT="$scratch/current"

"$scratch/setup/box/setup-games.sh" > "$scratch/out" 2>&1 || { cat "$scratch/out"; fail=1; }
expect_has "the timer is on before the first deploy" "enable --now yapp-games-word.timer" "$(cat "$calls")"
expect_lacks "nothing to run before the first deploy" "start yapp-games-word.service" "$(cat "$calls")"
expect_has "it says when the word comes" "after the first deploy" "$(cat "$scratch/out")"

: > "$calls"
mkdir -p "$scratch/release/deployment/hetzner/box"
ln -s "$scratch/release" "$YAPP_CURRENT"
"$scratch/setup/box/setup-games.sh" > "$scratch/out" 2>&1 || { cat "$scratch/out"; fail=1; }
expect_lacks "nothing to run in an older release" "start yapp-games-word.service" "$(cat "$calls")"

: > "$calls"
cp "$scratch/setup/box/games-word.py" "$scratch/release/deployment/hetzner/box/"
"$scratch/setup/box/setup-games.sh" > "$scratch/out" 2>&1 || { cat "$scratch/out"; fail=1; }
expect_has "with a release that has it, the word is made at once" "start yapp-games-word.service" "$(cat "$calls")"
expect_has "and shown" "word show" "$(cat "$calls")"

[ "$fail" = 0 ] || exit 1
echo "setup-games: ok"
