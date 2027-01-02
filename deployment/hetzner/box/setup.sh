#!/usr/bin/env bash
# Sets up the application on the public server, after cloud-init (ADR-0017 §2): Postgres,
# Caddy, LiveKit, the YAPP server's unit, and the backup timer's place. Run as root on
# the server, over Tailscale, from a copy of this directory and the repo's scripts/:
#
#   sudo deployment/hetzner/box/setup.sh /path/to/site.conf
#
# site.conf (not secret) names the site:
#   YAPP_DOMAIN=chat.example.org
#   MEDIA_DOMAIN=media.example.org
#   ACME_EMAIL=ops@example.org
#   MACHINE_LOGS_14_DAYS=yes     (only on a machine that is YAPP's alone: every program's
#                                 logs are then kept 14 days; box/setup-cleaning.sh)
# To move to a new domain, run box/set-names.sh alone; it explains the optional settings.
#
# Safe to run again: it never overwrites a secret it made before, never drops a name the
# server answers on (box/set-names.sh does, when told which), and only replaces the
# config files that come from this repository. Secrets are made here, on the server, and
# never leave it: the LiveKit key and secret, and so the YAPP server's copy of them.
#
# Vendor facts, each to verify unless linked:
# - Caddy's apt repository: https://caddyserver.com/docs/install
# - LiveKit v1.14.0 release assets and their SHA-256 digests: from GitHub's release
#   page (https://github.com/livekit/livekit/releases/tag/v1.14.0), the version the
#   project tests against (.github/actions/livekit)
# - Ubuntu 24.04 ships Postgres 16 and `borgbackup` 1.2 (universe), with local peer
#   authentication and an included conf.d directory by default (to verify)
set -euo pipefail

site=${1:?usage: box/setup.sh SITE_CONF}
[ "$(id -u)" = 0 ] || { echo "run as root (sudo)" >&2; exit 1; }
here=$(cd "$(dirname "$0")/.." && pwd)        # deployment/hetzner
# shellcheck source=/dev/null
. "$site"
: "${YAPP_DOMAIN:?site.conf must set YAPP_DOMAIN}"
: "${MEDIA_DOMAIN:?site.conf must set MEDIA_DOMAIN}"
: "${ACME_EMAIL:?site.conf must set ACME_EMAIL}"
"$here/box/set-names.sh" "$site" --check      # before anything changes

# Before another version: media-livekit's test
# `sounds_that_were_never_sent_leave_no_place_to_take` must pass against it. Side talk goes by
# how this one gives a track its place (crates/media-livekit/src/announcing.rs).
LIVEKIT_VERSION=1.14.0
case "$(uname -m)" in
    x86_64)
        livekit_asset=livekit_${LIVEKIT_VERSION}_linux_amd64.tar.gz
        livekit_sha=9e1e8fccab70d0b5c0c9a507e94d0935fa8aead7aeef9bb4140a1127a1af793b
        ;;
    aarch64)
        livekit_asset=livekit_${LIVEKIT_VERSION}_linux_arm64.tar.gz
        livekit_sha=30938fd4ffbee4d9e828e5c411342d7d3c9babe4dc0313b6046400ef7c4908c5
        ;;
    *) echo "unsupported machine $(uname -m)" >&2; exit 1 ;;
esac

step() { printf '==> %s\n' "$*"; }

step "packages"
export DEBIAN_FRONTEND=noninteractive
if [ ! -f /etc/apt/sources.list.d/caddy-stable.list ]; then
    apt-get update      # a fresh machine knows no packages yet
    apt-get install -y debian-keyring debian-archive-keyring apt-transport-https curl gnupg
    curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/gpg.key' \
        | gpg --dearmor -o /usr/share/keyrings/caddy-stable-archive-keyring.gpg
    curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt' \
        -o /etc/apt/sources.list.d/caddy-stable.list
    chmod o+r /usr/share/keyrings/caddy-stable-archive-keyring.gpg \
        /etc/apt/sources.list.d/caddy-stable.list
fi
apt-get update
apt-get install -y postgresql caddy borgbackup rsync perl openssl

step "users and directories"
id yapp >/dev/null 2>&1 || useradd --system --home /var/lib/yapp --create-home --shell /usr/sbin/nologin yapp
id livekit >/dev/null 2>&1 || useradd --system --no-create-home --shell /usr/sbin/nologin livekit
# Backups run as their own user (threat model T49, T50): it holds the Storage Box key
# and the Borg passphrase, which the YAPP server's process can't read, and it reads the
# data directory through its group and Postgres through a read-only role.
id yapp-backup >/dev/null 2>&1 \
    || useradd --system --home /var/lib/yapp-backup --no-create-home --shell /usr/sbin/nologin yapp-backup
install -d -o yapp -g yapp-backup -m 0750 /var/lib/yapp
# setgid: new files and folders get the group yapp-backup; the server's UMask=0027
# leaves them group-readable (yapp-server.service).
install -d -o yapp -g yapp-backup -m 2750 /var/lib/yapp/data
# Pre-deploy backups: root's alone (0711: `yapp-backup` may pass through to the
# directory deploy.sh hands it, nobody may list or write here; box/predeploy.sh).
install -d -o root -g root -m 0711 /var/lib/yapp-predeploy
install -d -o yapp-backup -g yapp-backup -m 0700 /var/lib/yapp-backup /var/lib/yapp-backup/borg
install -d -o root -g root -m 0755 /etc/yapp /opt/yapp /opt/yapp/releases
install -d -o yapp-backup -g yapp-backup -m 0700 /etc/yapp/backup
install -d -o root -g livekit -m 0750 /etc/livekit
install -d -o caddy -g caddy -m 0750 /var/log/caddy
# YAPP's official bots: their user and the folder their key goes in.
"$here/box/setup-bots.sh"
# What only our own public server has, where cloud-init made `ops`: app updates and, below, the
# word about web games. A server set up with deployment/self-host has neither.
ours=no
if id ops >/dev/null 2>&1; then ours=yes; fi
# App updates, served by Caddy under /desktop/: `ops` publishes them over Tailscale
# (scripts/publish-update.sh), everyone may read them (they're public downloads,
# signed). Not backed up: every file is published again from the founder's Mac.
[ "$ours" = no ] || install -d -o ops -g ops -m 0755 /srv/yapp-updates /srv/yapp-updates/stable \
    /srv/yapp-updates/beta /srv/yapp-updates/downloads

step "postgres: socket only, peer authentication"
pg_conf=$(find /etc/postgresql -maxdepth 3 -type d -name conf.d | head -n1)
[ -n "$pg_conf" ] || { echo "no Postgres conf.d directory found" >&2; exit 1; }
cat > "$pg_conf/10-yapp.conf" <<'CONF'
# No TCP at all: the YAPP server and the backup connect over the Unix socket as `yapp`.
listen_addresses = ''
CONF
systemctl enable --now postgresql
# Only when it doesn't use that yet: a restart cuts off the server that is running.
[ -z "$(runuser -u postgres -- psql -tAc 'SHOW listen_addresses' 2>/dev/null || echo unknown)" ] \
    || systemctl restart postgresql
grep -q 1 <<<"$(runuser -u postgres -- psql -tAc "SELECT 1 FROM pg_roles WHERE rolname = 'yapp'")" \
    || runuser -u postgres -- createuser yapp
grep -q 1 <<<"$(runuser -u postgres -- psql -tAc "SELECT 1 FROM pg_database WHERE datname = 'yapp'")" \
    || runuser -u postgres -- createdb --owner yapp yapp
# The backup's role: may read every table (pg_read_all_data, Postgres 14 and later),
# write none. Peer authentication maps the OS user yapp-backup to it.
grep -q 1 <<<"$(runuser -u postgres -- psql -tAc "SELECT 1 FROM pg_roles WHERE rolname = 'yapp-backup'")" \
    || runuser -u postgres -- createuser yapp-backup
runuser -u postgres -- psql -qc 'GRANT pg_read_all_data TO "yapp-backup"'

step "livekit $LIVEKIT_VERSION"
if ! grep -qF "$LIVEKIT_VERSION" <<<"$(/usr/local/bin/livekit-server --version 2>/dev/null || true)"; then
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    curl -fsSL -o "$tmp/$livekit_asset" \
        "https://github.com/livekit/livekit/releases/download/v$LIVEKIT_VERSION/$livekit_asset"
    echo "$livekit_sha  $tmp/$livekit_asset" | sha256sum -c --quiet
    tar -C "$tmp" -xzf "$tmp/$livekit_asset" livekit-server
    install -m 0755 "$tmp/livekit-server" /usr/local/bin/livekit-server
fi
install -o root -g livekit -m 0640 "$here/livekit.yaml" /etc/livekit/livekit.yaml
if [ ! -f /etc/livekit/keys.env ]; then
    # Made here, never shown, never leaving the server.
    key="yapp-$(openssl rand -hex 6)"
    secret=$(openssl rand -hex 32)
    ( umask 077; printf 'LIVEKIT_KEYS="%s: %s"\n' "$key" "$secret" > /etc/livekit/keys.env )
fi
# Which key signs what LiveKit tells the YAPP server (livekit.yaml's webhook). Also added to
# a file from before: LiveKit doesn't start with a webhook and no key for it.
if ! grep -q '^LIVEKIT_WEBHOOK_API_KEY=' /etc/livekit/keys.env; then
    # shellcheck source=/dev/null
    ( . /etc/livekit/keys.env
      printf 'LIVEKIT_WEBHOOK_API_KEY=%s\n' "${LIVEKIT_KEYS%%: *}" >> /etc/livekit/keys.env )
fi

step "the YAPP server's settings"
if [ ! -f /etc/yapp/yapp.env ]; then
    # shellcheck source=/dev/null
    . /etc/livekit/keys.env
    key=${LIVEKIT_KEYS%%: *}
    secret=${LIVEKIT_KEYS#*: }
    ( umask 077; cat > /etc/yapp/yapp.env <<ENV
# Written by box/setup.sh. Secrets: YAPP_MEDIA_API_SECRET (and any GIF provider key
# added later). Root only; systemd reads it before starting the server as \`yapp\`.
# Peer authentication over the Unix socket, so there is no database password
# (the socket form of the URL is to verify against sqlx's docs).
DATABASE_URL=postgres:///yapp?host=/var/run/postgresql
YAPP_DATA_DIR=/var/lib/yapp/data
# Seals two-step sign-in secrets; made 0600 at first start. Outside the data directory,
# so backups (run as yapp-backup) never hold it with the database: copy it off once
# (README.md, step 6).
YAPP_TWO_FACTOR_KEY_FILE=/var/lib/yapp/two-factor.key
YAPP_PUBLIC_ORIGIN=https://$YAPP_DOMAIN
YAPP_MEDIA_URL=wss://$MEDIA_DOMAIN
YAPP_MEDIA_API_URL=http://127.0.0.1:7880
YAPP_MEDIA_API_KEY=$key
YAPP_MEDIA_API_SECRET=$secret
# Workspace owners may make sign-up links (beta slice 4, docs/plans/2026-12-17-beta-slice4.md),
# only in workspaces an instance admin allows with yapp-server admin allow-sign-up.
# Remove this line, or set it to 0, and restart to stop every such link at once.
YAPP_WORKSPACE_SIGN_UP=1
# The most accounts this server takes; 0 is no limit. Whoever has one keeps it.
YAPP_MAX_ACCOUNTS=500
# The most megabits a second a shared screen may use, for each person watching: 10 is enough for
# 1080p, 12 for 1440p, 20 for 4K.
YAPP_MAX_SHARE_MBIT=20
ENV
    )
fi

step "caddy"
install -d -m 0755 /etc/systemd/system/caddy.service.d
install -m 0644 "$here/systemd/caddy-yapp.conf" /etc/systemd/system/caddy.service.d/yapp.conf

step "units"
for unit in yapp-server.service yapp-bots.service livekit.service yapp-backup.service yapp-backup.timer; do
    install -m 0644 "$here/systemd/$unit" "/etc/systemd/system/$unit"
done
systemctl daemon-reload
systemctl enable --now livekit
systemctl enable caddy
# Caddy's site.env and Caddyfile, its restart (its drop-in may be new too), and the names in
# yapp.env.
"$here/box/set-names.sh" "$site" --restart
# The word about web games, beside the updates of each name.
[ "$ours" = no ] || "$here/box/setup-games.sh"
# Old copies go by themselves, and with MACHINE_LOGS_14_DAYS=yes the machine's logs too.
if [ "${MACHINE_LOGS_14_DAYS:-}" = yes ]; then "$here/box/setup-cleaning.sh" --machine-logs
else "$here/box/setup-cleaning.sh"; fi
# The server starts with its first deploy (box/deploy.sh), the backup timer once
# /etc/yapp/backup/backup.env exists (README, "Backups").
systemctl enable yapp-server yapp-bots
if [ -f /etc/yapp/backup/backup.env ]; then systemctl enable --now yapp-backup.timer; fi

step "done"
echo "Next: deploy a release with box/deploy.sh, then set up backups (README)."
