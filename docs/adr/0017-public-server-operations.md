# ADR-0017: Operating the public server

- Status: proposed. The host (one Hetzner Cloud server, about $5–10 a month) was approved
  by the founder on 2026-12-17 (roadmap decision log); the rest waits for the founder's
  review of the beta plan.
- Date: 2026-12-17
- Deciders: founder, founding engineer

## Context

The community beta lets strangers join and stay ([roadmap](../roadmap.md) Beta row, the
plan in `docs/plans/2026-12-17-beta.md`). That needs a server on the internet, which we
have never run: the team's server lives on the founder's Mac and is reached only over
Tailscale. AGENT.md §11 asks for TLS everywhere, backups with restore tests, secrets
protected at rest, redacted logs, release signing and an incident playbook before public
hosting; the [threat model](../security/threat-model.md#public-server-beta) (T46–T56)
lists what must hold.

What we have: a server that runs behind a proxy (`--trusted-proxy`, #76) or with its own
TLS (T17), `/healthz`, `scripts/backup.sh`, `restore.sh` and `restore-test.sh`, and a
[self-hosting guide](../self-hosting.md) never yet followed on a fresh host. Voice and
screen share go through LiveKit (ADR-0009), which needs UDP. The team is the founder and
agents: nobody is on call.

## Decision

1. **One Hetzner Cloud server in the EU**, run from the `hcloud` CLI: a CX23 (2 vCPU,
   4 GB, 20 TB traffic, about €6 a month when decided; *price and whether it includes a
   public IPv4 address to verify at purchase*), or the ARM CAX11 if the CX23 is sold out
   (then everything runs on arm64; *LiveKit's arm64 build to verify*).
2. **What runs on it:** Caddy (TLS with automatic certificates, the only thing listening
   on 80 and 443), the YAPP server on `127.0.0.1` with `--trusted-proxy 127.0.0.1`,
   Postgres on its Unix socket with peer authentication, LiveKit with its API on
   `127.0.0.1` and its media ports open, Tailscale, and unattended security updates.
   Each service has its own user and systemd unit.
3. **The network:** Hetzner's cloud firewall and nftables on the host both let in only 80
   and 443 TCP and LiveKit's media ports (*exact ports to verify against LiveKit's
   docs*). SSH listens only on the Tailscale interface, with keys only. Per-address
   connection limits sit in front of the server (T36's residual; *Caddy or nftables, to
   verify*).
4. **Who holds what:** the founder creates the Hetzner account, pays, and runs `hcloud
   context create yapp` in their own terminal, so the API token stays in their Mac's
   `hcloud` config; scripts in `deployment/hetzner/` only call `hcloud --context yapp`, never
   read or print the token, and every command that creates something paid waits for the
   founder's yes. The founder also holds the domain, the Tailscale auth key, the backup
   repository's passphrase and key (in a password manager), and the backup admin key
   that alone can prune (on their Mac, never on a server). No operator secret is in the repository, CI or
   cloud-init user-data; host secrets are copied over Tailscale SSH after first boot
   (T50).
5. **Backups:** a nightly BorgBackup archive (the database and the uploads), encrypted by
   Borg (`repokey-blake2`) and kept on a Hetzner Storage Box in another location.
   - **A hacked server can't delete history.** The server's key is forced to `borg serve
     --append-only` in the Storage Box's `authorized_keys`, so it can add archives but
     never remove committed data (Borg's "append-only mode" notes; that the Storage Box
     honours a forced command is *to verify*, with a check in the playbook). Pruning to
     14 daily and 8 weekly, and compacting, happen only from the founder's Mac, with a
     separate admin key that never lives on a server, and compacting only after a `borg check` of all that stays. Once a week,
     so that nothing deleted stays in a backup for more than 11 weeks (12 after a week's outage).
   - **The server's process can't read the backup's credentials.** Backups run as a
     separate `yapp-backup` user that owns the Storage Box key and the passphrase; the
     server's unit can't see them (`InaccessiblePaths`). The backup reads Postgres
     through a read-only role and the uploads through its group.
   - **Trade-off:** Borg needs the passphrase to write, so it is on the server, and root
     there can read old backups. That adds little, since root there already holds the
     live data. Deletion and ransomware are the bigger risks, and append-only covers
     them. No `age` layer on top: Borg couldn't deduplicate it, so storage would grow by
     a full copy a night.
   - A restore drill from a real archive on a throwaway server before strangers arrive,
     then monthly.
6. **Updates of the server:** CI builds the Linux server binary from a tag, with a
   SHA-256; `deploy.sh` fetches it, checks the hash, takes a backup, installs, and
   restarts with `--migrate`. Migrations only go forward, so rolling back means restoring
   the pre-deploy backup and the previous binary. LiveKit is pinned to a version and
   upgraded on purpose. The OS takes security updates unattended; reboots are by hand,
   announced in the team channel.
7. **Watching it:** an uptime check on `/healthz` that alerts the founder, a disk-use
   alert at 80 %, journald kept 14 days, and `docs/ops/playbook.md` for: the server down,
   the disk full, a leaked token or key, an abuse wave, and restoring onto a new box.
8. **The team moves first:** the team's server is restored onto the box and used for weeks
   before any stranger joins; the Mac-hosted server is then retired.

## Alternatives considered

- **Keep hosting on the founder's Mac** (Tailscale only, as now): free, but it can't take
  strangers without opening the founder's home network, and it sleeps when the Mac does.
  Lost.
- **DigitalOcean (`doctl`)**: a comparable CLI and plain VMs, at roughly twice the price
  for the same memory (decision log). The fallback if Hetzner fails us.
- **An app platform (such as Fly.io)**: less to run, but UDP media for LiveKit is awkward
  there (decision log). Lost.
- **LiveKit Cloud instead of LiveKit on the box**: less load on our box, but every call's
  media goes through a third party and the cost grows with use. Lost for the beta;
  revisit if calls stutter.
- **A managed database**: backups handled for us, at an extra monthly cost (*to verify*) on top of the box. Lost for the beta.
- **The server's own TLS instead of Caddy**: one process fewer, but we'd write certificate
  renewal ourselves and LiveKit's signalling would still want a proxy. Lost.
- **Backups encrypted with `age` to the founder's key, copied with rsync** (this ADR's first
  draft): the server couldn't read old backups, but its storage credentials could
  overwrite or delete them, and each night was a full copy. Lost to Borg append-only:
  deletion is the bigger risk.
- **Borg, plus `age` on each night's archive**: keeps old backups from the server, but
  Borg can't deduplicate encrypted blobs. Lost; a monthly `age`-encrypted export from
  the founder's Mac is the place to add it, if wanted.

## Consequences

- One box is one point of failure: if it dies, everyone is offline until a restore onto a
  new box, and up to a day of messages may be lost. Hourly WAL archiving would shrink
  that; not planned.
- Two shared vCPUs carry chat, Postgres and LiveKit. A share watched by many people may
  saturate them (decision log).
- The founder's Mac, Tailscale account and Hetzner account become the keys to the
  service: their security is the service's security (T48).
- Nobody is on call; incidents at night wait until morning. The playbook and the lockdown
  button (beta slice 5b) are the stopgap.
- The self-hosting guide gets its first real run on a fresh Linux host, and will change.
- Self-critique: we are writing operations for a service we've never run; the first
  weeks with only the team on it are there to find what this ADR gets wrong.
- **Revisit when:** calls stutter or more than about 30 people are active at once (move
  LiveKit to its own box); a day's loss is too much (WAL archiving); Hetzner raises
  prices or sells out (DigitalOcean); before any paid hosting (separate staging and
  production, AGENT.md §1).
