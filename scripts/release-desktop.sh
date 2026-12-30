#!/usr/bin/env bash
# Releases a version of the desktop app from the founder's Mac, once GitHub has built it
# (docs/ops/releasing.md):
#   1. Fetches the Windows, Linux and unsigned Mac files, and checks that GitHub attests each
#      for the release's commit on main, from a run on GitHub's own machines
#      (scripts/lib/attested.sh). Looks at what the update host has now: never an older version.
#   2. Signs the Mac app and has Apple check it (scripts/release-macos.sh).
#   3. Asks. Until your yes nobody has seen anything, and the update key isn't asked for.
#   4. Signs all updates, then publishes them (scripts/publish-update.sh), every download
#      before the first manifest, and looks at them from outside, as an app does.
#   5. Compares the release with what was checked here once more, makes it public, and looks at
#      that as a visitor does. If that isn't right, it makes the release a draft again.
#
#   scripts/release-desktop.sh <version> [--dry-run]
#
# It stops at the first doubt, and can be started again: what is done stays done. The DMG made
# here is known by its SHA-256 (<version>/made), and no other is ever taken for it. --dry-run
# fetches and checks for real, signs ad hoc and the updates with a key made for that, and
# sends nothing: not to Apple, GitHub or the update host.
#
# Keys stay on this Mac: codesign asks the keychain for the certificate, and notarytool for its
# profile. The update key goes from the command that prints it straight into the signing tool,
# once for each of the six updates; this script never sees it. That tool is built first.
#
# It reads ~/.local/state/yapp/release.env (or YAPP_RELEASE_ENV), lines of NAME=value. None of
# it is secret. The first four are this Mac's own word for what an app may trust: all three apps
# are built with what packaging/update-values.env says, and this goes on only if that file, at
# the release's commit, says the same:
#   YAPP_TEAM_ID             the Developer ID's team
#   YAPP_UPDATE_SOURCE       the update source, the public key, and the next one
#   YAPP_UPDATE_KEY
#   YAPP_UPDATE_NEXT_KEY
#   YAPP_UPDATE_UPLOAD       where updates go (user@host:/path/)
#   YAPP_UPDATE_SSH_CONFIG   an ssh config file for that (optional)
#   YAPP_UPDATE_KEY_COMMAND  a command that prints the update key, say your password manager's
#   YAPP_UPDATE_SIGNING_KEY  or, second best, the key's file, 0600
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
# Main as it is now, into `main`. The release's commit must be on it: only main is released.
look_at_main() {
    git fetch --quiet "https://github.com/$release_repo.git" refs/heads/main || refuse "main can't be fetched from GitHub"
    main=$(git rev-parse FETCH_HEAD)
    git merge-base --is-ancestor "$commit" "$main" || refuse "$commit isn't on main"
}
# The release's tag names this commit, or there is none yet: going public makes it.
look_at_tag() {
    local at
    at=$(gh api "repos/$release_repo/git/matching-refs/tags/$tag" \
        --jq ".[] | select(.ref == \"refs/tags/$tag\") | \"\(.object.type) \(.object.sha)\"") \
        || refuse "GitHub doesn't say whether there is a tag $tag"
    [ "$at" = "commit $commit" ] || { [ -z "$at" ] && [ "${1:-}" != needed ]; } \
        || refuse "the tag $tag isn't at the release's commit, but at: ${at:-nothing}"
}

# ── The code of the release: a clean checkout of its own, which goes on from here ─────────
if [ -z "${YAPP_RELEASE_COMMIT:-}" ]; then
    commit=$(release targetCommitish .targetCommitish) \
        || refuse "there is no release $tag: run the workflow desktop-release first"
    [[ $commit =~ ^[0-9a-f]{40}$ ]] || refuse "the release $tag names no commit, but \"$commit\""
    look_at_main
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
[ "$(git rev-parse HEAD)" = "$commit" ] || refuse "$PWD isn't at $commit: delete $work and start again"
[ -z "$(git status --porcelain)" ] || refuse "$PWD has changes: delete $work and start again"
[ "$(sed -n 's/^version = "\(.*\)"$/\1/p' apps/desktop-gpui/Cargo.toml | head -n1)" = "$version" ] \
    || refuse "the app at $commit isn't version $version"
[ "$(release targetCommitish .targetCommitish)" = "$commit" ] || refuse "the release's commit has changed"
look_at_tag

unset YAPP_TEAM_ID YAPP_UPDATE_SOURCE YAPP_UPDATE_KEY YAPP_UPDATE_NEXT_KEY YAPP_UPDATE_UPLOAD \
    YAPP_UPDATE_SSH_CONFIG YAPP_UPDATE_KEY_COMMAND YAPP_UPDATE_SIGNING_KEY YAPP_NOTARY_PROFILE \
    YAPP_RELEASE_BINARY YAPP_RELEASE_OUT YAPP_UPDATE_OUT YAPP_UPDATE_VERSION YAPP_UPDATE_TOOL

# Before anything about a key is known here: building runs code of others.
say "build the tool that signs updates"
nice -n 19 cargo build --release --locked -p yapp-update-tool </dev/null
export YAPP_UPDATE_TOOL=$PWD/target/release/yapp-update YAPP_UPDATE_VERSION=$version YAPP_UPDATE_DAYS=14

# ── What this Mac knows ───────────────────────────────────────────────────────────────────
settings=${YAPP_RELEASE_ENV:-$HOME/.local/state/yapp/release.env}
[ -f "$settings" ] || refuse "$settings isn't there (docs/ops/releasing.md, one-time steps)"
while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in '' | '#'*) continue ;; esac
    name=${line%%=*}
    value=${line#*=}
    case "$name" in
        YAPP_TEAM_ID | YAPP_UPDATE_SOURCE | YAPP_UPDATE_KEY | YAPP_UPDATE_NEXT_KEY | YAPP_UPDATE_UPLOAD | \
            YAPP_UPDATE_SSH_CONFIG | YAPP_UPDATE_KEY_COMMAND | YAPP_UPDATE_SIGNING_KEY | YAPP_NOTARY_PROFILE) export "$name=$value" ;;
        *) refuse "$settings: what is \"$name\"?" ;;
    esac
done < "$settings"
# shellcheck source=scripts/lib/update-env.sh
. scripts/lib/update-env.sh
[[ ${YAPP_TEAM_ID:-} =~ $update_team_re ]] || refuse "$settings: no YAPP_TEAM_ID"
[[ ${YAPP_UPDATE_SOURCE:-} =~ $update_source_re ]] || refuse "$settings: no YAPP_UPDATE_SOURCE"
[[ ${YAPP_UPDATE_KEY:-} =~ $update_key_re ]] || refuse "$settings: no YAPP_UPDATE_KEY"
[[ ${YAPP_UPDATE_NEXT_KEY:-} =~ $update_key_re ]] || refuse "$settings: no YAPP_UPDATE_NEXT_KEY"
[ -n "${YAPP_UPDATE_UPLOAD:-}" ] || refuse "$settings: no YAPP_UPDATE_UPLOAD"
# What all three apps were built with is what this Mac trusts.
built_with=$(scripts/update-values.sh --team) || refuse "packaging/update-values.env at ${commit:0:9} isn't right"
while IFS= read -r line; do
    name=${line%%=*}
    [ "${line#*=}" = "${!name}" ] || refuse "packaging/update-values.env at ${commit:0:9} has another $name than $settings"
done <<<"$built_with"

identity=$(security find-identity -v -p codesigning \
    | sed -n "s/.*\"\(Developer ID Application: .*($YAPP_TEAM_ID)\)\"\$/\1/p" | head -n1)
if [ "$dry_run" = no ]; then
    [ -n "$identity" ] || refuse "the Developer ID certificate of team $YAPP_TEAM_ID isn't in the keychain"
    if [ -z "${YAPP_UPDATE_KEY_COMMAND:-}" ]; then
        [ -n "${YAPP_UPDATE_SIGNING_KEY:-}" ] \
            || refuse "$settings: no YAPP_UPDATE_KEY_COMMAND, so nothing says where the update key is"
        [ -f "$YAPP_UPDATE_SIGNING_KEY" ] || refuse "the update key isn't at $YAPP_UPDATE_SIGNING_KEY. Never paste it anywhere"
        [ "$(stat -f %Lp "$YAPP_UPDATE_SIGNING_KEY")" = 600 ] || refuse "others can read the update key: chmod 600 $YAPP_UPDATE_SIGNING_KEY"
    fi
    # Now, not after half of it is out.
    ssh ${YAPP_UPDATE_SSH_CONFIG:+-F "$YAPP_UPDATE_SSH_CONFIG"} -o BatchMode=yes -o ConnectTimeout=15 \
        "${YAPP_UPDATE_UPLOAD%%:*}" true </dev/null || refuse "the update host doesn't answer"
fi

# ── What GitHub built ─────────────────────────────────────────────────────────────────────
say "fetch what GitHub built, and check that it did"
zip=YAPP-$version-windows-x86_64.zip
setup=YAPP-$version-windows-x86_64-setup.exe
appimage=YAPP-$version-linux-x86_64.AppImage
targz=YAPP-$version-linux-x86_64.tar.gz
dmg=YAPP-$version-macos-arm64.dmg
unsigned=YAPP-$version-macos-arm64-unsigned.tar.gz
files=$work/files
mkdir -p "$files"

# The newest run that built all of it on GitHub's machines. A `trial` succeeds too, without that.
run=''
runs=$(gh run list --repo "$release_repo" --workflow desktop-release.yml --branch main --commit "$commit" \
    --event workflow_dispatch --status success --limit 20 --json databaseId --jq '.[].databaseId')
for one in $runs; do
    if is_githubs_run "$one"; then run=$one; break; fi
done
[ -n "$run" ] || refuse "no finished run of desktop-release for $commit: wait for it, or look at what failed"
echo "run $run"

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
# Attested under its own name, and by that run.
ours() { is_attested "$1" "$commit" "$2" && [ "$attested_run" = "$run" ]; } # file name
for file in "$zip" "$setup" "$appimage" "$targz" "$unsigned"; do
    if [ ! -f "$files/$file" ] || ! ours "$files/$file" "$file" 2>/dev/null; then
        fetch "$file"
        ours "$work/fetching/$file" "$file" || refuse "GitHub doesn't attest $file for run $run at $commit"
        mv -f "$work/fetching/$file" "$files/$file"
    fi
    echo "ok: $file"
done

sha() { shasum -a 256 "$1" | cut -d' ' -f1; }

# ── What the update host has now ──────────────────────────────────────────────────────────
say "what apps are offered now"
now=$work/now
mkdir -p "$now"
verify_keys=(--key "$YAPP_UPDATE_KEY" --next-key "$YAPP_UPDATE_NEXT_KEY")

older() { # version version: whether the first comes before the second
    awk -v a="$1" -v b="$2" 'BEGIN {
        pa = index(a, "-"); pb = index(b, "-")
        split(pa ? substr(a, 1, pa - 1) : a, x, "."); split(pb ? substr(b, 1, pb - 1) : b, y, ".")
        for (i = 1; i <= 3; i++) if (x[i] + 0 != y[i] + 0) exit !(x[i] + 0 < y[i] + 0)
        # 0.0.12-rc.1 comes before 0.0.12. Between two of those the updater decides.
        exit !(pa && !pb) }'
}
# The version and SHA-256 the host offers, from a manifest that our key signed, an expired one
# too. Nothing if it has none yet.
offered() { # channel platform
    local file=$now/$1-$2.json end code said
    for end in '' .sig; do
        code=$(curl --silent --show-error --proto =https --max-redirs 0 --output "$file$end" \
            --write-out '%{http_code}' "$YAPP_UPDATE_SOURCE$1/$2.json$end") || return 1
        [ "$code" != 404 ] || { [ -z "$end" ] && return 0; return 1; }
        [ "$code" = 200 ] || { echo "the update host answers $code" >&2; return 1; }
    done
    # The signature is what it looks at first: "it expired" means that it was ours.
    said=$("$YAPP_UPDATE_TOOL" verify --manifest "$file" --sig "$file.sig" "${verify_keys[@]}" 2>&1) \
        || [[ $said == "yapp-update: it expired at "* ]] || { echo "$said" >&2; return 1; }
    echo "$(plutil -extract version raw "$file") $(plutil -extract sha256 raw "$file")"
}
dmg_out=''
for channel in stable beta; do
    for platform in windows-x86_64 linux-x86_64 macos-aarch64; do
        there=$(offered "$channel" "$platform") || refuse "the $channel manifest for $platform on the update host isn't right"
        [ -n "$there" ] || { echo "$channel $platform: nothing yet"; continue; }
        read -r its_version its_sha <<<"$there"
        [[ $its_version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ && $its_sha =~ ^[0-9a-f]{64}$ ]] \
            || refuse "the $channel manifest for $platform can't be read"
        echo "$channel $platform: $its_version"
        ! older "$version" "$its_version" || refuse "apps are offered $its_version already, which is newer than $version"
        [ "$its_version" = "$version" ] || continue
        case "$platform" in
            windows-*) [ "$its_sha" = "$(sha "$files/$zip")" ] || refuse "apps are offered another $zip" ;;
            linux-*) [ "$its_sha" = "$(sha "$files/$appimage")" ] || refuse "apps are offered another $appimage" ;;
            *) [ -z "$dmg_out" ] || [ "$dmg_out" = "$its_sha" ] || refuse "stable and beta offer different DMGs"
                dmg_out=$its_sha ;;
        esac
    done
done

# ── The Mac app ───────────────────────────────────────────────────────────────────────────
# GitHub's own SHA-256 of a file of the release, or nothing.
published_sha() { release assets ".assets[] | select(.name == \"$1\") | .digest" | sed 's/^sha256://'; }
team_only="anchor apple generic and certificate leaf[subject.OU] = \"$YAPP_TEAM_ID\""
# A DMG of ours that Apple has checked, with this version's app in it, which it has too.
finished() { # file
    local at=$work/mounted app good=no
    xcrun stapler validate "$1" >/dev/null 2>&1 || return 1
    codesign --verify --strict -R="$team_only" "$1" 2>/dev/null || return 1
    spctl --assess --type open --context context:primary-signature "$1" 2>/dev/null || return 1
    mkdir -p "$at"
    hdiutil attach -quiet -nobrowse -readonly -mountpoint "$at" "$1" || return 1
    app=$at/YAPP.app
    if [ "$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist" 2>/dev/null)" != "$version" ]; then
        echo "the app in $1 isn't $version" >&2
    elif codesign --verify --deep --strict -R="$team_only and identifier \"dev.yapp.desktop\"" "$app" 2>/dev/null \
        && xcrun stapler validate "$app" >/dev/null 2>&1; then
        good=yes
    fi
    hdiutil detach -quiet "$at" || hdiutil detach -quiet -force "$at" || return 1
    [ "$good" = yes ]
}

draft=$(release isDraft .isDraft)
mac=$files/$dmg
if [ "$dry_run" = yes ]; then
    say "sign the Mac app (dry run: ad hoc)"
    scripts/release-macos.sh --dry-run --built "$files/$unsigned"
    mac=$PWD/target/release-macos/$dmg
else
    # Which DMG is this version's: the one noted as it was made here, or else the one apps are
    # offered in a manifest that our key signed. Every older DMG of ours is signed and checked
    # by Apple too, so that alone says nothing.
    want=''
    if [ -f "$work/made" ]; then
        read -r want made_from < "$work/made"
        [[ $want =~ ^[0-9a-f]{64}$ && $made_from = "$commit" ]] || refuse "$work/made isn't about $commit"
        [ -z "$dmg_out" ] || [ "$dmg_out" = "$want" ] || refuse "apps are offered another $dmg than the one made here"
    fi
    want=${want:-$dmg_out}
    if [ -n "$want" ] && [ -f "$mac" ] && [ "$(sha "$mac")" = "$want" ]; then
        say "the Mac app is signed already"
    elif [ -n "$want" ] && [ "$(published_sha "$dmg")" = "$want" ]; then
        say "the Mac app is signed already: fetch it"
        fetch "$dmg"
        [ "$(sha "$work/fetching/$dmg")" = "$want" ] || refuse "GitHub gives another $dmg than the one made here"
        mv -f "$work/fetching/$dmg" "$mac"
    elif [ "$draft" = false ] || [ -n "$dmg_out" ]; then
        # What people may already have is never made anew.
        refuse "$version is out, and its $dmg isn't here: nothing says that the one on GitHub is the one made here"
    else
        say "sign the Mac app, and have Apple check it (some minutes)"
        YAPP_SIGN_IDENTITY=$identity scripts/release-macos.sh --built "$files/$unsigned"
        cp "target/release-macos/$dmg" "$files/"
        finished "$mac" || refuse "$dmg isn't YAPP $version, signed by you and checked by Apple"
        want=$(sha "$mac")
        echo "$want $commit" > "$work/made"
        tar -czf "$work/symbols-$version-macos-arm64.tar.gz" -C target/release-macos "YAPP-$version-macos-arm64.dSYM"
    fi
    finished "$mac" || refuse "$dmg isn't YAPP $version, signed by you and checked by Apple"
    (cd "$files" && shasum -a 256 "$dmg" > "$dmg.sha256")
    if [ "$(published_sha "$dmg")" != "$want" ] || [ "$(published_sha "$dmg.sha256")" != "$(sha "$mac.sha256")" ]; then
        [ "$draft" = true ] || refuse "the public release has another $dmg than the one made here"
        gh release upload "$tag" "$mac" "$mac.sha256" --repo "$release_repo" --clobber
    fi
fi

# ── Your yes ──────────────────────────────────────────────────────────────────────────────
# The release is what was checked here, all of it at one look: its commit, its tag, whether it is
# a draft, and each file by name and SHA-256, with none missing and none more.
look_at_release() {
    local there line name wanted=("$zip" "$setup" "$appimage" "$targz" "$dmg" "$dmg.sha256") seen=0
    [ "$dry_run" = yes ] || [ "$(sha "$mac")" = "$want" ] || refuse "$mac has changed"
    there=$(release assets,isDraft,targetCommitish \
        '"\(.targetCommitish) \(.isDraft)", (.assets[] | "\(.digest) \(.name)")') || refuse "GitHub doesn't show the release"
    { read -r line
      [ "${line% *}" = "$commit" ] || refuse "the release's commit has changed"
      [ "${line##* }" = "$draft" ] || refuse "somebody else made the release public, or a draft again"
      while read -r line name; do
          case " ${wanted[*]} " in *" $name "*) ;; *) refuse "the release holds a file that isn't ours: $name" ;; esac
          # A dry run makes a DMG of its own, which isn't in the release.
          case "$dry_run $name" in "yes $dmg"*) continue ;; esac
          [ "$line" = "sha256:$(sha "$files/$name")" ] || refuse "$name in the release isn't the one checked here"
          seen=$((seen + 1))
      done
      [ "$seen" = "$([ "$dry_run" = yes ] && echo 4 || echo 6)" ] || refuse "a file is missing in the release"
    } <<<"$there"
    look_at_tag
}
if [ "$dry_run" = no ]; then
    say "ready"
    echo "Checked: Windows, Linux and Mac, all built from ${commit:0:9}. Look at the Mac app first:"
    echo "  $mac"
    [ "$draft" = true ] || echo "The release is public already; this goes on with the updates."
    look_at_main
    ahead=$(git rev-list --count "$commit..$main")
    echo
    echo "Commit ${commit:0:9}, $(git log -1 --format=%cd --date=format-local:'%Y-%m-%d %H:%M' "$commit"):"
    echo "  $(git log -1 --format=%s "$commit" | LC_ALL=C tr -d '\000-\037\177')"
    case "$ahead" in
        0) echo "It is the newest on main." ;;
        1) echo "main is 1 commit ahead of it, which isn't in this version." ;;
        *) echo "main is $ahead commits ahead of it, which aren't in this version." ;;
    esac
    printf 'Everybody with YAPP gets %s. Type the version to go on: ' "$version"
    answer=''
    read -r answer </dev/tty || true
    [ "$answer" = "$version" ] || refuse "nothing more was published. Start again when you're ready"
fi
# It may have waited for hours.
look_at_release

# ── Out ───────────────────────────────────────────────────────────────────────────────────
# "stable" is what every installed app listens to; "beta" is for those who chose it.
updates="windows-x86_64 $files/$zip
linux-x86_64 $files/$appimage
macos-aarch64 $mac"
dry=()
[ "$dry_run" = no ] || dry=(--dry-run)
publish() { # step channel platform file
    YAPP_UPDATE_OUT=target/signed-$2-$3 \
        scripts/publish-update.sh ${dry[@]+"${dry[@]}"} --only "$1" "$2" "$3" "$4" </dev/null
}
each_update() { # step
    local channel platform file
    for channel in stable beta; do
        while read -r platform file; do
            publish "$1" "$channel" "$platform" "$file"
        done <<<"$updates"
    done
}

if [ "$dry_run" = yes ]; then
    # The real key isn't asked for: this one is made now and trusted by nobody.
    keys=$(mktemp -d)
    trap 'rm -rf "${keys:?}"' EXIT
    YAPP_UPDATE_KEY=$("$YAPP_UPDATE_TOOL" keygen "$keys/of-this-dry-run")
    export YAPP_UPDATE_KEY YAPP_UPDATE_SIGNING_KEY="$keys/of-this-dry-run"
    unset YAPP_UPDATE_NEXT_KEY YAPP_UPDATE_KEY_COMMAND
fi
say "sign the updates"
each_update sign

say "publish the downloads, then the manifests"
while read -r platform file; do
    publish download stable "$platform" "$file"
done <<<"$updates"
each_update manifest
[ "$dry_run" = no ] || { say "dry run: all fine, nothing was sent"; exit 0; }

# ── From outside ──────────────────────────────────────────────────────────────────────────
say "look at the updates from outside, as an app does"
look=$work/outside
mkdir -p "$look"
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

# From going public until it has been looked at from outside, whatever ends this script makes
# the release a draft again.
take_back() {
    trap - EXIT
    echo >&2
    if gh release edit "$tag" --repo "$release_repo" --draft=true >&2 && [ "$(release isDraft .isDraft)" = true ]; then
        echo "The release $tag is a DRAFT AGAIN: visitors no longer see it. Apps are offered $version" >&2
        echo "already, with the files checked here. Find out what is wrong, then start this again." >&2
    else
        echo "The release $tag IS STILL PUBLIC: making it a draft again failed. Do it now, by hand:" >&2
        echo "  gh release edit $tag --repo $release_repo --draft=true" >&2
    fi
    exit 1
}
look_at_release
if [ "$draft" = true ]; then
    say "make the release public"
    trap take_back EXIT
    gh release edit "$tag" --repo "$release_repo" --draft=false
fi
say "look at the release from outside, as a visitor does"
for file in "$zip" "$setup" "$appimage" "$targz" "$dmg"; do
    # GitHub may need a moment after the release went public.
    curl --fail --silent --show-error --location --proto =https --proto-redir =https \
        --retry 5 --retry-delay 5 --retry-all-errors --output "$look/download" \
        "https://github.com/$release_repo/releases/download/$tag/$file" || refuse "visitors can't download $file"
    [ "$(sha "$look/download")" = "$(sha "$files/$file")" ] || {
        trap take_back EXIT # also if it was public before
        refuse "visitors get another $file"; }
    echo "ok: $file"
done
look_at_tag needed
trap - EXIT
echo
[ -n "${YAPP_UPDATE_KEY_COMMAND:-}" ] || {
    echo "REMINDER: the update key is a file that every program you run can read. Put it in your password"
    echo "manager, set YAPP_UPDATE_KEY_COMMAND, and delete $YAPP_UPDATE_SIGNING_KEY (docs/ops/releasing.md)."
    echo; }
echo "DONE. YAPP $version is out for Windows, Linux and Mac."
echo "Keep the Mac symbols: $work/symbols-$version-macos-arm64.tar.gz"
