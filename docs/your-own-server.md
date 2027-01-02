# Your own server in a few steps

For someone who has rented a small Linux server and wants YAPP on it. You type a few answers, and it sets up
everything: the certificate, the database, calls and a backup every night. YAPP is pre-alpha: don't run it where a
security flaw would hurt anyone ([SECURITY.md](../SECURITY.md)).

**How well tried is this?** On 2026-12-27 and 30 and 2027-01-02, the last with server 0.0.15, on empty Ubuntu 24.04 and
26.04 machines (x86-64, containers with systemd): setting up, stopping half-way and going on, updating, going back, and
restoring a backup on the same machine and on a new one. The certificates came from a test authority, not from Let's
Encrypt. Not tried: a rented server with a public name, ARM, and a real call. Please
[open an issue](https://github.com/EliasHanken/yapp/issues) about anything that doesn't match.

**From which version:** server 0.0.15. While an older one is the newest, setup says so and changes nothing. **On Ubuntu
26.04, 0.0.15 can't be set up a second time,** such as after stopping half-way, and can't take a backup from another
machine: it says `install: No such file or directory`. The next version can, and `sudo yappctl update` gets there.

## Before you start

1. **Rent a server** with Ubuntu 24.04 or newer, and nothing else on it. Our own server
   has 2 CPU cores and 4 GB of memory; [crowd.md](benchmarks/crowd.md) has what a small one was measured to carry.
2. **Get a name**, such as `example.org`, and make two A records that point at the server's IPv4 address:

   | Name | For |
   |---|---|
   | `chat.example.org` | YAPP itself. People type this one |
   | `media.example.org` | Calls. Nobody sees it |

   At Cloudflare, set both to "DNS only". Make no AAAA record unless you know the server's IPv6 address is right.
3. **Open the ports**, if your provider has a firewall of its own: 80, 443 and 7881 for TCP, and 50000 to 60000 for UDP.

## Set it up

Sign in to the server (`ssh root@<its address>`, or as your provider says) and run:

```sh
curl -fsSLO https://raw.githubusercontent.com/EliasHanken/yapp/main/deployment/self-host/yappctl
sudo bash yappctl setup
```

It asks for the two names, an email address for Let's Encrypt, and the username and password you want. If a name doesn't
lead to the server yet, it says what to change and waits. After that it asks nothing more, and takes a few minutes.

It ends with a list of what works and what's missing. Then sign in from the app with `https://chat.example.org`, and
invite people under Settings → Invites.

**Two things to do yourself**, since they can't be done for you:

- **Save the two-step key and your settings** outside the server. The last lines say how. They aren't in the backups on
  purpose: whoever gets a backup shouldn't get the key too.
- **Copy the backups** in `/var/backups/yapp` to another machine now and then. If the server is lost, they are lost with
  it.

If it stops half-way, the last lines say why. Mend that and run the same command again: it goes on from there.

## Afterwards

| You want to | Run |
|---|---|
| See what works and what's missing | `sudo yappctl check` |
| Get the newest server | `sudo yappctl update` |
| Go back to the one before | `sudo yappctl back` |
| Make a backup now | `sudo yappctl backup` |
| Put a backup back | `sudo yappctl restore <folder>` |
| Do what `yapp-server admin` does | `sudo yappctl admin invite`, or `admin --help` for all of it |

- **An update** makes a backup first. People's apps reconnect by themselves. Calls can break off, so choose a quiet moment.
- **Going back** may have to put that backup back too, when the newer version changed the database. It says so and asks
  first, as what people wrote after the update is then gone from YAPP. It stays on the machine beside the new one.
  The backup made before an update is deleted after 14 days; after that, this way back is closed.
- **If an update stops half-way,** run it again: it finishes. `check` says so too.
- **Restoring** also moves what was there aside, and puts it back if the restore fails.
- **On a new machine:** point the names at it, set it up as above, copy a backup folder over, and run
  `sudo yappctl restore <folder>`. It asks for the two-step key you saved. Choose the same Ubuntu or a newer one, as an
  older Postgres can't read a newer one's backup.

## What it does to the machine

It installs Postgres, [Caddy](https://caddyserver.com) (which gets and renews the certificates) and
[LiveKit](https://livekit.io) (calls), and runs the server and YAPP's own bots, each as a user of its own. It opens the
ports in `ufw` if that is on and you say yes. SSH, your users and your names' records are left alone. On a machine that
already has Postgres, Caddy or a YAPP set up by hand, it stops before changing anything.

The download is checked against the SHA-256 that the release page lists for it. That finds a damaged file, not one that
someone swapped on that page. To check for that too, copy the SHA-256 from the summary of
[the run that built it](https://github.com/EliasHanken/yapp/actions/workflows/server-release.yml), and give it along:
`sudo YAPP_SHA256=<sha256> bash yappctl setup`, or `sudo YAPP_SHA256=<sha256> yappctl update`.

Settings are in `/etc/yapp/yapp.env`. It is written once, so what you change stays; then
`sudo systemctl restart yapp-server`. [self-hosting.md](self-hosting.md) explains each. What the scripts underneath said
is in `/var/log/yappctl.log`. Why it's made this way: [the plan](plans/2026-12-27-own-server.md).
