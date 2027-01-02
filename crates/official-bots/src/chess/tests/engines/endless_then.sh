#!/bin/sh
# An engine for tests: it plays one game it knows by heart, and
# writes one line without an end the second time.
asked=0
while read -r word rest; do
  case $word in
    uci) echo "id name Test"; echo uciok ;;
    isready) echo readyok ;;
    position) set -- $rest; [ $# -gt 1 ] && shift 2 || shift; played=$# ;;
    go)
      asked=$((asked + 1))
      [ "$asked" -lt 2 ] || { head -c 200000 /dev/zero | tr "\\0" x; continue; }
      set -- e2e4 e7e5 g1f3 b8c6 f1c4 g8f6
      shift "$played"
      echo "info depth 1 pv $1"
      echo "bestmove $1" ;;
  esac
done
