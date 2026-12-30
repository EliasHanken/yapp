#!/usr/bin/env bash
# apt-get for the jobs on GitHub's Ubuntu machines, which gives up on a mirror that doesn't
# answer. On 2026-12-29 one `apt-get update` stood still for an hour, until the job's own limit:
# the first mirror was gone, and the second answered.
#
#   apt.sh update
#   apt.sh install <package>...
#
# - Acquire::http::Timeout goes for connecting and for waiting for data, and https takes it
#   over (apt-transport-http(1), apt-transport-https(1)). After it apt goes on to the next
#   mirror, if the list has one (apt-transport-mirror(1)).
# - Acquire::Retries is 0 on purpose. With 1 or more (Ubuntu's apt has 3), apt 2.8 can wait for
#   good for a file it has given up on, with a second mirror that works
#   (https://bugs.launchpad.net/ubuntu/+source/apt/+bug/2139418).
# - So we try again ourselves: `timeout` ends the whole command, also when a mirror sends a
#   byte now and then and never meets apt's limit, and what fetches gets one more try.
#
# A mirror that's gone costs 4 minutes at most in `update`, and 8 in `install`.
set -euo pipefail

options=(-q -o Acquire::http::Timeout=10 -o Acquire::https::Timeout=10 -o Acquire::Retries=0)

# Run apt-get with the rest for at most $1 seconds.
limited() {
  local seconds="$1" status=0
  shift
  # Under sudo, so that it may end what root runs. apt's helpers are in its group and end too.
  sudo timeout --verbose --kill-after=10 "$seconds" \
    env DEBIAN_FRONTEND=noninteractive apt-get "${options[@]}" "$@" || status=$?
  case "$status" in
    0) ;;
    124 | 137) echo "::warning::apt-get $1 took longer than $seconds seconds and was ended" ;;
    *) echo "::warning::apt-get $1 failed ($status)" ;;
  esac
  return "$status"
}

# The same, twice at most.
fetch() {
  limited "$@" && return
  echo "Once more in 10 seconds"
  sleep 10
  limited "$@" && return
  echo "::error::apt-get $2 failed twice. Unless apt names another reason above, a package mirror is down: run the job again later."
  return 1
}

case "${1:-}" in
  update)
    # Without --error-on, apt only warns of a list it couldn't fetch, and the install after it
    # says that a package doesn't exist.
    fetch 120 update --error-on=any
    ;;
  install)
    shift
    # Fetched first, so that only that is ended and tried again, never dpkg in the middle.
    fetch 240 install -y --no-install-recommends --download-only "$@"
    limited 300 install -y --no-install-recommends --no-download "$@" || {
      echo "::error::apt-get couldn't install what it had fetched"
      exit 1
    }
    ;;
  *)
    echo "apt.sh update, or apt.sh install <package>..." >&2
    exit 2
    ;;
esac
