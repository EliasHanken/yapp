#!/usr/bin/env bash
# Checks the update values a build is about to compile in (YAPP_UPDATE_SOURCE,
# YAPP_UPDATE_KEY, YAPP_UPDATE_NEXT_KEY), with the shapes release-macos.sh uses. Run by
# desktop-release.yml before the Windows and Linux builds.
#   - None set: a warning; that build won't check for updates.
#   - Only one of the source and the key, or anything malformed: it fails.
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=scripts/lib/update-env.sh
. scripts/lib/update-env.sh

fail() { echo "::error::$*" >&2; exit 1; }
source=${YAPP_UPDATE_SOURCE:-}
key=${YAPP_UPDATE_KEY:-}
next=${YAPP_UPDATE_NEXT_KEY:-}
if [ -z "$source" ] && [ -z "$key" ]; then
    [ -z "$next" ] || fail "YAPP_UPDATE_NEXT_KEY is set without YAPP_UPDATE_SOURCE and YAPP_UPDATE_KEY"
    echo "::warning::no YAPP_UPDATE_SOURCE or YAPP_UPDATE_KEY: this build won't check for updates"
    exit 0
fi
[[ $source =~ $update_source_re ]] || fail "YAPP_UPDATE_SOURCE: an https URL ending in /"
[[ $key =~ $update_key_re ]] || fail "YAPP_UPDATE_KEY: an update public key (base64, 44 characters)"
[ -z "$next" ] || [[ $next =~ $update_key_re ]] || fail "YAPP_UPDATE_NEXT_KEY: an update public key (base64, 44 characters)"
echo "update values: ok"
