#!/usr/bin/env bash
# Rehearses scripts/release-desktop.sh with the scripts as they are here, on a Mac: the whole
# way, a second go, and each case where it must stop (docs/ops/releasing.md). GitHub, Apple, the
# certificate and the update host are stand-ins in a temporary folder, the programs are tiny,
# and the update key is made for this. Nothing leaves this Mac and nothing is really signed.
#
#   packaging/rehearse-release.sh
#
# YAPP_UPDATE_TOOL: a built yapp-update (default: built here).
set -euo pipefail
cd "$(dirname "$0")/.."
[ "$(uname)-$(uname -m)" = Darwin-arm64 ] || { echo "rehearse-release.sh is for a Mac with Apple silicon" >&2; exit 1; }
root=$PWD
tool=${YAPP_UPDATE_TOOL:-}
if [ -z "$tool" ]; then
    nice -n 19 cargo build --release --locked -p yapp-update-tool
    tool=$root/target/release/yapp-update
fi
sim=$(mktemp -d)
sim=$(cd "$sim" && pwd -P)
trap 'rm -rf "${sim:?}"' EXIT
export SIM=$sim SIM_TOOL=$tool
mkdir "$sim/bin" "$sim/programs" "$sim/other" "$sim/good"
public=$("$tool" keygen "$sim/key")
next=$("$tool" keygen "$sim/next")
other=$("$tool" keygen "$sim/stranger")
secret=$(grep -v '^#' "$sim/key")

# The scripts as they are here, committed in a clone: a release needs a clean checkout.
git clone --quiet --shared "$root" "$sim/src"
for file in $(git ls-files -mo --exclude-standard scripts packaging .github); do
    mkdir -p "$sim/src/$(dirname "$file")"
    if [ -e "$file" ]; then cp "$file" "$sim/src/$file"; else rm -f "$sim/src/$file"; fi
done
cat > "$sim/src/packaging/update-values.env" <<X
YAPP_UPDATE_SOURCE=https://updates.example.org/desktop/
YAPP_UPDATE_KEY=$public
YAPP_UPDATE_NEXT_KEY=$next
YAPP_TEAM_ID=ABCDE12345
X
in_src() { git -C "$sim/src" -c user.name=Rehearsal -c user.email=rehearsal@example.org "$@"; }
in_src add -A
in_src commit --quiet --allow-empty -m "fix(app): a title to be shown"
commit=$(in_src rev-parse HEAD)
before=$(in_src rev-parse HEAD^)
later=$(in_src commit-tree -p "$commit" -m one "$commit^{tree}")
later=$(in_src commit-tree -p "$later" -m two "$later^{tree}")
# GitHub's main: a repository here, which git takes for the one on github.com.
git clone --quiet --bare --shared "$sim/src" "$sim/github.git"
export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0="url.$sim/github.git.insteadOf" \
    GIT_CONFIG_VALUE_0=https://github.com/EliasHanken/yapp.git
main_is() { in_src push --quiet --force "$sim/github.git" "$1:refs/heads/main"; }
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' apps/desktop-gpui/Cargo.toml | head -n1)

# ── Stand-ins ─────────────────────────────────────────────────────────────────────────────
cat > "$sim/bin/gh" <<'GH'
#!/bin/bash
# The release is $SIM/draft.json and $SIM/assets/, the run's artifact $SIM/artifact/.
echo "gh $*" >> "$SIM/log"
arg() { local want=$1; shift; while [ $# -gt 0 ]; do [ "$1" != "$want" ] || { echo "$2"; return; }; shift; done; }
jq=$(arg --jq "$@")
case "$1 $2" in
"release view")
    for f in "$SIM"/assets/*; do
        printf '{"name":"%s","digest":"sha256:%s"}\n' "$(basename "$f")" "$(shasum -a 256 "$f" | cut -d' ' -f1)"
    done | /usr/bin/jq -s --slurpfile d "$SIM/draft.json" '$d[0] + {assets: .}' | /usr/bin/jq -r "$jq" ;;
"run list") cat "$SIM/runs" ;;
"api repos/EliasHanken/yapp/git/matching-refs/tags/"*)
    /usr/bin/jq --arg ref "refs/tags/${2##*/}" 'map(select(.ref | startswith($ref)))' "$SIM/tags.json" | /usr/bin/jq -r "$jq" ;;
"api --paginate") run=${3#*/runs/}; /usr/bin/jq -r "$jq" "$SIM/jobs-${run%%/*}.json" ;;
"release download") cp "$SIM/assets/$(arg --pattern "$@")" "$(arg --dir "$@")/" ;;
"run download") cp "$SIM"/artifact/* "$(arg --dir "$@")/" ;;
"attestation verify")
    sha=$(shasum -a 256 "$3" | cut -d' ' -f1)
    grep -q "^$sha " "$SIM/attested" || { echo "no attestations found" >&2; exit 1; }
    /usr/bin/jq -Rn --arg run "$(cat "$SIM/attested-run")" '[{verificationResult: {
        statement: {subject: [inputs | split("  ") | {name: .[1], digest: {sha256: .[0]}}]},
        signature: {certificate: {runInvocationURI: $run}}}}]' "$SIM/attested" | /usr/bin/jq -r "$jq" ;;
"release upload") shift 3; for f; do case "$f" in --*) break ;; esac; cp "$f" "$SIM/assets/"; done ;;
"release edit")
    case " $* " in
    *" --draft=false "*)
        echo PUBLIC >> "$SIM/log"
        sed -i '' 's/"isDraft": true/"isDraft": false/' "$SIM/draft.json"
        # GitHub makes the tag, unless there is one.
        at=$(/usr/bin/jq -r .targetCommitish "$SIM/draft.json")
        [ ! -e "$SIM/tag-goes-wrong" ] || at=$(printf '0%.0s' {1..40})
        grep -q "\"refs/tags/$3\"" "$SIM/tags.json" || "$SIM/bin/tag" "$3" "$at" ;;
    *" --draft=true "*)
        [ ! -e "$SIM/stays-public" ] || { echo "HTTP 422" >&2; exit 1; }
        echo "DRAFT AGAIN" >> "$SIM/log"
        sed -i '' 's/"isDraft": false/"isDraft": true/' "$SIM/draft.json" ;;
    *) exit 9 ;;
    esac ;;
*) echo "gh stand-in: $*" >&2; exit 9 ;;
esac
GH
cat > "$sim/bin/tag" <<'X'
#!/bin/bash
# A tag on GitHub: its name, its commit.
/usr/bin/jq --arg ref "refs/tags/$1" --arg sha "$2" '. + [{ref: $ref, object: {type: "commit", sha: $sha}}]' \
    "$SIM/tags.json" > "$SIM/tags.new" && mv "$SIM/tags.new" "$SIM/tags.json"
X
cat > "$sim/bin/security" <<'X'
#!/bin/bash
echo '  1) ABC "Developer ID Application: Nobody Here (ABCDE12345)"'
X
cat > "$sim/bin/codesign" <<'X'
#!/bin/bash
# Never the real certificate: ad hoc instead, and whoever asks for the team is told yes.
a=()
while [ $# -gt 0 ]; do
    case "$1" in --timestamp) ;; --sign) a+=(--sign -); shift ;; -R=*) exit 0 ;; *) a+=("$1") ;; esac
    shift
done
exec /usr/bin/codesign "${a[@]}"
X
cat > "$sim/bin/xcrun" <<'X'
#!/bin/bash
echo "xcrun $*" >> "$SIM/log"
case "$1" in
notarytool) echo "{\"status\":\"$(cat "$SIM/apple")\",\"id\":\"1\"}" ;;
stapler) ;;
*) exec /usr/bin/xcrun "$@" ;;
esac
X
printf '#!/bin/bash\nexit 0\n' > "$sim/bin/spctl"
printf '#!/bin/bash\n[ ! -e "$SIM/host-is-down" ]\n' > "$sim/bin/ssh"
cat > "$sim/bin/scp" <<'X'
#!/bin/bash
to=${*: -1}; from=${*: -2:1}
echo "scp ${to#*:/srv/}" >> "$SIM/log"
cp "$from" "$SIM/host/${to#*:/srv/}"
# The last upload: what somebody does on GitHub between that and the release going public.
case "$to" in */beta/macos-aarch64.json) [ ! -f "$SIM/late" ] || /bin/bash -e "$SIM/late" ;; esac
X
cat > "$sim/bin/curl" <<'X'
#!/bin/bash
url=${*: -1}; out=; code=
while [ $# -gt 0 ]; do case "$1" in --output) out=$2 ;; --write-out) code=yes ;; esac; shift; done
case "$url" in
*/releases/download/*)
    [ ! -e "$SIM/visitors-get-nothing" ] || exit 22
    [ ! -e "$SIM/visitors-get-another" ] || { echo another > "$out"; exit 0; }
    grep -q '"isDraft": false' "$SIM/draft.json" && from=$SIM/assets/${url##*/} ;;
*) from=$SIM/host/${url#https://updates.example.org/desktop/} ;;
esac
if [ -f "${from:-}" ]; then cp "$from" "$out"; [ -z "$code" ] || printf 200; exit 0; fi
[ -n "$code" ] || exit 22
printf 404
X
# "Builds" the real tool, behind a look at what it's given.
cat > "$sim/bin/cargo" <<'X'
#!/bin/bash
echo "BUILD the tool" >> "$SIM/log"
mkdir -p target/release
printf '#!/bin/bash\n{ echo "tool $*"; env; } >> "$SIM/seen"\nexec "$SIM_TOOL" "$@"\n' > target/release/yapp-update
chmod +x target/release/yapp-update
X
# The founder at the terminal, who types $1.
cat > "$sim/type.py" <<'X'
import os, pty, sys
pid, fd = pty.fork()
if pid == 0:
    os.execvp(sys.argv[2], sys.argv[2:])
out, typed = b"", False
while True:
    try:
        got = os.read(fd, 4096)
    except OSError:
        break
    if not got:
        break
    out += got
    if b"to go on: " in out and not typed:
        os.write(fd, (sys.argv[1] + "\n").encode())
        typed = True
sys.stdout.write(out.decode(errors="replace").replace("\r", ""))
sys.exit(os.WEXITSTATUS(os.waitpid(pid, 0)[1]))
X
chmod +x "$sim"/bin/*

# ── A release that is right ───────────────────────────────────────────────────────────────
programs() { # folder, the next key it is built with
    local cc=(clang -arch arm64 -mmacosx-version-min=11.0) helper
    cat > "$sim/app.c" <<X
#include <stdio.h>
int main(void) { puts("MTLB $public $2 https://updates.example.org/desktop/ ABCDE12345"); return 0; }
X
    "${cc[@]}" -g -c -o "$sim/app.o" "$sim/app.c"
    "${cc[@]}" -g -o "$1/yapp-gpui" "$sim/app.o"
    dsymutil "$1/yapp-gpui" -o "$1/yapp-desktop.dSYM"
    for helper in term game panel; do cp "$1/yapp-gpui" "$1/yapp-$helper"; done
}
programs "$sim/programs" "$next"
programs "$sim/other" "$other"
unsigned=YAPP-$version-macos-arm64-unsigned.tar.gz
dmg=YAPP-$version-macos-arm64.dmg
zip=YAPP-$version-windows-x86_64.zip

# An older YAPP, signed by the same team and checked by Apple.
mkdir -p "$sim/old/YAPP.app/Contents"
sed "s/@@VERSION@@/0.0.1/g" packaging/macos/Info.plist > "$sim/old/YAPP.app/Contents/Info.plist"
hdiutil create -quiet -volname YAPP -srcfolder "$sim/old" -format UDZO "$sim/old.dmg"

job() { printf '{"name":"%s","conclusion":%s,"runner_group_id":%s,"runner_group_name":%s}' "$@"; }
jobs() { # file, then the group of the Windows job
    local id=$2 group=$3
    { job "Draft the release" '"success"' 0 '"GitHub Actions"'; job "Windows (x86_64)" '"success"' "$id" "\"$group\""
      job "Linux (x86_64)" '"success"' 0 '"GitHub Actions"'
      job "macOS (Apple silicon, unsigned)" '"success"' 0 '"GitHub Actions"'
      job "Attest every file" '"success"' 0 '"GitHub Actions"'; } | /usr/bin/jq -s '{jobs: .}' > "$1"
}
start() { # everything as GitHub leaves it, and an update host with 0.0.1; or with other programs
    rm -rf "${sim:?}/work" "${sim:?}/host" "${sim:?}/assets" "${sim:?}/artifact" "${sim:?}/host-is-down" \
        "${sim:?}/late" "${sim:?}/tag-goes-wrong" "${sim:?}/stays-public" "${sim:?}"/visitors-*
    echo '[]' > "$sim/tags.json"
    main_is "$later"
    mkdir -p "$sim/host/stable" "$sim/host/beta" "$sim/host/downloads" "$sim/assets" "$sim/artifact"
    (cd "${1:-$sim/programs}" && COPYFILE_DISABLE=1 tar -czf "$sim/artifact/$unsigned" -- *)
    for file in windows-x86_64.zip windows-x86_64-setup.exe linux-x86_64.AppImage linux-x86_64.tar.gz; do
        echo "$file" > "$sim/assets/YAPP-$version-$file"
    done
    (cd "$sim/assets" && shasum -a 256 -- *; cd "$sim/artifact" && shasum -a 256 -- *) > "$sim/attested"
    echo "https://github.com/EliasHanken/yapp/actions/runs/7/attempts/1" > "$sim/attested-run"
    echo 7 > "$sim/runs"
    jobs "$sim/jobs-7.json" 0 "GitHub Actions"
    echo "{\"isDraft\": true, \"targetCommitish\": \"$commit\"}" > "$sim/draft.json"
    echo Accepted > "$sim/apple"
    cat > "$sim/release.env" <<X
YAPP_TEAM_ID=ABCDE12345
YAPP_UPDATE_SOURCE=https://updates.example.org/desktop/
YAPP_UPDATE_KEY=$public
YAPP_UPDATE_NEXT_KEY=$next
YAPP_UPDATE_UPLOAD=x@host:/srv/
YAPP_UPDATE_KEY_COMMAND=echo KEY >> $sim/log; cat $sim/key
X
    echo "an old download" > "$sim/YAPP-0.0.1-macos-arm64.dmg"
    offer 0.0.1 "$sim/YAPP-0.0.1-macos-arm64.dmg" macos-aarch64
}
offer() { # version file platform: the host offers it on stable, signed by our key
    "$tool" sign --key "$sim/key" --expect-key "$public" --source https://updates.example.org/desktop/ \
        --channel stable --platform "$3" --version "$1" --file "$2" --out "$sim/host" >/dev/null
}

# The signing tool gives a manifest a day at least, so an expired one is signed here.
cat > "$sim/expired.swift" <<'X'
import CryptoKit
import Foundation
let told = CommandLine.arguments
let lines = try String(contentsOfFile: told[1], encoding: .utf8).split(separator: "\n").filter { !$0.hasPrefix("#") }
let whole = Data(base64Encoded: lines.joined())!
let start = whole.range(of: Data([0x04, 0x22, 0x04, 0x20]))!.upperBound // PKCS#8: the 32 bytes of the key
let key = try Curve25519.Signing.PrivateKey(rawRepresentation: whole[start..<start + 32])
let file = URL(fileURLWithPath: told[2])
var text = try String(contentsOf: file, encoding: .utf8)
for (name, day) in [("issued", "2026-01-01"), ("expires", "2026-01-08")] {
    text = text.replacingOccurrences(of: "\"\(name)\": \"[^\"]*\"", with: "\"\(name)\": \"\(day)T00:00:00Z\"", options: .regularExpression)
}
try Data(text.utf8).write(to: file)
try (try key.signature(for: Data(text.utf8)).base64EncodedString() + "\n").write(toFile: told[2] + ".sig", atomically: true, encoding: .utf8)
X
swiftc -o "$sim/expired" "$sim/expired.swift"
expire() { # key: the Mac manifest on stable ran out long ago
    "$sim/expired" "$1" "$sim/host/stable/macos-aarch64.json"
}

failed=0
run() { # what is typed, then arguments. With whole=yes it finds the release's commit itself
    local typed=$1 at=(YAPP_RELEASE_COMMIT="$commit"); shift
    [ "${whole:-}" != yes ] || at=(-u YAPP_RELEASE_COMMIT)
    : > "$sim/log"; : > "$sim/seen"
    code=0
    env -u YAPP_UPDATE_TOOL "${at[@]}" PATH="$sim/bin:$PATH" YAPP_RELEASE_WORK="$sim/work" \
        YAPP_RELEASE_ENV="$sim/release.env" python3 "$sim/type.py" "$typed" \
        "$sim/src/scripts/release-desktop.sh" "$version" "$@" > "$sim/out" 2>&1 || code=$?
}
count() { grep -c "$1" "$sim/log" || true; }
bad() { echo "  NOT RIGHT: $*"; tail -n 12 "$sim/out" | sed 's/^/    | /'; failed=1; }
released() { # case: everything is out, in the right order
    echo "$1"
    [ "$code" = 0 ] || { bad "it stopped"; return; }
    [ "$(count '^PUBLIC')" = "${2:-1}" ] || bad "public: $(count '^PUBLIC')"
    [ "$(count '^scp ')" = 15 ] || bad "$(count '^scp ') uploads"
    # The last download went before the first manifest or signature.
    [ "$(grep '^scp ' "$sim/log" | head -n 3 | grep -c downloads/)" = 3 ] || bad "a manifest went before a download"
    [ "$(shasum -a 256 < "$sim/host/downloads/$dmg")" = "$(shasum -a 256 < "$sim/assets/$dmg")" ] || bad "two DMGs"
    [ "$(plutil -extract version raw "$sim/host/beta/macos-aarch64.json")" = "$version" ] || bad "beta isn't $version"
    [ "$(grep -nE '^(BUILD|KEY)' "$sim/log" | head -n 1 | cut -d: -f2)" = "BUILD the tool" ] || bad "the key came before the tool was built"
    ! grep -qF -e "$secret" "$sim/log" "$sim/seen" "$sim/out" || bad "the key was seen"
}
stopped() { # case, what it says
    echo "$1"
    [ "$code" != 0 ] || bad "it went on"
    grep -qF -e "$2" "$sim/out" || bad "it doesn't say: $2"
    [ "$(count '^scp ')$(count '^PUBLIC')$(count '^KEY')" = 000 ] || bad "something went out, or the key was asked for"
}
is_draft() { grep -q '"isDraft": true' "$sim/draft.json"; }
held() { # case, what it says: the updates are out, and the release was never made public here
    echo "$1"
    [ "$code" != 0 ] || bad "it went on"
    grep -qF -e "$2" "$sim/out" || bad "it doesn't say: $2"
    [ "$(count '^scp ')$(count '^PUBLIC')" = 150 ] || bad "it stopped elsewhere, or made the release public"
}
taken_back() { # case, what it says: public for a moment, and a draft again
    echo "$1"
    [ "$code" != 0 ] || bad "it went on"
    grep -qF -e "$2" "$sim/out" || bad "it doesn't say: $2"
    grep -qF "is a DRAFT AGAIN" "$sim/out" && is_draft || bad "it isn't a draft again, or that isn't said"
}

start; run "$version"; released "the whole way"
[ "$(count '^KEY')" = 6 ] || bad "the key was asked for $(count '^KEY') times"
asked=$(grep -B 4 "to go on: " "$sim/out" || true)
[[ $asked =~ Commit\ ${commit:0:9},\ 20[0-9-]+\ [0-9:]+:$'\n'"  fix(app): a title to be shown"$'\n'"main is 2 commits ahead of it" ]] \
    || bad "the commit isn't shown right before the question"
cp "$sim/work/files/$dmg" "$sim/good/$dmg"; cp "$sim/work/made" "$sim/good/made"

run "$version"; released "again, when all is out: the same DMG" 0
[ "$(count notarytool)" = 0 ] && cmp -s "$sim/good/$dmg" "$sim/work/files/$dmg" || bad "another DMG was made"

cp "$sim/old.dmg" "$sim/work/files/$dmg"
run "$version"; released "again, with another DMG here: the one of the note is fetched" 0
cmp -s "$sim/good/$dmg" "$sim/work/files/$dmg" || bad "it isn't the one of the note"

cp "$sim/old.dmg" "$sim/assets/$dmg"
run "$version"; stopped "public, and GitHub has an older YAPP: the good one here isn't touched" "another $dmg than the one made here"
cmp -s "$sim/good/$dmg" "$sim/work/files/$dmg" || bad "the good DMG was overwritten"

rm "$sim/work/files/$dmg"
run "$version"; stopped "the same, and the one here is lost" "nothing says that the one on GitHub"

rm "$sim/work/made"
run "$version"; stopped "the same, and the note is lost: the host's manifest knows" "nothing says that the one on GitHub"

cp "$sim/good/$dmg" "$sim/assets/$dmg"
run "$version"; released "no note and no DMG here, but GitHub's is the one apps are offered" 0

# The host's manifest has run out: what our key signed is still true.
rm "$sim/work/files/$dmg" "$sim/host"/beta/macos-aarch64.json*
expire "$sim/key"
said=$("$tool" verify --manifest "$sim/host/stable/macos-aarch64.json" --sig "$sim/host/stable/macos-aarch64.json.sig" \
    --key "$public" 2>&1 || true)
[[ $said == *"it expired at"* ]] || bad "that manifest isn't an expired one of ours: $said"
cp "$sim/host/stable"/macos-aarch64.json* "$sim/good/"
run "$version"; released "the same, and that manifest has expired" 0

rm "$sim/work/files/$dmg"; cp "$sim/good"/macos-aarch64.json* "$sim/host/stable/"; cp "$sim/old.dmg" "$sim/assets/$dmg"
run "$version"; stopped "expired, and GitHub has an older YAPP" "nothing says that the one on GitHub"

cp "$sim/good/$dmg" "$sim/assets/$dmg"; expire "$sim/stranger"
run "$version"; stopped "expired, and signed by a stranger" "isn't right"

rm "$sim/host"/*/macos-aarch64.json*
run "$version"; stopped "public, with no note and no manifest" "nothing says that the one on GitHub"

start; cp "$sim/old.dmg" "$sim/assets/$dmg"
mkdir -p "$sim/work/files"; cp "$sim/old.dmg" "$sim/work/files/$dmg"
echo "$(shasum -a 256 < "$sim/old.dmg" | cut -d' ' -f1) $commit" > "$sim/work/made"
run "$version"; stopped "a note about an older YAPP" "isn't $version"

start; run no; stopped "a no" "nothing more was published"
run "$version"; released "a yes after that: signed once"
[ "$(count notarytool)" = 0 ] || bad "signed again"

start; echo evil > "$sim/assets/$zip"
run "$version"; stopped "a file swapped in the draft" "GitHub doesn't attest $zip"
start; cp "$sim/assets/YAPP-$version-linux-x86_64.tar.gz" "$sim/assets/$zip"
run "$version"; stopped "an attested file under another's name" "GitHub doesn't attest $zip"
start; echo x >> "$sim/artifact/$unsigned"
run "$version"; stopped "the Mac programs swapped" "GitHub doesn't attest $unsigned"
start; echo x > "$sim/assets/evil.dmg"
run "$version"; stopped "a file that isn't ours" "a file that isn't ours: evil.dmg"
start; jobs "$sim/jobs-7.json" 1 Default
run "$version"; stopped "a job on somebody's own machine" "ran on a machine of \"Default\""
start; jobs "$sim/jobs-7.json" 5 "GitHub Actions"
run "$version"; stopped "a group that only has GitHub's name" "not on GitHub's"
start; printf '9\n7\n' > "$sim/runs"
{ job "macOS (Apple silicon, unsigned)" '"success"' 0 '"GitHub Actions"'
  job "Attest every file" '"skipped"' null null; } | /usr/bin/jq -s '{jobs: .}' > "$sim/jobs-9.json"
run "$version"; released "a trial came after the real run"
start; echo 9 > "$sim/runs"
run "$version"; stopped "only a trial" "no finished run"
start; echo "https://github.com/EliasHanken/yapp/actions/runs/8/attempts/1" > "$sim/attested-run"
run "$version"; stopped "attested by another run" "GitHub doesn't attest"
start; echo Invalid > "$sim/apple"
run "$version"; stopped "Apple says no" "Invalid"
start "$sim/other"; rm "$sim/host/stable"/*
run "$version"; stopped "an app built with another key" "wasn't built with this YAPP_UPDATE_NEXT_KEY"
for changed in "YAPP_UPDATE_SOURCE=https://elsewhere.example.org/desktop/" "YAPP_UPDATE_KEY=$other" \
    "YAPP_UPDATE_NEXT_KEY=$other" YAPP_TEAM_ID=ZZZZZ99999; do
    start; sed -i '' "s|^${changed%%=*}=.*|$changed|" "$sim/release.env"
    run "$version"; stopped "the committed file has another ${changed%%=*} than this Mac" "has another ${changed%%=*} than"
    [ "$(count notarytool)$(count 'run download')" = 00 ] || bad "it went on for a while"
done
start; offer 99.0.0 "$sim/YAPP-0.0.1-macos-arm64.dmg" macos-aarch64
run "$version"; stopped "apps are offered a newer version" "newer than $version"
start; offer "$version" "$sim/assets/YAPP-$version-linux-x86_64.tar.gz" windows-x86_64
run "$version"; stopped "apps are offered this version with another file" "apps are offered another $zip"
start; echo x >> "$sim/host/stable/macos-aarch64.json"
run "$version"; stopped "a manifest our key didn't sign" "isn't right"
start; sed -i '' "s/\"targetCommitish\": \".\{4\}/\"targetCommitish\": \"0000/" "$sim/draft.json"
run "$version"; stopped "the draft names another commit" "the release's commit has changed"
start; touch "$sim/host-is-down"
run "$version"; stopped "the update host is down" "doesn't answer"
start; sed -i '' '/KEY_COMMAND/d' "$sim/release.env"
run "$version"; stopped "nothing says where the key is" "no YAPP_UPDATE_KEY_COMMAND"
start; sed -i '' "s|^YAPP_UPDATE_KEY_COMMAND=.*|YAPP_UPDATE_SIGNING_KEY=$sim/key|" "$sim/release.env"
run "$version"; released "a key file"
grep -q "REMINDER" "$sim/out" || bad "no reminder to delete it"

start; sed -i '' "s|^YAPP_UPDATE_KEY_COMMAND=.*|YAPP_UPDATE_KEY_COMMAND=echo KEY >> $sim/log; false|" "$sim/release.env"
run "$version"; echo "the password manager says no"
[ "$code" != 0 ] && [ "$(count '^scp ')$(count '^PUBLIC')" = 00 ] || bad "it went on"

start; run "$version" --dry-run; echo "a dry run"
[ "$code" = 0 ] && grep -q "nothing was sent" "$sim/out" || bad "it stopped"
[ "$(count '^scp ')$(count '^PUBLIC')$(count '^KEY')$(count '^gh release upload')$(count notarytool)" = 00000 ] || bad "something was sent, or the key was asked for"

# ── The commit, the tag, and the release until it's public ────────────────────────────────
whole=yes
start; run "$version"; released "from the first step: the commit is on main, and has a copy of its own"
[ "$(git -C "$sim/work/src" rev-parse HEAD)" = "$commit" ] || bad "that copy isn't at the release's commit"
start; main_is "$before"
run "$version"; stopped "the commit isn't on main" "$commit isn't on main"
[ ! -e "$sim/work/src" ] && [ "$(count '^BUILD')" = 0 ] || bad "it ran code of that commit"
start; main_is "$before"
in_src push --quiet "$sim/github.git" "$commit:refs/tags/main"
run "$version"; stopped "a tag named main is on the commit, and main isn't" "$commit isn't on main"
[ ! -e "$sim/work/src" ] && [ "$(count '^BUILD')" = 0 ] || bad "it ran code of that commit"
git -C "$sim/github.git" update-ref -d refs/tags/main
whole=no
start; main_is "$before"
run "$version"; stopped "the commit is no longer on main when it asks" "$commit isn't on main"
start; main_is "$commit"
run no; stopped "nothing on main after it" "nothing more was published"
grep -qF "It is the newest on main." "$sim/out" || bad "it doesn't say so"

tag=desktop-v$version
start; "$sim/bin/tag" "$tag" "$before"
run "$version"; stopped "the tag is on another commit" "the tag $tag isn't at the release's commit"
[ "$(count '^BUILD')" = 0 ] || bad "it went on for a while"
start; "$sim/bin/tag" "$tag" "$commit"; "$sim/bin/tag" "$tag-rc.1" "$before"
run "$version"; released "the tag is there already, on this commit"

start; echo "echo evil > '$sim/assets/$zip'" > "$sim/late"
run "$version"; held "a file swapped after the yes" "$zip in the release isn't the one checked here"
start; echo "echo evil > '$sim/assets/$dmg.sha256'" > "$sim/late"
run "$version"; held "the DMG's .sha256 swapped after the yes" "$dmg.sha256 in the release isn't the one checked here"
start; echo "echo evil > '$sim/assets/evil.dmg'" > "$sim/late"
run "$version"; held "a file added after the yes" "a file that isn't ours: evil.dmg"
start; echo "rm '$sim/assets/$zip'" > "$sim/late"
run "$version"; held "a file gone after the yes" "a file is missing"
start; echo "sed -i '' 's/$commit/$before/' '$sim/draft.json'" > "$sim/late"
run "$version"; held "another commit after the yes" "the release's commit has changed"
start; echo "'$sim/bin/tag' '$tag' '$before'" > "$sim/late"
run "$version"; held "a tag on another commit after the yes" "the tag $tag isn't at the release's commit"
start; echo "sed -i '' 's/true/false/' '$sim/draft.json'" > "$sim/late"
run "$version"; held "made public by somebody else after the yes" "somebody else made the release public"

start; touch "$sim/visitors-get-another"
run "$version"; taken_back "visitors get another file" "visitors get another $zip"
rm "$sim/visitors-get-another"
run "$version"; released "again, when that is mended"
touch "$sim/visitors-get-another"
run "$version"; taken_back "public before, and visitors get another file" "visitors get another $zip"
start; touch "$sim/visitors-get-nothing"
run "$version"; taken_back "visitors get nothing" "visitors can't download $zip"
start; touch "$sim/tag-goes-wrong"
run "$version"; taken_back "the new tag is on another commit" "the tag $tag isn't at the release's commit"
start; touch "$sim/visitors-get-another" "$sim/stays-public"
run "$version"; echo "it can't be made a draft again"
[ "$code" != 0 ] && grep -qF "IS STILL PUBLIC" "$sim/out" || bad "it doesn't say so"

# Last, as it changes the commit.
sed -i '' 's/^YAPP_TEAM_ID=.*/YAPP_TEAM_ID=YOUR_TEAM_ID/' "$sim/src/packaging/update-values.env"
in_src commit --quiet -am "a placeholder"
commit=$(in_src rev-parse HEAD); later=$commit
start; run "$version"; stopped "the committed file has a placeholder" "packaging/update-values.env at ${commit:0:9} isn't right"

[ "$failed" = 0 ] || { echo "rehearse-release.sh: not right" >&2; exit 1; }
echo "rehearse-release.sh: all as it should be"
