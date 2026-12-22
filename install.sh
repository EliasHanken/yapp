#!/bin/sh
# Installs the YAPP desktop app on Linux, or updates it to the newest version:
#
#   curl -fsSL https://raw.githubusercontent.com/EliasHanken/yapp/main/install.sh | sh
#
# It puts the app at ~/.local/bin/yapp and an entry in your apps menu. No root. The
# download comes from this repository's releases and is checked against the SHA-256
# GitHub lists for it. YAPP_VERSION=0.0.3 picks a version.
# To remove it: rm ~/.local/bin/yapp ~/.local/share/applications/yapp.desktop
set -eu

repo=EliasHanken/yapp
# Everything is in functions and runs from the last line, so a download that's cut off
# does nothing.
say() { printf '%s\n' "$*"; }
stop() { printf 'YAPP: %s\n' "$*" >&2; exit 1; }

# The newest release that has the app, as "<sha256> <url>".
newest() {
    releases=$(curl -fsSL "https://api.github.com/repos/$repo/releases?per_page=100") || return 1
    printf '%s\n' "$releases" | tr ',{}' '\n' |
        awk -F'"' -v wanted="${YAPP_VERSION:-}" '
            $2 == "digest" { digest = $4; sub(/^sha256:/, "", digest) }
            $2 == "browser_download_url" {
                url = $4
                if (url !~ /\/desktop-v[0-9.]+\/YAPP-[0-9.]+-linux-x86_64\.AppImage$/) next
                version = url; sub(/.*\/desktop-v/, "", version); sub(/\/.*/, "", version)
                # 0.0.2 opens no window on Linux: only if asked for.
                if (wanted == "" ? version ~ /^0\.0\.[12]$/ : version != wanted) next
                split(version, n, ".")
                rank = n[1] * 1000000 + n[2] * 1000 + n[3]
                if (rank > best) { best = rank; found = digest " " url }
            }
            END { print found }'
}

main() {
    case "$(uname -s)" in
        Linux) ;;
        Darwin) stop "there's no Mac download yet. Watch https://github.com/$repo/releases" ;;
        *) stop "this is for Linux. On Windows, use the PowerShell line in the README." ;;
    esac
    [ "$(uname -m)" = x86_64 ] || stop "there's only a build for 64-bit Intel and AMD so far."
    for tool in curl awk sha256sum mktemp; do
        command -v "$tool" >/dev/null || stop "this needs $tool. Install it and try again."
    done

    found=$(newest) || stop "couldn't reach GitHub. Try again in a while."
    [ -n "$found" ] || stop "there's no Linux version to install yet. Watch https://github.com/$repo/releases"
    sum=${found%% *} url=${found#* }
    [ "${#sum}" -eq 64 ] || stop "GitHub lists no SHA-256 for the download, so nothing was installed."

    bin="$HOME/.local/bin"
    apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
    mkdir -p "$bin" "$apps"
    # Beside where it goes, so it's moved in whole, also over a running one.
    new=$(mktemp "$bin/.yapp-new.XXXXXX")
    trap 'rm -f "$new"' EXIT
    say "Downloading ${url##*/}"
    curl -fL --progress-bar -o "$new" "$url" || stop "the download failed, so nothing was installed."
    printf '%s  %s\n' "$sum" "$new" | sha256sum -c - >/dev/null 2>&1 ||
        stop "the download isn't what GitHub lists, so nothing was installed."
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

main
