# Self-hosting a YAPP server

**On a fresh Ubuntu server, [one command does this for you](your-own-server.md)**, calls included. This is
the way by hand, and where every setting is explained.

One machine runs the server and Postgres. People connect with the desktop app over
HTTPS. This guide is for Linux with systemd. YAPP is pre-alpha: don't run it where a security
flaw would hurt anyone ([SECURITY.md](../SECURITY.md)).

**How well tried is this?** Steps 1 to 7 were followed on 2026-12-26 on two empty Ubuntu 24.04
machines (x86-64, containers with systemd), one with a server built there and one with the
ready-made 0.0.8: signing in from the app, sending a message, starting YAPP's own bots, a nightly
backup, and restoring it on the same machine and on the new one. The certificate came through
certbot from a test authority, not from Let's Encrypt. Not tried: a rented server with a public
name, ARM, a proxy in front, voice, and moving to a new address. Please open an issue about
anything that doesn't match.

## What you need

- A Linux server with a public IPv4 address, and a domain name pointing at it
  (`chat.example.org` below). The server below listens on IPv4 only, so give the name an A
  record and no AAAA record.
- Ports 443 (the server) and 80 (the certificate) open to the internet, in the machine's firewall
  and in your provider's.
- Postgres 16 or newer on the same machine (development and tests use 18). On Ubuntu 24.04,
  `sudo apt install postgresql` gives you 16.
- A TLS certificate for the domain. Let's Encrypt works; see below.

## 1. Get the server

Clone the repository first, somewhere it can stay: the backup scripts are in it.

```sh
sudo apt install git
git clone https://github.com/EliasHanken/yapp.git && cd yapp
```

**Ready-made.** The [releases](https://github.com/EliasHanken/yapp/releases) named "Server" hold
`yapp-server` for Linux on x86-64 and ARM (`aarch64` in the names). Take the newest one. Its
SHA-256 is in the summary of the run that built it, under
[server-release](https://github.com/EliasHanken/yapp/actions/workflows/server-release.yml): copy it
from there and not from the release page, so that a file swapped on that page doesn't pass.

```sh
version=<the newest, such as 0.0.14>
sha256=<from the run's summary>
file=yapp-server-$version-x86_64-linux.tar.gz
curl -fLO "https://github.com/EliasHanken/yapp/releases/download/server-v$version/$file"
echo "$sha256  $file" | sha256sum -c && tar -xzf "$file" ./yapp-server \
  && sudo install -m 0755 yapp-server /usr/local/bin/
```

It prints `OK` after the file's name. If it says `FAILED`, nothing is installed: don't use the file.

**Or build it yourself**, with [rustup](https://rustup.rs) (it fetches the right version of Rust by
itself) and a C compiler:

```sh
sudo apt install build-essential
cargo build --release -p yapp-server
sudo install -m 0755 target/release/yapp-server /usr/local/bin/
```

That took 9 minutes on 4 cores and 2 GB of disk, and the compiler used 2.5 GB of memory, so a
small rented server may run out.

## 2. Database

```sh
openssl rand -hex 24                             # a password: only letters and digits
sudo -u postgres createuser --pwprompt yapp      # paste it here, twice
sudo -u postgres createdb --owner yapp yapp
```

The password goes into an address in a settings file that a shell reads too, where signs such as
`/`, `&` and `$` mean something else. Keep Postgres listening on localhost only. That is the
default.

## 3. A user and directories for the server

```sh
sudo useradd --system --home /var/lib/yapp --create-home yapp
sudo install -d -o yapp -m 0700 /var/lib/yapp/data
sudo install -d -o root -m 0755 /etc/yapp
sudo install -d -o yapp -m 0700 /etc/yapp/tls
```

`/etc/yapp` belongs to root, not to `yapp`: root's shell reads the settings there in the commands
further down, so the server's own user must not be able to replace them.

`/var/lib/yapp/data` holds uploaded files and profile pictures, so back it up with the
database. At first start the server also makes `two-factor.key` there (32 random bytes,
mode 0600), which seals two-step sign-in secrets and apps' webhook secrets; it refuses to start if that file is
readable by anyone else or the wrong size. To keep it elsewhere, set
`YAPP_TWO_FACTOR_KEY_FILE` (or `--two-factor-key-file`). It's backed up on its own, never
with the database: see [Backups](#7-backups).

Make the settings file, which only root may read, and open it:

```sh
sudo install -m 0600 /dev/null /etc/yapp/yapp.env
sudoedit /etc/yapp/yapp.env
```

Put this in it, with your password and your name:

```sh
DATABASE_URL=postgres://yapp:<password>@127.0.0.1/yapp
YAPP_DATA_DIR=/var/lib/yapp/data
YAPP_TLS_CERT=/etc/yapp/tls/fullchain.pem
YAPP_TLS_KEY=/etc/yapp/tls/privkey.pem
YAPP_PUBLIC_ORIGIN=https://chat.example.org
```

## 4. Certificate

The server does TLS itself and reads the certificate chain and key as PEM files. With
[certbot](https://certbot.eff.org) (`sudo apt install certbot`):

```sh
sudo certbot certonly --standalone -d chat.example.org \
  --deploy-hook 'install -o yapp -m 0600 "$RENEWED_LINEAGE/fullchain.pem" "$RENEWED_LINEAGE/privkey.pem" /etc/yapp/tls/'
```

`--standalone` needs port 80 free while it runs. The deploy hook copies each renewed
certificate to where the server reads it. The server checks the files every 10 minutes
and uses a renewed certificate for new connections without a restart. If the new files
are broken, it logs an error and keeps the old certificate.

## 5. Run it

`/etc/systemd/system/yapp.service`:

```ini
[Unit]
Description=YAPP server
After=network-online.target postgresql.service
Wants=network-online.target

[Service]
User=yapp
EnvironmentFile=/etc/yapp/yapp.env
ExecStart=/usr/local/bin/yapp-server serve --bind 0.0.0.0:443 --migrate
AmbientCapabilities=CAP_NET_BIND_SERVICE
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/var/lib/yapp
PrivateTmp=true
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

```sh
sudo systemctl daemon-reload && sudo systemctl enable --now yapp
curl https://chat.example.org/healthz      # prints "ok"
```

The server refuses plain HTTP on a public address. Without `YAPP_TLS_CERT` and
`YAPP_TLS_KEY` it only binds to this machine (127.0.0.1).

### What the server asks GitHub

A link to a public pull request, issue, workflow run, commit, release or to lines of a file
on GitHub, in a workspace's channel, shows a card with what it is. The server asks `https://api.github.com` for it,
without an account; people's apps don't. GitHub sees your server's address and which items
are linked, never who linked them or where. It answers 60 such requests an hour for your
address: past that, new links stay plain links until the next hour, and cards keep the time
they're from. One person's links may cause 15 of them an hour and a workspace's 30; opening
channels, which looks again at what's old, 5 and 10 more.

In a channel that has a repository, a number like `#123` is a link to its issue or pull
request, and resting the pointer on it asks for the title, if it isn't held already: 10 an
hour for one person and 20 for a workspace. Writing numbers asks nothing.

A workspace's owner or admins turn this off in its settings, on GitHub. To turn
it off for the whole server, start it with `--no-link-cards` (or `YAPP_NO_LINK_CARDS=1`).
Numbers stay links then, without titles.

### Docs

Docs, pages that a workspace's members write together, are still being tried out: a server has them
only if it's started with `--docs` (or `YAPP_DOCS=1`). Without it the app shows no Docs. Turning
it off again deletes nothing that people keep: the pages are there when it's back on. Only what was
due to go anyway still goes, such as pages 30 days after they were deleted.

Before you turn it on:

- **Going back to an older server** takes more than the older program, also if Docs was never on.
  This release adds tables to the database as it starts, and an older server refuses a database
  that's newer than it is. On the setup in `deployment/hetzner` that's `rollback.sh --restore`,
  which brings back the backup from just before the update: what was written since is only in the
  copy it keeps aside. Elsewhere, back up the database and the data folder before you update.
- **Every member may make pages and folders, and write in those at the top**, unless someone who manages
  the workspace says otherwise on a page or folder ("Who can see and change it"). Pages that were there
  before the update stay with those who manage the workspace. Each member makes at most 50, and deletes
  only their own; those who manage the workspace delete any, and restore them for 30 days. Only they move
  a page out of a folder that's for some people only, or somebody else's page into one. There's no
  switch yet for a whole workspace. A page's history keeps who wrote what.
- **A workspace's owner and admins see and change every page**, also one that's only for some
  people. The app says so where that's set. Tell people who come from private channels, which work
  differently.
- **Pages have no word filter, and nobody can report a page or a comment yet.** The word filter does
  read comments. Until then, whoever may change a page takes bad words out by
  hand, and those who manage the workspace delete the page. A time-out stops somebody from writing there
  as everywhere.
- **Someone's own data:** the export of an account has the pages they wrote in or an agent of theirs
  made, and their comments, as far as they can read them then, and none of it while docs are switched off. Whoever deletes their
  account can have their comments go with their messages, if the app's box says so. Pages stay either way, under
  "Deleted account", as do messages and comments that somebody leaves behind.
- **Disk and memory:** a workspace has at most 1,000 pages of 50,000 characters and about as many in
  the bin, each with up to 250 old versions, and pictures in pages are files as those in messages
  are. The edits of a week are kept too, 4 MB a page at most. Pages that are open take up to about
  128 MB of memory: when that's full, the server says that too many are open, and people try again.
  Look at both in the first days.

### Behind a reverse proxy instead

If a proxy (Caddy, nginx, `tailscale serve`) on the same machine already does TLS, drop
the two `YAPP_TLS_*` lines and run `serve --bind 127.0.0.1:7171 --trusted-proxy
127.0.0.1`. The proxy must pass WebSocket upgrades on `/v1/gateway`,
on `/v1/games/table` for games people play together, and on `/v1/bot/games` for those
games' own programs. All games together send at most 4 MB a second; set `YAPP_MAX_GAMES_KB_PER_SECOND` to less if your line is slow (at least 1025).

Every connection then comes from the proxy, so `--trusted-proxy` tells the server to take
the client's address from the `X-Forwarded-For` header the proxy adds. Without it, the
server sees everyone as the proxy's address: one person's mistyped passwords would hit
the login limit for all, and a network one person signed in from would count as everyone's.

- Give the address the proxy connects from, or a range (`10.0.0.0/8`). Repeat the flag
  for more, or list them comma-separated in `YAPP_TRUSTED_PROXIES` in `yapp.env`.
- Only connections from those addresses are believed. The server reads the header from
  the right, skips your trusted proxies and takes the first other address; whatever a
  client put further left is ignored. Your proxy must add or replace the header (Caddy,
  nginx with `$proxy_add_x_forwarded_for`, and `tailscale serve` all do).
- A value it can't read (not an IP address, or one with a port) falls back to the proxy's
  address, logged at debug level without the header's contents. The `Forwarded` header
  isn't read.
- `tailscale serve` also sends `Tailscale-User-Login` and similar identity headers. YAPP
  ignores them: people sign in to YAPP with their own accounts.
- The proxy's own log can say more than YAPP's, which has no request paths: the ids in them, beside
  the IP address, say whom somebody blocks or befriends and whose terminal they watch, and what follows
  `/i/`, `/v1/hooks/` and `/passkeys/`, or a `?`, can be secret. Leave those out of its access log and
  its error log, with the `Referer` header and the answers' headers (`Location` is the whole address
  again, `Content-Disposition` a file's name), or keep no such log. For Caddy, copy the two `format filter` blocks of `deployment/hetzner/Caddyfile`.
  `POST /v1/call-answers` says who answered about a call, and when, though not what: leave it out of the
  access log altogether, in Caddy with `log_skip /v1/call-answers`. Give the logs an end too, as
  IP addresses are personal data. A limit by size alone doesn't: on a quiet server the file is never full. That
  Caddyfile's `roll_at` and `roll_keep_for` make it 14 days (Caddy 2.11 or later), and
  `deployment/hetzner/systemd/journald-yapp.conf` does the same for journald.
- Never trust an address that untrusted clients could connect from directly, or they can
  choose their own address. If the server is reachable only through the proxy, as with
  `--bind 127.0.0.1`, that holds.
- IPv6 clients are limited per /64, since a device may pick any address in its /64.
  On a tailnet every device has an address Tailscale assigned, all in one /64, so
  friends connecting over IPv6 would share a limit again. Add `--per-address-ipv6
  fd7a:115c:a1e0::/48` (or `YAPP_PER_ADDRESS_IPV6`) to count each tailnet address on its
  own. Only list ranges where the network hands out the addresses; on a LAN where
  devices choose their own, each new address would get fresh attempts.
- Set `YAPP_PUBLIC_ORIGIN` (or `--public-origin`) to the address people use, such as
  `https://chat.example.org`. The app puts it in the invite links it makes. Without it, a
  link names the address the inviter's app is connected to, and an app on the server's
  own machine reaches it on `127.0.0.1`: a link nobody else can use.
- Passkeys are off until you name the domain they belong to: `YAPP_PASSKEY_DOMAIN` (or
  `--passkey-domain`), with `YAPP_PUBLIC_ORIGIN` set to an `https` address. It's the name in that
  address or a parent of it: for `https://chat.example.org`, `example.org` or
  `chat.example.org`. **Choose it once.** A passkey works only with the domain it was made for,
  so after a change nobody's works until they make a new one: they sign in with their password,
  and Settings › Account shows the old one with Add and Remove. The server says at start how
  many that is, and with a domain that doesn't fit the address it logs an error and runs
  without passkeys. Pick the parent only if everything under it is yours; if another site lives
  there, name the server's whole address. Keep the page's
  address out of your proxy's log, as for invites: it's under `/passkeys/`.
  An app adds and uses passkeys only when it's connected through `YAPP_PUBLIC_ORIGIN` itself; by
  another name of the server it says where to sign in. To try them on one computer, use the same
  name on both sides, since `localhost` and `127.0.0.1` are two: `--public-origin
  http://localhost:7171 --passkey-domain localhost`, and `http://localhost:7171` in the app.

For `tailscale serve` in front of a server on 127.0.0.1:7171 (the address is the one
`tailscale serve status` shows):

```sh
yapp-server serve --bind 127.0.0.1:7171 \
  --trusted-proxy 127.0.0.1 --per-address-ipv6 fd7a:115c:a1e0::/48 \
  --public-origin https://<machine>.<tailnet>.ts.net
```

### Voice audio (optional)

Voice channels work without this: people see who is in them. Audio comes from a separate
media server (LiveKit, ADR-0009). The app server hands out passes into voice rooms and
removes people from rooms when they leave or lose access, and the app connects to it for
sound, cameras and screen shares. We develop and test with LiveKit 1.14. To configure it, add to
`/etc/yapp/yapp.env`:

```sh
YAPP_MEDIA_URL=wss://media.example.org        # where clients will connect
YAPP_MEDIA_API_URL=http://127.0.0.1:7880      # where this server reaches its API
YAPP_MEDIA_API_KEY=...                         # the media server's API key
YAPP_MEDIA_API_SECRET=...                      # and its secret: only ever in this file
```

Set all four or none of them; the server refuses to start with only some. The secret
is read only from the environment, never from a flag, so it doesn't show up in process
lists.

**A shared screen may use at most 20 Mbit/s**, for each person who watches it. Your server sends all
of that, so it's the setting that matters most if you pay for data. Set another number with
`YAPP_MAX_SHARE_MBIT` in `yapp.env` (or `--max-share-mbit`), and restart the server:

| | Largest picture of a share | At most, for each person watching |
|---|---|---|
| `20` (as it comes) | 4K, 30 a second | 9 GB an hour |
| `12` | 1440p, 60 a second | 5.4 GB |
| `10` | 1080p, 60 a second | 4.5 GB |
| `6` | 1080p, coarser when much of it moves | 2.7 GB |

- So far the app sends 1080p with at most 10 Mbit/s whatever you allow beyond that: the choice of a
  larger picture comes later.
- Text and anything that stands still use far less than that. A second screen shared by the same
  person is always 1080p with at most 3 Mbit/s, on top of the first.
- It holds for calls that people join from then on. A call that's on goes on as it was.
- The app is told the number and keeps to it. LiveKit has no limit for one track, so it doesn't
  check: somebody who changed their app could send more, as they could before. Apps from before this
  setting don't know it, and send up to 6.

LiveKit must void the tokens of someone the server takes out, or they could rejoin with
a token they still hold for up to ten minutes. Turn that on in LiveKit's config:

```yaml
token_revocation:
  enabled: true
```

The app server checks this when it starts and refuses to run if LiveKit isn't reachable
or doesn't revoke tokens. Start LiveKit first. Keep the two servers' clocks in sync (NTP):
LiveKit refuses removals from a server whose clock is more than a minute off.

Also have LiveKit say who is speaking every 100 ms rather than its default 400 ms, and
without averaging two of those, so the speaking ring on someone's avatar follows their
voice instead of lagging up to a second behind. It only sends an update when someone's
level changes, so this costs little:

```yaml
audio:
  update_interval: 100
  smooth_intervals: 1
```

And let LiveKit send repair packets (FlexFEC) with a screen share to the people watching
it: a watcher on a lossy network (bad Wi-Fi) then rebuilds lost packets instead of
freezing until the next keyframe. It's sent only to watchers whose app asks, which the
desktop app does only while the share it watches loses packets. Meanwhile it costs them
a quarter to a half more of the share's bandwidth; on a clean network, nothing
([research/share-loss.md](research/share-loss.md)):

```yaml
rtc:
  flexfec:
    downstream_enabled: true
```

And let LiveKit ask for a camera's small picture anew more often than its own twice a second.
Someone who joins from far away (120 ms and back) then sees the others sooner: in our
measurements none of 32 pictures came more than 0.4 s after the sound, instead of 23 of 48. It
cost nothing we could measure while watchers lost packets
([benchmarks/voice.md](benchmarks/voice.md)):

```yaml
rtc:
  pli_throttle:
    low_quality: 100ms
```

And let LiveKit tell the app server who comes into a room. When somebody may send less than
before (a time-out, say), the app server already looks once a second for those who come back
with an older pass. Told by LiveKit, it looks at once. Without this everything works as
before.

```yaml
webhook:
  api_key: ...                                   # the same as YAPP_MEDIA_API_KEY
  urls:
    - http://127.0.0.1:7171/v1/media/events      # where LiveKit reaches the app server
  filter_params:
    include_events:
      - participant_joined
```

The messages are signed with that key's secret, and the app server believes no others. They
aren't for the internet: where both servers run on one machine, have your proxy answer 404 to
`/v1/media/events`, as `deployment/hetzner/Caddyfile` does. If LiveKit runs on another machine,
let only its address reach that path, over TLS. LiveKit doesn't start with a webhook whose key
it doesn't know.

### YAPP's own bots (optional)

YAPP comes with a few bots of its own, which a workspace's admin adds with one click. They
run beside the server as a second process of the same program, `yapp-server bots`, with a
user of its own, so a bot that fails can't stop chat. They are **Who's in?**, which gathers
people for a game or a call (`/whosin Valorant 21:00 5`), and **Game night**, with a duel
(`/duel`), a quiz (`/quiz`), scores (`/scores`) and results of daily puzzles played elsewhere
(`/daily`) in a channel. **Chess** comes with its game (section 6). Without this, the server runs as before, and a workspace's Apps page
says it isn't running them.

At each start the server writes a new key to a file, and the bots' process reads it. The key
lets its holder act as every one of those bots, so only the two users may read the file.
Make the second user and the folder:

```sh
sudo useradd --system --user-group --no-create-home --shell /usr/sbin/nologin yapp-bots
echo 'd /run/yapp-bots 2750 yapp yapp-bots -' | sudo tee /etc/tmpfiles.d/yapp-bots.conf
sudo systemd-tmpfiles --create /etc/tmpfiles.d/yapp-bots.conf
```

(`2750`: only `yapp` writes there, and the files get the group `yapp-bots`, which may read
them. The server refuses a folder others can write in.) Tell the server, in
`/etc/yapp/yapp.env`:

```sh
YAPP_BOTS_KEY_FILE=/run/yapp-bots/key
```

and in `yapp.service` let it write there: `ReadWritePaths=/var/lib/yapp -/run/yapp-bots`.
Then the second unit, `/etc/systemd/system/yapp-bots.service`:

```ini
[Unit]
Description=YAPP's official bots
After=yapp.service
PartOf=yapp.service

[Service]
User=yapp-bots
Group=yapp-bots
Environment=YAPP_BOTS_KEY_FILE=/run/yapp-bots/key
ExecStart=/usr/local/bin/yapp-server bots
Restart=on-failure
RestartSec=5
MemoryMax=128M
CPUQuota=20%
IPAddressDeny=any
IPAddressAllow=127.0.0.1
RestrictAddressFamilies=AF_INET AF_INET6
InaccessiblePaths=-/etc/yapp -/var/lib/yapp
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true

[Install]
WantedBy=yapp.service
```

```sh
sudo systemctl daemon-reload && sudo systemctl enable yapp-bots
sudo systemctl restart yapp          # starts both
journalctl -u yapp -u yapp-bots -n 20
```

The bots reach the server on 127.0.0.1 alone, at a port the server picks at each start and
writes beside the key; your proxy and your firewall need no change. The bots' log says it's
waiting for the server for a second or so, then `running the official bots`.

**Computers to play chess against** need a chess engine beside the bots, Patricia (MIT). Our releases for the
public server bring one in `chess/`. To build it yourself, on Intel or AMD from about 2015 or on ARM
(tried in an emulator only), and with `clang` installed:

```sh
scripts/build-chess-engine.sh out/chess
sudo install -D -m 0755 out/chess/patricia /usr/local/lib/yapp/patricia
```

Then add two lines to `[Service]` in `yapp-bots.service`, raise `MemoryMax` to `192M`, and restart as above. Without it
people play each other as before.

```ini
Environment=YAPP_CHESS_ENGINE=/usr/local/lib/yapp/patricia
OOMPolicy=continue
```

To turn the bots off, set `YAPP_NO_OFFICIAL_BOTS=1` (or `--no-official-bots`) and restart
the server: nobody can add one, and those already added stop answering until you turn them
on again.

## 6. The first account

```sh
sudo sh -c 'set -a; . /etc/yapp/yapp.env; yapp-server admin create-user --username you --admin'
```

It reads the password from the first line you type. The password shows on screen as you
type it, so clear the terminal afterwards. Then sign in from the desktop app with
`https://chat.example.org`. As an instance admin you invite people under
Settings → Invites, under **Invite people** in a community where you may, or from the command
line with `yapp-server admin invite`.

Workspace owners can't make links that create accounts unless you let them: anyone with
an account can make a workspace and own it. With `YAPP_WORKSPACE_SIGN_UP=1` set, allow
one workspace at a time; `--revoke` stops its live links at once:

```sh
sudo sh -c 'set -a; . /etc/yapp/yapp.env; yapp-server admin allow-sign-up --workspace <id or unique name>'
```

It prints the workspace's owner, so check that it's the one you meant. Those links make at
most 10 accounts an hour per workspace and 30 for all workspaces together
(`YAPP_MAX_SIGN_UPS_PER_WORKSPACE_PER_HOUR`, `YAPP_MAX_SIGN_UPS_PER_HOUR`); your own
invites count against neither.

**The server takes at most 500 accounts**, by your invites and by workspaces' links alike. Set
another number with `YAPP_MAX_ACCOUNTS` in `yapp.env` (or `--max-accounts`), or `0` for no limit,
and restart the server.

- When it's full, a new account is refused before anything is made. The app says that the server is
  full, and the invite isn't used up. The server's log has a line for each refusal.
- Whoever has an account keeps it and signs in as before, also if there are more than the number
  says: after you lowered it, or after an update to the first version that has the limit.
- Bots and agents don't count, and neither do deleted accounts. Someone who asked to delete theirs
  counts for the 7 days in which they can still change their mind.
- `yapp-server admin create-user` makes an account all the same, so you can't lock yourself out.
  It counts like any other.

Anyone may report how a workspace they're in looks: its icon, banner and name. Those reports
come to you, not to whoever runs the workspace, and the app has no page for them yet. List
them, and take a workspace's icon and banner away or give it another name if you must; nobody
there can choose new ones until you `--allow` it. Run it as the server's own user, so it can
delete the pictures:

```sh
sudo sh -c 'set -a; . /etc/yapp/yapp.env; runuser -u yapp -- yapp-server admin looks'
sudo sh -c 'set -a; . /etc/yapp/yapp.env; runuser -u yapp -- yapp-server admin looks --take-away <id or unique name>'
sudo sh -c 'set -a; . /etc/yapp/yapp.env; runuser -u yapp -- yapp-server admin looks --rename <id or unique name> --to "Workspace"'
```

The list shows each workspace as it was when it was reported, as it is now, and the look that
can be put back, with where the pictures are on the disk. They stay there while the report is
open. Taking the look away or renaming closes the reports about that workspace, so if both the
picture and the name have to go, give `--take-away` and `--rename` in one command. It prints
what the workspace looks like then, and names pictures it couldn't delete or didn't find.
`--allow` lets them choose both again. The running server notices within 10 seconds and tells
everyone's app. What a report kept is deleted 90 days after it closes.

People can play only the games you approve, and chess, which comes with the server (below). A web game is a folder with an `index.html`, everything it
loads, and a `yapp-game.toml`. It runs in a window of its own without internet, so whatever it would fetch
from elsewhere is missing. **Look before you add one:** its files, its licence, and who made its pictures, sounds and
fonts. A folder can say "MIT" and hold a font that isn't free to pass on.

```toml
name = "2048"
maker = "Gabriele Cirulli"
version = "478b6ec"
licence = "MIT"
# You played it with the keyboard alone.
by_keyboard = true
# How many can play at one table, 1 to 16, if there's a number.
# places = 2
# Only for a game with a program of its own: the id of the app that program connects as.
# app = "com.example.blocks"
```

```sh
sudo sh -c 'set -a; . /etc/yapp/yapp.env; runuser -u yapp -- yapp-server admin games add <folder>'
sudo sh -c 'set -a; . /etc/yapp/yapp.env; runuser -u yapp -- yapp-server admin games list'
sudo sh -c 'set -a; . /etc/yapp/yapp.env; runuser -u yapp -- yapp-server admin games remove <name>'
```

**What Unity and Godot export goes in as it is.** Put `yapp-game.toml` beside the `index.html` and name that folder:

| Made with | What to set |
|---|---|
| **Unity** | Nothing: its default, Gzip, works, and so does Disabled. Brotli works only with Decompression Fallback on (all three are in Player, Publishing Settings). Build into a folder with a plain name, without spaces, as Unity calls its files after it |
| **Godot 4** | Name the page `index.html`. Thread Support stays off (Export, Web), as it is from the start |

Unity's own page shows the game at a fixed 960 × 600, and a smaller window cuts it off. To fill the window, change two lines
in the exported `index.html`: `fullscreenContainer.style.width` from `"960px"` to `"100vw"`, and `.height` from `"600px"` to
`"calc(100vh - 38px)"`, which leaves room for the bar below. Or use a template of your own that fills the window.

`add` unpacks `.gz` files, and they keep their names, as the page asks for them. **A game has at most 64 MB and 2,000 files,
counted unpacked,** and a server 50 games. `.unityweb` files stay packed and count as they are: the game unpacks them itself.
If something can't work, `add` says what to change, and nothing is added or replaced. That goes for any file a web game can't
use, too: take it out of the folder, or say `--leave-out` to go on without all of them, and `add` prints which.
Hidden files and links always stay out. An app from before servers took `.gz` and `.unityweb` files can't open such a game:
it says "Couldn't get it from the server", and fetches all of it again at each press on Play. Update the app.

Adding one with the same name and maker replaces it, and what people had saved in it stays.
Another maker's game with that name is refused, as it would read those saves: `remove` the old one first. After
`remove` they go: each app deletes them when it next looks at the list.

A game may have **a program of its own**, for what one page can't keep: a world, a score for all. It never runs on your
server. It's an app like any bot, runs on a computer of whoever adds that app to a community, and connects here from
there. `app` in the note says which one, and that app has to be registered here first. `add` prints who registered it. The
program is told who sits where, by numbers and never by name, and what people do in that game. Without the line, or with
another app's id, it hears nothing, and an app that no game names can't connect. A change made here from the command line can take 15 seconds until a connected program is held to it, or a second while people play. A server takes 50 such connections, 10 of them for the communities of one owner (YAPP's own bots have 200 and 20 of their own), and
20 tables where somebody plays alone with a program, beside the 20 where people play together. **When you name an app for a
game that had none, what people had saved in that game goes:** the program could have known them again by it.

**Chess** is such a game, and it comes with the server: its program is one of YAPP's own bots (section 5), which runs
beside your server, and its page is part of the server's program. You approve nothing by hand: as you install or update the
server you say yes to the page in it. Once the bots' process runs, an admin of a community adds Chess under From YAPP, and
people there can play. Nobody else is offered it. Each start of the server puts in the page that belongs to that version,
also after you go back to an older one; what people saved stays. **If you don't want it:**

```sh
sudo sh -c 'set -a; . /etc/yapp/yapp.env; runuser -u yapp -- yapp-server admin games remove Chess'
sudo sh -c 'set -a; . /etc/yapp/yapp.env; runuser -u yapp -- yapp-server admin games add --shipped chess'
```

The first takes it away, with what people saved in it, and no update brings it back; `admin games list` says that it's off.
The second brings it back. While `--no-official-bots` turns off YAPP's bots, or an instance admin or a community's admin
switches Chess off, nobody can play it there, and what people saved stays.
If you approved the page by hand before, the server takes that copy over. If you have another game called Chess, or one
that names our bot, that one stays, and the server's log says why ours isn't there: `remove` yours, and ours is there from
the next start on. That doesn't switch ours off, but if it was off before, it stays off. `remove` prints which it is. A bot of YAPP's own takes one game,
and a second that names it is refused. Each community that has chess
takes one of the connections for bots of YAPP's own. A game outlives a restart of the bots. Someone who said that Chess may know
them, which app 0.0.10 asks, finds it again after a restart of the server too; a guest doesn't.

From server 0.0.9 with app 0.0.8, people in a channel see who plays which game there, unless
that person chose "Just me". Who plays is only in the server's memory. A workspace's owner and
admins can turn it off for their channels, under Games on the Channels page; people can still
play by themselves.

From app 0.0.9, with a server newer than 0.0.9, everyone in a call sees who in it watches a
shared screen. People who can read the channel but aren't in the call don't. The server keeps it
in memory only, not in the database, its own log or an export, until the person stops
watching or leaves, or the share ends. Someone whose connection breaks stays named for as long as
their seat is held, up to 30 seconds after the server notices, also for what the same person shares
next. After a restart the apps say it again. Apps up to 0.0.8 can't say whether they watch: the call reads whose
app that is, not whether they do. There's no switch to turn this off.

The same goes for who shares only the sound of a program, which program, and who listens. It takes
the right to share and to speak. After a restart that sound goes on, if the person may still share it.
**Listen isn't a lock:** what someone shares is open to everyone in the call. An app up to 0.0.8 plays
that sound to whoever watches the same person's screen (up to 0.0.3 even without that). The call
reads whose app that is and that they may hear it, not whether they do.

An invite link opened in a browser shows a plain page that names the workspace, offers
the app's downloads and opens the link in the app. If the link is only for people who
already have an account, it says so, and which one to ask for instead. Set
`YAPP_DOWNLOADS_URL` to where people get the app (an https address, such as your releases
page; of a list of releases on GitHub it shows the app's alone); without it the page has
no download links.

Apps send crash reports to the server they're signed in to, and only if the person agreed
(Settings › Privacy). A report holds the app version, the system, and where in the app it
stopped, with nothing about who sent it; the server keeps reports 90 days and takes at
most 10 an hour and 20 a day per account, and 500 a day from everyone
(`YAPP_MAX_CRASH_REPORTS_PER_HOUR`, `YAPP_MAX_CRASH_REPORTS_PER_DAY`). The same crash again
from the same account that day is counted, not kept twice. Read them grouped by bug, and delete a group once it's
fixed:

```sh
sudo sh -c 'set -a; . /etc/yapp/yapp.env; yapp-server admin crashes --since 7d'
sudo sh -c 'set -a; . /etc/yapp/yapp.env; yapp-server admin crashes --show <fingerprint>'
sudo sh -c 'set -a; . /etc/yapp/yapp.env; yapp-server admin crashes --delete <fingerprint>'
```

After a call, the app may ask how it was: at most once a week, and people can turn it off
(Settings › Voice). The server counts the answers by day, app version and system, without who
answered or which call it was, for 90 days. Nobody reads them in the app. With few people on the
server, you may still be able to guess who it was, say the only one on Linux, and Settings says so.
To see whether people hear bad sound, and with which version:

```sh
sudo sh -c 'set -a; . /etc/yapp/yapp.env; yapp-server admin call-answers --since 30d'
```

People can turn on two-step sign-in (a code from an authenticator app after the
password) in Settings › Account. Someone who lost both their phone and their recovery
codes can't sign in. Once you're sure it's really them, since this is a way into their
account, turn it off for them; the server log records it by account id. As with a recovery code,
this signs out every device of theirs, removes their passkeys and ends what they made that works
without signing in: AI tokens, bots' tokens, and webhooks' addresses. Their agents lose their
computers, and need linking again. The other bots and the webhooks are silent until somebody who
manages them makes a new token or address. It ends their recovery codes too, also one you made for
them, and they save new ones in Settings › Account. Their password stays, and is what they sign in
with; if they should set a new one, make them a recovery code (below) instead of this:

```sh
sudo sh -c 'set -a; . /etc/yapp/yapp.env; yapp-server admin two-factor-off <username>'
```

Someone who forgot their password uses one of their recovery codes. The others they have stay
usable. If they have none left, you can make them one:

```sh
sudo sh -c 'set -a; . /etc/yapp/yapp.env; yapp-server admin recovery-code <username>'
```

**Check first who's asking.** Whoever has this code has the account, and a message from a new
address or an unknown number is no proof. Call them on a number you already had, or meet them.
If they're still signed in somewhere, the command says so: ask them there. It also says when they
asked for the account to be deleted, as using the code keeps it. Give them the code in a call or in
person, not where others can read it.

They enter it in the app under **Forgot password?** and choose a new password. It works once, for
24 hours. It ends sooner if you make another, or if they change their password, save new recovery
codes or get back in with a recovery code of their own. Using it does what every recovery code
does: they're signed out everywhere, two-step sign-in is turned off, their passkeys are removed, and
what they made that works without signing in ends, as with `two-factor-off`.
The recovery codes they had end too, and the app asks them to save new ones. The code is shown only
there, so don't run the command where its output is kept.

**If someone tells you they never asked for a code** and can't change their password, run the
command again: that ends the one you gave away.

The server needs no restart (after an update, restart it first, so that it knows about these codes).
Within about ten seconds its log records each code you made, by account id, also one that has
already ended. The app tells the person that you did, on every device where they're signed in, once
it's in front.

Someone who lost a device can remove its passkey themselves, and using a recovery code
removes them all. If they can do neither, `yapp-server admin passkeys-off <username>`, run
the same way, removes every passkey of theirs. Either way, devices that are signed in stay
signed in, also those a passkey signed in: they sign out the ones they don't know in
Settings › Devices.

Pictures are kept without their hidden notes (place, time, camera): the app takes them out
of photos and videos before it sends them, and the server out of profile pictures, banners,
stickers and custom emoji. The server leaves files in messages as they came, so those from
older apps and from bots can still have theirs, and what a camera writes into a video's
pictures themselves stays. Profile pictures and banners stored by an older server are cleaned
once with this, which must run as the server's own user:

```sh
sudo sh -c 'set -a; . /etc/yapp/yapp.env; runuser -u yapp -- yapp-server admin clean-pictures --look-only'
sudo sh -c 'set -a; . /etc/yapp/yapp.env; runuser -u yapp -- yapp-server admin clean-pictures'
```

The first only counts them. You can stop the second with Ctrl-C: it finishes the picture at
hand. If it's cut off or the disk is full, everyone keeps the picture they had. Run it
again for the rest: it also deletes the old files that an earlier run left, and names those
it can't delete. Cleaned pictures get a new id, which
apps hear of when they next connect, so run it just before you restart the server. Backups
made earlier still hold the old files.

Never run it while a backup is being made: the backup would name pictures whose files it no
longer finds. Make a fresh backup when it's done.

## 7. Backups

`scripts/backup.sh` writes the database (a `pg_dump`) and the data directory, with
checksums, into a new directory. It's safe to run while the server runs. It needs
`pg_dump` of your Postgres version. Nightly, from root's crontab (`sudo crontab -e`):

```sh
0 3 * * * set -a; . /etc/yapp/yapp.env; /path/to/yapp/scripts/backup.sh /var/backups/yapp/$(date +\%F)
```

Copy the backups off the machine, with their times (`rsync -a`), and give them an end, there
too: what people delete stays in them. This line, beside the other, deletes those older than
70 days:

```sh
30 3 * * * /path/to/yapp/scripts/clean-backups.sh /var/backups/yapp
```

It deletes nothing, and says so, if there's no whole backup from the last 3 days with the right
checksums: were the nightly one to break unnoticed, your last good backup would go too. It
leaves a folder alone that has anything else in it. On the other machine, run the same script
over the copies.

Two things aren't in the backups, so keep them somewhere safe yourself: your settings
(`/etc/yapp/yapp.env`, which holds passwords), and which version of the server you ran, since
an older one refuses a newer one's database.

**The two-step sign-in key isn't in these backups, on purpose.** `two-factor.key` opens
the two-step secrets in the database, so a stolen backup with both would hand them over.
Copy it once to somewhere else, such as your password manager (`base64
/var/lib/yapp/data/two-factor.key`); it never changes. When you restore, put it back
**after** `restore.sh` and **before** starting the server, as [below](#restoring); otherwise the
server makes a new one, and nobody with two-step sign-in on can finish signing in. They can
still get in with a recovery code, which turns two-step sign-in off, or you can turn it off for
someone with `yapp-server admin two-factor-off <username>` once you're sure it's really them:
it's a way into their account.

The same key seals apps' webhook secrets. **Restore the key file too, or rotate every
app's secret.** Without the key, no app's webhook events are sent: each one fails as
`no_secret` (nothing goes out unsigned), and after a day it becomes a dead letter. The
server warns at start with how many apps are affected. Each app's developer fixes theirs
on its Developer page (a new webhook secret) and puts the new secret in their bot.

### Restoring

`scripts/restore.sh` wants an empty database and an empty data directory, and refuses otherwise.

**On a new machine,** follow steps 1 to 4 with your old `yapp.env` (and that password for the
database), and the same version of the server or a newer one. Make the unit file in step 5, but
don't start it: it would fill the database.

**On the same machine,** stop the server and move what's there out of the way, then make an empty
database:

```sh
sudo systemctl stop yapp
sudo -u postgres psql -c 'ALTER DATABASE yapp RENAME TO yapp_old'
sudo mv /var/lib/yapp/data /var/lib/yapp/data.old
sudo -u postgres createdb --owner yapp yapp
```

**Then, on either,** restore:

```sh
sudo sh -c 'set -a; . /etc/yapp/yapp.env; /path/to/yapp/scripts/restore.sh /var/backups/yapp/<date>'
```

Put the key back. This asks for it, so it doesn't end up in your shell's history. Paste it as
`base64` printed it, and press Enter; nothing shows as you paste:

```sh
read -rsp 'Key: ' key; echo "$key" | base64 -d | sudo install -o yapp -m 0600 /dev/stdin /var/lib/yapp/data/two-factor.key; unset key
```

On Ubuntu 26.04 `install` fails on `/dev/stdin` when the file is there already. To do this a second
time there, `sudo rm` the file first. Only once you have the key in your password manager: without
it nobody's two-step codes work.

And start the server:

```sh
sudo systemctl daemon-reload && sudo systemctl enable --now yapp
```

What people deleted after the backup was made is back, messages and accounts, so tell them. An
account whose owner had asked before it goes again by itself. For the others, see "After a restore"
in `deployment/hetzner/README.md`.

Sign in and look around before you delete `yapp_old` (`sudo -u postgres dropdb yapp_old`) and
`data.old`. If `restore.sh` stops half-way, drop the database and the data directory it began on
and make the database again before the next try. On a new machine, set up the nightly backup
again: the crontab wasn't in the backup.

`scripts/restore-test.sh` proves the whole round trip on a scratch Postgres: it seeds a
server, backs it up, restores it, checks every table and file, and signs in on the copy.
Run it after changing anything about backups.

## 8. Moving to a new address

Each app remembers the address it signed in to. If that address just stops, its person
can't connect and has to sign in again at the new one. So let both work for a while. Here
you move from `chat.example.org` to `chat.example.com`:

1. Point the new name at the same server, and leave the old one as it is. If your DNS
   provider can put a proxy in front of a name (Cloudflare's orange cloud), turn that off:
   calls don't go through it.
2. Let the server answer on both names:
   - **The server does TLS itself:** get one certificate for both. The first `-d` is the
     name you have, and `--cert-name` keeps certbot renewing the same certificate:

     ```sh
     sudo certbot certonly --standalone --cert-name chat.example.org \
       -d chat.example.org -d chat.example.com \
       --deploy-hook 'install -o yapp -m 0600 "$RENEWED_LINEAGE/fullchain.pem" "$RENEWED_LINEAGE/privkey.pem" /etc/yapp/tls/'
     ```

     The server picks it up within 10 minutes.
   - **Behind a proxy:** give the new name the same settings as the old one. In Caddy, put
     both on one line: `chat.example.com, chat.example.org {`. If you have voice, do the
     same for the media name.
3. Check that `curl https://chat.example.com/healthz` and the same on the old name both
   print `ok`.
4. In `/etc/yapp/yapp.env`, set `YAPP_PUBLIC_ORIGIN=https://chat.example.com`, and
   `YAPP_MEDIA_URL` if the media name changed. When nobody is in a call, `sudo systemctl
   restart yapp`. New invite links use the new name; old links and apps keep working.
5. Tell people the new address. An app moves when its person signs in there. Look over
   webhooks set up elsewhere, such as at GitHub: they still call the old name.

If you built the apps yourself with an update address on the old name, that address is
built in: keep publishing there until everyone has a newer app.

Take the old name away last, when nobody uses it, and keep the domain itself for a good
while after. Whoever gets it next could pose as your server to an app that still knows it.

If you used the scripts in `deployment/hetzner`, `box/set-names.sh` does steps 2 to 4 except
the restart ([its README](../deployment/hetzner/README.md#11-moving-to-a-new-domain)).

## 9. Upgrading

Back up, install the new binary, then `sudo systemctl restart yapp`. `--migrate` in the
unit applies database changes on start. Desktop apps reconnect by themselves. Your unit
file keeps working as it is: YAPP's own bots need [a second one](#yapps-own-bots-optional),
and without it the server runs without them.

From server 0.0.11, chess comes with the server. If YAPP's own bots already run, there's nothing more to set up: an admin of a
community adds Chess under From YAPP. If they don't, set them up first. If you don't want chess,
[section 6](#6-the-first-account) says how to remove it.

Server 0.0.12 brings [Docs](#docs), which is off until you turn it on. The app shows it from 0.0.11.
From server 0.0.13 every member may write in Docs. Pages that were there before stay with those who manage the workspace.

Server 0.0.15 ends, once, as it first starts, the bots' tokens, link codes and webhook addresses in a community that
were made by somebody who is banned from it; a new ban does that from then on. So a bot or a webhook may go quiet
after the update. It stays where it is, with its messages: the community's log says which one, and an
admin makes a new token or address for it. Bans that were lifted before change nothing.

To see which ones before you update, ask the database (`sudo -u postgres psql yapp`) while the older server still
runs. It only reads, and leaves out link codes, which run out by themselves:

```sql
WITH bots AS (
  SELECT i.workspace_id, i.bot_id, COALESCE(i.token_holder,
    (SELECT l.actor_id FROM audit_log l
     WHERE l.action IN ('app_token_rotated', 'app_linked')
       AND l.target_user_id = i.bot_id AND l.workspace_id = i.workspace_id
     ORDER BY l.id DESC LIMIT 1), i.installed_by) AS maker
  FROM bot_tokens t JOIN app_installations i ON i.id = t.installation_id
  JOIN apps a ON a.id = i.app_id WHERE NOT a.official
), hooks AS (
  SELECT w.workspace_id, w.bot_id, COALESCE(w.secrets_holder,
    (SELECT l.actor_id FROM audit_log l
     WHERE l.action = 'webhook_regenerated'
       AND l.target_user_id = w.bot_id AND l.workspace_id = w.workspace_id
     ORDER BY l.id DESC LIMIT 1), w.created_by) AS maker
  FROM webhooks w
), theirs AS (
  SELECT 'bot' AS what, * FROM bots UNION ALL SELECT 'webhook', * FROM hooks
)
SELECT s.name AS community, t.what, u.display_name
FROM theirs t
JOIN workspace_bans b ON b.workspace_id = t.workspace_id AND b.user_id = t.maker
JOIN workspaces s ON s.id = t.workspace_id
JOIN users u ON u.id = t.bot_id
ORDER BY 1, 2, 3;
```

From server 0.0.16 the same ends when an account is deleted, 7 days after they asked for it, and so do the invites
they made. As it first starts it does that once for the accounts deleted before. An admin makes a new token or
address for what should go on.

Calls go on through the restart if the server may finish what it's doing, which takes up to
15 s. systemd waits long enough. If you run it in Docker, give it more than Docker's 10 s:
`docker run --stop-timeout 30`, or `stop_grace_period: 30s` in a compose file.

Going back to an older binary after a migration means restoring the backup you made
first: an older binary refuses the newer schema. That matters for one release in
particular. From the release with migration 0061 (Connect, the Developer page), the
first start seals apps' webhook secrets, and no earlier binary can read them. Only the
backup from before that start has them in the old form.
