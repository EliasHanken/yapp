#!/bin/bash
# The Ctrl+Y tests, in a clean environment with a temporary HOME: nobody's own dotfiles,
# history or variables are read.
set -e
bin=$(cd "$(dirname "$0")" && pwd)/target/release
home=$(mktemp -d /private/tmp/yts.XXXX)
trap 'rm -rf "$home"' EXIT
cd "$home"
env -i HOME="$home" ${YAPP_TRY_OLD_BASH:+YAPP_TRY_OLD_BASH=1} PATH=/usr/bin:/bin TERM=xterm-256color LANG=en_US.UTF-8 USER=tester SHELL=/bin/zsh "$bin/drive" "$@"
