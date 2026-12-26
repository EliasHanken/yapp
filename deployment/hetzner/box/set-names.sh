#!/usr/bin/env bash
# The names this server answers on (docs/plans/2026-12-22-domain.md). setup.sh runs it;
# to move to a new domain, run it alone, as root on the server:
#
#   sudo deployment/hetzner/box/set-names.sh /path/to/site.conf [options]
#
# With a new name in site.conf, Caddy serves the new and the old one side by side, so
# apps that only know the old one keep working and updating. Once the new name answers,
# the server's links and calls use it. A name is only taken away by --drop.
#
#   --drop NAME     stop answering on an old name
#   --back-to NAME  make an old name the main one again (site.conf must name it)
#   --check         only check site.conf against what is served, and that the passkey domain
#                   in yapp.env fits the public address; change nothing
#
# site.conf (not secret):
#   YAPP_DOMAIN=chat.example.com
#   MEDIA_DOMAIN=media.example.com
#   ACME_EMAIL=ops@example.com
# and, when wanted:
#   UPDATES_DOMAIN=updates.example.com       a name of its own for app updates
#   OLD_YAPP_DOMAINS="chat.example.org"      old names, for a new machine that can't
#   OLD_MEDIA_DOMAINS="media.example.org"    know them; otherwise they're remembered
#
# Safe to run again, also after stopping half-way: Caddy has every name before any link
# uses the new one, and each file is replaced whole. The names being served are kept in
# /etc/caddy/site.env, the main one first.
set -euo pipefail
set -f      # names are split on spaces below, never expanded to file names

caddy_dir=${YAPP_CADDY_DIR:-/etc/caddy}
env_file=${YAPP_ENV_FILE:-/etc/yapp/yapp.env}
updates_dir=${YAPP_UPDATES_DIR:-/srv/yapp-updates-domain}
tries=${YAPP_NAME_TRIES:-12}

usage() { echo "usage: box/set-names.sh SITE_CONF [--check] [--drop NAME]... [--back-to NAME]..." >&2; exit 2; }
refuse() { echo "$*" >&2; exit 1; }
say() { printf '%s\n' "$*"; }

[ $# -ge 1 ] || usage
site=$1; shift
drop='' back_to='' check=no
while [ $# -gt 0 ]; do
    case $1 in
        --check) check=yes; shift ;;
        --drop) [ $# -ge 2 ] || usage; drop="$drop $2"; shift 2 ;;
        --back-to) [ $# -ge 2 ] || usage; back_to="$back_to $2"; shift 2 ;;
        *) usage ;;
    esac
done
[ "$(id -u)" = 0 ] || refuse "run as root (sudo)"
here=$(cd "$(dirname "$0")/.." && pwd)        # deployment/hetzner

unset YAPP_DOMAIN MEDIA_DOMAIN ACME_EMAIL UPDATES_DOMAIN OLD_YAPP_DOMAINS OLD_MEDIA_DOMAINS
# shellcheck source=/dev/null
. "$site"
: "${YAPP_DOMAIN:?site.conf must set YAPP_DOMAIN}"
: "${MEDIA_DOMAIN:?site.conf must set MEDIA_DOMAIN}"
: "${ACME_EMAIL:?site.conf must set ACME_EMAIL}"
OLD_YAPP_DOMAINS=${OLD_YAPP_DOMAINS:-}
OLD_MEDIA_DOMAINS=${OLD_MEDIA_DOMAINS:-}

# Lists of names are separated by one space.
has() { case " $1 " in *" $2 "*) return 0 ;; *) return 1 ;; esac; }
is_name() {
    local label='[a-z0-9]([a-z0-9-]*[a-z0-9])?'
    [[ $1 =~ ^$label(\.$label)+$ ]]
}
served() { # KEY: the names Caddy has for it now, the main one first
    [ -f "$caddy_dir/site.env" ] || return 0
    sed -n "s/^$1=//p" "$caddy_dir/site.env" | tr -d ','
}
setting() { # KEY: its value in yapp.env, without the quotes systemd takes off
    [ -f "$env_file" ] || return 0
    sed -n "s/^$1=//p" "$env_file" | tail -n 1 |
        sed -e 's/[[:space:]]*$//' -e 's/^"\(.*\)"$/\1/' -e "s/^'\(.*\)'\$/\1/"
}
# KEY MAIN OLD: the main name, then every other one served now or named in OLD.
names_for() {
    local list=$2 name now
    now=$(served "$1")
    if has "${now#* }" "$2" && [ "${now%% *}" != "$2" ] && ! has "$back_to" "$2"; then
        refuse "$2 is an old name here; ${now%% *} is the main one. Is this an old site.conf? To go back on purpose: --back-to $2"
    fi
    for name in $now $3; do
        has "$list $drop" "$name" || list="$list $name"
    done
    echo "$list"
}

# Passkeys belong to a name for good: the one in the public address, or a parent of it.
fits() { # NAME DOMAIN: whether passkeys of DOMAIN work on NAME
    is_name "$2" || return 1
    case .$1 in *".$2") return 0 ;; *) return 1 ;; esac
}
# The passkey domain that stood in yapp.env while NAME was the main name. It's kept there
# in a comment, written with the move, so going back to NAME makes its passkeys work again.
passkeys_at() { # NAME
    sed -n "s/^# passkeys at ${1//./\\.}: //p" "$env_file" | tail -n 1
}
check_passkeys() { # with any other domain the server turns passkeys off
    local domain origin
    domain=$(setting YAPP_PASSKEY_DOMAIN)
    origin=$(setting YAPP_PUBLIC_ORIGIN)
    [ -n "$domain" ] || return 0
    case $origin in
        https://*) origin=${origin#https://}; origin=${origin%%/*}; origin=${origin%%:*} ;;
        *) origin='' ;;
    esac
    fits "$origin" "$domain" || refuse "Passkeys won't work: YAPP_PASSKEY_DOMAIN=$domain in $env_file must be the name in YAPP_PUBLIC_ORIGIN (${origin:-an https address, which is missing}) or a parent of it. Passwords still work. Correct it, then restart yapp-server."
}

# Everything is checked before anything changes.
for name in "$YAPP_DOMAIN" "$MEDIA_DOMAIN" ${UPDATES_DOMAIN:+"$UPDATES_DOMAIN"} $OLD_YAPP_DOMAINS $OLD_MEDIA_DOMAINS; do
    is_name "$name" || refuse "site.conf: '$name' isn't a plain lower-case host name, such as chat.example.org"
done
for name in $back_to; do
    has "$YAPP_DOMAIN $MEDIA_DOMAIN" "$name" || refuse "--back-to $name: site.conf must name it as YAPP_DOMAIN or MEDIA_DOMAIN"
done
for name in $drop; do
    if has "$YAPP_DOMAIN $MEDIA_DOMAIN ${UPDATES_DOMAIN:-}" "$name"; then
        refuse "--drop $name: site.conf still uses it"
    elif has "$OLD_YAPP_DOMAINS $OLD_MEDIA_DOMAINS" "$name"; then
        refuse "--drop $name: take it out of OLD_YAPP_DOMAINS or OLD_MEDIA_DOMAINS in site.conf first"
    elif [ "$(setting YAPP_PUBLIC_ORIGIN)" = "https://$name" ] || [ "$(setting YAPP_MEDIA_URL)" = "wss://$name" ]; then
        refuse "--drop $name: the server's links or calls still use it. Run this without --drop first"
    elif ! has "$(served YAPP_DOMAIN) $(served MEDIA_DOMAIN) $(served UPDATES_DOMAIN)" "$name"; then
        say "$name isn't served here: nothing to drop"
    else
        say "Dropping $name: apps that only know this name can't connect, and get no more updates."
    fi
done
chat=$(names_for YAPP_DOMAIN "$YAPP_DOMAIN" "$OLD_YAPP_DOMAINS")
media=$(names_for MEDIA_DOMAIN "$MEDIA_DOMAIN" "$OLD_MEDIA_DOMAINS")
# One name only: its folder's manifests are signed for one address (ADR-0018).
updates=$(served UPDATES_DOMAIN)
if has "$drop" "$updates"; then updates=''; fi
if [ -n "$updates" ] && [ "${UPDATES_DOMAIN:-$updates}" != "$updates" ]; then
    refuse "UPDATES_DOMAIN is $updates here, and apps are built with it. To change it anyway: --drop $updates"
fi
updates=${UPDATES_DOMAIN:-$updates}
seen=''
for name in $chat $media $updates; do
    ! has "$seen" "$name" || refuse "$name can't be used for two things (chat, media, updates)"
    seen="$seen $name"
done
if [ "$check" = yes ]; then
    check_passkeys
    exit 0
fi

umask 077
new=''
trap 'rm -f ${new:+"$new"}' EXIT
# FILE SOURCE...: puts the sources, joined, in Caddy's directory, whole or not at all.
write_for_caddy() {
    local file=$1; shift
    new=$(mktemp "$caddy_dir/.new.XXXXXX")
    cat "$@" > "$new"
    chgrp caddy "$new"
    chmod 0640 "$new"
    mv "$new" "$caddy_dir/$file"
    new=''
}

if [ -n "$updates" ]; then
    # `ops` publishes here over Tailscale, like /srv/yapp-updates (setup.sh).
    for dir in "$updates_dir" "$updates_dir/stable" "$updates_dir/beta" "$updates_dir/downloads"; do
        install -d -m 0755 "$dir"
        chown ops:ops "$dir"
    done
    # The word about web games is said at every address (setup-games.sh).
    if id yapp-games >/dev/null 2>&1; then
        install -d -m 0755 "$updates_dir/games"
        chown yapp-games:yapp-games "$updates_dir/games"
    fi
fi
write_for_caddy site.env - <<ENV
YAPP_DOMAIN=${chat// /, }
MEDIA_DOMAIN=${media// /, }
ACME_EMAIL=$ACME_EMAIL${updates:+
UPDATES_DOMAIN=$updates}
ENV
write_for_caddy Caddyfile "$here/Caddyfile" ${updates:+"$here/Caddyfile.updates"}
# Not a reload: only a restart reads site.env again.
systemctl restart caddy

# Whether people can reach NAME: this server holds a certificate for it, and it answers
# from outside too, not through Cloudflare's proxy (which carries no calls).
answers() {
    local try headers
    for ((try = 1; try <= tries; try++)); do
        if curl -sI --max-time 5 --resolve "$1:443:127.0.0.1" "https://$1/" >/dev/null \
            && headers=$(curl -sI --max-time 5 "https://$1/"); then
            grep -qi '^server: *cloudflare' <<<"$headers" || return 0
            say "$1 goes through Cloudflare's proxy: set its DNS records to \"DNS only\"."
            return 1
        fi
        [ "$try" = "$tries" ] || sleep 5
    done
    say "$1 doesn't answer yet: check its DNS records, and journalctl -u caddy."
    return 1
}

# KEY SCHEME NAMES: moves one address in yapp.env from an old name to the main one, once
# that answers. An address that isn't one of ours was written by hand and stays.
# The passkey domain moves in the same write when it doesn't fit the new name.
moved=no waiting=no passkeys_were='' left='' kept=''
move_address() {
    local main=${3%% *} now name passkeys=''
    now=$(setting "$1")
    [ "$now" != "$2$main" ] || return 0
    for name in $3; do
        [ "$now" = "$2$name" ] || continue
        if answers "$main"; then
            if [ "$1" = YAPP_PUBLIC_ORIGIN ]; then
                passkeys=$(setting YAPP_PASSKEY_DOMAIN)
                if [ -n "$passkeys" ] && ! fits "$main" "$passkeys"; then
                    passkeys_were=$passkeys left=$name
                    passkeys=$main
                    kept=$(passkeys_at "$main")
                    if fits "$main" "$kept"; then passkeys=$kept; else kept=''; fi
                else
                    passkeys=''
                fi
            fi
            new=$(mktemp "$env_file.new.XXXXXX")
            cp -p "$env_file" "$new"
            sed -e "s|^$1=.*|$1=$2$main|" \
                ${passkeys:+-e "s|^YAPP_PASSKEY_DOMAIN=.*|YAPP_PASSKEY_DOMAIN=$passkeys|"} \
                ${passkeys:+-e "/^# passkeys at ${name//./\\.}: /d"} \
                "$env_file" > "$new"
            if [ -n "$passkeys" ]; then
                [ -z "$(tail -c 1 "$new")" ] || echo >> "$new"      # its last line may lack an end
                echo "# passkeys at $name: $passkeys_were" >> "$new"
            fi
            mv "$new" "$env_file"
            new=''
            moved=yes
        else
            waiting=yes
        fi
        return 0
    done
    say "$1 in $env_file isn't one of these names, so it stays as it is."
}
move_address YAPP_PUBLIC_ORIGIN https:// "$chat"
move_address YAPP_MEDIA_URL wss:// "$media"

say "Served: $chat $media${updates:+ $updates}"
if [ "$waiting" = yes ]; then
    say "What doesn't answer isn't used in links or calls yet. Run this again when it does."
fi
if [ -n "$passkeys_were" ]; then
    say "Passkeys now belong to $(setting YAPP_PASSKEY_DOMAIN), and before to $passkeys_were: after the restart people sign in with their password and add their passkey again.${kept:+ The ones made for $kept before work again.}"
    say "Going --back-to $left makes those of $passkeys_were work again."
fi
if [ "$moved" = yes ]; then
    say "New links and calls use the new name after: sudo systemctl restart yapp-server (when nobody is in a call)."
fi
check_passkeys
