#!/bin/sh
# Installs the YAPP desktop app on Linux or a Mac, or updates it to the newest version:
#
#   curl -fsSL https://raw.githubusercontent.com/EliasHanken/yapp/main/install.sh | sh
#
# No root. The download comes from this repository's releases and is checked against the
# SHA-256 GitHub lists for it. YAPP_VERSION=0.0.4 picks a version.
# Linux: the app goes to ~/.local/bin/yapp, with an entry in your apps menu.
#   To remove it: rm ~/.local/bin/yapp ~/.local/share/applications/yapp.desktop
# Mac (Apple silicon): the app goes to Applications in your home folder, or stays in the
# main Applications folder if it's there. Apple's signature is checked too.
#   To remove it: move YAPP to the Trash.
set -eu

repo=EliasHanken/yapp
bundle=dev.yapp.desktop
# Who signs the Mac app: Apple's certificate for our team.
signer='anchor apple generic and certificate leaf[subject.OU] = "7B484TB563"'
# Everything is in functions and runs from the last line, so a download that's cut off
# does nothing.
say() { printf '%s\n' "$*"; }
stop() { printf 'YAPP: %s\n' "$*" >&2; exit 1; }

needs() {
    for tool in "$@"; do
        command -v "$tool" >/dev/null || stop "this needs $tool. Install it and try again."
    done
}

# The newest release that has the file ending in $1, as "<sha256> <url>". Versions that
# don't open there ($2, a pattern) only if asked for.
newest() {
    releases=$(curl -fsSL "https://api.github.com/repos/$repo/releases?per_page=100") || return 1
    printf '%s\n' "$releases" | tr ',{}' '\n' |
        awk -F'"' -v wanted="${YAPP_VERSION:-}" -v file="$1" -v broken="$2" '
            $2 == "digest" { digest = $4; sub(/^sha256:/, "", digest) }
            $2 == "browser_download_url" {
                url = $4
                if (url !~ /\/desktop-v[0-9.]+\/[^\/]+$/) next
                version = url; sub(/.*\/desktop-v/, "", version); sub(/\/.*/, "", version)
                name = url; sub(/.*\//, "", name)
                if (name != "YAPP-" version "-" file) next
                if (wanted == "" ? version ~ broken : version != wanted) next
                split(version, n, ".")
                rank = n[1] * 1000000 + n[2] * 1000 + n[3]
                if (rank > best) { best = rank; found = digest " " url }
            }
            END { print found }'
}

# Sets `sum` and `url` for the file ending in $1 (see `newest`), for $3.
find_download() {
    found=$(newest "$1" "$2") || stop "couldn't reach GitHub. Try again in a while."
    [ -n "$found" ] || stop "there's no $3 version to install yet. Watch https://github.com/$repo/releases"
    sum=${found%% *} url=${found#* }
    [ "${#sum}" -eq 64 ] || stop "GitHub lists no SHA-256 for the download, so nothing was installed."
}

# Downloads `url` to $1 and checks it against `sum`; the rest is the command that does.
download() {
    to=$1; shift
    say "Downloading ${url##*/}"
    curl -fL --progress-bar -o "$to" "$url" || stop "the download failed, so nothing was installed."
    printf '%s  %s\n' "$sum" "$to" | "$@" >/dev/null 2>&1 ||
        stop "the download isn't what GitHub lists, so nothing was installed."
}

linux() {
    [ "$(uname -m)" = x86_64 ] || stop "there's only a build for 64-bit Intel and AMD so far."
    needs curl awk sha256sum mktemp
    # 0.0.2 opens no window on Linux.
    find_download linux-x86_64.AppImage '^0[.]0[.][12]$' Linux

    bin="$HOME/.local/bin"
    apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
    mkdir -p "$bin" "$apps"
    # Beside where it goes, so it's moved in whole, also over a running one.
    new=$(mktemp "$bin/.yapp-new.XXXXXX")
    trap 'rm -f "$new"' EXIT
    download "$new" sha256sum -c -
    chmod 755 "$new"
    mv -f "$new" "$bin/yapp"

    cat >"$apps/yapp.desktop" <<ENTRY
[Desktop Entry]
Type=Application
Name=YAPP
Comment=Chat, voice and screen sharing with your community
Exec="$bin/yapp" %u
Terminal=false
Categories=Network;InstantMessaging;Chat;
MimeType=x-scheme-handler/yapp;
ENTRY
    if command -v update-desktop-database >/dev/null; then
        update-desktop-database "$apps" 2>/dev/null || true
    fi
    say "YAPP is installed. Open it from your apps menu, or run $bin/yapp"
}

# The bundle id of the app at $1.
bundle_of() { plutil -extract CFBundleIdentifier raw "$1/Contents/Info.plist" 2>/dev/null; }

# 0.0.5 and older can't make the folder an update inside the app is downloaded to, so
# version $1 gets it here, private like all of the app's data. Without it only that update
# fails, so nothing here stops the install.
# shellcheck disable=SC3067 # a Mac's sh has -O
make_update_folder() {
    case "$1" in 0.0.[1-5]) ;; *) return 0 ;; esac
    data="$HOME/Library/Application Support/yapp"
    # Only in your own: with sudo it would be root's, and the app couldn't use it.
    [ -O "$HOME" ] || return 0
    if [ -e "$data" ]; then [ -O "$data" ] || return 0; else first=1; fi
    (
        umask 077
        mkdir -p "$data/updates/downloads"
        # What the app notes at a first start, which it tells by an empty folder.
        [ -z "${first:-}" ] || printf '%s' "$1" >"$data/whats-new-seen"
    ) 2>/dev/null || true
}

mac() {
    [ "$(uname -m)" = arm64 ] || stop "there's only a build for Macs with Apple silicon so far."
    needs curl awk shasum mktemp hdiutil ditto codesign plutil
    find_download macos-arm64.dmg '^$' Mac

    apps="$HOME/Applications"
    [ "$(bundle_of /Applications/YAPP.app)" != "$bundle" ] || apps=/Applications
    app="$apps/YAPP.app"
    if [ -e "$app" ] && [ "$(bundle_of "$app")" != "$bundle" ]; then
        stop "$app is another app. Move it away and try again."
    fi
    mkdir -p "$apps"
    [ -w "$apps" ] || stop "you can't change $apps. Ask whoever installed YAPP there."
    # Beside where it goes, so the finished app is moved in whole.
    work=$(mktemp -d "$apps/.yapp-new.XXXXXX")
    trap 'hdiutil detach -quiet "$work/disk" 2>/dev/null || true; rm -rf "$work"' EXIT
    download "$work/YAPP.dmg" shasum -a 256 -c -
    mkdir "$work/disk"
    hdiutil attach -quiet -nobrowse -readonly -mountpoint "$work/disk" "$work/YAPP.dmg" ||
        stop "the download doesn't open, so nothing was installed."
    ditto "$work/disk/YAPP.app" "$work/YAPP.app"
    codesign --verify --deep --strict -R="$signer" "$work/YAPP.app" 2>/dev/null ||
        stop "the app isn't signed by us, so nothing was installed."
    [ ! -e "$app" ] || mv "$app" "$work/old.app"
    mv "$work/YAPP.app" "$app" || {
        [ ! -e "$work/old.app" ] || mv "$work/old.app" "$app"
        stop "couldn't put YAPP in $apps."
    }
    version=${url##*/YAPP-}
    make_update_folder "${version%%-*}"
    say "YAPP is installed in $apps. Open it from there or with Spotlight. If it was open, quit it first."
}

main() {
    case "$(uname -s)" in
        Linux) linux ;;
        Darwin) mac ;;
        *) stop "this is for Linux and Macs. On Windows, use the PowerShell line in the README." ;;
    esac
}

main
