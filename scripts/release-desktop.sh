#!/usr/bin/env bash
# Releases a version of the desktop app from the founder's Mac, once GitHub has built it
# (docs/ops/releasing.md):
#   1. Fetches the Windows, Linux and unsigned Mac files, and checks that GitHub attests each
#      was built from the release's commit on main.
#   2. Signs the Mac app and has Apple check it (scripts/release-macos.sh).
#   3. Asks. Until your yes nobody has seen anything.
#   4. Publishes the signed updates (scripts/publish-update.sh), and looks at them from
#      outside, as an app does.
#   5. Only then makes the release on GitHub public, and looks at that as a visitor does.
#
#   scripts/release-desktop.sh <version> [--dry-run]
#
# It stops at the first doubt, and can be started again: what is done stays done. --dry-run
# fetches and checks for real, signs ad hoc, and sends nothing: not to Apple, GitHub or the
# update host.
#
# Keys stay on this Mac: codesign asks the keychain for the certificate, notarytool for its
# profile, and scripts/publish-update.sh gets the path of the update key, never its content.
#
# It reads ~/.local/state/yapp/release.env (or YAPP_RELEASE_ENV), lines of NAME=value. None of
# it is secret, but it's this Mac's own word for what an app may trust, so it isn't taken from
# GitHub:
#   YAPP_TEAM_ID             the Developer ID's team
#   YAPP_UPDATE_SOURCE       the update source, the public key, and the next one
#   YAPP_UPDATE_KEY
#   YAPP_UPDATE_NEXT_KEY
#   YAPP_UPDATE_UPLOAD       where updates go (user@host:/path/)
#   YAPP_UPDATE_SSH_CONFIG   an ssh config file for that (optional)
#   YAPP_UPDATE_SIGNING_KEY  the update key's file, 0600 (default ~/yapp-update-current.key)
#   YAPP_NOTARY_PROFILE      (default yapp-notary)
set -euo pipefail
cd "$(dirname "$0")/.."

refuse() { echo >&2; echo "STOPPED: $*" >&2; exit 1; }
say() { echo; echo "==> $*"; }
usage() { echo "usage: scripts/release-desktop.sh <version> [--dry-run]" >&2; exit 2; }

dry_run=no
version=''
for arg in "$@"; do
    case "$arg" in
        --dry-run) dry_run=yes ;;
        -*) usage ;;
        *) [ -z "$version" ] || usage; version=$arg ;;
    esac
done
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || usage
[ "$(uname)" = Darwin ] || refuse "this is for the founder's Mac"
command -v gh >/dev/null || refuse "gh isn't installed"
# shellcheck source=scripts/lib/attested.sh
. scripts/lib/attested.sh
tag=desktop-v$version
work=${YAPP_RELEASE_WORK:-$HOME/.local/state/yapp/releases/$version}

# A field of the GitHub release, as it is now.
release() { gh release view "$tag" --repo "$release_repo" --json "$1" --jq "$2"; }

# ── The code of the release: a clean checkout of its own, which goes on from here ─────────
if [ -z "${YAPP_RELEASE_COMMIT:-}" ]; then
    commit=$(release targetCommitish .targetCommitish) \
        || refuse "there is no release $tag: run the workflow desktop-release first"
    [[ $commit =~ ^[0-9a-f]{40}$ ]] || refuse "the release $tag names no commit, but \"$commit\""
    git fetch --quiet "https://github.com/$release_repo.git" main
    git merge-base --is-ancestor "$commit" FETCH_HEAD || refuse "$commit isn't on main"
    mkdir -p "$work"
    if [ ! -e "$work/src" ]; then
        git worktree add --quiet --force --detach "$work/src" "$commit"
    fi
    [ -f "$work/src/scripts/release-desktop.sh" ] || refuse "$commit is from before this script"
    export YAPP_RELEASE_COMMIT=$commit YAPP_RELEASE_WORK=$work
    exec "$work/src/scripts/release-desktop.sh" "$@"
fi
commit=$YAPP_RELEASE_COMMIT

say "YAPP $version, commit ${commit:0:9}"
[ "$(git rev-parse HEAD)" = "$commit" ] || refuse "$PWD isn't at $commit: delete that folder and start again"
[ -z "$(git status --porcelain)" ] || refuse "$PWD has changes: delete that folder and start again"
[ "$(sed -n 's/^version = "\(.*\)"$/\1/p' apps/desktop-gpui/Cargo.toml | head -n1)" = "$version" ] \
    || refuse "the app at $commit isn't version $version"
[ "$(release targetCommitish .targetCommitish)" = "$commit" ] || refuse "the release's commit has changed"

# ── What this Mac knows ───────────────────────────────────────────────────────────────────
settings=${YAPP_RELEASE_ENV:-$HOME/.local/state/yapp/release.env}
[ -f "$settings" ] || refuse "$settings isn't there (docs/ops/releasing.md, one-time steps)"
unset YAPP_TEAM_ID YAPP_UPDATE_SOURCE YAPP_UPDATE_KEY YAPP_UPDATE_NEXT_KEY YAPP_UPDATE_UPLOAD \
    YAPP_UPDATE_SSH_CONFIG YAPP_UPDATE_SIGNING_KEY YAPP_NOTARY_PROFILE \
    YAPP_RELEASE_BINARY YAPP_RELEASE_OUT YAPP_UPDATE_OUT YAPP_UPDATE_VERSION YAPP_UPDATE_TOOL
while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in '' | '#'*) continue ;; esac
    name=${line%%=*}
    value=${line#*=}
    case "$name" in
        YAPP_TEAM_ID | YAPP_UPDATE_SOURCE | YAPP_UPDATE_KEY | YAPP_UPDATE_NEXT_KEY | YAPP_UPDATE_UPLOAD | \
            YAPP_UPDATE_SSH_CONFIG | YAPP_UPDATE_SIGNING_KEY | YAPP_NOTARY_PROFILE) export "$name=$value" ;;
        *) refuse "$settings: what is \"$name\"?" ;;
    esac
done < "$settings"
# shellcheck source=scripts/lib/update-env.sh
. scripts/lib/update-env.sh
[[ ${YAPP_TEAM_ID:-} =~ ^[A-Z0-9]{10}$ ]] || refuse "$settings: no YAPP_TEAM_ID"
[[ ${YAPP_UPDATE_SOURCE:-} =~ $update_source_re ]] || refuse "$settings: no YAPP_UPDATE_SOURCE"
[[ ${YAPP_UPDATE_KEY:-} =~ $update_key_re ]] || refuse "$settings: no YAPP_UPDATE_KEY"
[ -n "${YAPP_UPDATE_UPLOAD:-}" ] || refuse "$settings: no YAPP_UPDATE_UPLOAD"
export YAPP_UPDATE_SIGNING_KEY="${YAPP_UPDATE_SIGNING_KEY:-$HOME/yapp-update-current.key}"

identity=$(security find-identity -v -p codesigning \
    | sed -n "s/.*\"\(Developer ID Application: .*($YAPP_TEAM_ID)\)\"\$/\1/p" | head -n1)
have_key=yes
[ -f "$YAPP_UPDATE_SIGNING_KEY" ] || have_key=no
if [ "$dry_run" = no ]; then
    [ -n "$identity" ] || refuse "the Developer ID certificate of team $YAPP_TEAM_ID isn't in the keychain"
    [ "$have_key" = yes ] || refuse "the update key isn't at $YAPP_UPDATE_SIGNING_KEY. Never paste it anywhere"
    # Now, not after half of it is out.
    ssh ${YAPP_UPDATE_SSH_CONFIG:+-F "$YAPP_UPDATE_SSH_CONFIG"} -o BatchMode=yes -o ConnectTimeout=15 \
        "${YAPP_UPDATE_UPLOAD%%:*}" true </dev/null || refuse "the update host doesn't answer"
fi
[ -n "$identity" ] || echo "note: no Developer ID certificate here (a dry run needs none)"
[ "$have_key" = yes ] || echo "note: no update key here: signing the updates isn't tried"

# ── What GitHub built ─────────────────────────────────────────────────────────────────────
say "fetch what GitHub built, and check who built it"
zip=YAPP-$version-windows-x86_64.zip
setup=YAPP-$version-windows-x86_64-setup.exe
appimage=YAPP-$version-linux-x86_64.AppImage
targz=YAPP-$version-linux-x86_64.tar.gz
dmg=YAPP-$version-macos-arm64.dmg
unsigned=YAPP-$version-macos-arm64-unsigned.tar.gz
files=$work/files
mkdir -p "$files"

run=$(gh run list --repo "$release_repo" --workflow desktop-release.yml --branch main --commit "$commit" \
    --event workflow_dispatch --status success --limit 1 --json databaseId --jq '.[0].databaseId // empty')
[ -n "$run" ] || refuse "no finished run of desktop-release for $commit: wait for it, or look at what failed"

assets=$(release assets '.assets[].name')
while IFS= read -r asset; do
    case "$asset" in
        "$zip" | "$setup" | "$appimage" | "$targz" | "$dmg" | "$dmg.sha256") ;;
        *) refuse "the release holds a file that isn't ours: $asset" ;;
    esac
done <<<"$assets"

# What is here and attested stays; anything else is fetched again, over what was there.
fetch() { # file
    local new=$work/fetching
    mkdir -p "$new"
    if [ "$1" = "$unsigned" ]; then
        rm -f "${new:?}/${1:?}" # gh run download doesn't write over a file
        gh run download "$run" --repo "$release_repo" --name "macos-unsigned-$version" --dir "$new"
    else
        gh release download "$tag" --repo "$release_repo" --pattern "$1" --dir "$new" --clobber
    fi
    [ -f "$new/$1" ] || refuse "$1 isn't there"
}
for file in "$zip" "$setup" "$appimage" "$targz" "$unsigned"; do
    if [ ! -f "$files/$file" ] || ! is_attested "$files/$file" "$commit" 2>/dev/null; then
        fetch "$file"
        is_attested "$work/fetching/$file" "$commit" \
            || refuse "GitHub doesn't attest that $file was built from $commit"
        mv -f "$work/fetching/$file" "$files/$file"
    fi
    echo "ok: $file"
done

# ── The Mac app ───────────────────────────────────────────────────────────────────────────
sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
# GitHub's own SHA-256 of a file of the release, or nothing.
published_sha() { release assets ".assets[] | select(.name == \"$1\") | .digest" | sed 's/^sha256://'; }
# A DMG of ours that Apple has checked.
finished() { # file
    [ -f "$1" ] && xcrun stapler validate "$1" >/dev/null 2>&1 \
        && codesign --verify --strict -R="anchor apple generic and certificate leaf[subject.OU] = \"$YAPP_TEAM_ID\"" "$1" 2>/dev/null \
        && spctl --assess --type open --context context:primary-signature "$1" 2>/dev/null
}

draft=$(release isDraft .isDraft)
mac=$files/$dmg
if [ "$dry_run" = yes ]; then
    say "sign the Mac app (dry run: ad hoc)"
    scripts/release-macos.sh --dry-run --built "$files/$unsigned"
    mac=$PWD/target/release-macos/$dmg
elif [ "$draft" = false ] || { finished "$mac" && [ "$(sha "$mac")" = "$(published_sha "$dmg")" ]; }; then
    # A second go. What people may already have is never made anew.
    say "the Mac app is signed already"
    if [ ! -f "$mac" ] || [ "$(sha "$mac")" != "$(published_sha "$dmg")" ]; then
        fetch "$dmg"
        finished "$work/fetching/$dmg" || refuse "the published $dmg isn't signed by you and checked by Apple"
        mv -f "$work/fetching/$dmg" "$mac"
    fi
    finished "$mac" || refuse "$dmg isn't signed by you and checked by Apple"
else
    say "sign the Mac app, and have Apple check it (some minutes)"
    YAPP_SIGN_IDENTITY=$identity scripts/release-macos.sh --built "$files/$unsigned"
    cp "target/release-macos/$dmg" "target/release-macos/$dmg.sha256" "$files/"
    finished "$mac" || refuse "$dmg isn't signed by you and checked by Apple"
    tar -czf "$work/symbols-$version-macos-arm64.tar.gz" -C target/release-macos "YAPP-$version-macos-arm64.dSYM"
    gh release upload "$tag" "$mac" "$mac.sha256" --repo "$release_repo" --clobber
fi

# ── Your yes ──────────────────────────────────────────────────────────────────────────────
say "build the tool that signs updates"
nice -n 19 cargo build --release --locked -p yapp-update-tool
export YAPP_UPDATE_TOOL=$PWD/target/release/yapp-update YAPP_UPDATE_VERSION=$version YAPP_UPDATE_DAYS=14

if [ "$dry_run" = no ]; then
    say "ready"
    echo "Checked: Windows, Linux and Mac, all built from ${commit:0:9}. Look at the Mac app first:"
    echo "  $mac"
    [ "$draft" = true ] || echo "The release is public already; this goes on with the updates."
    printf 'Everybody with YAPP gets %s. Type the version to go on: ' "$version"
    answer=''
    read -r answer </dev/tty || true
    [ "$answer" = "$version" ] || refuse "nothing more was published. Start again when you're ready"
    # It may have waited for hours.
    [ "$(release targetCommitish .targetCommitish)" = "$commit" ] || refuse "the release's commit has changed"
fi
# What visitors will download is what was checked here.
for file in "$zip" "$setup" "$appimage" "$targz" "$dmg"; do
    if [ "$file" = "$dmg" ] && [ "$dry_run" = yes ]; then continue; fi
    [ "$(sha "$files/$file")" = "$(published_sha "$file")" ] || refuse "$file in the release isn't the one checked here"
done

# ── Out ───────────────────────────────────────────────────────────────────────────────────
# "stable" is what every installed app listens to; "beta" is for those who chose it.
updates="windows-x86_64 $files/$zip
linux-x86_64 $files/$appimage
macos-aarch64 $mac"
if [ "$have_key" = yes ]; then
    say "sign the updates"
    dry=()
    [ "$dry_run" = no ] || dry=(--dry-run)
    for channel in stable beta; do
        while read -r platform file; do
            YAPP_UPDATE_OUT=target/signed-$channel-$platform \
                scripts/publish-update.sh ${dry[@]+"${dry[@]}"} "$channel" "$platform" "$file" </dev/null
        done <<<"$updates"
    done
fi
[ "$dry_run" = no ] || { say "dry run: all fine, nothing was sent"; exit 0; }

# ── From outside ──────────────────────────────────────────────────────────────────────────
say "look at the updates from outside, as an app does"
look=$work/outside
mkdir -p "$look"
verify_keys=(--key "$YAPP_UPDATE_KEY")
[ -z "${YAPP_UPDATE_NEXT_KEY:-}" ] || verify_keys+=(--next-key "$YAPP_UPDATE_NEXT_KEY")
as_an_app() { # path under the source, file
    curl --fail --silent --show-error --proto =https --max-redirs 0 --output "$2" "$YAPP_UPDATE_SOURCE$1"
}
for channel in stable beta; do
    while read -r platform file; do
        manifest=$look/$channel-$platform.json
        as_an_app "$channel/$platform.json" "$manifest"
        as_an_app "$channel/$platform.json.sig" "$manifest.sig"
        as_an_app "downloads/$(basename "$file")" "$look/update"
        [ "$(sha "$look/update")" = "$(sha "$file")" ] || refuse "apps get another $(basename "$file")"
        "$YAPP_UPDATE_TOOL" verify --manifest "$manifest" --sig "$manifest.sig" "${verify_keys[@]}" \
            --source "$YAPP_UPDATE_SOURCE" --file "$look/update" >/dev/null \
            || refuse "the $channel update for $platform isn't $version"
        echo "ok: $channel $platform"
    done <<<"$updates"
done

if [ "$draft" = true ]; then
    say "make the release public"
    gh release edit "$tag" --repo "$release_repo" --draft=false
fi
say "look at the release from outside, as a visitor does"
for file in "$zip" "$setup" "$appimage" "$targz" "$dmg"; do
    # GitHub may need a moment after the release went public.
    curl --fail --silent --show-error --location --proto =https --proto-redir =https \
        --retry 5 --retry-delay 5 --retry-all-errors --output "$look/download" \
        "https://github.com/$release_repo/releases/download/$tag/$file"
    [ "$(sha "$look/download")" = "$(sha "$files/$file")" ] || refuse "visitors get another $file"
    echo "ok: $file"
done
echo
echo "DONE. YAPP $version is out for Windows, Linux and Mac."
echo "Keep the Mac symbols: $work/symbols-$version-macos-arm64.tar.gz"
