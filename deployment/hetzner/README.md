# The public server on Hetzner: playbook

Beta slice 1 (ADR-0017, threat model T46–T56; both arrive with #214). **Nothing here has
run on a real server yet.** No account, token or server exists: the founder buys the
server later. Everything below is written to be reviewed first, then run step by step.

Every fact about a vendor (Hetzner, Tailscale, Caddy, LiveKit, Ubuntu) is either linked
to the vendor's docs or marked *to verify*. The list of what to verify is at the end.

## Who does what

- **[Founder]**: anything that costs money, creates an account, or touches a credential:
  the Hetzner account and its token, the Tailscale key, the domain, the backup key, and
  a yes before each command that creates something paid.
- **[Lead]**: everything else, from the founder's Mac or over Tailscale, using the
  founder's `hcloud` context without ever reading the token.

## Files

| File | What it is | Where it goes |
|---|---|---|
| `cloud-init.yaml` | First boot: `ops` user, SSH keys only, no root, nftables, security updates, journald 14 days, Tailscale | A template; `render-user-data.sh` fills it for `hcloud server create` |
| `render-user-data.sh` | Fills the template from the SSH public key and the Tailscale key file (0600) | Runs on the Mac; writes `out/user-data.yaml` (0600, git-ignored) |
| `firewall-rules.json` | The Hetzner Cloud firewall: 80, 443, 7881/tcp, 50000–60000/udp, ICMP. Never 22 | `hcloud firewall create --rules-file` |
| `box/setup.sh` | Postgres, Caddy, LiveKit 1.14.0 (pinned, SHA-256 checked), the units, the YAPP server's settings | Runs once (or again) on the server as root |
| `Caddyfile`, `systemd/caddy-yapp.conf` | TLS, security headers, request size limits, logs without credentials or invite paths | `/etc/caddy/` |
| `livekit.yaml`, `systemd/livekit.service` | LiveKit on its documented ports, TURN off, no secrets in the file | `/etc/livekit/`, `/etc/systemd/system/` |
| `systemd/yapp-server.service` | The YAPP server on 127.0.0.1:7171 behind Caddy, hardened | `/etc/systemd/system/` |
| `box/deploy.sh`, `box/rollback.sh` | Deploy a CI-built release (SHA-256 checked, backup first); go back | On the server |
| `box/backup-nightly.sh`, `box/retention.sh`, `systemd/yapp-backup.*` | Nightly dump, encrypted with `age` to the founder's key, uploaded to a Storage Box; 14 daily and 8 weekly kept | On the server |
| `box/restore-backup.sh` | Restores an encrypted backup into an empty server | On a new or throwaway server |
| `check.sh`, `tests/` | Offline checks: run by `scripts/check.sh` and CI | Here |
| `.github/workflows/server-release.yml` | Builds the server on Ubuntu 24.04 and publishes `server-v<version>` | GitHub Actions, started by hand |

Names used below: server `yapp-1`, firewall `yapp-public`, SSH key `yapp-ops`, sites
`chat.example.org` and `media.example.org`. Replace the example domain with the real one.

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
   expiring in 1 day**. It reaches the server inside cloud-init's user-data, which stays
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
rsync -aR deployment/hetzner scripts ops@yapp-1:yapp-setup/
ssh ops@yapp-1
cat > site.conf <<'EOF'
YAPP_DOMAIN=chat.example.org
MEDIA_DOMAIN=media.example.org
ACME_EMAIL=ops@example.org
EOF
sudo yapp-setup/deployment/hetzner/box/setup.sh site.conf
```

`setup.sh` makes LiveKit's key and secret on the server and writes
`/etc/yapp/yapp.env` (root, 0600). They never leave the server. A GIF provider key, if
wanted, goes into `yapp.env` by hand, typed through `sudoedit`, never pasted into a
command line.

## 6. [Lead] First deploy

1. GitHub → Actions → **server-release** → Run workflow, version `0.0.2` (for example).
   The run's summary shows the asset and its SHA-256.
2. On the server, with the SHA-256 copied **from the run's summary**:

   ```sh
   sudo yapp-setup/deployment/hetzner/box/deploy.sh server-v0.0.2 <sha256>
   ```

   Later deploys use `/opt/yapp/current/deployment/hetzner/box/deploy.sh`, from the
   release itself.
3. From outside: `curl -sI https://chat.example.org/healthz` answers `200` with
   `strict-transport-security`; `curl -sI http://chat.example.org/` redirects.
4. The team's data: back up the Mac-hosted server with `scripts/backup.sh`, copy the
   directory over Tailscale, stop `yapp-server`, and restore it with
   `scripts/restore.sh` into the new, empty database (as `box/restore-backup.sh` does,
   without the decryption). Then start the server and sign in from YAPP.

## 7. Backups

1. **[Founder]** Order a Storage Box in another location (*product and price to
   verify*), create a sub-account for YAPP, enable SSH for it. Then make the backup key
   on your Mac and keep the private half offline (a password manager):

   ```sh
   age-keygen -o ~/.config/yapp-deploy/yapp-backup.key && chmod 600 ~/.config/yapp-deploy/yapp-backup.key
   age-keygen -y ~/.config/yapp-deploy/yapp-backup.key     # the public key: send this one
   ```
2. **[Lead]** On the server, as root:

   ```sh
   echo 'age1...' > /etc/yapp/backup/recipients.txt   # the founder's public key
   sudo -u yapp ssh-keygen -t ed25519 -N '' -f /etc/yapp/backup/storagebox_ed25519
   ssh-keyscan -p 23 u12345.your-storagebox.de > /etc/yapp/backup/known_hosts
   chown yapp:yapp /etc/yapp/backup/*; chmod 600 /etc/yapp/backup/*
   ( umask 077; printf 'BACKUP_TARGET=%s\nBACKUP_DIR=yapp\n' u12345-sub1@u12345.your-storagebox.de > /etc/yapp/backup.env )
   chown yapp:yapp /etc/yapp/backup.env
   systemctl enable --now yapp-backup.timer
   systemctl start yapp-backup && journalctl -u yapp-backup -n 20
   ```

   Compare the scanned host key with the fingerprints Hetzner publishes (*to verify
   where*) before trusting it. Add `storagebox_ed25519.pub` to the Storage Box account as
   [Hetzner describes](https://docs.hetzner.com/storage/storage-box/access/access-ssh-rsync-borg/)
   (port 23, OpenSSH format).
3. What the box can and can't do: it encrypts to the founder's public key, so it can't
   read a backup back. It **can** delete backups on the Storage Box. Hetzner documents
   an append-only mode only for Borg, not for plain rsync or SFTP. That is T49's
   residual; Storage Box snapshots, if available, would cover it (*to verify*).

## 8. Restore rehearsal (before strangers arrive, then monthly)

1. **[Founder]** says yes to a throwaway server, and makes a fresh one-off Tailscale key
   (step 2).
2. **[Lead]** Create `yapp-restore` as in step 3, with its own rendered user-data and
   **no** firewall rule changes. Run `box/setup.sh` with `site.conf` naming
   `restore.invalid` domains (Caddy then fails to get certificates, which is fine: the
   rehearsal talks to the server on 127.0.0.1).
3. Copy last night's encrypted backup from `yapp-1:/var/lib/yapp-backup/` to
   `yapp-restore` over Tailscale.
4. **[Founder]** Copy the private key there for this restore only:
   `scp ~/.config/yapp-deploy/yapp-backup.key ops@yapp-restore:` then on it
   `sudo install -m 600 yapp-backup.key /root/ && rm yapp-backup.key`.
5. **[Lead]**:

   ```sh
   sudo yapp-setup/deployment/hetzner/box/restore-backup.sh yapp-YYYY-MM-DD.tar.age /root/yapp-backup.key
   sudo yapp-setup/deployment/hetzner/box/deploy.sh <the tag yapp-1 runs> <its sha256>
   curl -s http://127.0.0.1:7171/healthz
   sudo -u yapp psql -d yapp -tAc 'SELECT count(*) FROM users; SELECT count(*) FROM messages'
   ```

   The script deletes the key when it ends. Compare the counts with `yapp-1`'s.
6. **[Lead]** `hcloud --context yapp server delete yapp-restore`, and note the date and
   the result in the M-report or the beta report.

## 9. Rollback

- **The new release fails and added no migration:** `sudo
  /opt/yapp/current/deployment/hetzner/box/rollback.sh`. It points `/opt/yapp/current`
  back at the previous release and restarts.
- **It migrated the database:** the older binary refuses the newer schema. `sudo
  …/rollback.sh --restore` stops the server, keeps the failed database as
  `yapp_failed_<time>` and the data as `data.failed-<time>`, and restores the backup
  `deploy.sh` took just before. Messages sent between the deploy and the rollback are
  only in the kept copies.
- **The server is gone:** create a new one (steps 3–5), then restore last night's
  backup (step 8's commands, on the new server). Up to a day of messages is lost (T49).

## 10. Routine

- **Updates:** security updates install by themselves. Reboots are by hand, announced in
  the team channel: `ssh ops@yapp-1 'test -f /var/run/reboot-required && cat
  /var/run/reboot-required.pkgs'`, then `sudo reboot`.
- **LiveKit:** pinned to 1.14.0, the version the project tests against. Upgrading means
  changing `LIVEKIT_VERSION` and both digests in `box/setup.sh`, from the GitHub release
  page, and running it again.
- **Logs:** `journalctl -u yapp-server`, `journalctl -u livekit`, `/var/log/caddy/`. Kept
  14 days.

## Not done yet (slice 1's remaining work)

- An **uptime check** on `/healthz` that alerts the founder, and a **disk-use alert**
  (T56). Which service sends the alert is the founder's choice (beta plan, open
  question 6).
- **Per-address connection limits** in front of the server (T36's residual, T51). Caddy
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
   stays readable through the metadata service; Storage Box snapshots and host-key
   fingerprints; whether a server's public address is on its interface (LiveKit's
   `use_external_ip: false` relies on it).
2. Tailscale: the access-policy syntax for the tag; that a stateful firewall dropping
   unsolicited inbound UDP still lets it connect (directly or through its relays).
3. Ubuntu 24.04: Postgres 16 with `conf.d` included and local peer authentication by
   default; `age` in the archive; `ssh` as the service name.
4. sqlx: that `postgres:///yapp?host=/var/run/postgresql` connects over the socket with
   peer authentication.
5. LiveKit: that `LIVEKIT_KEYS` in the environment sets the keys; whether it also offers
   the Tailscale address as a candidate (harmless, but tidy to exclude).
6. Caddy: the admin socket (`admin unix//run/caddy/admin.sock`) with `caddy reload` from
   the packaged unit; the `{args[0]}` snippet syntax; `caddy validate` on the Caddyfile
   (needs Caddy installed; `check.sh` runs it when it is).
7. GitHub: that the release workflow's asset name matches `deploy.sh`
   (`yapp-server-<version>-x86_64-linux.tar.gz`), on its first run.
