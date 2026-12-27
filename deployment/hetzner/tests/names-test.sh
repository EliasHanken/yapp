#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# box/set-names.sh: the names the server answers on. One name leaves the
# files as they always were; a new name joins the old one, and only being asked by name
# takes one away. Caddy checks a new file before it is used, and what doesn't work is put
# back. Offline: caddy, curl, systemctl, flock, chgrp and sleep are
# fakes; cp and mv are real until a test has them fail.
cd "$(dirname "$0")/.." || exit 1
# shellcheck source=lib.sh
. tests/lib.sh

fake chgrp
fake flock
fake chown
fake sleep
echo 'echo 0' > "$scratch/bin/id"
# systemctl: each restart or reload of Caddy goes as the next line of $scratch/going says:
# ok, fail, silent (it runs and answers nobody) or stopped (somebody ends the script)
# or killed (it, or the machine, is gone at once); ok without one. $scratch/now is how Caddy
# is since: a restart that fails leaves it down, a reload that fails as it was.
cat > "$scratch/bin/systemctl" <<'FAKE'
#!/usr/bin/env bash
echo "systemctl|$*" >> "$CALLS"
case $1 in
    is-active) [ "$(cat "$SCRATCH/now")" != down ]; exit ;;
    restart|reload) ;;
    *) exit 0 ;;
esac
next=$(head -n 1 "$SCRATCH/going")
rest=$(sed 1d "$SCRATCH/going"); printf '%s\n' "$rest" > "$SCRATCH/going"
case ${next:-ok}/$1 in
    fail/restart) echo down > "$SCRATCH/now"; exit 1 ;;
    fail/reload) exit 1 ;;
    stopped/*) kill -TERM "$PPID" ;;
    killed/*) echo ok > "$SCRATCH/now"; kill -9 "$PPID" ;;
    *) echo "${next:-ok}" > "$SCRATCH/now" ;;
esac
FAKE
# cp and mv: with $scratch/full a copy is cut short, as on a full disk; with $scratch/no-mv
# nothing is moved; with $scratch/again a second signal comes with each move. "late" in the
# file means only once Caddy has been told of the new files.
for name in cp mv; do cat > "$scratch/bin/$name" <<FAKE
#!/usr/bin/env bash
real=$(command -v $name) name=$name
FAKE
cat >> "$scratch/bin/$name" <<'FAKE'
for to; do :; done
on() {
    [ -e "$SCRATCH/$1" ] || return 1
    [ "$(cat "$SCRATCH/$1")" != late ] || grep -qE '^systemctl.re(load|start)' "$CALLS"
}
if [ "$name" = cp ] && on full; then echo cut > "$to"; echo "cp: No space left on device" >&2; exit 1; fi
if [ "$name" = mv ] && on no-mv; then exit 1; fi
if [ "$name" = mv ] && on again; then kill -TERM "$PPID"; fi
exec "$real" "$@"
FAKE
done
# runuser: runs it, and says as whom. caddy: takes a file unless $scratch/refuses is there. It
# gets no environment but the one it is given, so this writes the paths into it.
cat > "$scratch/bin/runuser" <<'FAKE'
#!/usr/bin/env bash
echo "runuser|$1 $2" >> "$CALLS"
shift 3
"$@"
FAKE
cat > "$scratch/bin/caddy" <<FAKE
#!/usr/bin/env bash
for file; do :; done
echo "caddy|\$1|\$YAPP_DOMAIN|\$MEDIA_DOMAIN|\$ACME_EMAIL|\$UPDATES_DOMAIN" >> "$calls"
cat "\$file" > "$scratch/checked"
cat "$scratch/caddy/Caddyfile" > "$scratch/in-use-meanwhile" 2>/dev/null
[ ! -e "$scratch/refuses" ] || { echo "Error: line 7: a made-up mistake"; exit 1; }
FAKE
# curl: answers for the names in $scratch/answering, with the headers in $scratch/headers.
cat > "$scratch/bin/curl" <<'FAKE'
#!/usr/bin/env bash
for url; do :; done
host=${url#*://}; host=${host%%/*}
case " $* " in *" --resolve "*) where=here ;; *) where=outside ;; esac
echo "curl|$where|$host" >> "$CALLS"
[ "$where" = outside ] || [ "$(cat "$SCRATCH/now")" = ok ] || exit 7
[ "${url%%:*}" = https ] || exit 0
grep -qxF "$host" "$ANSWERING" || exit 6
cat "$HEADERS"
FAKE
chmod +x "$scratch/bin/"*
export SCRATCH="$scratch" CALLS="$calls" ANSWERING="$scratch/answering" HEADERS="$scratch/headers"
printf 'HTTP/2 200\nserver: Caddy\n' > "$HEADERS"

export YAPP_CADDY_DIR="$scratch/caddy" YAPP_ENV_FILE="$scratch/yapp.env" YAPP_NAME_TRIES=2 \
    YAPP_UPDATES_DIR="$scratch/updates"

# A server set up with one name, as setup.sh has always left it.
fresh() {
    rm -f "$scratch/full" "$scratch/no-mv" "$scratch/again"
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
    echo ok > "$scratch/now"; : > "$scratch/going"; rm -f "$scratch/refuses"
}
going() { printf '%s\n' "$@" > "$scratch/going"; }
applied() { sed -n 's/^systemctl|\(re[a-z]* caddy\)$/\1/p' "$calls" | tr '\n' ' ' | sed 's/ $//'; }
in_caddys_folder() { ls -A "$scratch/caddy" | tr '\n' ' ' | sed 's/ $//'; }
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
expect "one name: nobody else is asked" "" "$(grep '^curl|outside' "$calls" || true)"
expect "the same names: a reload is enough" "reload caddy" "$(applied)"

# A new name joins the old one.
fresh; conf "${new[@]}"; run
expect "two names: status" 0 "$status"
expect "other names: Caddy restarts" "restart caddy" "$(applied)"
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
expect "nothing half-written is left, and what was there is kept" \
    "Caddyfile Caddyfile.before site.env site.env.before" "$(in_caddys_folder)"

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
        after-caddy) going fail fail; box/set-names.sh "$scratch/site.conf" >/dev/null 2>&1 || true
            expect "Caddy not restarted: links stay" "https://chat.example.org" "$(env_of YAPP_PUBLIC_ORIGIN)" ;;
    esac
    run
    expect "stopped $stop: ends the same" "$moved" "$(state)"
done

# A new Caddyfile from a release, with the names there are: checked by the server's own Caddy,
# as its own user (as root it could leave a log file that Caddy can't write), before it is used.
older() { fresh; echo '# from an older release' >> "$scratch/caddy/Caddyfile"; conf "${one[@]}"; before=$(state); }
older; run
expect "a new file: in use" "0|$(cat Caddyfile)" "$status|$(cat "$scratch/caddy/Caddyfile")"
expect "a new file: checked as caddy, with the names" \
    "runuser|-u caddy caddy|validate|chat.example.org|media.example.org|ops@example.org|" \
    "$(grep -E '^(runuser|caddy)' "$calls" | tr '\n' ' ' | sed 's/ $//')"
expect "a new file: that one is checked" "$(cat Caddyfile)" "$(cat "$scratch/checked")"
expect_has "a new file: not in use while it is checked" "from an older release" "$(cat "$scratch/in-use-meanwhile")"
expect "a new file: a reload" "reload caddy" "$(applied)"
expect_has "a new file: the old one is kept" "from an older release" "$(cat "$scratch/caddy/Caddyfile.before")"
run
expect_has "again: the old one is still kept" "from an older release" "$(cat "$scratch/caddy/Caddyfile.before")"
older; run --restart
expect "--restart: a restart" "0|restart caddy" "$status|$(applied)"
fresh; conf "${new[@]}" UPDATES_DOMAIN=updates.example.com; run
expect_has "new names: checked with them" \
    "caddy|validate|chat.example.com, chat.example.org|media.example.com, media.example.org|ops@example.org|updates.example.com" "$(cat "$calls")"

# A file that Caddy doesn't take is never used.
older; touch "$scratch/refuses"; run
expect "a bad file: refused" 1 "$status"
expect "a bad file: nothing changed" "$before" "$(state)"
expect "a bad file: Caddy is left alone" "" "$(applied)"
expect_has "a bad file: what Caddy says" "a made-up mistake" "$out"
expect_has "a bad file: says that nothing changed" "Nothing was changed" "$out"
expect "a bad file: nothing is left of it" "Caddyfile site.env" "$(in_caddys_folder)"

# What Caddy takes and doesn't go on with is put back, and so are the names.
older; going fail; run
expect "a reload that fails: status" 1 "$status"
expect "a reload that fails: the old file" "$before" "$(state)"
expect "a reload that fails: Caddy goes on, untouched" "reload caddy" "$(applied)"
expect_has "a reload that fails: says so" "The old file is back, and Caddy answers with it" "$out"
older; going silent; run
expect "no answer after a reload: status" 1 "$status"
expect "no answer after a reload: the old file" "$before" "$(state)"
expect "no answer after a reload: Caddy starts anew with it" "reload caddy restart caddy" "$(applied)"
expect_has "no answer after a reload: says so" "The old file is back, and Caddy answers with it" "$out"
fresh; before=$(state); conf "${new[@]}"; going fail; run
expect "a restart that fails: status" 1 "$status"
expect "a restart that fails: the old names, and links as they were" "$before" "$(state)"
expect "a restart that fails: Caddy starts with them" "restart caddy restart caddy|ok" "$(applied)|$(cat "$scratch/now")"
expect_has "a restart that fails: says so" "The old file is back, and Caddy answers with it" "$out"
fresh; before=$(state); conf "${new[@]}"; going fail fail; run
expect "the old one fails too: status, and the old file" "1|$before" "$status|$(state)"
expect_has "the old one fails too: says so" "Caddy doesn't answer with it either" "$out"
older; going stopped; run
expect "ended in the middle: the old file, and Caddy on it" "1|$before|reload caddy restart caddy" "$status|$(state)|$(applied)"
older; going stopped; echo late > "$scratch/again"; run
expect "ended twice: the old files, whole" "1|$before|reload caddy restart caddy" "$status|$(state)|$(applied)"
expect_has "ended twice: gone back to the end" "The old file is back, and Caddy answers with it" "$out"
expect "ended twice: nothing half-written is left" "Caddyfile Caddyfile.before site.env site.env.before" "$(in_caddys_folder)"

# A full disk: what is needed to go back is there before anything changes, or nothing does.
older; echo always > "$scratch/full"; run
expect "a full disk: nothing changed" "1|$before|" "$status|$(state)|$(applied)"
expect_has "a full disk: says so" "Nothing was changed" "$out"
older; echo late > "$scratch/full"; going silent; run
expect "a disk full by then: the old files, whole" "1|$before" "$status|$(state)"
expect_has "a disk full by then: says so" "The old file is back, and Caddy answers with it" "$out"
older; echo late > "$scratch/no-mv"; going silent; run
expect "no way back: Caddy isn't started on half of it" "1|reload caddy" "$status|$(applied)"
expect_has "no way back: says so" "couldn't be put back" "$out"

# Gone at once between the change and the look whether Caddy answers: nobody knows if that
# file works, so the one from before it stays the one to go back to.
unproven() { older; going killed; run; echo '# never seen to work' >> "$scratch/caddy/Caddyfile"; : > "$calls"; }
unproven; run
expect "after a kill: fine" "0|$(cat Caddyfile)" "$status|$(cat "$scratch/caddy/Caddyfile")"
expect "after a kill: a restart, as nobody knows what Caddy has" "restart caddy" "$(applied)"
expect_has "after a kill: the file that worked is kept" "from an older release" "$(cat "$scratch/caddy/Caddyfile.before")"
expect "after a kill: nothing of it is left" "Caddyfile Caddyfile.before site.env site.env.before" "$(in_caddys_folder)"
unproven; going fail; run
expect "after a kill, and it fails: back to what worked" "1|$before" "$status|$(state)"
unproven; run; echo '# a later release' >> "$scratch/caddy/Caddyfile"; run
expect_has "after a kill and a good run: as ever" "a later release" "$(cat "$scratch/caddy/Caddyfile.before")"

# Two at once would mix their files.
older; status=0; out=$(FAKE_EXIT_flock=1 box/set-names.sh "$scratch/site.conf" 2>&1) || status=$?
expect "another one at work: refused, nothing changed" "1|$before|" "$status|$(state)|$(applied)"
expect_has "another one at work: says so" "already running" "$out"

older; echo down > "$scratch/now"; run
expect "Caddy was down: a start, not a reload" "0|restart caddy" "$status|$(applied)"

# A new machine has nothing to go back to, and no certificate yet: it's enough that Caddy answers.
fresh; rm "$scratch/caddy/site.env"; : > "$ANSWERING"; conf "${one[@]}"; run
expect "a new machine: fine" "0|restart caddy" "$status|$(applied)"
fresh; rm "$scratch/caddy/"*; conf "${one[@]}"; going fail; run
expect "a new machine that fails: status" 1 "$status"
expect_has "a new machine that fails: says so" "nothing to go back to" "$out"

fresh; conf "${new[@]}"; FAKE_EXIT_chgrp=1 box/set-names.sh "$scratch/site.conf" >/dev/null 2>&1 || true
expect "a write that fails leaves nothing behind" "Caddyfile site.env" "$(in_caddys_folder)"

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
