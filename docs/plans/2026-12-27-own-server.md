# Your own server in a few steps

For [#748](https://github.com/EliasHanken/yapp/issues/748). Someone who has rented a small Linux
server gets YAPP running on it without knowing how it works inside. Today they follow
[self-hosting.md](../self-hosting.md) by hand: about 40 commands, two unit files, a settings file,
and voice is a separate project.

## What they do

1. Rent a server with Ubuntu, and point two names at it: `chat.example.org` for YAPP and
   `media.example.org` for calls.
2. On the server:

   ```sh
   curl -fsSLO https://raw.githubusercontent.com/EliasHanken/yapp/main/deployment/self-host/yappctl
   sudo bash yappctl setup
   ```

3. Sign in from the app.

After that, `sudo yappctl` has one command for each thing they need:

| Command | What it does |
|---|---|
| `check` | Says what works and what's missing, a line each, with what to do about it |
| `update` | Backs up, then installs the newest server |
| `back` | Goes back to the version before the last update |
| `backup`, `restore <folder>` | A backup now; and putting one back |
| `admin …` | `yapp-server admin …`, with the settings and the user it needs |

## What it asks

Everything at the start, so the rest runs alone: the two names, an email address for Let's Encrypt,
and a username and password for the first account.

## What it sets up

What our own server has ([deployment/hetzner](../../deployment/hetzner/README.md)): Postgres reachable
on this machine only, Caddy with certificates it renews itself, LiveKit, the server and its official bots, each
as a user of its own. Backups differ: every night, on the machine itself, the last 14 kept.

## What it leaves alone

- **A server that is already set up by hand** ([self-hosting.md](../self-hosting.md)), or a machine
  where something else uses port 80 or 443: it stops before changing anything.
- **SSH, users, and the firewall.** With `ufw` on, it asks before it opens the ports. The
  provider's own firewall it can't see, so it names them.
- **DNS.** It checks both names first and says what to change.
- **What you change yourself** in `/etc/yapp/yapp.env`: it's written once.

## What it can't do, and says

- **Backups lie on the same machine.** `check` says so each time: copying them off needs somewhere to put
  them, which is yours to choose.
- **The two-step key and `yapp.env` aren't in the backups**, on purpose. Setup ends by saying which to copy.
- **Whether calls get through** from outside: it can't try UDP from the machine itself.

## Approaches

| | For | Against |
|---|---|---|
| **A command around `deployment/hetzner/box`** (picked) | Our own server has run on those scripts since 2026-12-21: pre-update backups, going back over a migration, names, sandboxed units. One way to run a server, mended in one place | Ubuntu only. `box/setup.sh` must work without what's only ours |
| **Docker Compose** | Any distribution; many self-hosters expect it | No image is published, LiveKit wants the host's network, and update, going back and backups would be written and tested a second time |
| **A script that follows self-hosting.md** | Matches what the guide teaches | A third way, without voice or going back |

Compose can come later beside this, if people ask for it.

## How

- `deployment/self-host/yappctl` is one bash file. Fetched alone, it downloads the newest server release,
  checks it against the SHA-256 GitHub lists, and goes on with the copy inside, so the scripts always match the
  server. That is the trust `install.sh` has. It's weaker than our own deploys, where a person copies the digest
  from the build: someone who can change our releases can change both.
  Whoever wants the stronger check gives the digest from the build along (`YAPP_SHA256`).
- `box/setup.sh` skips what is only ours when there's no `ops` user: the folder for app updates and the
  word about games.
- Differences are drop-ins beside the shared units, so an update never overwrites them: LiveKit's API answers
  on 127.0.0.1 only (our own machine has a firewall for that), and the nightly backup is a local one.
- `update` notes the database's newest migration beside the program it leaves, and `back` compares. The same: only the
  program goes back, and the copy from before the update isn't needed. Different: it says that what was written since is
  set aside, asks, and restores that copy. If that fails, what was there is put back.
- One lock around everything that changes something. An update whose last part failed is noted, and the next `update`
  finishes it.
- Nothing runs where `/etc/yapp/backup/backup.env` is: that server backs up to another machine, which this would replace.
- `update` and `back` run the shared setup of the release they went to, so LiveKit's and Caddy's versions
  and files follow.

## Not in this

Behind another proxy, without a public name, several servers, off-site backups, ARM tried for real, moving a
hand-made server over, and a page in the app that updates the server.
