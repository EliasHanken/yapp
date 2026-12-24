#!/usr/bin/env bash
# Frees disk space taken by development: build output, finished worktrees,
# unused Docker data. Never touches work in progress.
#
#   scripts/clean-dev.sh          show what would go, ask, then clean
#   scripts/clean-dev.sh --auto   no questions; only cleans what is safe right now
#
# What counts as "in use", and is left alone:
#   - the build folder while cargo or rustc runs in this repo or one of its worktrees, or
#     a program from that folder does (its tests, the app)
#   - a worktree with uncommitted or untracked changes, a commit that is not on
#     GitHub, or a file changed in the last 2 hours
#
# YAPP_CLEAN_LIMIT_GB (default 80): --auto cleans the build folder only above it, and
# removes the build folder of a worktree still in use once it passes the limit too
# (never while something builds or runs there; it is rebuilt on its next build).
# Log: ~/.local/state/yapp/clean-dev.log
set -uo pipefail
cd "$(dirname "$0")/.." || exit
repo=$(pwd)

auto=0
case "${1:-}" in
  --auto) auto=1 ;;
  "") ;;
  *) echo "usage: $0 [--auto]" >&2; exit 2 ;;
esac
limit_gb="${YAPP_CLEAN_LIMIT_GB:-80}"

log_dir="$HOME/.local/state/yapp"
mkdir -p "$log_dir"
log="$log_dir/clean-dev.log"
say() { echo "$*"; echo "$(date '+%F %T') $*" >>"$log"; }

# One run at a time.
lock="$log_dir/clean-dev.lock"
if ! mkdir "$lock" 2>/dev/null; then
  echo "clean-dev: another run is in progress ($lock)"; exit 0
fi
trap 'rmdir "$lock"' EXIT

gb() { du -sk "$1" 2>/dev/null | awk '{printf "%.1f", $1/1048576}'; }

# Does a program, or a script given the folder, run from there? Tests run for minutes
# after cargo has built them.
running_from() { pgrep -f -- "$1" >/dev/null; }

# Is a build running in this repo or one of its worktrees, or a program from its folder?
building() {
  local pids
  running_from "$repo/target/" && return 0
  pids=$(pgrep -x cargo; pgrep -x rustc) || true
  [ -z "$pids" ] && return 1
  for pid in $pids; do
    cwd=$(lsof -a -p "$pid" -d cwd -Fn 2>/dev/null | sed -n 's/^n//p')
    case "$cwd" in "$repo"*|*/worktrees/*|*/wt-*) return 0 ;; esac
  done
  return 1
}

# Worktrees that are safe to remove: clean, idle for 2 hours, everything pushed.
finished_worktrees() {
  git worktree list --porcelain | sed -n 's/^worktree //p' | while read -r wt; do
    [ "$wt" = "$repo" ] && continue
    [ -d "$wt" ] || continue
    [ -n "$(git -C "$wt" status --porcelain 2>/dev/null)" ] && continue
    [ -n "$(find "$wt" -path "$wt/target" -prune -o -path "$wt/.git" -prune -o -type f -mmin -120 -print -quit 2>/dev/null)" ] && continue
    [ -z "$(git -C "$wt" branch -r --contains HEAD 2>/dev/null)" ] && continue
    echo "$wt"
  done
}

# Is a build running in this one folder, or a program from it?
building_in() {
  local pids cwd
  running_from "$1" && return 0
  pids=$(pgrep -x cargo; pgrep -x rustc) || true
  for pid in $pids; do
    cwd=$(lsof -a -p "$pid" -d cwd -Fn 2>/dev/null | sed -n 's/^n//p')
    case "$cwd" in "$1"*) return 0 ;; esac
  done
  return 1
}

# Worktrees still in use, whose build folder has grown past the limit.
big_worktree_targets() {
  git worktree list --porcelain | sed -n 's/^worktree //p' | while read -r wt; do
    [ "$wt" = "$repo" ] && continue
    [ -d "$wt/target" ] || continue
    awk "BEGIN{exit !($(gb "$wt/target") > $limit_gb)}" || continue
    echo "$wt/target"
  done
}

target_gb=0; [ -d target ] && target_gb=$(gb target)
worktrees=$(finished_worktrees)
big_targets=$(big_worktree_targets)
clean_target=0
if building; then
  say "clean-dev: a build is running here, the build folder stays (${target_gb} GB)"
elif [ "$auto" = 0 ] || awk "BEGIN{exit !($target_gb > $limit_gb)}"; then
  clean_target=1
fi

echo "clean-dev: what would go"
[ "$clean_target" = 1 ] && echo "  build folder (target): ${target_gb} GB, rebuilt on the next build"
for wt in $worktrees; do echo "  finished worktree: $wt ($(gb "$wt") GB)"; done
for t in $big_targets; do echo "  build folder of a worktree in use: $t ($(gb "$t") GB), unless it is building"; done
command -v docker >/dev/null && echo "  Docker: dangling images and build cache older than a week"

if [ "$auto" = 0 ]; then
  printf "Delete these? [y/N] "; read -r answer
  case "$answer" in y|Y|yes) ;; *) echo "nothing deleted"; exit 0 ;; esac
fi

for wt in $worktrees; do
  git worktree remove --force "$wt" && say "removed worktree $wt"
done
git worktree prune

for t in $big_targets; do
  [ -d "$t" ] || continue
  if building_in "${t%/target}"; then
    say "clean-dev: $t is in use, it stays"
  else
    size=$(gb "$t"); rm -rf "$t" && say "removed build folder $t (${size} GB)"
  fi
done

if [ "$clean_target" = 1 ] && [ -d target ]; then
  if building; then
    say "clean-dev: a build started meanwhile, the build folder stays"
  else
    cargo clean -q && say "removed build folder (${target_gb} GB)"
  fi
fi

if command -v docker >/dev/null && docker info >/dev/null 2>&1; then
  docker image prune -f >/dev/null && docker builder prune -f --filter until=168h >/dev/null \
    && say "pruned dangling Docker images and old build cache"
fi

say "clean-dev: done, $(df -h / | awk 'NR==2{print $4}') free"
