#!/usr/bin/env bash
# Offline checks for the desktop release (beta slice 2): run by scripts/check.sh and CI.
# No network, no certificate, no build: on macOS, scripts/release-macos.sh --dry-run
# bundles a stand-in binary, signs it ad hoc and makes the DMG, and an oversized one
# must fail the size gate.
set -euo pipefail
cd "$(dirname "$0")/.."
say() { echo "  $*"; }

for script in release-desktop release-macos build-macos check-macos-build lib/attested; do bash -n "scripts/$script.sh"; done
bash -n packaging/rehearse-release.sh
bash -n scripts/publish-update.sh
bash -n scripts/update-values.sh
bash -n scripts/linux-window-smoke.sh
sh -n install.sh
if command -v shellcheck >/dev/null; then
    shellcheck -x -S warning scripts/release-desktop.sh scripts/release-macos.sh scripts/build-macos.sh scripts/check-macos-build.sh scripts/lib/attested.sh packaging/rehearse-release.sh scripts/publish-update.sh scripts/update-values.sh scripts/linux-window-smoke.sh packaging/check.sh install.sh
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
assert info["NSCameraUsageDescription"].strip(), "the camera's usage string"
assert info["NSLocalNetworkUsageDescription"].strip(), "why a call reaches for the local network"
assert info.get("NSAudioCaptureUsageDescription", "").strip(), "why a program's sound is recorded: without it macOS gives silence"
dev_app = open("scripts/dev-app.sh").read()
for key in ("NSMicrophoneUsageDescription", "NSCameraUsageDescription", "NSLocalNetworkUsageDescription", "NSAudioCaptureUsageDescription"):
    assert f"<key>{key}</key><string>{info[key]}</string>" in dev_app, f"the dev build says the same {key}"

ent = plistlib.load(open("packaging/macos/YAPP.entitlements", "rb"))
assert ent == {"com.apple.security.device.audio-input": True, "com.apple.security.device.camera": True}, \
    f"only the microphone's and the camera's entitlements, nothing loosening the hardened runtime: {ent}"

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
build = open("scripts/build-macos.sh").read()
assert "--profile dist " in build and "--profile dist " in workflow
# GitHub and the founder's Mac build the macOS programs with the same script, and nothing else.
for name, text in (("release-macos.sh", code), ("desktop-release.yml", workflow)):
    assert "scripts/build-macos.sh" in text and "scripts/check-macos-build.sh" in text, f"{name} builds and checks with these"
assert "cargo build" not in code, "release-macos.sh builds with build-macos.sh"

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
real = code.split('if [ "$dry_run" = yes ]; then\n    identity=-\n', 1)[1].split("\nelse\n", 1)[1].split("\nfi\n", 1)[0]
assert "YAPP_RELEASE_BINARY" in real and "git status --porcelain" in real, \
    "outside --dry-run: no stand-in binary, and a clean tree"
assert "targetCommitish" in code and "git rev-parse HEAD" in code, "the DMG's commit is compared with the draft's"
# What GitHub built is signed only if it's attested for this workflow and this commit of main,
# under its name, by a run whose jobs were all on GitHub's machines; and what is checked is the
# copy that is signed. packaging/rehearse-release.sh tries all of it.
taken = code.split('if [ -n "$built" ]; then', 1)[1].split("\nelif ", 1)[0]
order = ['cp "$built" "$ours"', 'is_attested "$ours" "$head" "$name-unsigned.tar.gz" ||', 'is_githubs_run "$attested_run" ||',
         'tar -xzf "$ours"', "scripts/check-macos-build.sh"]
assert [taken.index(step) for step in order] == sorted(taken.index(step) for step in order), "attested before it is unpacked"
attested = open("scripts/lib/attested.sh").read()
for flag in ('--repo "$release_repo"', '--signer-workflow "$release_repo/$release_workflow"', '--signer-digest "$2"',
             "--source-ref refs/heads/main", '--source-digest "$2"', "--deny-self-hosted-runners"):
    assert flag in attested, f"an attestation is checked with {flag}"
assert "release_workflow=.github/workflows/desktop-release.yml\n" in attested
one = "\n".join(l for l in open("scripts/release-desktop.sh").read().splitlines() if not l.lstrip().startswith("#"))
order = ["cargo build", 'done < "$settings"', "scripts/update-values.sh --team", 'is_githubs_run "$one"', 'ours "$work/fetching/$file" "$file" ||', "! older ",
         "scripts/release-macos.sh --built", "read -r answer </dev/tty", "each_update sign", "publish download stable",
         "each_update manifest", "\nlook_at_release\nif ", "trap take_back EXIT\n    gh release edit", "--draft=false",
         "releases/download/", "look_at_tag needed"]
assert "--draft=false" in one and [one.index(step) for step in order] == sorted(one.index(step) for step in order), \
    "the tool built, files checked, signed, asked, updates signed, downloads out, manifests out, and only then public"
fetches = [l.strip() for l in one.splitlines() if "git fetch" in l]
assert fetches and all('.git" refs/heads/main ||' in l for l in fetches), f"main is fetched by its full name: {fetches}"
assert "SIGNING_KEY:-$HOME" not in one, "no key file is assumed"
# The update key goes from its command into the tool, and nowhere else.
assert '/bin/bash -c "$YAPP_UPDATE_KEY_COMMAND" </dev/null | "$tool" sign --key - "$@"' in open("scripts/publish-update.sh").read()
assert not re.search(r"\$\([^)]*YAPP_UPDATE_KEY_COMMAND|(cat|<) *\"?\$YAPP_UPDATE_SIGNING_KEY", one + open("scripts/publish-update.sh").read())
# The word itself: asked for by one job, which runs no code of ours or of a dependency.
jobs = dict(re.findall(r"^  ([a-z]+):\n(.*?)(?=^  [a-z]+:\n|\Z)", workflow.split("\njobs:\n", 1)[1], re.S | re.M))
assert sorted(jobs) == ["attest", "draft", "linux", "macos", "windows"], sorted(jobs)
asks = [name for name, job in jobs.items() if "id-token" in job or "attestations:" in job]
assert asks == ["attest"] and "id-token" not in workflow.split("\njobs:\n", 1)[0], asks
assert re.findall(r"uses: (\S+?)@[0-9a-f]{40} ", jobs["attest"]) == ["actions/attest"] and jobs["attest"].count("uses:") == 1
assert not re.search(r"checkout|cargo|scripts/|secrets\.", jobs["attest"]), "the attesting job runs nothing of ours"
assert "needs: [draft, windows, linux, macos]" in jobs["attest"]
assert "actions/cache" not in jobs["macos"], "what another run may write never gets into what we sign"
# The macOS job can write nothing and knows no secret, and the Xcode it builds with is named.
assert "permissions:" not in jobs["macos"] and "secrets." not in workflow and "permissions:\n  contents: read\n" in workflow
assert re.search(r"DEVELOPER_DIR: /Applications/Xcode_[0-9.]+\.app/Contents/Developer\n", jobs["macos"])
assert "!inputs.trial" in jobs["draft"], "a trial makes no draft"
assert "group: ${{ inputs.trial && 'desktop-release-trial' || 'desktop-release' }}\n" in workflow, "a release never waits for a trial"
# Symbols for crash reports: kept as workflow artifacts, with a retention period.
steps = workflow.split("\n      - ")
for path in ("target/dist/yapp_desktop.pdb", "target/dist/yapp-desktop.dwp"):
    found = [st for st in steps if f"path: {path}\n" in st]
    assert len(found) == 1 and re.search(r"uses: actions/upload-artifact@[0-9a-f]{40} ", found[0]) \
        and re.search(r"retention-days: \d+", found[0]), f"{path} is kept as an artifact with a retention period"
# Both Linux jobs make room on disk before linking libwebrtc (the shared action).
action = open(".github/actions/linux-desktop-deps/action.yml").read()
assert "Room on disk" in action and "/usr/local/lib/android" in action
assert "uses: ./.github/actions/linux-desktop-deps" in workflow and "uses: ./.github/actions/linux-desktop-deps" in open(".github/workflows/ci.yml").read()

# 0.0.2 ran on Linux without a window: both display backends stay on, and CI and the release
# open the window, the release before it uploads the binary and the AppImage.
manifest = open("apps/desktop-gpui/Cargo.toml").read()
assert re.search(r"""cfg\(target_os = "linux"\)'\.dependencies\]\ngpui_platform = .*"wayland", "x11\"""", manifest), \
    "the Linux app is built with Wayland and X11"
smoke = "uses: ./.github/actions/linux-window-smoke"
assert smoke in open(".github/workflows/ci.yml").read() and smoke in workflow
linux_job = workflow.split("\n  linux:\n", 1)[1]
assert linux_job.index(smoke) < linux_job.index("gh release upload"), "the window is checked before the upload"
appimage = linux_job.split("- name: AppImage", 1)[1]
assert appimage.index('linux-window-smoke.sh "$asset"') < appimage.index("gh release upload")

# Updates (ADR-0018): a real release is built with our team ID and the update source and
# keys; the update signing key never reaches the repository or CI.
assert "values=$(scripts/update-values.sh --team)" in real and "update_env " not in real, \
    "a real release takes its update values and team from packaging/update-values.env"
assert 'env ${build_env[@]+"${build_env[@]}"} \\\n        scripts/build-macos.sh' in code
publish = open("scripts/publish-update.sh").read()
pcode = "\n".join(l for l in publish.splitlines() if not l.lstrip().startswith("#"))
ups = [l.strip() for l in pcode.splitlines() if l.strip().startswith("step scp")]
assert len(ups) == 3 and "downloads/" in ups[0] and ups[1].endswith('.json.sig"') and ups[2].endswith('.json"'), \
    f"upload order: download, signature, manifest: {ups}"
assert "--max-redirs 0" in pcode and "--proto =https" in pcode, "what was published is fetched as the app fetches it"
import subprocess
tracked = subprocess.run(["git", "grep", "-l", "-e", "YAPP update signing key", "-e", "BEGIN PRIVATE KEY"],
                         capture_output=True, text=True).stdout.split()
assert set(tracked) <= {"crates/update-tool/src/main.rs", "packaging/check.sh"}, \
    f"a private key in the repository? {tracked}"
# All three builds take the update source, the keys and the team from packaging/update-values.env,
# in the step right before they build, and nothing in .github names or sets one of them.
for name, flag in (("windows", ""), ("linux", ""), ("macos", ' "$TEAM"')):
    read = f'run: scripts/update-values.sh{flag} >> "$GITHUB_ENV"\n      - name: Build\n'
    assert jobs[name].count(read) == 1 and jobs[name].count("GITHUB_ENV") == 1, f"{name} is built with packaging/update-values.env"
assert "TEAM: ${{ inputs.trial && '--trial' || '--team' }}\n" in jobs["macos"], "a trial has a team nobody has"
import pathlib
for file in sorted(p for p in pathlib.Path(".github").rglob("*") if p.is_file()):
    text = file.read_text()
    assert not re.search(r"YAPP_(UPDATE_(SOURCE|KEY|NEXT_KEY)|TEAM_ID)\b", text, re.I), \
        f"{file}: the update values come from packaging/update-values.env only"
    # The only repository variable that is read is the switch of the Windows signing step.
    used = re.findall(r"\bvars\b\s*(?:\.\s*[\w*-]+|\[[^\]]*\]?|\))", text, re.I)
    assert used == (["vars.YAPP_WINDOWS_SIGNING"] if file.name == "desktop-release.yml" else []), \
        f"{file} reads repository variables: {used}"
for wf in (workflow, open(".github/workflows/ci.yml").read()):
    assert "YAPP_UPDATE_SIGNING_KEY" not in wf and "yapp-update sign" not in wf, "updates are never signed in CI"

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
# YAPP may run with its window away: Setup and the uninstaller end it by themselves.
assert re.search(r"^CloseApplications=force$", iss, re.M), "an update goes on while YAPP runs"
icon_window = re.search(r"ClockIcon = '([^']+)';", iss).group(1)
staying = open("apps/desktop-gpui/src/staying/windows.rs").read()
assert f'let class = w!("{icon_window}");' in staying, "the uninstaller asks the icon's window to close"
startup = open("apps/desktop-gpui/src/startup/windows.rs").read()
assert r"RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'YAPP');" in iss \
    and r'r"Software\Microsoft\Windows\CurrentVersion"' in startup and 'w!("YAPP")' in startup, \
    "nothing starts with Windows once YAPP is removed"
assert "packaging\\windows\\yapp.iss" in workflow and "ISCC.exe isn't on this runner image" in workflow, \
    "the release builds the installer, and says so plainly when Inno Setup is missing"
# The app looks for yapp-term, yapp-game and yapp-panel beside itself, whichever way it came.
# No game opens on Linux yet, so that one isn't there.
assert workflow.count("-p yapp-desktop -p yapp-term") == 2, "Windows and Linux are built with yapp-term"
# Built as yapp-gpui, all of it would be made small, what a call sounds like too (Cargo.toml).
for name, text in (("desktop-release.yml", workflow), ("build-macos.sh", build)):
    assert "-p yapp-gpui" not in text, f"{name}: a release is built as yapp-desktop"
assert workflow.count("--locked -p yapp-game\n") == 1, "Windows is built with yapp-game"
panel = re.search(r"^\[profile\.dist-panel\]\n(.*?)(?:\n\n|\Z)", cargo, re.S | re.M).group(1)
assert 'panic = "unwind"' in panel, "a yapp-panel that breaks still ends the program it runs"
assert workflow.count("--profile dist-panel --locked -p yapp-panel --bin yapp-panel\n") == 2, "both are built with yapp-panel"
assert 'Source: "{#TermExe}"; DestDir: "{app}"; DestName: "yapp-term.exe"' in iss, "the installer has yapp-term"
assert '"/DTermExe=$PWD\\dist\\windows\\yapp-term.exe"' in workflow
assert 'Source: "{#GameExe}"; DestDir: "{app}"; DestName: "yapp-game.exe"' in iss, "the installer has yapp-game"
assert '"/DGameExe=$PWD\\dist\\windows\\yapp-game.exe"' in workflow
assert 'Source: "{#PanelExe}"; DestDir: "{app}"; DestName: "yapp-panel.exe"' in iss, "the installer has yapp-panel"
assert '"/DPanelExe=$PWD\\dist\\windows\\yapp-panel.exe"' in workflow
# An update takes from the zip what the updater's list says and nothing else, and an app that's
# out already has the list it was built with.
swap = open("crates/client-core/src/updater/swap.rs").read()
listed = re.search(r"^const BESIDE: &\[&str\] = &\[([^\]]*)\];$", swap, re.M)
zipped = re.search(r'7z a [^\n]* "\.\./\$asset" ([^\n)]*)\)', workflow)
assert listed and zipped, "the updater's list and the line that makes the Windows zip"
listed, zipped = re.findall(r'"([^"]+)"', listed.group(1)), zipped.group(1).split()
assert sorted(zipped) == sorted(["YAPP.exe", *listed]), \
    f"the Windows zip has {zipped}, and an update takes YAPP.exe and {listed} (BESIDE in swap.rs)"
installed = re.findall(r'DestName: "([^"]+\.exe)"', iss)
assert sorted(installed) == sorted(zipped), f"the installer has {installed}, the zip {zipped}"
assert '-czf "$asset" yapp yapp-term yapp-panel\n' in workflow, "the Linux archive has both"
assert '"$appdir/usr/bin/yapp-panel"' in workflow, "the AppImage has yapp-panel"
for helper in ("yapp-term", "yapp-game", "yapp-panel"):
    assert f"stat -c %s dist/windows/{helper}.exe" in workflow, f"{helper} counts for the size"
assert "features trial" not in workflow + build, "yapp-game's walls stay up"
assert "-setup.exe" in workflow and "gh release upload" in workflow
PY
say "packaging files: ok"

# Whose machines a run was on, as GitHub's API tells it (scripts/lib/attested.sh).
stand_in=$(mktemp -d)
cat > "$stand_in/gh" <<'GH'
#!/bin/bash
while [ $# -gt 0 ]; do [ "$1" = --jq ] && exec jq -r "$2" "$JOBS"; shift; done
GH
chmod +x "$stand_in/gh"
machines() { # expect(ok|fail), the Windows job's group id and name, the last job's conclusion
    python3 - "$stand_in/jobs" "$2" "$3" "$4" <<'PY'
import json, sys
names = ["Draft the release", "Windows (x86_64)", "Linux (x86_64)", "macOS (Apple silicon, unsigned)", "Attest every file"]
jobs = [{"name": n, "conclusion": "success", "runner_group_id": 0, "runner_group_name": "GitHub Actions"} for n in names]
jobs[1].update(runner_group_id=int(sys.argv[2]), runner_group_name=sys.argv[3])
jobs[4].update(conclusion=sys.argv[4])
json.dump({"jobs": jobs}, open(sys.argv[1], "w"))
PY
    local got=fail
    # shellcheck source=scripts/lib/attested.sh
    ! (. scripts/lib/attested.sh; PATH="$stand_in:$PATH" JOBS="$stand_in/jobs" is_githubs_run 7) 2>/dev/null || got=ok
    [ "$got" = "$1" ] || { echo "a run with a job on $2 $3, attesting: $4: $got, wanted $1" >&2; exit 1; }
}
machines ok 0 "GitHub Actions" success
machines fail 1 Default success
machines fail 5 "GitHub Actions" success
machines fail 0 Default success
machines fail 0 "GitHub Actions" skipped
rm -rf "${stand_in:?}"
say "GitHub's own machines: ok"

# The AppImage starts the app, or yapp-term if asked, with the arguments as they are.
appdir=$(mktemp -d)
mkdir -p "$appdir/usr/bin"
cp packaging/linux/AppRun "$appdir/AppRun"
for bin in yapp yapp-term; do
    printf '#!/bin/sh\necho "%s:$#:$*"\n' "$bin" > "$appdir/usr/bin/$bin"
    chmod +x "$appdir/usr/bin/$bin"
done
app_run() { # expect, then arguments
    local expect=$1 got; shift
    got=$("$appdir/AppRun" "$@")
    [ "$got" = "$expect" ] || { echo "AppRun $*: $got, wanted $expect" >&2; exit 1; }
}
app_run "yapp:0:"
app_run "yapp:1:yapp://invite/a b" "yapp://invite/a b"
app_run "yapp-term:0:" yapp-term
app_run "yapp-term:3:-- tmux attach" yapp-term -- tmux attach
rm -rf "$appdir"
say "AppRun: ok"

# The values the apps are built with: the committed file is right, and a file of any other shape
# gives nothing at all.
good_key=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=
next_key=BAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=
[ "$(scripts/update-values.sh --team | cut -d= -f1 | tr '\n' ' ')" = "YAPP_UPDATE_SOURCE YAPP_UPDATE_KEY YAPP_UPDATE_NEXT_KEY YAPP_TEAM_ID " ]
[ "$(scripts/update-values.sh | wc -l)" -eq 3 ]
[ "$(scripts/update-values.sh --trial | tail -n 1)" = YAPP_TEAM_ID=TRIAL00000 ]
# install.sh asks for the signature of the same team.
grep -qF "certificate leaf[subject.OU] = \"$(scripts/update-values.sh --team | sed -n 's/^YAPP_TEAM_ID=//p')\"" install.sh \
    || { echo "install.sh and packaging/update-values.env name different teams" >&2; exit 1; }
values=$(mktemp -d)
right="# a comment

YAPP_UPDATE_SOURCE=https://updates.example.org/desktop/
YAPP_UPDATE_KEY=$good_key
YAPP_UPDATE_NEXT_KEY=$next_key
YAPP_TEAM_ID=ABCDE12345"
values_check() { # expect(ok|fail), what, the file's text
    local got=fail
    printf '%s\n' "$3" > "$values/file"
    if scripts/update-values.sh --team "$values/file" > "$values/out" 2>/dev/null; then got=ok; fi
    [ "$got" = "$1" ] || { echo "update-values.sh, $2: $got, wanted $1" >&2; exit 1; }
    [ "$got" = ok ] || [ ! -s "$values/out" ] || { echo "update-values.sh, $2: it failed and printed values" >&2; exit 1; }
}
values_check ok "four values" "$right"
values_check ok "line ends of Windows" "${right//$'\n'/$'\r\n'}"
values_check fail "nothing" ""
values_check fail "http" "${right/https:/http:}"
values_check fail "no / at the end" "${right/desktop\//desktop}"
values_check fail "a short key" "${right/$good_key/short}"
values_check fail "no key" "${right/YAPP_UPDATE_KEY=$good_key$'\n'/}"
values_check fail "an empty next key" "${right/$next_key/}"
values_check fail "the same key twice" "${right/$next_key/$good_key}"
values_check fail "a placeholder for the team" "${right/ABCDE12345/YOUR_TEAM_ID}"
values_check fail "a value twice" "$right
YAPP_TEAM_ID=ABCDE12345"
values_check fail "another name" "$right
PATH=/tmp"
values_check fail "another order" "YAPP_TEAM_ID=ABCDE12345
$right"
values_check fail "quotes" "${right/ABCDE12345/\"ABCDE12345\"}"
values_check fail "a space before a name" "${right/YAPP_TEAM_ID/ YAPP_TEAM_ID}"
values_check fail "a command" "${right/updates.example.org/\$(touch $values/ran).example.org}"
[ ! -e "$values/ran" ] || { echo "update-values.sh ran what the file says" >&2; exit 1; }
rm -rf "${values:?}"
say "update-values.sh: ok"

# The folder install.sh makes for an app that can't make it itself, in a home made here.
homes=$(mktemp -d)
update_folder() { # home, version
    mkdir -p "$homes/$1"
    HOME="$homes/$1" sh -euc "$(sed -n '/^make_update_folder() {$/,/^}$/p' install.sh); make_update_folder \"\$1\"" sh "$2"
}
app_data="Library/Application Support/yapp"
update_folder new 0.0.5
for made in "" /updates /updates/downloads; do
    case $(ls -ld "$homes/new/$app_data$made") in
        drwx------*) ;;
        *) echo "install.sh: $app_data$made isn't there for this user only" >&2; exit 1 ;;
    esac
done
[ "$(cat "$homes/new/$app_data/whats-new-seen")" = 0.0.5 ] ||
    { echo "install.sh: a first install would be told what's new" >&2; exit 1; }
mkdir -p "$homes/used/$app_data"
update_folder used 0.0.4
[ -d "$homes/used/$app_data/updates/downloads" ] && [ ! -e "$homes/used/$app_data/whats-new-seen" ] ||
    { echo "install.sh: an app used before needs its folder and nothing else" >&2; exit 1; }
update_folder later 0.0.6
[ ! -e "$homes/later/Library" ] || { echo "install.sh: 0.0.6 makes its own folder" >&2; exit 1; }
mkdir -p "$homes/odd/Library"
touch "$homes/odd/Library/Application Support"
update_folder odd 0.0.5 || { echo "install.sh: the folder failing stopped the install" >&2; exit 1; }
rm -rf "$homes"
say "install.sh's folder for updates: ok"

if [ "$(uname)" = Darwin ]; then
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    cp /usr/bin/true "$tmp/yapp-gpui"
    cp /usr/bin/true "$tmp/yapp-term"
    cp /usr/bin/true "$tmp/yapp-game"
    cp /usr/bin/true "$tmp/yapp-panel"
    YAPP_RELEASE_BINARY="$tmp/yapp-gpui" YAPP_RELEASE_OUT="$tmp/ok" \
        scripts/release-macos.sh --dry-run > "$tmp/ok.log" 2>&1 \
        || { cat "$tmp/ok.log"; echo "release-macos.sh --dry-run failed" >&2; exit 1; }
    [ -f "$tmp/ok/YAPP-$(sed -n 's/^version = "\(.*\)"$/\1/p' apps/desktop-gpui/Cargo.toml | head -n1)-macos-$(uname -m).dmg" ] \
        || { echo "the dry run made no DMG" >&2; exit 1; }
    grep -q '^\[dry run, not run\] xcrun notarytool submit .* --keychain-profile yapp-notary --wait$' "$tmp/ok.log" \
        || { echo "the dry run didn't show the notarytool command" >&2; exit 1; }
    for name in yapp-term yapp-game yapp-panel; do
        helper="$tmp/ok/YAPP.app/Contents/MacOS/$name"
        [ -x "$helper" ] || { echo "the app has no $name" >&2; exit 1; }
        codesign --verify --strict "$helper"
        [ -z "$(codesign --display --entitlements - --xml "$helper" 2>/dev/null)" ] \
            || { echo "$name is signed with entitlements it doesn't need" >&2; exit 1; }
    done
    # The game window's trial build has its walls behind switches: it never goes out.
    mkdir "$tmp/trial"
    cp /usr/bin/true "$tmp/trial/yapp-gpui"
    cp /usr/bin/true "$tmp/trial/yapp-term"
    cp /usr/bin/true "$tmp/trial/yapp-panel"
    { cat /usr/bin/true; echo "yapp-game: a trial, never for a release"; } > "$tmp/trial/yapp-game"
    if YAPP_RELEASE_BINARY="$tmp/trial/yapp-gpui" YAPP_RELEASE_OUT="$tmp/trial-out" \
        scripts/release-macos.sh --dry-run > "$tmp/trial.log" 2>&1; then
        echo "a trial build got into the app" >&2; exit 1
    fi
    grep -q "is a trial build" "$tmp/trial.log" || { cat "$tmp/trial.log"; exit 1; }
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
    # What GitHub built: a dry run takes it, and it holds the four programs and the symbols only.
    version=$(sed -n 's/^version = "\(.*\)"$/\1/p' apps/desktop-gpui/Cargo.toml | head -n1)
    if [ "$(uname -m)" = arm64 ]; then
        unsigned=YAPP-$version-macos-arm64-unsigned.tar.gz
        mkdir -p "$tmp/built/yapp-desktop.dSYM/Contents" "$tmp/more"
        cp "$tmp"/yapp-{gpui,term,game,panel} "$tmp/built/"
        echo symbols > "$tmp/built/yapp-desktop.dSYM/Contents/Info.plist"
        (cd "$tmp/built" && COPYFILE_DISABLE=1 tar -czf "$tmp/$unsigned" -- *)
        built_run() { # log, file, then arguments
            local log=$1 file=$2; shift 2
            env -u YAPP_TEAM_ID YAPP_RELEASE_OUT="$tmp/built-out" scripts/release-macos.sh "$@" --built "$file" > "$log" 2>&1
        }
        built_run "$tmp/built.log" "$tmp/$unsigned" --dry-run || { cat "$tmp/built.log"; exit 1; }
        [ -f "$tmp/built-out/YAPP-$version-macos-arm64.dmg" ] && [ -d "$tmp/built-out/YAPP-$version-macos-arm64.dSYM" ] \
            || { echo "no DMG, or no symbols, of what GitHub built" >&2; exit 1; }
        grep -q '^\[dry run, not run\] gh attestation verify .* --source-ref refs/heads/main ' "$tmp/built.log" \
            || { echo "the dry run didn't show the attestation's command" >&2; exit 1; }
        touch "$tmp/built/.hidden"
        (cd "$tmp/built" && COPYFILE_DISABLE=1 tar -czf "$tmp/more/$unsigned" -- * .hidden)
        if built_run "$tmp/more.log" "$tmp/more/$unsigned" --dry-run; then
            echo "a file that isn't ours was taken" >&2; exit 1
        fi
        grep -q "holds something else: .hidden" "$tmp/more.log" || { cat "$tmp/more.log"; exit 1; }
        # A stand-in isn't what a release is built with.
        if YAPP_UPDATE_SOURCE=https://updates.example.org/desktop/ YAPP_UPDATE_KEY=$good_key YAPP_TEAM_ID=ABCDE12345 \
            scripts/check-macos-build.sh "$tmp/built" > "$tmp/standin.log" 2>&1; then
            echo "check-macos-build.sh took a stand-in" >&2; exit 1
        fi
        say "release-macos.sh --built: ok"
    fi
    # A real release refuses to go without a team ID, or with another team than the file's.
    real_release() { # log, then environment
        local log=$1; shift
        if env -u YAPP_RELEASE_BINARY "$@" YAPP_RELEASE_OUT="$tmp/real" scripts/release-macos.sh > "$log" 2>&1; then
            echo "a real release went ahead: $log" >&2; cat "$log" >&2; exit 1
        fi
    }
    real_release "$tmp/no-team.log" YAPP_SIGN_IDENTITY="Developer ID Application: Nobody"
    grep -q "doesn't end in a team ID" "$tmp/no-team.log" || { cat "$tmp/no-team.log"; exit 1; }
    real_release "$tmp/other-team.log" YAPP_SIGN_IDENTITY="Developer ID Application: Nobody (ABCDE12345)" YAPP_TEAM_ID=ABCDE12345
    grep -q "names another team" "$tmp/other-team.log" || { cat "$tmp/other-team.log"; exit 1; }
    say "release-macos.sh --dry-run, the size gate, no stand-in for real, and our team for real: ok"
fi
