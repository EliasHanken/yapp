#!/usr/bin/env bash
# Offline checks for the desktop release (beta slice 2): run by scripts/check.sh and CI.
# No network, no certificate, no build: on macOS, scripts/release-macos.sh --dry-run
# bundles a stand-in binary, signs it ad hoc and makes the DMG, and an oversized one
# must fail the size gate.
set -euo pipefail
cd "$(dirname "$0")/.."
say() { echo "  $*"; }

bash -n scripts/release-macos.sh
if command -v shellcheck >/dev/null; then
    shellcheck -x -S warning scripts/release-macos.sh packaging/check.sh
    say "shellcheck: ok"
fi

python3 - <<'PY'
import plistlib, re
info = plistlib.load(open("packaging/macos/Info.plist", "rb"))
assert info["CFBundleIdentifier"] == "dev.yapp.desktop", info["CFBundleIdentifier"]
dev = re.search(r"<key>CFBundleIdentifier</key><string>([^<]+)<", open("scripts/dev-app.sh").read()).group(1)
assert dev != info["CFBundleIdentifier"], "the release and dev builds need different bundle ids"
assert info["NSMicrophoneUsageDescription"].strip(), "the microphone's usage string"
assert info["CFBundleShortVersionString"] == "@@VERSION@@" == info["CFBundleVersion"]
assert "NSCameraUsageDescription" not in info, "YAPP doesn't use the camera"

ent = plistlib.load(open("packaging/macos/YAPP.entitlements", "rb"))
assert ent == {"com.apple.security.device.audio-input": True}, \
    f"only the microphone's entitlement, nothing loosening the hardened runtime: {ent}"

budget = open("packaging/size-budget.env").read()
assert re.search(r"^YAPP_APP_BUDGET_MB=\d+$", budget, re.M), "one budget, in whole MB"
release = open("scripts/release-macos.sh").read()
workflow = open(".github/workflows/desktop-release.yml").read()
for name, text in (("release-macos.sh", release), ("desktop-release.yml", workflow)):
    assert "packaging/size-budget.env" in text and "YAPP_APP_BUDGET_MB" in text, f"{name} reads the one budget"

code = "\n".join(l for l in release.splitlines() if not l.lstrip().startswith("#"))
notary = [l for l in code.splitlines() if "notarytool" in l and "submit" in l]
assert notary and all("--keychain-profile" in l for l in notary), "notarytool reads the keychain profile"
assert not re.search(r"--password|--apple-id|--key-id|--issuer|APPLE_PASSWORD", code), \
    "no Apple credential ever passes through the script"
assert "--options runtime" in code and "--timestamp" in code and '--entitlements "$entitlements"' in code
assert "codesign --verify --deep --strict" in code and "stapler validate" in code and "spctl --assess -vv" in code
assert "--profile dist" in code and "--profile dist" in workflow

cargo = open("Cargo.toml").read()
dist = re.search(r"^\[profile\.dist\]\n(.*?)(?:\n\n|\Z)", cargo, re.S | re.M).group(1)
assert 'inherits = "release"' in dist and 'strip = "symbols"' in dist, dist

# The AppImage's tools: downloaded in CI only, at pinned versions, refused on a mismatch.
for tool in ("APPIMAGETOOL", "RUNTIME"):
    url = re.search(rf"{tool}_URL: (https://github\.com/AppImage/\S+)", workflow)
    sha = re.search(rf"{tool}_SHA256: ([0-9a-f]{{64}})\n", workflow)
    assert url and "/continuous/" not in url.group(1) and sha, f"{tool} pinned to a release, with its SHA-256"
    assert f'echo "${tool}_SHA256  ' in workflow, f"{tool} is checked before use"
assert '--runtime-file "$tools/runtime"' in workflow, "appimagetool must not fetch a runtime itself"
assert "appimagetool" not in release, "nothing AppImage runs on the founder's Mac"

# A real release builds what it signs, from a clean tree at the draft's commit.
real = code.split('if [ "$dry_run" = yes ]; then\n    identity=-\nelse', 1)[1].split("\nfi\n", 1)[0]
assert "YAPP_RELEASE_BINARY" in real and "git status --porcelain" in real, \
    "outside --dry-run: no stand-in binary, and a clean tree"
assert "targetCommitish" in code and "git rev-parse HEAD" in code, "the DMG's commit is compared with the draft's"
# Symbols for crash reports: kept as workflow artifacts, with a retention period.
steps = workflow.split("\n      - ")
for path in ("target/dist/yapp_gpui.pdb", "target/dist/yapp-gpui.dwp"):
    found = [st for st in steps if f"path: {path}\n" in st]
    assert len(found) == 1 and re.search(r"uses: actions/upload-artifact@[0-9a-f]{40} ", found[0]) \
        and re.search(r"retention-days: \d+", found[0]), f"{path} is kept as an artifact with a retention period"
# Both Linux jobs make room on disk before linking libwebrtc (the shared action).
action = open(".github/actions/linux-desktop-deps/action.yml").read()
assert "Room on disk" in action and "/usr/local/lib/android" in action
assert "uses: ./.github/actions/linux-desktop-deps" in workflow and "uses: ./.github/actions/linux-desktop-deps" in open(".github/workflows/ci.yml").read()

# Windows signing stays a marked, switched-off hook until an option is chosen.
assert "vars.YAPP_WINDOWS_SIGNING == 'on'" in workflow and "HOOK" in workflow

# yapp:// links (beta slice 4): every package registers the scheme, and only the
# release app does on macOS, so the dev build never takes links meant for it.
url_types = info.get("CFBundleURLTypes", [])
assert [t["CFBundleURLSchemes"] for t in url_types] == [["yapp"]], url_types
assert "CFBundleURLTypes" not in open("scripts/dev-app.sh").read(), "the dev build claims no scheme"
desktop = open("packaging/linux/yapp.desktop").read()
assert re.search(r"^Exec=yapp %u$", desktop, re.M), "the link reaches the app as its argument"
assert re.search(r"^MimeType=x-scheme-handler/yapp;$", desktop, re.M)
iss = open("packaging/windows/yapp.iss").read()
for line in ("PrivilegesRequired=lowest", "DefaultDirName={autopf}\\YAPP"):
    assert re.search(rf"^{re.escape(line)}$", iss, re.M), f"per user, no admin: {line}"
assert "HKLM" not in iss and "HKCR" not in iss, "only the user's own registry"
assert 'Subkey: "Software\\Classes\\yapp\\shell\\open\\command"' in iss
assert 'ValueData: """{app}\\YAPP.exe"" ""%1"""' in iss, "the link as one quoted argument"
assert 'ValueName: "URL Protocol"; ValueData: ""' in iss
assert "packaging\\windows\\yapp.iss" in workflow and "ISCC.exe isn't on this runner image" in workflow, \
    "the release builds the installer, and says so plainly when Inno Setup is missing"
assert "-setup.exe" in workflow and "gh release upload" in workflow
PY
say "packaging files: ok"

if [ "$(uname)" = Darwin ]; then
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    cp /usr/bin/true "$tmp/yapp-gpui"
    YAPP_RELEASE_BINARY="$tmp/yapp-gpui" YAPP_RELEASE_OUT="$tmp/ok" \
        scripts/release-macos.sh --dry-run > "$tmp/ok.log" 2>&1 \
        || { cat "$tmp/ok.log"; echo "release-macos.sh --dry-run failed" >&2; exit 1; }
    [ -f "$tmp/ok/YAPP-$(sed -n 's/^version = "\(.*\)"$/\1/p' apps/desktop-gpui/Cargo.toml | head -n1)-macos-$(uname -m).dmg" ] \
        || { echo "the dry run made no DMG" >&2; exit 1; }
    grep -q '^\[dry run, not run\] xcrun notarytool submit .* --keychain-profile yapp-notary --wait$' "$tmp/ok.log" \
        || { echo "the dry run didn't show the notarytool command" >&2; exit 1; }
    # Over the budget: a sparse file is as big as it says, without using the disk.
    # shellcheck source=size-budget.env
    . packaging/size-budget.env
    mkfile -n "$((YAPP_APP_BUDGET_MB + 1))m" "$tmp/big"
    if YAPP_RELEASE_BINARY="$tmp/big" YAPP_RELEASE_OUT="$tmp/big-out" \
        scripts/release-macos.sh --dry-run > "$tmp/big.log" 2>&1; then
        echo "an app over the budget wasn't refused" >&2; exit 1
    fi
    grep -q "over the size budget" "$tmp/big.log" || { cat "$tmp/big.log"; exit 1; }
    # A real release never signs a binary it didn't build.
    if YAPP_SIGN_IDENTITY="Developer ID Application: Nobody (TEAM)" YAPP_RELEASE_BINARY="$tmp/yapp-gpui" \
        YAPP_RELEASE_OUT="$tmp/real" scripts/release-macos.sh > "$tmp/real.log" 2>&1; then
        echo "a real release accepted a stand-in binary" >&2; exit 1
    fi
    grep -q "for --dry-run only" "$tmp/real.log" || { cat "$tmp/real.log"; exit 1; }
    say "release-macos.sh --dry-run, the size gate, no stand-in for real: ok"
fi
