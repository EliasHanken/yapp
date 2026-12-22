#!/bin/bash
# One or more scenarios of `terminal-spike-call measure`, in a clean environment.
bin=$(cd "$(dirname "$0")" && pwd)/target/release
for s in "$@"; do
  home=$(mktemp -d /private/tmp/yts.XXXX); cd "$home" || exit 1
  env -i HOME="$home" PATH=/usr/bin:/bin TERM=xterm-256color LANG=en_US.UTF-8 USER=tester SHELL=/bin/zsh "$bin/terminal-spike-call" measure "$s" 2>&1
  cd /; rm -rf "$home"
done
