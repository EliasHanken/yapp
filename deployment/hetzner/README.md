# The public server on Hetzner: playbook

Beta slice 1 (ADR-0017, threat model T46–T56). A server set up from these files
has been running since 2026-12-21. Restoring has been practised with made-up data and a
pretend Storage Box (section 8), not yet from its real off-site backups, and some of the text
below still speaks of the time before the server existed.

Every fact about a vendor (Hetzner, Tailscale, Caddy, LiveKit, Borg, Ubuntu) is either
linked to the vendor's docs or marked *to verify*. The list of what to verify is at the
end.

## Who does what

- **[Founder]**: anything that costs money, creates an account, or touches a credential:
  the Hetzner account and its token, the Tailscale key, the domain, the backup admin key
  and passphrase, and a yes before each command that creates something paid.
- **[Lead]**: everything else, from the founder's Mac or over Tailscale, using the
  founder's `hcloud` context without ever reading the token.

## Files

| File | What it is | Where it runs |
|---|---|---|
| `cloud-init.yaml` | First boot: `ops` user, SSH keys only, no root, nftables, security updates, Tailscale | A template; `render-user-data.sh` fills it for `hcloud server create` |
| `render-user-data.sh` | Fills the template from the SSH public key and the Tailscale key file (0600) | The Mac; writes `out/user-data.yaml` (0600, git-ignored) |
| `firewall-rules.json` | The Hetzner Cloud firewall: 80, 443, 7881/tcp, 50000–60000/udp, ICMP. Never 22 | `hcloud firewall create --rules-file` |
| `box/setup.sh` | Postgres, Caddy, LiveKit 1.14.0 (pinned, SHA-256 checked), Borg, the users and units, the YAPP server's settings | On the server as root, once or again |
| `box/set-names.sh` | The names the server answers on: a new one beside the old one, and an old one gone only when told (section 11) | On the server as root; `setup.sh` runs it |
| `Caddyfile`, `Caddyfile.updates`, `systemd/caddy-yapp.conf` | TLS, security headers, request size limits; logs without credentials, query strings, ids or secret paths | `/etc/caddy/` |
| `livekit.yaml`, `systemd/livekit.service` | LiveKit on its documented ports, TURN off, no secrets in the file | `/etc/livekit/`, `/etc/systemd/system/` |
| `systemd/yapp-bots.service`, `systemd/yapp-bots.conf`, `box/setup-bots.sh` | YAPP's official bots beside the server: a user of their own that reaches the server on this machine and nothing else, and the folder their key goes in | `/etc/systemd/system/`, `/etc/tmpfiles.d/` |
| `box/games-word.py`, `box/setup-games.sh`, `systemd/yapp-games-word.*` | The word every app reads about web games: in which web views the walls held, and what is turned off (below, "Games: on and off") | On the server, hourly as `yapp-games`; by hand as root |
| `systemd/yapp-server.service` | The YAPP server on 127.0.0.1:7171 behind Caddy, sandboxed, blind to the backup's credentials | `/etc/systemd/system/` |
| `box/deploy.sh`, `box/rollback.sh` | Deploy a CI-built release (SHA-256 checked, unpacked as root's, backup first); go back | On the server |
| `box/backup-nightly.sh`, `box/borg-env.sh`, `box/borg.sh`, `systemd/yapp-backup.*` | A nightly Borg archive (database and uploads) on a Storage Box, as the `yapp-backup` user, with an append-only key | On the server |
| `box/restore-backup.sh` | Restores a Borg archive into an empty server | On a new or throwaway server |
| `storagebox-authorized-keys.sh` | The Storage Box's `authorized_keys`: servers forced to `borg serve --append-only`, the founder's admin key not | The founder's Mac |
| `init-backup-repo.sh` | Creates the Borg repository with the admin key, and exports its key | The founder's Mac, once |
| `prune-backups.sh`, `prune-look.py` | A look for odd or missing archives, then 14 daily and 8 weekly stay, `borg check` of all that stays, then compact; admin key only | The founder's Mac, weekly |
| `prune-reminder.ics` | A calendar entry for that, every week | The founder's calendar, once |
| `box/setup-cleaning.sh`, `box/clean-old.sh`, `systemd/yapp-clean-old.*`, `systemd/journald-yapp.conf` | Every day, the copies from before an update past 14 days go; with `--machine-logs`, all logs into journald for 14 days | On the server as root; `setup.sh` runs it |
| `check.sh`, `tests/` | Offline checks, and tests with fake `borg` and `pg_dump` | `scripts/check.sh` and CI |
| `.github/workflows/server-release.yml` | Builds the server on Ubuntu 24.04 and publishes `server-v<version>` | GitHub Actions, started by hand |

Names used below: server `yapp-1`, firewall `yapp-public`, SSH key `yapp-ops`, sites
`chat.example.org` and `media.example.org`, Storage Box `u12345` with sub-account
`u12345-sub1`. Replace them with the real ones.

## 1. [Founder] Hetzner account and the CLI context

1. Create the Hetzner account, add the payment method, **turn on two-factor sign-in**,
   and create a Cloud project named `yapp`.
2. In the project, create an API token (Security → API tokens, read and write; *menu
   names to verify*). Don't save it anywhere else.
3. On your Mac, install the CLI (`brew install hcloud`; *to verify*) and run, in your own
   terminal:

   ```sh
   hcloud context create yapp
   ```

   It asks for the token: paste it there. Don't use `--token-from-env`, which would put
   it in an environment variable and maybe your shell history. The CLI keeps its contexts
   in `~/.config/hcloud/cli.toml` (the default `--config` path, per the
   [CLI reference](https://github.com/hetznercloud/cli/blob/main/docs/reference/manual/hcloud_context_create.md);
   that the token is stored there is *to verify*). Nobody else reads that file.
4. Check, read-only: `hcloud --context yapp location list` and
   `hcloud --context yapp server-type describe cx23`. ADR-0017 picked a CX23 in the EU
   (`fsn1`, `nbg1` or `hel1`; *names and the price to verify here*).

## 2. [Founder] Tailscale key

1. In the tailnet's access policy, add a tag owner and limit who reaches it (*the policy
   syntax to verify in Tailscale's admin console*):

   ```json
   "tagOwners": { "tag:yapp-server": ["autogroup:admin"] },
   ```

   and allow only the operators' devices to reach `tag:yapp-server`.
2. Create an auth key: **one-off (not reusable), pre-approved, tagged `tag:yapp-server`,
   expiring in 1 day**. The tag matters: cloud-init runs `tailscale up
   --advertise-tags=tag:yapp-server`, and with a key that doesn't carry the tag (or no
   tag owner in the policy) the server never joins, and there's no other way in. Seen on
   the first setup (2026-12-21): delete the server and create it again with a tagged
   key. It reaches the server inside cloud-init's user-data, which stays
   readable on the server (threat model T50), so it must be worthless once used.
3. Save it in a file only you can read:

   ```sh
   mkdir -p ~/.config/yapp-deploy && chmod 700 ~/.config/yapp-deploy
   pbpaste > ~/.config/yapp-deploy/tailscale-authkey && chmod 600 ~/.config/yapp-deploy/tailscale-authkey
   ```

## 3. [Lead] Create the server (after the founder's yes: it starts billing)

```sh
cd <repo>
deployment/hetzner/check.sh
deployment/hetzner/render-user-data.sh yapp-1 ~/.ssh/id_ed25519.pub ~/.config/yapp-deploy/tailscale-authkey

hcloud --context yapp ssh-key create --name yapp-ops --public-key-from-file ~/.ssh/id_ed25519.pub
hcloud --context yapp firewall create --name yapp-public \
  --rules-file deployment/hetzner/firewall-rules.json
hcloud --context yapp server create --name yapp-1 --type cx23 --image ubuntu-24.04 \
  --location fsn1 --ssh-key yapp-ops --firewall yapp-public \
  --user-data-from-file deployment/hetzner/out/user-data.yaml \
  --enable-protection delete,rebuild --label app=yapp

rm -P deployment/hetzner/out/user-data.yaml      # the key inside is used; delete it anyway
```

- The `server create` flags are from the
  [CLI reference](https://github.com/hetznercloud/cli/blob/main/docs/reference/manual/hcloud_server_create.md).
  The `ssh-key create` flag name and the `ubuntu-24.04` image name are *to verify*.
- `--ssh-key` stops Hetzner from setting a root password (*to verify*). cloud-init
  disables root login anyway (`disable_root`).
- Check the firewall is on the server:
  `hcloud --context yapp firewall describe yapp-public`. If it isn't, apply it
  ([reference](https://github.com/hetznercloud/cli/blob/main/docs/reference/manual/hcloud_firewall_apply-to-resource.md)):
  `hcloud --context yapp firewall apply-to-resource --type server --server yapp-1 yapp-public`.

Wait for it to join the tailnet, then check the first boot:

```sh
tailscale status | grep yapp-1
ssh ops@yapp-1 'cloud-init status --wait; sudo nft list table inet yapp_filter; sudo sshd -T | grep -E "permitrootlogin|passwordauthentication"'
```

From **outside** the tailnet (a phone hotspot), check that SSH doesn't answer:
`nc -vz -w 5 <public IPv4> 22` must time out. That is T48's check.

## 4. [Founder] DNS

Point `chat.example.org` and `media.example.org` at the server (`hcloud --context yapp
server ip yapp-1`, and `--ipv6`; *flag to verify*): A and AAAA records. Caddy gets the
certificates once they resolve.

## 5. [Lead] Set up the application

```sh
rsync -aR deployment/hetzner scripts ops@yapp-1:/tmp/yapp-setup/
ssh ops@yapp-1
sudo rm -rf /opt/yapp-setup && sudo mv /tmp/yapp-setup /opt/yapp-setup
sudo chown -R root:root /opt/yapp-setup && sudo chmod -R u=rwX,go=rX /opt/yapp-setup
printf 'YAPP_DOMAIN=%s\nMEDIA_DOMAIN=%s\nACME_EMAIL=%s\nMACHINE_LOGS_14_DAYS=yes\n' \
  chat.example.org media.example.org ops@example.org > site.conf
sudo /opt/yapp-setup/deployment/hetzner/box/setup.sh site.conf
```

`MACHINE_LOGS_14_DAYS=yes` is for a machine that is YAPP's alone, like this one: every program's
logs are then kept 14 days, and rsyslog is off. Leave it out where other things run too; then
giving the logs an end is yours (threat model T54).

The scripts live in `/opt/yapp-setup` (root's, readable by all), not in a home
directory, because the `yapp` and `yapp-backup` users run some of them.

`setup.sh` also makes `/srv/yapp-updates` (`stable/`, `beta/`, `downloads/`, owned by
`ops`), which Caddy serves at `https://<chat domain>/desktop/`: the update host
(`docs/ops/releasing.md`). Releases are published into it from the founder's Mac over
Tailscale (`YAPP_UPDATE_UPLOAD=ops@yapp-1:/srv/yapp-updates/`). Everything there is signed
and public, and published again from the Mac if lost, so it isn't backed up.

`setup.sh` makes LiveKit's key and secret on the server and writes
`/etc/yapp/yapp.env` (root, 0600). They never leave the server. A GIF provider key, if
wanted, goes into `yapp.env` by hand through `sudoedit`, never pasted into a command
line.

## 6. [Lead] The team's data, then the first deploy

**Order matters:** the first deploy starts the server, which migrates and fills an empty
database. The team's data must go in **before** that, while the database is still empty.

1. **The team's data** (skip for a fresh start). On the Mac-hosted server, run
   `scripts/backup.sh` into a new directory and copy it over Tailscale to
   `/tmp/team-backup` on `yapp-1`. Then on `yapp-1`:

   ```sh
   sudo chown -R yapp:yapp /tmp/team-backup
   sudo runuser -u yapp -- env DATABASE_URL='postgres:///yapp?host=/var/run/postgresql' \
     YAPP_DATA_DIR=/var/lib/yapp/data /opt/yapp-setup/scripts/restore.sh /tmp/team-backup
   sudo chgrp -R yapp-backup /var/lib/yapp/data && sudo chmod -R g+rX,g-w,o-rwx /var/lib/yapp/data
   sudo find /var/lib/yapp/data -type d -exec chmod g+s {} +
   sudo rm -rf /tmp/team-backup
   ```

   `backup.sh` leaves out the two-step sign-in key (`two-factor.key` in the old data
   directory). If anyone there turned two-step sign-in on, or registered an app with a
   webhook (the key seals webhook secrets too), copy that file over too and put it
   where this server reads it, before the first deploy:
   `sudo install -o yapp -g yapp -m 600 /tmp/two-factor.key /var/lib/yapp/two-factor.key`
   (then delete `/tmp/two-factor.key`).

   `restore.sh` refuses a database that already has tables, which is why this comes
   first.

   **Postgres versions.** `restore.sh` uses `pg_restore`, which can't read a dump made
   by a newer Postgres. The Mac's dev container runs Postgres 18 and the server 16, so
   on the first setup (2026-12-21) the data went over as plain SQL instead:
   `docker exec yapp-dev-postgres-1 pg_dump -U yapp -d yapp_shared -Fp --no-owner
   --no-privileges`, with the 18-only lines removed (`SET transaction_timeout`,
   `\restrict`, `\unrestrict`), restored with `psql -v ON_ERROR_STOP=1 -1` as `yapp`
   into the empty database; the files from `data/objects` as a tarball, then the
   ownership commands above. If the server was started by mistake, drop and recreate the database
   (`sudo -u postgres dropdb yapp && sudo -u postgres createdb --owner yapp yapp`),
   empty `/var/lib/yapp/data`, and restore again.
2. **The release.** GitHub → Actions → **server-release** → Run workflow, with a version
   such as `0.0.2`. The run's summary shows the asset and its SHA-256.
3. **Deploy**, with the SHA-256 copied **from the run's summary**:

   ```sh
   sudo /opt/yapp-setup/deployment/hetzner/box/deploy.sh server-v0.0.2 <sha256>
   ```

   It backs up a database that has tables first (step 1's data, here). It starts the
   server, which migrates the team's data to the new schema. Later deploys use
   `/opt/yapp/current/deployment/hetzner/box/deploy.sh` from the running release.
4. From outside: `curl -sI https://chat.example.org/healthz` answers `200` with
   `strict-transport-security`, and `curl -sI http://chat.example.org/` redirects. Sign
   in from YAPP.
5. **[Founder] The two-step sign-in key**, once. The server made
   `/var/lib/yapp/two-factor.key` (0600, `yapp`'s) at its first start, if step 1 didn't
   bring one. It opens the two-step secrets in the database, so it's kept apart from the
   backups: Borg never sees it (it's outside the data directory, and `yapp-backup` can't
   read it). Copy it once into the password manager, next to Borg's key:
   `ssh ops@yapp-1 'sudo base64 /var/lib/yapp/two-factor.key' | pbcopy`, paste, then
   clear the clipboard. It never changes. Without it, a restored server can't check
   anyone's two-step codes: those people get in only with a recovery code, or by
   `yapp-server admin two-factor-off` once you're sure it's them (threat model T70).
   It can't open any app's webhook secret either. **Restore the key file too, or rotate
   every app's secret**: until then those apps get no events (each fails as `no_secret`
   and is a dead letter after a day), and the server's start log warns with how many
   apps (T74).
6. **[Founder] What else the backups don't have**, now and whenever you change it. They hold
   the database and the uploads, nothing from `/etc/yapp`. Keep in the password manager:
   - The settings, without LiveKit's key and secret, which a new server makes for itself.
     They can hold a GIF key, and `YAPP_PASSKEY_DOMAIN`, without which nobody's passkey
     works: `ssh ops@yapp-1 'sudo grep -v YAPP_MEDIA_API_ /etc/yapp/yapp.env' | pbcopy`,
     paste, then clear the clipboard.
   - `site.conf` from step 5, and any changes made with `systemctl edit`.
   - Which systems have games turned off by hand (section 10). A new server doesn't know.

## 7. Backups (Borg, append-only)

**What protects what (threat model T49, T50):**
- **The server can't delete history.** Its key is forced to `borg serve --append-only`
  on the Storage Box, so a hacked server can add archives, or mark them deleted, but
  can't remove committed data. Only the founder's admin key prunes, and it never lives
  on a server. From [Borg's notes on append-only mode](https://borgbackup.readthedocs.io/en/stable/usage/notes.html):
  "a hacked client machine cannot delete backups on the server permanently".
  [Hetzner documents](https://docs.hetzner.com/storage/storage-box/access/access-ssh-rsync-borg/)
  that append-only mode exists on a Storage Box, and that keys live in
  `.ssh/authorized_keys` ([adding keys](https://docs.hetzner.com/storage/storage-box/ssh-keys/add-ssh-keys)).
  That it honours a `command="…"` on a key is **not** in Hetzner's docs: step 6's check
  below tests it.
- **The server's process can't read the backup's credentials.** Backups run as the
  `yapp-backup` user, which alone owns `/etc/yapp/backup` (the Storage Box key, the
  passphrase, `backup.env`). `yapp-server.service` can't even see that directory
  (`InaccessiblePaths`). The backup reads Postgres through a read-only role
  (`pg_read_all_data`) and the uploads through its group.
- **Trade-off, accepted:** Borg needs the passphrase to write, so the server holds it,
  and someone with root on the server can read old backups. That adds little, since
  root there already holds the live data. The bigger risks are deletion and ransomware,
  and append-only covers those.
- **No `age` layer on top.** It would keep old backups from the server, but every night
  would become a new opaque blob Borg can't deduplicate, so storage would grow by a full
  copy a night, for little gain while the live data is on the server. If that changes,
  a monthly `age`-encrypted export from the founder's Mac is where to add it back.

1. **[Founder]** Order a Storage Box in another location (*product and price to
   verify*), create a sub-account for YAPP, and enable SSH for it.
2. **[Founder]** On your Mac, make the admin key (it never leaves the Mac; give it a
   passphrase), and a strong repository passphrase in your password manager:

   ```sh
   ssh-keygen -t ed25519 -f ~/.ssh/yapp-borg-admin -C yapp-borg-admin
   ```
3. **[Lead]** On the server, make its key (as `yapp-backup`), record the Storage Box's
   host key, and send the public key to the founder:

   ```sh
   sudo -u yapp-backup ssh-keygen -t ed25519 -N '' -C yapp-1 -f /etc/yapp/backup/storagebox_ed25519
   sudo sh -c 'ssh-keyscan -p 23 u12345.your-storagebox.de > /etc/yapp/backup/known_hosts'
   sudo cat /etc/yapp/backup/storagebox_ed25519.pub    # public: save on the Mac as yapp-1.pub
   ```

   Compare the scanned host key with the fingerprints Hetzner publishes (*where, to
   verify*) before trusting it.
4. **[Founder]** Write the Storage Box's `authorized_keys` and upload it, the first time
   with the sub-account's password. This replaces the whole file:

   ```sh
   deployment/hetzner/storagebox-authorized-keys.sh ~/.ssh/yapp-borg-admin.pub yapp-1.pub > authorized_keys
   scp -P 23 authorized_keys u12345-sub1@u12345.your-storagebox.de:.ssh/authorized_keys
   ```

   (*Whether `.ssh` must be created first, to verify.*) Then create the repository with
   the admin key. Borg asks for the new passphrase twice, and the script exports the
   repository's key for your password manager:

   ```sh
   BORG_REPO=ssh://u12345-sub1@u12345.your-storagebox.de:23/./yapp-borg \
     deployment/hetzner/init-backup-repo.sh ~/.ssh/yapp-borg-admin
   ```
5. **[Founder]** Give the server the passphrase without it ever being on screen or in a
   command line (copy it from the password manager first):

   ```sh
   pbpaste | ssh ops@yapp-1 'sudo install -o yapp-backup -g yapp-backup -m 600 /dev/stdin /etc/yapp/backup/borg-passphrase'
   ```

   On Ubuntu 26.04 `install` fails on `/dev/stdin` when the file is there already. To do this a
   second time there, `sudo rm` the file first. Only once you have the passphrase in the password
   manager: that file may be the last copy.
6. **[Lead]** Finish, run one backup, and check append-only:

   ```sh
   sudo sh -c 'echo BORG_REPO=ssh://u12345-sub1@u12345.your-storagebox.de:23/./yapp-borg > /etc/yapp/backup/backup.env'
   sudo chown yapp-backup:yapp-backup /etc/yapp/backup/*; sudo chmod 600 /etc/yapp/backup/*
   sudo systemctl enable --now yapp-backup.timer
   sudo systemctl start yapp-backup && journalctl -u yapp-backup -n 30
   sudo -u yapp-backup /opt/yapp/current/deployment/hetzner/box/borg.sh list
   sudo -u yapp-backup sftp -P 23 -i /etc/yapp/backup/storagebox_ed25519 \
     -o UserKnownHostsFile=/etc/yapp/backup/known_hosts u12345-sub1@u12345.your-storagebox.de
   ```

   **The last command must not open an SFTP session**: the forced command runs Borg
   instead. If it does open one, the Storage Box ignores `command=`, and the server
   could delete backups. Stop and tell the lead (T49's evidence).
7. **[Founder] Pruning, once a week**, from your Mac only. Open `prune-reminder.ics` once
   and your calendar reminds you every Sunday. The command:

   ```sh
   BORG_REPO=ssh://u12345-sub1@u12345.your-storagebox.de:23/./yapp-borg \
     deployment/hetzner/prune-backups.sh ~/.ssh/yapp-borg-admin
   ```

   It asks for the passphrase once, lists the archives with those that go (14 daily and 8
   weekly stay), and asks you to confirm. The rest needs nobody: it deletes exactly those,
   reads all that stays (`borg check --verify-data`), looks again whether anything was written
   meanwhile, and compacts.
   The reading downloads the whole repository, about a minute and a half for each GB at
   100 Mbit/s, so 20 GB is half an hour. **Done every week, what somebody
   deletes is out of the last backup after 11 weeks** (10 weeks, and up to one
   until you run it). Each week you skip adds one, and each night without a backup adds a day:
   12 weeks after a week's outage. Past 11 weeks, `journalctl -u yapp-backup` says so every
   night.

   A backup that was cut off leaves a part, named `….checkpoint`. It goes too, once a later
   backup is whole.

   No timer on the server can do this: its key may only add, so that whoever breaks in
   can't take the backups away. **But compacting makes final what a hacked server
   deleted or overwrote**; until then [Borg can bring it
   back](https://borgbackup.readthedocs.io/en/stable/usage/notes.html). So the script looks
   before it, and says `ODD:` when an archive is gone since the last clearing, a night is
   missing or double, or one has a strange name, or a time that is in the future or not the one
   in its name. It then takes only
   `prune anyway`. A night the server was down, or a backup you started by hand, explains
   itself. **If one is gone and you didn't delete it, stop:** the server may be compromised, so
   follow Borg's append-only recovery notes. If it says `stopped:`, nothing is final yet either.

   An archive that is odd by its name or time stays, and is `ODD:` each time. **Only if it has a
   name you gave it yourself**, take it away with the plain command, and mind the name: without
   one, Borg means the whole repository.

   ```sh
   BORG_RSH="ssh -i ~/.ssh/yapp-borg-admin -o IdentitiesOnly=yes" borg delete \
     --remote-path borg-1.2 ssh://u12345-sub1@u12345.your-storagebox.de:23/./yapp-borg::the-name
   ```

   Then run the clearing, and stop if it says that one is gone: a hacked server can make an
   archive that takes a good one along. For the same reason, delete no other odd one, also not
   one of ours with a time in the future. Follow the recovery notes.

   **What no list shows:** somebody with the server's key could overwrite data while it reads. So
   it reads the repository's `transactions` file before and after, where Borg on the Storage Box
   writes a line for each change made with a server's key, and stops if there's a new one. It
   also stops if the file can't be read, or if its last line is over an hour older than the
   newest archive: then the Storage Box no longer holds the server's key to adding. Don't compact
   by hand then; find out why. Two gaps stay: the second or so between the last look and Borg's
   own lock, and a Storage Box that stopped doing so since the last night's backup, which the
   next one shows.

   That every byte is there still doesn't prove that a server starts from it: only the rehearsal
   (section 8) does.

   What the last clearing left is remembered in `~/.config/yapp-deploy/backups-left.json` (ids,
   names and times). Without that file, the first time and on another computer, it can't know
   whether old archives are gone: it says from when the oldest is, and you say whether that's right.

## 8. Restore rehearsal (before strangers arrive, then monthly)

**Practised so far:** on 2026-12-25 with made-up data (200,241 messages, a 125 MB database,
about 114 MB of files), server 0.0.8 and a pretend Storage Box on the same machine. `setup.sh`
took 25 s and `restore-backup.sh` 12 s; from an empty machine to an answering server, with the
key and the deploy, 64 s. Every table and file was identical. That leaves out ordering the
machine, DNS, certificates, a real network and typing.

On 2026-12-26 "The server is gone" (section 9, steps 3 to 6 and 8) was followed with less data: a
backup made under 0.0.8 went onto a new machine that got 0.0.9. Every table and file was
identical, and the nightly backup ran again.

**The real off-site backup hasn't been restored yet**: write its time, and what was missing,
here.

1. **[Founder]** says yes to a throwaway server, and makes a fresh one-off Tailscale key
   (step 2).
2. **[Lead]** Create `yapp-restore` as in step 3, with its own rendered user-data, and run
   step 5 with `site.conf` naming `restore.invalid` domains. Caddy then fails to get
   certificates, which is fine: the rehearsal talks to the server on 127.0.0.1. Make its
   own backup key and host key as in 7.3, with `-C yapp-restore`.
3. **[Founder]** Add its key, append-only like yapp-1's, and give it the passphrase:

   ```sh
   deployment/hetzner/storagebox-authorized-keys.sh ~/.ssh/yapp-borg-admin.pub yapp-1.pub yapp-restore.pub > authorized_keys
   scp -P 23 -i ~/.ssh/yapp-borg-admin authorized_keys u12345-sub1@u12345.your-storagebox.de:.ssh/authorized_keys
   pbpaste | ssh ops@yapp-restore 'sudo install -o yapp-backup -g yapp-backup -m 600 /dev/stdin /etc/yapp/backup/borg-passphrase'
   ```

   A second time on Ubuntu 26.04, `sudo rm` the file first, as in 7.5, and only once what's in it is
   in the password manager. So with the two-step key below.
4. **[Lead]** On `yapp-restore`, write `backup.env` with the first two lines of 7.6. Leave
   the timer off: a rehearsal must not add archives to the real repository. Then:

   ```sh
   sudo -u yapp-backup /opt/yapp-setup/deployment/hetzner/box/borg.sh list --last 3
   sudo /opt/yapp-setup/deployment/hetzner/box/restore-backup.sh yapp-YYYY-MM-DDTHHMM
   # The two-step key from the password manager (6.5), pasted, before the server starts:
   base64 -d | sudo install -o yapp -g yapp -m 600 /dev/stdin /var/lib/yapp/two-factor.key
   sudo /opt/yapp-setup/deployment/hetzner/box/deploy.sh <tag> <its sha256>
   curl -s http://127.0.0.1:7171/healthz
   sudo -u yapp psql -d yapp -tAc 'SELECT count(*) FROM users; SELECT count(*) FROM messages'
   ```

   - **The tag** is the one `yapp-1` runs (`readlink /opt/yapp/current` there) or a newer
     one, which migrates the database. An older one refuses it. The archive doesn't say which
     release it was made under, so if you can't ask `yapp-1`, take the newest.
   - **The key goes in before the deploy.** Without it the server makes a new one, and signing
     in with a two-step code answers "internal error". If that happened, put the right key
     back with the same command and `sudo systemctl restart yapp-server`.
   - **If `restore-backup.sh` stops half-way,** it refuses the next try, because the database
     already has tables or the data directory isn't empty. Only on a server you're restoring
     onto, empty both, then run it again:

     ```sh
     sudo systemctl stop yapp-server
     sudo -u postgres dropdb yapp && sudo -u postgres createdb --owner yapp yapp
     sudo find /var/lib/yapp/data -mindepth 1 -delete
     ```

   Compare the counts with `yapp-1`'s.
5. **[Lead]** `hcloud --context yapp server delete yapp-restore`. **[Founder]** Upload
   `authorized_keys` again without `yapp-restore.pub`. Note the date and the result in
   the beta report.

### After a restore

A restore, and a rollback with `--restore`, bring back what was deleted since the copy was
made. Accounts whose owners asked before the copy go again by themselves. The others:

1. **Accounts asked to be deleted since.** While the old machine or its journal is there
   (14 days), with the copy's time in UTC:

   ```sh
   journalctl -u yapp-server --since '2026-12-30 03:15 UTC' | grep -E 'account deletion (asked for|cancelled)'
   ```

   Each line has the account's id, `delete_messages` and `delete_comments`. For each one that
   wasn't cancelled afterwards, with the time from its line, and the last two words `true` or
   `false` as there, in that order. A line without `delete_comments` means `false`: that person
   was told that their comments stay.

   ```sh
   sudo -u yapp psql -d yapp -c "INSERT INTO account_deletions (user_id, requested_at, delete_messages, delete_comments) VALUES ('<id>', '<time>', false, false) ON CONFLICT DO NOTHING"
   ```

   The server empties the account 7 days after that time, or within a minute if they're over.
2. **Messages deleted since are back**, and no list says which. Tell people, so they can
   delete them again. If the journal is gone too, tell them the same about accounts.

A list that does both is designed, not built:
[Deleting again after a restore](../../docs/plans/2026-12-30-deleting-again-after-a-restore.md).

## 9. Rollback

- **The new release fails and added no migration:** `sudo
  /opt/yapp/current/deployment/hetzner/box/rollback.sh`. It points `/opt/yapp/current`
  back at the previous release, installs that release's `yapp-server.service`, and
  restarts.
- **It migrated the database:** the older binary refuses the newer schema. `sudo
  …/rollback.sh --restore` stops the server, keeps the failed database as
  `yapp_failed_<time>` and the data as `data.failed-<time>`, and restores the backup
  `deploy.sh` took just before. That backup records which release it was made under,
  and the rollback refuses one that doesn't match the release it goes back to.
  Messages sent between the deploy and the rollback are only in the kept copies. Nothing
  deletes those by itself: once you have what you need from them, `sudo -u postgres dropdb
  yapp_failed_<time>` and `sudo rm -r /var/lib/yapp/data.failed-<time>`, within 14 days like
  the other copies. What was deleted since the deploy is back: see "After a restore".
- **To a release from before the daily cleaning** (one without `box/clean-old.sh`): its timer
  then fails every day, and the copies made before an update stay. Until you're on a newer
  release again, run it once a week from the one you left, which is still there:
  `sudo /opt/yapp/releases/<newer>/deployment/hetzner/box/clean-old.sh`. It leaves the machine's
  old log files alone; journald's own 14 days go on without it.
- **Webhook secrets (the release with migration 0061):** its first start seals apps'
  webhook secrets, and no older binary can read them. Going back past it is always the
  `--restore` rollback above. A secret rotated after the deploy is lost with the kept
  copy, so that app's developer rotates it again.
  Pre-deploy backups live in `/var/lib/yapp-predeploy/<release they were made under>` (root's
  only); the newest and the previous release's are kept, for 14 days (`<release>.migration` beside
  each, the number of its newest migration, stays longer), and a re-deploy of the
  current release keeps them as they are. After those 14 days, going back past a migration
  means restoring a nightly archive (section 8) made under the older release, and losing
  everything since. The rollback refuses while anyone but the server or the
  backup is connected to the database, and pauses the nightly backup while it runs.
- **The server is gone:** see below.

### The server is gone

Up to a day of messages is lost (T49). In this order:

1. **[Founder]** A new one-off Tailscale key (step 2), and a yes to the new server. Remove the
   old `yapp-1` from the tailnet, so that the new one gets its name (*to verify*).
2. **[Lead]** Create the server (step 3, only the `render-user-data.sh` and `server create`
   commands: the SSH key and the firewall are still in the project). **[Founder]** Point DNS at
   its new addresses (step 4).
3. **[Lead]** Set it up (step 5) with the `site.conf` you kept, and make its backup key (7.3).
4. **[Founder]** Add that key and give the server the passphrase (8.3). Leave out the lost
   server's key: `authorized_keys` then holds the admin key and the new one.
5. **[Lead]** Put your own lines back in `/etc/yapp/yapp.env` with `sudoedit`: those in the copy
   from 6.6 that the new file doesn't have. Don't replace the whole file, because LiveKit has a
   new key and secret there. Do the same for changes made with `systemctl edit`.
6. **[Lead]** Restore the newest archive, put the two-step key back and deploy (8.4).
7. **[Lead]** If games were turned off by hand for a system, turn them off again (section 10).
   Until then the new server doesn't tell apps that they're off.
8. **[Lead] Turn the nightly backup on.** `setup.sh` left it off, because `backup.env` wasn't
   there yet, and nothing says so later:

   ```sh
   sudo systemctl enable --now yapp-backup.timer
   sudo systemctl start yapp-backup && journalctl -u yapp-backup -n 30
   systemctl list-timers yapp-backup.timer
   sudo -u yapp-backup /opt/yapp/current/deployment/hetzner/box/borg.sh list --last 3
   ```

   The timer must have a next run, and the list a new archive from today.
9. **[Founder]** Publish the app updates again from the Mac: `/srv/yapp-updates` isn't in the
   backup (`docs/ops/releasing.md`).
10. Check from outside (6.4), sign in, and open an old picture. If the lost server may have been
    broken into, don't prune (7.7).

## 10. Routine

- **Updates:** security updates install by themselves. Reboots are by hand, announced in
  the team channel: `ssh ops@yapp-1 'test -f /var/run/reboot-required && cat
  /var/run/reboot-required.pkgs'`, then `sudo reboot`.
- **The server's unit:** `box/deploy.sh` and `box/rollback.sh` install
  `yapp-server.service` from the release they switch to, so its limits (`LimitNOFILE`,
  `MemoryMax`) come with it; changes of your own go in `sudo systemctl edit yapp-server`.
  A deploy runs the *running* release's `deploy.sh`, so on a server set up before this,
  the first release that has it installs no unit: run `sudo
  /opt/yapp/current/deployment/hetzner/box/deploy.sh` once more afterwards with the same
  tag and digest. Check with `systemctl show yapp-server -p LimitNOFILE -p MemoryMax`.
- **Official bots:** `yapp-bots.service` runs YAPP's own bots with the same program
  (`yapp-server bots`), starting and restarting with the server. A server set up before
  them gets a place for them once: `sudo
  /opt/yapp/current/deployment/hetzner/box/setup-bots.sh` from the first release that has
  it, then the deploy command again with the same tag and digest, which installs the
  unit. Until then the server runs as before, without them, and Settings › Apps says it
  isn't running YAPP's bots. To turn them off, put `YAPP_NO_OFFICIAL_BOTS=1` in `yapp.env` and restart
  the server. Logs: `journalctl -u yapp-bots`.
- **Games: on and off.** To turn web games off for one system, in the apps people already
  have:

  ```sh
  ssh ops@yapp-1 sudo /opt/yapp/current/deployment/hetzner/box/games-word.py off windows
  ```

  or `off macos`. It says what apps read from then on, and fails loudly if one of our addresses doesn't say "off".
  Apps ask every three hours, so all that run have heard it by then. A game that is open stays open.
  An app that can't reach us keeps games for up to a week on Windows. On a Mac it keeps them until it has
  heard "off" (ADR-0021). It stays off, whatever the attack runs say, until `… games-word.py auto windows`.
  Without it, Windows follows the runs by itself: every hour
  `yapp-games-word.timer` asks GitHub how they went. A web view needs twenty clean attacks from at least two runs. To have
  that sooner after a change to the walls, start `game-window-views` by hand on `main`, and once more when it's
  done. With `times` 5 (about 45 minutes) two runs are enough for what people have, which is tried on two Windows versions, and
  four for the others; with 10 (about 80 minutes) two are enough for all. **Each one started on `main` counts:** cancelled or failed, it takes games away for two days. To try something,
  start it on a branch. `… games-word.py show` prints the
  word, and `journalctl -u yapp-games-word` says why something didn't come. A run that lacks a result counts as not
  clean too, and the journal names it. **Read the run's log on GitHub first.** Only if it failed through a mistake of the
  trial's own, now mended, or GitHub broke it off: `… games-word.py explained <number>`, with the number from the journal
  or from the run's address. That leaves out all of the run, what went wrong in it too, so write in ADR-0021's plan why.
  For a run that was cut off by the time limit, the log has to show all of this: every finished attack ends with "0 wrong, 0 not
  known"; the one that was cut has no line with `WRONG` or `?`; the time limit is the only error; and the attacks went at
  their usual pace, with no hang where it was cut. **Never start an explained run again:** it stays left out for good, with
  whatever comes of it later. Starting a run again that once lacked a result, broke off or didn't end costs two more
  days, even if it's clean this time. Start a new one instead.
  "More runs than can be read" in the journal, time after time: find out who starts them; removing
  `/var/lib/yapp-games/results.json` then counts anew from nothing. A server set up before this gets its place once: `sudo
  /opt/yapp/current/deployment/hetzner/box/setup-games.sh`, and the Caddyfile (next point).
- **The Caddyfile** isn't part of a deploy. When a release changes it: `sudo
  /opt/yapp/current/deployment/hetzner/box/set-names.sh site.conf`, with the `site.conf`
  from step 5. It keeps every name being served. The server's own Caddy checks the new file
  first; if it finds a mistake, nothing changes. Then the script puts the file in place,
  reloads Caddy and looks whether every name that answered before still does. If not, it
  puts the old file back, restarts Caddy with it, says so and exits with 1. Its last words
  are either "Caddy answers with the new files" and "Served: …", or what went wrong. The
  old files stay as `Caddyfile.before` and `site.env.before` in `/etc/caddy`. If the
  machine goes down in the middle, run the same command again: it knows that the new file
  wasn't seen to work, and keeps the one from before it. Two runs at once are refused. Apps
  reconnect by themselves within moments: a reload ends their open connections too, but
  leaves no time in which nobody can connect. If the reload itself fails, Caddy goes on
  with the old file; `--restart` at the end of the command restarts it instead.
  `site.conf` is gone? `sudo sed 's/,.*//' /etc/caddy/site.env > site.conf` makes it anew
  from the main names; the old ones are remembered.
  Don't copy the file by hand: that loses the updates name (section 11).
- **LiveKit:** pinned to 1.14.0, the version the project tests against. Upgrading means
  changing `LIVEKIT_VERSION` and both digests in `box/setup.sh`, from the GitHub release
  page, and running it again. Before that, run media-livekit's test
  `sounds_that_were_never_sent_leave_no_place_to_take` against the new version: side talk
  goes by how 1.14 gives a track its place (`crates/media-livekit/src/announcing.rs`).
- **LiveKit's settings** (`livekit.yaml`) aren't part of a deploy either. When a release changes
  them, run `box/setup.sh` again, then `sudo systemctl restart livekit` when nobody is in a
  call. Don't copy the file by hand: LiveKit doesn't start with its webhook before `setup.sh`
  has added `LIVEKIT_WEBHOOK_API_KEY` to `/etc/livekit/keys.env`.
- **Logs:** `journalctl -u yapp-server`, `journalctl -u livekit`, `journalctl -t postgres`,
  `/var/log/caddy/`. Kept 14 days: journald closes its file every day and deletes it after
  14, and Caddy starts a new one every midnight and deletes the old ones 12 or 13 days later.
  That is with `MACHINE_LOGS_14_DAYS=yes` in `site.conf`. A server set up before
  `box/setup-cleaning.sh` gets it once, by hand, after its first deploy of a release that has
  it: `sudo /opt/yapp/current/deployment/hetzner/box/setup-cleaning.sh --machine-logs`, then the Caddyfile (above)
  **with `--restart`**, when nobody minds a moment without a connection: at a mere reload Caddy keeps
  its old rule for a file it already writes. What was logged before is gone 14 days later. `systemctl
  list-timers yapp-clean-old.timer` and `journalctl -u yapp-clean-old` say when it last ran and what went. Caddy's logs show which route was asked for, with "…" for every id,
  secret and query string (the Caddyfile says which).

## 11. Moving to a new domain

Apps remember the address they signed in to, and the address they get updates from is
built into them. So the old name keeps working beside the new one, and goes last. Here
the server moves from `chat.example.org` to `chat.example.com`.

1. **[Founder]** At the domain's DNS: A and AAAA records for `chat`, `media` and
   `updates`, pointing at the server's two addresses. At Cloudflare, each one **DNS
   only** (grey cloud): its proxy doesn't carry calls. Leave the old name's records alone.
2. **[Lead]** Put the new names in `site.conf` and run `set-names.sh`. It takes a
   minute, restarts only Caddy (apps reconnect), puts the old names back if Caddy doesn't
   answer with the new ones, and never touches the database:

   ```sh
   printf 'YAPP_DOMAIN=%s\nMEDIA_DOMAIN=%s\nUPDATES_DOMAIN=%s\nACME_EMAIL=%s\n' \
     chat.example.com media.example.com updates.example.com ops@example.com > site.conf
   sudo /opt/yapp/current/deployment/hetzner/box/set-names.sh site.conf
   ```

   Caddy now serves both names and asks for certificates for the new ones. Links and
   calls move to a new name only once it answers. If the script says a name doesn't
   answer yet, fix its records and run the same command again. Stopping it half-way is
   fine too. `setup.sh` with the new `site.conf` does the same, but also restarts Postgres.
   Passkeys belong to one name. If `YAPP_PASSKEY_DOMAIN` in `yapp.env` isn't the new name or
   a parent of it, it moves with the links, and the script says so: people then sign in with
   their password and add their passkey again. The script prints which name they belonged to
   and keeps it in a comment in `yapp.env`, so going `--back-to` the old name puts it back
   and those passkeys work again. A `YAPP_PASSKEY_DOMAIN` that doesn't fit the public
   address turns passkeys off at the next restart (passwords go on working): the script,
   also with `--check`, then says so and exits with 1.
3. **[Lead]** When nobody is in a call: `sudo systemctl restart yapp-server`. New invite
   links and calls now use the new name. Invites, webhooks and apps with the old one
   still work.
4. **[Lead]** From outside: `curl -sI https://chat.example.com/healthz` and the same on
   the old name both answer `200`. With passkeys on, `curl -s https://chat.example.com/v1/sign-in`
   says `{"passkeys":true}`, and on the old name too. An app
   on the old name still says where passkeys work: people sign in at the new name to add and
   use them. Then try an old invite link, a call from an app on the old
   name, and its update check.
5. **[Founder]** Keep publishing updates for the apps people have now **with the old
   address** (`YAPP_UPDATE_SOURCE=https://chat.example.org/desktop/`, into
   `/srv/yapp-updates/`): they refuse a download from any other. Apps built for the new
   address (`https://updates.example.com/`) get theirs from `/srv/yapp-updates-domain/`.
   The same release is signed once for each.

**Taking the old name away.** Not before a month has passed without an app on it. Caddy
keeps at least 12 days of logs, so look every ten days:

```sh
sudo sh -c 'zgrep -h "\"host\":\"chat.example.org\"" /var/log/caddy/yapp*.log*' \
  | grep -cE '"uri":"/(v1/gateway|desktop/)'
```

Then name each one: `sudo …/box/set-names.sh site.conf --drop chat.example.org --drop
media.example.org`. It refuses a name that links or calls still use. Apps that only know
the old name are cut off for good, so **[Founder]** says yes first. **Keep the server's IP
address and the old name until then**: whoever gets them next could pose as this server.

- **An old `site.conf`** is refused, so it can't turn the server back by accident. To go
  back on purpose: `--back-to chat.example.org --back-to media.example.org`. Both names
  stay served.
- **A new machine** (section 9) doesn't know the old names. Until they're gone, name them
  in its `site.conf`: `OLD_YAPP_DOMAINS=chat.example.org` and
  `OLD_MEDIA_DOMAINS=media.example.org`.

## Not done yet (slice 1's remaining work)

- An **uptime check** on `/healthz` that alerts the founder, and a **disk-use alert**
  (T56). Which service sends the alert is the founder's choice (beta plan, open
  question 6).
- **Per-address connection limits** in front of the server (T36's residual, T51). The
  server itself limits gateway connections per account, and per address before sign-in,
  and Caddy closes connections that send nothing; plain HTTP connections aren't counted. Caddy
  has no built-in limiter without a plugin (*to verify*); nftables `meter` rules are the
  likely place.
- **TURN** is off: people on networks that allow only TCP 443 can't join calls.
- `docs/ops/playbook.md` (ADR-0017 §7) for incidents: this README covers setup, deploys,
  backups and restores only.

## To verify before the first real run

Each of these is an assumption in the files above, not a checked fact:

1. Hetzner: the `cx23` type, location names, the `ubuntu-24.04` image name, the price
   and IPv4 billing; `hcloud ssh-key create --public-key-from-file`; that `--ssh-key`
   means no root password; that the cloud firewall's rules file uses the API's rule
   fields (`direction`, `protocol`, `port`, `source_ips`, `description`); that user-data
   stays readable through the metadata service; whether a server's public address is on
   its interface (LiveKit's `use_external_ip: false` relies on it).
2. Storage Box: **that a key's `command="…",restrict` is honoured** (7.6's SFTP check);
   that `borg-1.2` is the remote Borg's name and `--restrict-to-repository yapp-borg`
   (relative to the sub-account's home) works; the host-key fingerprints; whether `.ssh`
   exists for a new sub-account. Borg 1.2: `extract --stdout` and `export-tar
   --strip-components 4` as `box/restore-backup.sh` uses them worked with Borg 1.2.8 against
   a pretend Storage Box (section 8); not tried against the real one.
3. Tailscale: the access-policy syntax for the tag; that a stateful firewall dropping
   unsolicited inbound UDP still lets it connect (directly or through its relays).
4. Ubuntu 24.04: Postgres 16 with `conf.d` included and local peer authentication by
   default; that `pg_read_all_data` alone lets `pg_dump` dump the whole database;
   `borgbackup` 1.2 in the archive; `rsync` present; `ssh` as the service name.
5. sqlx: that `postgres:///yapp?host=/var/run/postgresql` connects over the socket with
   peer authentication.
6. LiveKit: that `LIVEKIT_KEYS` in the environment sets the keys, and that it logs no
   tokens at `info`; whether it also offers the Tailscale address as a candidate
   (harmless, but tidy to exclude).
7. Caddy: the admin socket (`admin unix//run/caddy/admin.sock`) with `caddy reload` from
   the packaged unit (if it fails, `set-names.sh` leaves the old file in use and says so); the `{args[0]}` snippet syntax; that the `regexp` log filter also
   covers request URIs in Caddy's error logs (the default logger);
   `caddy validate` on the Caddyfile (`check.sh` runs it where Caddy is installed);
   certificates for two names at once, and systemd passing on a `site.env` line with two
   names (`a, b`), which [its docs](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html) allow.
8. GitHub: on the release workflow's first run, that its asset names match `deploy.sh`
   (`yapp-server-<version>-x86_64-linux.tar.gz` and `…-aarch64-linux.tar.gz`), and that
   the server builds on the `ubuntu-24.04-arm` runner.
9. The official bots' unit, **not tried on a machine yet**: that it starts under its
   sandbox (`systemd-analyze security yapp-bots`, `journalctl -u yapp-bots`); that from it
   the internet and Postgres's socket can't be reached; that the server may write in
   `/run/yapp-bots` and the key file comes out `-rw-r----- yapp yapp-bots`; that a restart
   of the server restarts it; and its memory (`systemctl show yapp-bots -p MemoryPeak`),
   which should be under 30 MB.
10. The cleaning, **not tried on a machine yet**: that rsyslog is on the image at all and stays off
   after `systemctl mask`, that PostgreSQL's lines come in `journalctl -t postgres`, and that
   `yapp-clean-old.service` may delete in `/var/log` and `/var/lib/yapp-predeploy` from its
   sandbox (`sudo systemctl start yapp-clean-old && journalctl -u yapp-clean-old`).
11. The Storage Box: that `scp -P 23` with the admin key reads `yapp-borg/transactions`, and that
   its Borg writes a line there for each night's backup. `prune-backups.sh` stops if not.
12. systemd: that units in `/etc/systemd/system` can't be masked (so `rollback.sh` stops
   the backup timer instead). Borg: `--exclude` on an absolute path matches the archived
   path without its leading `/`.
