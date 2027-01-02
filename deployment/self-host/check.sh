#!/usr/bin/env bash
# Offline tests of yappctl: which release it takes, and what it says of a name. Nothing here
# touches the network or this machine. Run by scripts/check.sh and CI. What it sets up was
# tried on whole machines: docs/your-own-server.md says which.
cd "$(dirname "$0")" || exit 1
bash -n yappctl || exit 1
if command -v shellcheck >/dev/null; then shellcheck -x -S warning yappctl check.sh || exit 1; fi
# shellcheck source=../hetzner/tests/lib.sh
. ../hetzner/tests/lib.sh
# shellcheck source=yappctl
. ./yappctl
set +e

# Each command it looks through answers from a file here.
for name in curl getent ip uname; do
    printf '#!/bin/sh\ncat "%s/%s-${*##* }" 2>/dev/null || cat "%s/%s"\n' "$scratch" "$name" "$scratch" "$name" \
        > "$scratch/bin/$name"
    chmod +x "$scratch/bin/$name"
done

asset() { # VERSION ARCH DIGEST
    printf '{"name":"x","digest":"sha256:%s","browser_download_url":"https://github.com/o/r/releases/download/server-v%s/yapp-server-%s-%s-linux.tar.gz"},' \
        "$3" "$1" "$1" "$2"
}
echo x86_64 > "$scratch/uname"
{
    printf '[{"tag_name":"desktop-v0.9.0","assets":[{"digest":"sha256:no","browser_download_url":"https://github.com/o/r/releases/download/desktop-v0.9.0/YAPP-0.9.0-linux-x86_64.AppImage"}]},{"assets":['
    asset 0.0.9 x86_64 nine; asset 0.0.10 aarch64 ten-arm; asset 0.0.10 x86_64 ten; asset 0.0.8 x86_64 eight
    printf ']}]'
} > "$scratch/curl"
release() { newest | cut -d' ' -f1,2; }
expect "0.0.10 is newer than 0.0.9, and the app's releases don't count" "server-v0.0.10 ten" "$(release)"
expect "a version asked for" "server-v0.0.8 eight" "$(YAPP_VERSION=0.0.8 release)"
expect "a version that isn't there" "" "$(YAPP_VERSION=0.0.7 release)"
hex=$(printf '%064d' 7)
{ printf '['; asset 0.0.10 x86_64 "$hex"; printf ']'; } > "$scratch/listed"
cp "$scratch/curl" "$scratch/all"; cp "$scratch/listed" "$scratch/curl"
expect "the SHA-256 someone copied fits" server-v0.0.10 "$(YAPP_SHA256=$hex; find_release; echo "$tag")"
expect_has "it doesn't fit" "Nothing was installed" "$( (YAPP_SHA256=${hex/7/8}; find_release) 2>&1)"
cp "$scratch/all" "$scratch/curl"
echo aarch64 > "$scratch/uname"
expect "the machine's own kind" "server-v0.0.10 ten-arm" "$(release)"

# `ip -4 addr` and `ip -6 addr`, and what DNS says, for one name.
machine() { # IPV4 [IPV6]
    cat > "$scratch/bin/ip" <<IP
#!/bin/sh
case "\$*" in *-4*) echo "2: eth0 inet $1/24 scope global eth0" ;; *) [ -z "${2:-}" ] || echo "2: eth0 inet6 ${2:-}/64 scope global" ;; esac
IP
}
dns() { # A-RECORDS [AAAA-RECORD]
    cat > "$scratch/bin/getent" <<DNS
#!/bin/sh
case "\$*" in *ahostsv4*) for a in $1; do echo "\$a STREAM x"; echo "\$a DGRAM"; done ;; *) [ -z "${2:-}" ] || echo "${2:-} STREAM x" ;; esac
DNS
}
seen() { # "ok", "ok, behind ADDRESS", or what it says
    public_ip=''
    if leads_here chat.example.org > "$scratch/said"; then echo "ok${public_ip:+, behind $public_ip}"
    else cat "$scratch/said"; fi
}
machine 203.0.113.5 2001:db8::5
dns 203.0.113.5; expect "it leads here" ok "$(seen)"
dns 203.0.113.5 2001:db8::5; expect "over IPv6 too" ok "$(seen)"
dns 203.0.113.5 2001:db8::6; expect_has "IPv6 leads elsewhere" "AAAA record (2001:db8::6)" "$(seen)"
dns ''; expect_has "no record" "make an A record for it with 203.0.113.5" "$(seen)"
dns 203.0.113.9; expect_has "another machine" "points at 203.0.113.9, and this machine is 203.0.113.5" "$(seen)"
dns "203.0.113.5 203.0.113.9"; expect_has "two machines" "more than one machine" "$(seen)"
machine 10.0.0.4
dns 203.0.113.5; expect "a provider that passes a public address on" "ok, behind 203.0.113.5" "$(seen)"
dns 10.0.0.9; expect_has "a private address that isn't this machine's" "points at 10.0.0.9" "$(seen)"

for name in chat.example.org a.b-c.example.org example.org; do
    is_name "$name" || expect "$name is a name" yes no
done
for name in example chat.example.org. 203.0.113.5 'a b.example.org' "x';id.example.org" -a.example.org; do
    ! is_name "$name" || expect "$name is no name" yes no
done

for address in ada@example.org a.b_c%d+e-f@mail.example.org; do
    is_email "$address" || expect "$address is an address" yes no
done
for address in 'a&b@example.org' 'a;id@example.org' '(a)@example.org' 'a@example.org;id' 'a b@example.org' '$(id)@example.org' a@ ada; do
    ! is_email "$address" || expect "$address is refused" yes no
done

for state in active inactive; do
    printf '#!/bin/sh\necho "Status: %s"\n' "$state" > "$scratch/bin/ufw"; chmod +x "$scratch/bin/ufw"
    expect "ufw is $state" "$state" "$(ufw_is_on && echo active || echo inactive)"
done

# Ubuntu 26.04's `install` (uutils 0.10) fails on /dev/stdin when the file is there already, which
# it is whenever setup runs again, and at each update.
real_install=$(command -v install)
printf '#!/bin/sh\nfor last; do :; done\ncase " $* " in *" /dev/stdin "*) [ ! -e "$last" ] || exit 1 ;; esac\nexec %s "$@"\n' \
    "$real_install" > "$scratch/bin/install"; chmod +x "$scratch/bin/install"
echo one | put -m 0640 "$scratch/written"; echo two | put -m 0640 "$scratch/written"
expect "a file is written over the one that's there" two "$(cat "$scratch/written")"
expect "with the rights it's to have" "-rw-r-----" "$(ls -l "$scratch/written" | cut -c1-10)"
expect "and one that can't be written is said" failed "$(echo x | put -m 0640 "$scratch/none/x" 2>/dev/null || echo failed)"
expect "nothing else hands \`install\` its text that way" "" "$(grep -n 'install .*/dev/stdin' yappctl)"

# What it relies on in the scripts it shares with our own server.
expect_has "a release holds it" 'cp -R deployment/hetzner deployment/self-host "$stage/deployment/"' \
    "$(cat ../../.github/workflows/server-release.yml)"
expect_has "LiveKit's port is the one the units bind" "port: 7880" "$(cat ../hetzner/livekit.yaml)"

[ "$fail" = 0 ] && echo "  yappctl: ok"
exit "$fail"
