#!/usr/bin/env bash
# Publishes one update (beta slice 3, step 7; ADR-0018). It runs on the founder's Mac
# (docs/ops/releasing.md), and does these steps:
#   1. Signs the manifest for one channel and platform with the founder's offline key.
#   2. Checks it with the app's own verifier.
#   3. Uploads the download, then the signature, then the manifest.
#   4. Fetches what was published and checks it again.
#
#   scripts/publish-update.sh [--dry-run] [--only <step>] <stable|beta> <platform> <download>
#
# --only does one part, for scripts/release-desktop.sh, which signs everything before anything
# goes out and has every download in place before the first manifest: `sign` (steps 1 and 2),
# `download` (uploads it and fetches it back), then `manifest` (uploads the signature and the
# manifest that `sign` left in YAPP_UPDATE_OUT, and checks them).
#
# Platforms: macos-aarch64, windows-x86_64, linux-x86_64. --dry-run signs and checks
# here, then prints the uploads and the checks of what was published instead of running
# them: no network.
#
# Why that order: an app fetches the manifest, then its signature. A check made
# mid-upload sees a pair that doesn't match. It fetches again and calls that "changed,
# retry later", never tampering. The download is in place before any manifest names it.
#
# Environment:
#   YAPP_UPDATE_SOURCE       the update source the apps were built with (https, ends in /)
#   YAPP_UPDATE_KEY          the public key the apps trust (base64)
#   YAPP_UPDATE_NEXT_KEY     the next public key, if the apps trust one (optional)
#   YAPP_UPDATE_KEY_COMMAND  a command that prints the private key, say your password
#                            manager's. It goes straight into the signing tool: never into an
#                            argument, the environment or a file.
#   YAPP_UPDATE_SIGNING_KEY  without a command: a file only you can read (0600), or `-`
#                            (the default) to read the key from stdin. Never on a server or
#                            in CI.
#   YAPP_UPDATE_UPLOAD       the update source's folder for scp, user@host:/path/ (not
#                            needed for --dry-run; *the update host is to decide*)
#   YAPP_UPDATE_SSH_CONFIG   an ssh config file for scp (optional)
#   YAPP_UPDATE_VERSION      the version (default: apps/desktop-gpui/Cargo.toml's)
#   YAPP_UPDATE_DAYS         how long the manifest lives, 1 to 14 days (default 7)
#   YAPP_UPDATE_TOOL         a built yapp-update (default: built here)
#   YAPP_UPDATE_OUT          where the signed files go (default target/update-publish)
set -euo pipefail
cd "$(dirname "$0")/.."

usage() { echo "usage: scripts/publish-update.sh [--dry-run] [--only sign|download|manifest] <stable|beta> <platform> <download>" >&2; exit 2; }
refuse() { echo "$*" >&2; exit 1; }

dry_run=no
only=all
args=()
while [ $# -gt 0 ]; do
    case "$1" in
        --dry-run) dry_run=yes ;;
        --only) [[ ${2:-} =~ ^(sign|download|manifest)$ ]] || usage; only=$2; shift ;;
        -*) usage ;;
        *) args+=("$1") ;;
    esac
    shift
done
[ ${#args[@]} -eq 3 ] || usage
channel=${args[0]}
platform=${args[1]}
file=${args[2]}
[[ $channel =~ ^(stable|beta)$ ]] || refuse "channel: stable or beta"
[[ $platform =~ ^(macos-aarch64|windows-x86_64|linux-x86_64)$ ]] || refuse "platform: macos-aarch64, windows-x86_64 or linux-x86_64"
[ -f "$file" ] || refuse "$file: no such file"

# shellcheck source=scripts/lib/update-env.sh
. scripts/lib/update-env.sh
source=${YAPP_UPDATE_SOURCE:-}
[ -n "$source" ] || refuse "set YAPP_UPDATE_SOURCE to the update source the apps were built with"
[[ $source =~ $update_source_re ]] || refuse "YAPP_UPDATE_SOURCE: an https URL ending in /"
[[ ${YAPP_UPDATE_KEY:-} =~ $update_key_re ]] || refuse "set YAPP_UPDATE_KEY to the public key the apps trust (base64)"
# The keys the apps trust, for signing (--expect-key) and for checking (--key); the next
# key in both, so a manifest signed with it after a rotation checks out.
keys=(--expect-key "$YAPP_UPDATE_KEY")
verify_keys=(--key "$YAPP_UPDATE_KEY")
if [ -n "${YAPP_UPDATE_NEXT_KEY:-}" ]; then
    [[ $YAPP_UPDATE_NEXT_KEY =~ $update_key_re ]] || refuse "YAPP_UPDATE_NEXT_KEY: a public key (base64)"
    keys+=(--next-key "$YAPP_UPDATE_NEXT_KEY")
    verify_keys+=(--next-key "$YAPP_UPDATE_NEXT_KEY")
fi
upload=${YAPP_UPDATE_UPLOAD:-}
if [ "$dry_run" = yes ]; then
    upload=${upload:-user@update-host:/path/}
else
    [ -n "$upload" ] || refuse "set YAPP_UPDATE_UPLOAD to the update source's folder (user@host:/path/)"
fi
[[ $upload =~ ^[A-Za-z0-9._@-]+:/[^\ ]*/$ ]] || refuse "YAPP_UPDATE_UPLOAD: user@host:/path/ (ending in /)"

ssh_config=()
if [ -n "${YAPP_UPDATE_SSH_CONFIG:-}" ]; then
    [ -f "$YAPP_UPDATE_SSH_CONFIG" ] || refuse "YAPP_UPDATE_SSH_CONFIG: no such file"
    ssh_config=(-F "$YAPP_UPDATE_SSH_CONFIG")
fi

version=${YAPP_UPDATE_VERSION:-$(sed -n 's/^version = "\(.*\)"$/\1/p' apps/desktop-gpui/Cargo.toml | head -n1)}
name=$(basename "$file")
# The file must be this version's, for this platform's system: YAPP-<version>-<os>-…,
# so YAPP-1.4.0-rc.1-… is never taken for 1.4.0.
os=${platform%%-*}
[[ $name == "YAPP-$version-$os-"* ]] || refuse "$name isn't version $version's $os download"

# Steps that touch the update host: printed in a dry run.
step() {
    if [ "$dry_run" = yes ]; then
        printf '[dry run, not run]'; printf ' %q' "$@"; printf '\n'
    else
        "$@"
    fi
}

tool=${YAPP_UPDATE_TOOL:-}
if [ -z "$tool" ]; then
    nice -n 19 env CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" \
        cargo build --release --locked -p yapp-update-tool </dev/null # the key may be there
    tool=target/release/yapp-update
fi
# Where the signed files go: emptied before signing, so only under target/, or a folder that
# is new or empty.
out=${YAPP_UPDATE_OUT:-target/update-publish}
manifest="$out/$channel/$platform.json"
published="$out/published"

sign() { # the tool's other arguments
    if [ -n "${YAPP_UPDATE_KEY_COMMAND:-}" ]; then
        /bin/bash -c "$YAPP_UPDATE_KEY_COMMAND" </dev/null | "$tool" sign --key - "$@"
    else
        "$tool" sign --key "${YAPP_UPDATE_SIGNING_KEY:--}" "$@"
    fi
}
if [ "$only" = all ] || [ "$only" = sign ]; then
    if [[ $out == target/* && $out != *..* ]]; then
        rm -rf "${out:?}"
    elif [ -e "$out" ] && [ -n "$(ls -A "$out" 2>/dev/null || echo file)" ]; then
        refuse "YAPP_UPDATE_OUT: $out isn't empty; use a folder under target/, or a new one"
    fi
    echo "==> sign $channel $platform $version"
    sign "${keys[@]}" --source "$source" \
        --channel "$channel" --platform "$platform" --version "$version" --file "$file" \
        --out "$out" --days "${YAPP_UPDATE_DAYS:-7}"
fi
if [ "$only" != download ]; then
    "$tool" verify --manifest "$manifest" --sig "$manifest.sig" "${verify_keys[@]}" \
        --source "$source" --file "$file"
fi
[ "$only" != sign ] || exit 0

mkdir -p "$published"
fetch() { # url file
    step curl --fail --silent --show-error --proto =https --max-redirs 0 --output "$2" "$1"
}
if [ "$only" = all ]; then
    echo "==> upload: the download, then the signature, then the manifest"
else
    echo "==> upload $channel $platform: the $only"
fi
if [ "$only" != manifest ]; then
    step scp -q ${ssh_config[@]+"${ssh_config[@]}"} "$file" "${upload}downloads/$name"
fi
if [ "$only" = download ]; then
    fetch "${source}downloads/$name" "$published/$name"
    [ "$dry_run" = yes ] || cmp -s "$file" "$published/$name" \
        || refuse "the published $name isn't the one here (a cache? publish again)"
    exit 0
fi
step scp -q ${ssh_config[@]+"${ssh_config[@]}"} "$manifest.sig" "${upload}$channel/$platform.json.sig"
step scp -q ${ssh_config[@]+"${ssh_config[@]}"} "$manifest" "${upload}$channel/$platform.json"

echo "==> check what was published, as an app fetches it"
fetch "${source}$channel/$platform.json" "$published/$platform.json"
fetch "${source}$channel/$platform.json.sig" "$published/$platform.json.sig"
fetch "${source}downloads/$name" "$published/$name"
if [ "$dry_run" = yes ]; then
    echo "[dry run, not run] compare the published manifest and signature with $out, and verify them"
else
    cmp -s "$manifest" "$published/$platform.json" \
        || refuse "the published manifest isn't the one signed here (a cache? publish again)"
    cmp -s "$manifest.sig" "$published/$platform.json.sig" \
        || refuse "the published signature isn't the one made here"
    "$tool" verify --manifest "$published/$platform.json" --sig "$published/$platform.json.sig" \
        "${verify_keys[@]}" --source "$source" --file "$published/$name"
fi
echo "==> done: $channel $platform $version"
