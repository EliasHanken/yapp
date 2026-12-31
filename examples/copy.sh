#!/usr/bin/env bash
# Make one of these examples yours: a copy in a folder of its own, anywhere, with its own name
# and id, that builds without this repository around it.
#
#   examples/copy.sh front-desk ~/bots/plants ada
#
# "ada" is your username on the server: ids are taken once on each, and yours start with it.
set -euo pipefail

usage() { sed -n '2,/^[^#]/p' "$0" | sed -n 's/^# \{0,1\}//p' >&2; exit 1; }
fail() { echo "copy: $*" >&2; exit 1; }
[[ $# == 3 ]] || usage

examples="$(cd "$(dirname "$0")" && pwd -P)"
repository="$(dirname "$examples")"
example="$1" to="$2" you="$3"
from="$examples/$example"
name="$(basename "$to")"
[[ "$example" != */* && -d "$from" ]] || fail "there's no example called $example"
# An example that can't stand on its own yet says why in its Cargo.toml.
only_here="$(sed -n 's/^runs-only-here = "\(.*\)"$/\1/p' "$from/Cargo.toml" 2>/dev/null || true)"
[[ -z "$only_here" ]] ||
  fail "$example runs only from this repository for now, as $only_here: make a copy of the whole repository and change examples/$example in it"
[[ "$name" =~ ^[a-z]([a-z0-9-]*[a-z0-9])?$ ]] ||
  fail "a folder's name is small letters, digits and -, like plants"
[[ "$you" =~ ^[A-Za-z]([A-Za-z0-9-]*[A-Za-z0-9])?$ ]] ||
  fail "an id can't start with \"$you\": only letters, digits and - fit"
[[ ! -e "$to" ]] || fail "$to is there already"

# The files of folder $1 to $2, without its tests against the real server or the showcase's
# machine, which are only here.
bring() {
  mkdir -p "$2"
  (cd "$1" && find . -type f ! -path './tests/*' ! -path './.yapp/*' ! -path './target/*' \
    ! -name .DS_Store -print0 |
    tar -cf - --null -T -) | tar -xf - -C "$2"
}
bring "$from" "$to"
to="$(cd "$to" && pwd -P)"
# What some of them look at a machine with comes along, in a folder of its own.
machine=
if grep -q '^yapp-machine = { path = "../machine" }$' "$from/Cargo.toml" 2>/dev/null; then
  machine="$to/machine"
  bring "$examples/machine" "$machine"
fi

# Change the files named on the way in, with sed's script $1.
change() {
  local file
  while IFS= read -r file; do
    LC_ALL=C sed -e "$1" "$file" >"$file.new" && mv "$file.new" "$file"
  done
}
# As its id and its program's name, the example's own name.
change "s/yapp-$example/$name/g; s/yapp_${example//-/_}/${name//-/_}/g
  ${machine:+s|(\.\./machine/|(machine/|g}
  s|(\.\./\.\./|(https://github.com/EliasHanken/yapp/blob/main/|g
  s|(\.\./|(https://github.com/EliasHanken/yapp/blob/main/examples/|g
  s|^cd examples/$example\$|cd $name|" < <(find "$to" -type f)
if [[ -f "$to/yapp-app.toml" ]]; then
  # The first id is the bot's; those after it are its panels'.
  id="$(printf '%s.%s' "$you" "$name" | tr '[:upper:]' '[:lower:]')"
  awk -v id="$id" '!done && /^id = / { print "id = \"" id "\""; done = 1; next } { print }' \
    "$from/yapp-app.toml" >"$to/yapp-app.toml"
  # The bot's token is written to .yapp: it's never to be shared.
  printf '/target/\n/.yapp/\n' >"$to/.gitignore"
fi
of_all() { sed -n "s/^$1 = \"\(.*\)\"$/\1/p" "$repository/Cargo.toml" | head -n 1; }
# What sed would take for something else.
# shellcheck disable=SC2001 # quoting in a replacement differs between versions of bash
sdk="$(sed 's/[&|\]/\\&/g' <<<"$repository/crates/yapp-bot")"

# Have the Cargo.toml in $2, a copy of the one in $1, say itself what this repository says for
# all of its own.
stand_alone() {
  local dev='/^\[no such section\]$/d'
  # Those are for the tests that stayed behind.
  [[ ! -d "$1/tests" ]] || dev='/^\[dev-dependencies\]$/,/^$/d'
  change "s/^edition.workspace = true\$/edition = \"$(of_all edition)\"/
    s/^rust-version.workspace = true\$/rust-version = \"$(of_all rust-version)\"/
    s/^publish.workspace = true\$/publish = false/
    /^repository.workspace = true\$/d
    /^\[lints\]\$/,\$d
    $dev
    s|^yapp-machine = .*|yapp-machine = { path = \"machine\" }|
    s|^yapp-bot = .*|# On another computer: yapp-bot = { git = \"https://github.com/EliasHanken/yapp\" }\\
yapp-bot = { path = \"$sdk\" }|" <<<"$2/Cargo.toml"
}

if [[ -f "$from/Cargo.toml" ]]; then
  stand_alone "$from" "$to"
  [[ -z "$machine" ]] || stand_alone "$examples/machine" "$machine"
  printf '# Its own workspace, wherever it lives.\n[workspace]\n' >>"$to/Cargo.toml"
  # The versions it's tried with.
  cp "$repository/Cargo.lock" "$to/"
fi
echo "copy: $to is yours."
[[ ! -f "$to/README.md" ]] || echo "copy: its README.md says how to run it and what to tell your AI."
[[ ! -f "$to/Cargo.toml" ]] ||
  echo "copy: to share it, use the other yapp-bot line in Cargo.toml${machine:+ and machine/Cargo.toml}: this one is a folder of yours."
if [[ -f "$to/yapp-app.toml" ]]; then
  echo "copy: its id is $id. What people read is \"name\" in yapp-app.toml."
fi
