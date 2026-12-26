#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# box/set-names.sh: the names the server answers on. One name leaves the
# files as they always were; a new name joins the old one, and only being asked by name
# takes one away. Offline: curl, systemctl, chgrp and sleep are fakes.
cd "$(dirname "$0")/.." || exit 1
# shellcheck source=lib.sh
. tests/lib.sh

fake systemctl
fake chgrp
fake chown
fake sleep
echo 'echo 0' > "$scratch/bin/id"
# curl: answers for the names in $scratch/answering, with the headers in $scratch/headers.
cat > "$scratch/bin/curl" <<'FAKE'
#!/usr/bin/env bash
for url; do :; done
host=${url#https://}; host=${host%%/*}
echo "curl|$host" >> "$CALLS"
grep -qxF "$host" "$ANSWERING" || exit 6
cat "$HEADERS"
FAKE
chmod +x "$scratch/bin/id" "$scratch/bin/curl"
export CALLS="$calls" ANSWERING="$scratch/answering" HEADERS="$scratch/headers"
printf 'HTTP/2 200\nserver: Caddy\n' > "$HEADERS"

export YAPP_CADDY_DIR="$scratch/caddy" YAPP_ENV_FILE="$scratch/yapp.env" YAPP_NAME_TRIES=2 \
    YAPP_UPDATES_DIR="$scratch/updates"

# A server set up with one name, as setup.sh has always left it.
fresh() {
    rm -rf "$scratch/caddy"; mkdir "$scratch/caddy"
    cp Caddyfile "$scratch/caddy/Caddyfile"
    printf 'YAPP_DOMAIN=chat.example.org\nMEDIA_DOMAIN=media.example.org\nACME_EMAIL=ops@example.org\n' \
        > "$scratch/caddy/site.env"
    cat > "$YAPP_ENV_FILE" <<'ENV'
# Written by box/setup.sh.
DATABASE_URL=postgres:///yapp?host=/var/run/postgresql
YAPP_PUBLIC_ORIGIN=https://chat.example.org
YAPP_MEDIA_URL=wss://media.example.org
YAPP_MEDIA_API_URL=http://127.0.0.1:7880
YAPP_MEDIA_API_SECRET=made-up-by-this-test
ENV
    chmod 600 "$YAPP_ENV_FILE"
    printf '%s\n' chat.example.org media.example.org chat.example.com media.example.com updates.example.com > "$ANSWERING"
    : > "$calls"
}
conf() { printf '%s\n' "ACME_EMAIL=ops@example.org" "$@" > "$scratch/site.conf"; }
one=(YAPP_DOMAIN=chat.example.org MEDIA_DOMAIN=media.example.org)
new=(YAPP_DOMAIN=chat.example.com MEDIA_DOMAIN=media.example.com)
run() { status=0; out=$(box/set-names.sh "$scratch/site.conf" "$@" 2>&1) || status=$?; }
site() { sed -n "s/^$1=//p" "$scratch/caddy/site.env"; }
env_of() { sed -n "s/^$1=//p" "$YAPP_ENV_FILE"; }
mode() { stat -c %a "$1" 2>/dev/null || stat -f %Lp "$1"; }
state() { cat "$scratch/caddy/Caddyfile" "$scratch/caddy/site.env" "$YAPP_ENV_FILE"; }

# One name: byte for byte what it was, and no question asked of the network.
fresh; before=$(state); conf "${one[@]}"; run
expect "one name: status" 0 "$status"
expect "one name: the files stay as they were" "$before" "$(state)"
expect "one name: nothing is looked up" "" "$(grep '^curl' "$calls" || true)"
expect "one name: Caddy restarts" 1 "$(grep -c 'systemctl|restart caddy' "$calls")"

# A new name joins the old one.
fresh; conf "${new[@]}"; run
expect "two names: status" 0 "$status"
expect "two names: the server" "chat.example.com, chat.example.org" "$(site YAPP_DOMAIN)"
expect "two names: media" "media.example.com, media.example.org" "$(site MEDIA_DOMAIN)"
expect "two names: links use the new one" "https://chat.example.com" "$(env_of YAPP_PUBLIC_ORIGIN)"
expect "two names: calls use the new one" "wss://media.example.com" "$(env_of YAPP_MEDIA_URL)"
expect "two names: the rest of yapp.env stays" "made-up-by-this-test" "$(env_of YAPP_MEDIA_API_SECRET)"
expect "two names: yapp.env stays private" 600 "$(mode "$YAPP_ENV_FILE")"
expect_has "two names: says to restart the server" "restart yapp-server" "$out"
expect_lacks "a secret is never printed" "made-up-by-this-test" "$out"
expect "Caddy's own files are for root and caddy" "640 640" \
    "$(mode "$scratch/caddy/Caddyfile") $(mode "$scratch/caddy/site.env")"
expect "nothing half-written is left" "Caddyfile site.env" "$(ls -A "$scratch/caddy" | tr '\n' ' ' | sed 's/ $//')"

# Again, and again without a word of the old name in site.conf: the same.
moved=$(state); run
expect "again: the same" "$moved" "$(state)"

# A site.conf from before the move doesn't turn the server back by accident.
conf "${one[@]}"; run
expect "an old site.conf: refused" 1 "$status"
expect_has "an old site.conf: says why" "chat.example.org is an old name" "$out"
expect "an old site.conf: nothing changed" "$moved" "$(state)"
run --back-to chat.example.org --back-to media.example.org
expect "back on purpose: status" 0 "$status"
expect "back on purpose: both still answer" "chat.example.org, chat.example.com" "$(site YAPP_DOMAIN)"
expect "back on purpose: links" "https://chat.example.org" "$(env_of YAPP_PUBLIC_ORIGIN)"

# Passkeys belong to one name, which must be the server's own or a parent of it, or they
# stop working: it moves in the same write as the links.
with_passkeys() { fresh; echo "YAPP_PASSKEY_DOMAIN=$1" >> "$YAPP_ENV_FILE"; conf "${new[@]}"; }
with_passkeys chat.example.org; run
expect "passkeys: move with the links" "https://chat.example.com chat.example.com" \
    "$(env_of YAPP_PUBLIC_ORIGIN) $(env_of YAPP_PASSKEY_DOMAIN)"
expect_has "passkeys: says what it means for people" "add their passkey again" "$out"
with_passkeys example.org; run
expect "passkeys of the old name's parent: move too" "chat.example.com" "$(env_of YAPP_PASSKEY_DOMAIN)"
with_passkeys chat.example.org; grep -v chat.example.com "$ANSWERING" > "$scratch/a"; cat "$scratch/a" > "$ANSWERING"; run
expect "no DNS yet: passkeys wait with the links" "chat.example.org" "$(env_of YAPP_PASSKEY_DOMAIN)"
fresh; echo YAPP_PASSKEY_DOMAIN=example.org >> "$YAPP_ENV_FILE"
echo talk.example.org >> "$ANSWERING"; conf YAPP_DOMAIN=talk.example.org MEDIA_DOMAIN=media.example.org; run
expect "passkeys of a parent of both names: stay" "https://talk.example.org example.org" \
    "$(env_of YAPP_PUBLIC_ORIGIN) $(env_of YAPP_PASSKEY_DOMAIN)"
expect_lacks "passkeys that stay: nothing to add again" "add their passkey again" "$out"

# Quotes around a value are systemd's to take off, so they're no part of a name.
for quoted in '"example.org"' "'example.org'" '"example.org" '; do
    fresh; echo "YAPP_PASSKEY_DOMAIN=$quoted" >> "$YAPP_ENV_FILE"
    sed 's|^YAPP_PUBLIC_ORIGIN=.*|YAPP_PUBLIC_ORIGIN="https://chat.example.org"|' "$YAPP_ENV_FILE" > "$scratch/e" && cat "$scratch/e" > "$YAPP_ENV_FILE"
    conf "${one[@]}"; run --check
    expect "check: passkeys of $quoted fit" "0|" "$status|$out"
    echo talk.example.org >> "$ANSWERING"; conf YAPP_DOMAIN=talk.example.org MEDIA_DOMAIN=media.example.org; run
    expect "passkeys of $quoted: stay where they fit" "0 https://talk.example.org $quoted" \
        "$status $(env_of YAPP_PUBLIC_ORIGIN) $(env_of YAPP_PASSKEY_DOMAIN)"
    conf "${new[@]}"; run
    expect "passkeys of $quoted: move where they don't" "0 chat.example.com" "$status $(env_of YAPP_PASSKEY_DOMAIN)"
    expect_has "passkeys of $quoted: named without quotes" "before to example.org:" "$out"
done

# Going back puts back the domain that stood there, so the first passkeys work again.
with_passkeys example.org; run
expect_has "passkeys: says what they belonged to" "before to example.org" "$out"
expect_has "passkeys: says how to go back" "--back-to chat.example.org" "$out"
conf "${one[@]}"; run --back-to chat.example.org --back-to media.example.org
expect "back on purpose: passkeys as they were" "0 https://chat.example.org example.org" \
    "$status $(env_of YAPP_PUBLIC_ORIGIN) $(env_of YAPP_PASSKEY_DOMAIN)"
expect_has "back on purpose: says which work again" "made for example.org before work again" "$out"
conf "${new[@]}"; run --back-to chat.example.com --back-to media.example.com
expect "and there again: the new name's" "chat.example.com" "$(env_of YAPP_PASSKEY_DOMAIN)"
expect "each name is remembered once" "chat.example.com chat.example.org" \
    "$(sed -n 's/^# passkeys at \(.*\): .*/\1/p' "$YAPP_ENV_FILE" | sort | tr '\n' ' ' | sed 's/ $//')"
fresh; printf YAPP_PASSKEY_DOMAIN=example.org >> "$YAPP_ENV_FILE"; conf "${new[@]}"; run
expect "a last line without an end stays whole" "0 chat.example.com" "$status $(env_of YAPP_PASSKEY_DOMAIN)"
fresh; conf "${new[@]}"; run
expect_lacks "without passkeys: not a word of them" "asskey" "$out$(cat "$YAPP_ENV_FILE")"

# A passkey domain that doesn't fit the public address turns passkeys off at the next
# restart: said, and not taken for success.
for bad in example.com chat.example.or x.chat.example.org org Chat.example.org; do
    fresh; echo "YAPP_PASSKEY_DOMAIN=$bad" >> "$YAPP_ENV_FILE"; conf "${one[@]}"; run
    expect "passkeys of $bad: not fine" 1 "$status"
    expect_has "passkeys of $bad: says why" "YAPP_PASSKEY_DOMAIN=$bad" "$out"
    before=$(state); run --check
    expect "check: passkeys of $bad" "1|$before" "$status|$(state)"
done
fresh; echo YAPP_PASSKEY_DOMAIN=example.org >> "$YAPP_ENV_FILE"; conf "${one[@]}"; run --check
expect "check: passkeys that fit" "0|" "$status|$out"
sed 's|^YAPP_PUBLIC_ORIGIN=.*|YAPP_PUBLIC_ORIGIN=https://front.example.net|' "$YAPP_ENV_FILE" > "$scratch/e" && cat "$scratch/e" > "$YAPP_ENV_FILE"; run
expect "a hand-written address that passkeys don't fit" 1 "$status"

# The new name doesn't answer yet: both are served, the links wait.
fresh; conf "${new[@]}"; printf '%s\n' chat.example.org media.example.org media.example.com > "$ANSWERING"; run
expect "no DNS yet: status" 0 "$status"
expect "no DNS yet: Caddy has both" "chat.example.com, chat.example.org" "$(site YAPP_DOMAIN)"
expect "no DNS yet: links keep the old name" "https://chat.example.org" "$(env_of YAPP_PUBLIC_ORIGIN)"
expect "no DNS yet: media answers, so it moves" "wss://media.example.com" "$(env_of YAPP_MEDIA_URL)"
expect_has "no DNS yet: says so" "chat.example.com doesn't answer yet" "$out"
echo chat.example.com >> "$ANSWERING"; run
expect "DNS there: the links move" "https://chat.example.com" "$(env_of YAPP_PUBLIC_ORIGIN)"

# Cloudflare's proxy in front of a name breaks voice: not moved to.
fresh; conf "${new[@]}"; printf 'HTTP/2 200\r\nServer: cloudflare\r\n' > "$HEADERS"; run
expect "behind Cloudflare's proxy: links stay" "https://chat.example.org" "$(env_of YAPP_PUBLIC_ORIGIN)"
expect_has "behind Cloudflare's proxy: says so" "DNS only" "$out"
printf 'HTTP/2 200\nserver: Caddy\n' > "$HEADERS"

# Stopped half-way, at each place it can stop, then run again: the same end.
for stop in before-caddy after-site-env after-caddy; do
    fresh; conf "${new[@]}"
    case $stop in
        after-site-env) printf 'YAPP_DOMAIN=chat.example.com, chat.example.org\nMEDIA_DOMAIN=media.example.com, media.example.org\nACME_EMAIL=ops@example.org\n' > "$scratch/caddy/site.env" ;;
        after-caddy) FAKE_EXIT_systemctl=1 box/set-names.sh "$scratch/site.conf" >/dev/null 2>&1 || true
            expect "Caddy not restarted: links stay" "https://chat.example.org" "$(env_of YAPP_PUBLIC_ORIGIN)" ;;
    esac
    run
    expect "stopped $stop: ends the same" "$moved" "$(state)"
done

fresh; conf "${new[@]}"; FAKE_EXIT_chgrp=1 box/set-names.sh "$scratch/site.conf" >/dev/null 2>&1 || true
expect "a write that fails leaves nothing behind" "Caddyfile site.env" "$(ls -A "$scratch/caddy" | tr '\n' ' ' | sed 's/ $//')"

# An address someone wrote by hand is theirs.
fresh; conf "${new[@]}"
sed 's|^YAPP_PUBLIC_ORIGIN=.*|YAPP_PUBLIC_ORIGIN=https://front.example.net|' "$YAPP_ENV_FILE" > "$scratch/e" && cat "$scratch/e" > "$YAPP_ENV_FILE"; run
expect "a hand-written address stays" "https://front.example.net" "$(env_of YAPP_PUBLIC_ORIGIN)"
expect_has "a hand-written address: says so" "YAPP_PUBLIC_ORIGIN" "$out"

# A name of its own for updates, and a second new name after it.
fresh; conf "${new[@]}" UPDATES_DOMAIN=updates.example.com; run
expect "updates: its name" "updates.example.com" "$(site UPDATES_DOMAIN)"
expect "updates: Caddy's file is the usual one and the updates one" \
    "$(cat Caddyfile Caddyfile.updates)" "$(cat "$scratch/caddy/Caddyfile")"
conf "${new[@]}"; run
expect "updates: kept when site.conf doesn't name it" "updates.example.com" "$(site UPDATES_DOMAIN)"
expect_has "updates: still served" "UPDATES_DOMAIN" "$(cat "$scratch/caddy/Caddyfile")"
expect "updates: its folders" "beta downloads games stable" "$(ls "$scratch/updates" | tr '\n' ' ' | sed 's/ $//')"
conf "${new[@]}" UPDATES_DOMAIN=dl.example.com; run
expect "updates: another name is refused" 1 "$status"
conf "${new[@]}"; run --drop updates.example.com
expect "updates: dropped by name" "0||$(cat Caddyfile)" "$status|$(site UPDATES_DOMAIN)|$(cat "$scratch/caddy/Caddyfile")"

# A new machine during the move has no old files: site.conf can name the old ones.
fresh; rm "$scratch/caddy/"*; conf "${new[@]}" 'OLD_YAPP_DOMAINS="chat.example.org chat.example.net"' OLD_MEDIA_DOMAINS=media.example.org; run
expect "old names from site.conf" "chat.example.com, chat.example.org, chat.example.net" "$(site YAPP_DOMAIN)"

# Taking a name away: only by name, never the one in use.
fresh; conf "${new[@]}"; run; run --drop chat.example.org
expect "drop: status" 0 "$status"
expect "drop: only that one goes" "chat.example.com|media.example.com, media.example.org" "$(site YAPP_DOMAIN)|$(site MEDIA_DOMAIN)"
expect_has "drop: says what stops" "no more updates" "$out"
run --drop chat.example.org
expect "drop again: fine" 0 "$status"
run --drop chat.example.com
expect "drop the one in use: refused" 1 "$status"
expect "drop the one in use: still there" "chat.example.com" "$(site YAPP_DOMAIN)"
fresh; conf "${new[@]}"; printf '%s\n' chat.example.org media.example.org > "$ANSWERING"; run; run --drop chat.example.org
expect "drop a name the links use: refused" 1 "$status"
expect "drop a name the links use: still there" "chat.example.com, chat.example.org" "$(site YAPP_DOMAIN)"
fresh; conf "${new[@]}" OLD_YAPP_DOMAINS=chat.example.org; run; run --drop chat.example.org
expect "drop a name site.conf keeps: refused" 1 "$status"
expect_has "drop a name site.conf keeps: says why" "OLD_YAPP_DOMAINS" "$out"

# --check looks, and changes nothing.
fresh; before=$(state); conf "${new[@]}"; run --check
expect "check: fine, nothing changed" "0|$before" "$status|$(state)"
expect "check: runs nothing" "" "$(cat "$calls")"

# What isn't a name never reaches Caddy's file, and one name can't be two sites.
for bad in 'YAPP_DOMAIN="chat.example.com {"' 'YAPP_DOMAIN="chat.example.com, x.example.com"' \
    'YAPP_DOMAIN=https://chat.example.com' 'YAPP_DOMAIN=media.example.com' 'OLD_YAPP_DOMAINS="*"'; do
    fresh; before=$(state); conf "${new[@]}" "$bad"; run
    expect "refused: $bad" 1 "$status"
    expect "refused, nothing changed: $bad" "$before" "$(state)"
done
run --drop
expect "--drop needs a name" 2 "$status"

[ "$fail" = 0 ] || exit 1
echo "names: ok"
