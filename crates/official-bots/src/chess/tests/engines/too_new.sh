#!/bin/sh
# An engine for tests: the processor is too old for it, so it's ended as
# it begins to think.
while read -r word rest; do
  case $word in
    uci) echo "id name Test"; echo uciok ;;
    isready) echo readyok ;;
    go) kill -ILL $$ ;;
  esac
done
