#!/usr/bin/env bash
# Builds the app part's tests with `--bins` and with every program but yapp-gpui, in turn, from
# what the cache holds. Not for main.
set -euo pipefail
known="$(cargo metadata --format-version 1 --no-deps --locked)"
mine="$(jq -r '.packages[] | "-p", .name' <<<"$known" | tr -d '\r' | xargs)"
named="$(jq -r '[.packages[] | select(.name != "yapp-desktop") | .targets[]
    | select(.kind == ["bin"] and .test and .name != "yapp-gpui" and .name != "yapp-look") | .name]
    | unique[] | "--bin", .' <<<"$known" | tr -d '\r' | xargs)"
old="$(scripts/affected-tests.sh app <<<"$FILES" | xargs) --test new_databases"
new="${old/--bins/$named}"
echo "old: $old"
echo "new: $new"
cargo test --workspace $old --no-run
for way in old new new old old new; do
  if [ "$way" = old ]; then args=$old; else args=$new; fi
  cargo clean $mine
  cargo test --workspace $args --no-run --timings 2>&1 | grep -c Executable
  echo "== $way"
  python scripts/took.py
done
