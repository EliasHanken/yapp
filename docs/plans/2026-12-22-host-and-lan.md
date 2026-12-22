# Host from your own computer, and calls without the internet

Founder's picks, 2026-12-22. One plan, because they share a base: finding each other on a
network, and trusting a key instead of a domain name. Our code was read on main at 241d408e.
Nothing was run for this plan. **To verify** marks what wasn't tried, **estimate** what wasn't
measured.

## The short version

- **LAN mode is two things.** Between two people it's **Nearby**: the direct call and Send
  directly we already plan, with another way to say hello. For a group it's **Host**: someone's
  computer is the server.
- **Most of LAN mode's value is already on the roadmap.** Once direct calls and Send directly
  exist, a call or a file between two people on one network stays on that network. Nearby adds
  only the hour when the internet is down. It's small, so **build it, after those two**.
- **Host isn't worth it as "a server for people without one".** They can have a workspace on
  ours, which is awake at night and backed up. It's worth it for a LAN party, a home or a club
  room, and for people who want their data at home. So: **a small Host, for one network and
  Tailscale, decided after one day of measuring.** No relay through our server.

## What you do and see

**Nearby.** The internet goes. YAPP says so, as today, and offers one thing more:

```
 No connection to chat.example.org.  Messages wait here until it's back.
 [ Look for people nearby ]
 ───────────────────────────────────────────
 NEARBY   ● Bo    [ Call ] [ Send a file ]
          ● Eve   [ Call ] [ Send a file ]
 Only friends and people you've talked with. Others on this network can't see who you are.
```

**Host.** Settings › Host a server › **Get what's needed** (a separate download), then:

```
 HOSTING  "Friday LAN"        ● On, 6 people here            [ Stop ]
 Who can reach it   ( ) This network   ( ) This network and my Tailscale
 [ Copy invite ]    Last backup: today 03:00, on "Backup disk"
 This computer is the server. When it sleeps, everyone is offline.
```

Someone opening the invite reads this first: **"This server is Ada's computer. Ada can read
everything on it, direct messages too."**

## Goals, limits, failure

**Goals:** Nearby calls and files work with the router's internet unplugged. Hosting takes one
download and one click, with no terminal, domain or certificate to think about.

**Left out:** text messages over Nearby (the server gives messages their order, ADR-0004; they
wait in the outbox), Nearby calls for three or more (that's Host), strangers nearby, hosting on
Linux at first (there's the [guide](../self-hosting.md)), merging one workspace into a server
that has others, and public communities on someone's laptop.

**A failure if** a home computer ends up open to the internet, the network learns who is there,
or a dead laptop takes a group's history with it.

## Today

| What | Now | What it means here |
|---|---|---|
| Database | Postgres only: about 615 queries in 82 files, 66 migrations, 842 database tests. They lean on row locks (`FOR UPDATE`, about 50, and `SKIP LOCKED`) and Postgres's text search (`search.rs`) | The big fork, below |
| Calls | LiveKit, a separate program. The server won't start if it's configured but not reachable. LiveKit publishes [no macOS build][lk], only Linux and Windows | We'd build and sign it ourselves |
| Files, mail | Files in a folder (`storage.rs`). No mail is sent at all | Nothing to do |
| Encryption and names | The server does its own TLS, and refuses plain HTTP beyond this computer (`config.rs`). The app trusts only certificates the system trusts (`client-core/tls.rs`) | A home computer has no name to get a certificate for, so the app must learn to trust a key from an invite |
| Several servers | One at a time (`invite_offer.rs`). The app starts on `YAPP_SERVER` or this computer; no saved choice was found | **Joining a friend's Host means leaving your usual server.** Switching without signing out comes first |
| Direct calls | The server half is built; the app half and Send directly aren't | Nearby waits for them |
| Size | The app is 62–63 MB installed (`docs/ops/releasing.md`); about 34 MB is the *download* | 37 MB left under the 100 MB ceiling, not 60 |

## The database: bundle Postgres

| | Bundled Postgres | SQLite as a second database |
|---|---|---|
| Work now | Build, sign, start and stop it | Rewrite the queries, the locking and search, and all 66 migrations: a milestone by itself (estimate) |
| Work for ever | Ship its fixes several times a year; 18 is [supported until November 2030][pgv] | Every feature written and tested twice. A mistake in one shows up as lost messages or a wrong permission on some servers only |
| Moving to a real server | The backup we have (`pg_dump`) | A converter, to be kept right as well |
| Size | 14–17 MB (estimate) | Almost nothing |

**Picked: Postgres.** SQLite itself would cope with a group of friends (its authors say
[100,000 hits a day][sqlite] is fine); keeping two databases correct is what we can't afford.
What we lose is simplicity: three programs to start instead of one.

**What gets downloaded.** Not part of the app; fetched when asked for, through the updater's
signed manifest, like `yapp-play` (ADR-0019).

| Part | Licence | Unpacked | Source of the number |
|---|---|---|---|
| Postgres 18, trimmed | [PostgreSQL][pgl]: keep the notice | 14–17 MB | Adding up only the files we need in a [published build][pgb]. As published it's 89 MB packed for Mac, mostly LLVM, Python and language tables |
| LiveKit 1.14 | Apache-2.0 | 83 MB (Linux, arm64) | Our container image. Packed, [19–21 MB][lk] |
| `yapp-server` | Ours | 17 MB | A release build of 18 December, Mac |
| **Together** | | **about 115 MB, 30–35 MB to download** | Estimate; slice H0 measures |

In the app that would make about 180 MB, far over the ceiling.

## How friends reach a computer at home

| Way | Cost, and who pays | What's exposed | Verdict |
|---|---|---|---|
| Same network | Nothing | Anyone on that network can knock. Entry takes an invite and a sign-in | **First version** |
| Tailscale | Free for [up to 6 people, not for business][ts]. [Sharing one computer][tss] works on every plan. Each friend installs it and makes an account | Only people you shared it with | **First version** |
| Opening the router | Nothing, but it fails where the provider shares one address between homes | A home computer, to the whole internet | **Never**, and we never ask the router to do it |
| Relaying through our server | Us. A call of five is about 0.6–0.9 GB an hour; one 5 Mbit/s screen share to four is 9 GB (arithmetic, from 64–100 kbit/s a voice) | Our one box carries strangers' servers, with the abuse and the promise to keep it running | Not now |
| [iroh][iroh], a library that dials a key and relays only when it must | Its docs say about 9 in 10 connections go direct. Our own relay, or theirs [from $19 a month][irohp] | [Who talks to whom and how much][irohf], not what | The one to try if Host is loved. It would carry chat and files; **group calls don't fit** without work on LiveKit's own traffic (to verify) |

So a friend elsewhere without Tailscale can't join a Host. The invite says that.

## How Host works

- **One helper, `yapp-host`**, started by the app, starts the other three. It stops them when the
  app quits or crashes, so nothing is left running. Quitting with people on asks first.
- **Only what must be reachable is.** Postgres and LiveKit's control port stay on this computer,
  Postgres with a random password (its own default is to [trust everyone local][initdb]). The
  server and LiveKit's media (one UDP and one TCP port) listen on the chosen network's address
  and the Tailscale address, never on "all". **On another network, hosting pauses and asks.**
- **A key instead of a name.** Each Host makes a key once. The invite carries its fingerprint and
  current addresses, and the app accepts that key and nothing else for that server. Sign-ins and
  the local copy hang on the server's address today (`paths.rs`, `session.rs`); for a Host they
  hang on the key, so a new address from the router changes nothing. The invite must travel by a
  way you trust: someone who can swap it can swap the server.
- **Calls trust the same key.** LiveKit's docs say [self-signed certificates don't work][lkd]. Its
  Rust SDK lets the app bring its own connection (`livekit_net::set_ws_client`), so ours can check
  the key. **To verify first**: without it, Host has no group calls and isn't worth building.
- **Permissions are unchanged.** The host is the instance admin there is today; everything else
  goes through `authz.rs`. Capability: `host.v1`. Older apps can't read these invites and say to
  update.

**When that computer…**

| | What happens |
|---|---|
| **Sleeps** | We hold off idle sleep while people are on. Closing the lid still sleeps it ([Windows][win] says apps can't stop that; on a Mac, to verify). Others read "Ada's computer is asleep"; their messages wait in the outbox, and calls end |
| **Dies** | Restore the last backup on another computer. The key is in it, so everyone reconnects by themselves. Each restore raises a number, and apps refuse an older copy that wakes up later |
| **Loses its disk** | Whatever wasn't backed up is gone. A backup runs daily and before every update, seven kept, in a folder you pick; on the same disk, a warning stays up |
| **Needs an update** | With the app: back up, then migrate. Going back means that backup, as on our own server |
| **Is outgrown** | The backup restores on a real server, and the other way round. The Host then tells its apps "moved to https://…", signed with its key, and sign-ins move along. **The whole server only**: names, accounts and direct messages would clash with those of a server that has others, ours included |

A backup holds everyone's messages and, unlike `scripts/backup.sh`, the two-step key. So it's
encrypted with a code shown once. Lose the code and the backup is useless; the app says so.

## How Nearby works

**Nothing new carries the voice or the file.** It's the peer connection from
[fast voice](2026-12-20-fast-voice.md) and Send directly's data channel. Only the hello changes:
the same small messages (8 KB, 20 addresses at most) go straight across the network, not
through `POST /v1/calls/{id}/signal`.

1. **While online**, the app fetches a secret for each person the direct-call rule allows
   (`direct_calls::eligible`: friends or people who both wrote, no block, neither on "never").
   The server works it out from a secret of its own, the pair and the week, so there's no new
   table. It gives four weeks' worth; after a month offline, Nearby stops knowing people.
2. **Finding each other** uses the system's own service discovery (Bonjour, [Windows'][winsd],
   Avahi). A phone-book entry like that [tells the network who is there][rfc8882], so ours has a
   random name that changes, and no person, computer or version. It's announced **only after you
   press the button**, and for as long as the list is open or a call runs.
3. **Who is who.** The two apps open an encrypted connection (TLS 1.3, throwaway certificates),
   then each proves it knows a pair's secret, tied to that very connection so nobody can sit in
   between. A stranger gets random bytes and learns neither name.
4. The call or file starts. With no LiveKit underneath, **a lost path ends the call**, after ten
   seconds of trying.

**Chosen:** secrets from the server, not keys per device. **Why:** no new cryptography library,
and blocking works at once (your app drops that person's secret). **Weak spot:** whoever runs the
server could pose as someone nearby, and a stolen laptop is believed for up to four weeks.
**Look again** when end-to-end encryption brings verified device keys. We don't call it
end-to-end encrypted, and the handshake gets a security review before release.

**What the systems ask**

- **macOS** shows its [Local Network question][tn3179] at the first press, never at launch. We
  add the reason and the service name to `Info.plist`. By Apple's definition a VPN isn't a local
  network, so Tailscale shouldn't trigger it; that answers an open point in fast voice (still to
  be tried).
- **Windows** asks about its firewall when an app first listens. Someone who isn't an
  administrator [gets a block rule whatever they answer][winfw], and our installer has no
  administrator rights to prevent it. Both sides dial, so one open side is enough to say hello;
  whether the call then connects is **to verify**. Two blocked sides: the app says why.
- **School, hotel and café Wi-Fi** often keeps devices apart. Then neither feature works there,
  and no setting of ours changes it.
- **Two laptops on one cable, no router:** not at first. Fast voice leaves out the addresses they
  would use.

## Hostile people on the same network

| They try to | What holds |
|---|---|
| See who's there | Random names, sent only when you look. They can still tell that some computer uses YAPP, and how much two computers exchange |
| Pose as Bo, or as the Host | Both must prove a secret or key the network never sees |
| Listen in | TLS for the hello and the Host; WebRTC's own encryption for voice, video and files |
| Ring everyone | Unknown people can't ring at all; known ones three times a minute |
| Flood it | Few open handshakes per address, five seconds each, then dropped. A determined flood still breaks anyone's Wi-Fi |
| Guess passwords on a Host | Today's sign-in limits per address (T4); on one network each device has its own |
| Send a bad file | The same warnings as Send directly |

**The host is the one to trust most**: they can read all of it, and hold their friends' data. The
joining card says so in words. Each feature gets its row in the threat model when built.

**Accessibility:** both screens are lists and buttons with names, and "Bo is nearby" and "hosting
stopped" are read out. **Storage:** Nearby stores nothing on a server; Host uses the host's own
disk and shows how much.

## Slices

Each a day or less; sizes are estimates. **Nearby** needs fast voice 7a–8 and Send directly first.

| | Slice | Done when |
|---|---|---|
| N1 | Server: secrets for people you may reach directly, `nearby.v1` | Blocked, "never" and strangers get none, by test |
| N2 | Finding and proving, between two apps without windows | A stranger, a replay and someone in between all fail, by test; the parser is fuzzed |
| N3 | Calls over it | Two test apps talk with no server running |
| N4 | Files over it | A file resumes after a drop |
| N5 | The screen, the systems' questions, walked on a Mac and a Windows PC with the internet unplugged | Works, or says why not |
| **H0** | **One day of measuring**: Postgres trimmed, LiveKit built for Mac, a call over the key. Size, start time, memory | **Go or stop** |
| H1 | Switch servers without signing out | Useful alone, for anyone with two servers |
| H2 | Invites with a key, in the app and the protocol | The wrong key is refused, for calls too |
| H3 | `yapp-host` starts and stops the three | Killing the app leaves nothing running |
| H4 | Signed builds and the download | Installs on a clean Mac and PC |
| H5 | The Host screen: start, stop, invite, sleep, network changed | A group call on one network |
| H6 | Backup, and restore on another computer | Everyone reconnects by themselves |
| H7 | Tailscale's address; finding the Host again after its address changes | A friend elsewhere joins |
| H8 | Moving to a real server and back | Counts match, sign-ins survive |

## Decided here

- **The Host runs only while YAPP runs.** Simple, and nothing hides in the background. Weak spot:
  quitting the app stops the server. Look again if hosts ask for "always on".
- **Switching servers, not two at once.** On a Host you miss notifications from your usual server.
  Both at once is its own, bigger plan.
- **Our own trimmed Postgres, from its official source**, sorting text its built-in way, so moving
  between computers can't change the order of things or damage an index.
- **Windows and Mac first**, one version of Postgres everywhere (18, as on our server).

## Questions only the founder can answer

1. **In what order?** (a) Nearby after direct calls and Send directly, then the one-day Host
   measurement, then you decide on Host. (b) Host first. (c) Nearby only, and drop Host.
   *My pick: (a).* About 5 days for Nearby and one for measuring; the rest of Host is about 8
   more (estimates).
2. **Who can reach a computer that hosts?** (a) Only the same network, and Tailscale for friends
   elsewhere. (b) Also friends without Tailscale, relayed by us. *My pick: (a).* It costs nothing.
   (b) puts other people's servers on our box and our bill, and group calls still wouldn't work
   without more work.
3. **May Host be a separate download of about 30–35 MB (about 115 MB on disk), with Postgres and
   LiveKit built and signed by us?** The app itself doesn't grow. (a) Yes, if the one-day
   measurement goes well. (b) No, then we drop Host and make the self-hosting guide easier
   instead. *My pick: (a).* No bill, but several security updates a year to ship for as long as
   Host exists, Go added to our release builds, and one new library for encrypted backups (`age`,
   licence to be checked).

[lk]: https://github.com/livekit/livekit/releases/tag/v1.14.0
[lkd]: https://docs.livekit.io/transport/self-hosting/deployment/
[pgv]: https://www.postgresql.org/support/versioning/
[pgl]: https://www.postgresql.org/about/licence/
[pgb]: https://github.com/theseus-rs/postgresql-binaries/releases/tag/18.7.0
[initdb]: https://www.postgresql.org/docs/18/app-initdb.html
[sqlite]: https://www.sqlite.org/whentouse.html
[ts]: https://tailscale.com/pricing
[tss]: https://tailscale.com/kb/1084/sharing
[iroh]: https://www.iroh.computer/blog/v1
[irohp]: https://www.iroh.computer/pricing
[irohf]: https://docs.iroh.computer/about/faq
[win]: https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-setthreadexecutionstate
[winsd]: https://learn.microsoft.com/en-us/windows/win32/api/windns/nf-windns-dnsservicebrowse
[winfw]: https://learn.microsoft.com/en-us/windows/security/operating-system-security/network-security/windows-firewall/rules
[rfc8882]: https://www.rfc-editor.org/rfc/rfc8882.html
[tn3179]: https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy
