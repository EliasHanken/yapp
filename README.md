# YAPP

> Working codename, not a cleared brand.

A free, open-source, performance-first communication platform for desktop: talk, work, play
and build together. Self-hosted and managed instances run the same software. Native Rust
from server to pixels: an [axum](https://github.com/tokio-rs/axum) server on PostgreSQL, a
portable client core with an offline cache, and a desktop app on
[GPUI](https://www.gpui.rs).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/pictures/channel-dark.png">
  <img src="docs/pictures/channel-light.png" alt="A channel in YAPP. On the left, four communities and the channels of the one that's open. In the middle, messages from friends, and an event on Monday evening with the buttons Going and Interested. On the right, who is online, and the channel's bots.">
</picture>

**Status: pre-alpha.** We use it ourselves every day, and test builds are out for Mac, Windows
and Linux. It will have flaws: don't run it where a security flaw would hurt anyone
([SECURITY.md](SECURITY.md)). What comes next is in [the roadmap](docs/roadmap.md).

**Want to help?** [CONTRIBUTING.md](CONTRIBUTING.md) is the way in.

## Install

**Windows** (PowerShell):

```powershell
irm https://raw.githubusercontent.com/EliasHanken/yapp/main/install.ps1 | iex
```

**Mac** (Apple silicon) **and Linux** (x86-64):

```sh
curl -fsSL https://raw.githubusercontent.com/EliasHanken/yapp/main/install.sh | sh
```

Then sign in with a server address and an invite from someone on that server. Both lines
install for your user only, without an administrator, and check the download's SHA-256. The
Mac app is signed and checked by Apple; the builds for Windows aren't signed yet. You can
read the scripts first ([install.ps1](install.ps1), [install.sh](install.sh)), or take a file
from [the releases](https://github.com/EliasHanken/yapp/releases).

**To update,** run the same line again. YAPP also looks for updates by itself every six
hours and offers **Restart to update** just above your name, at the bottom of the sidebar.
You can check by hand in Settings › About and updates.

## What it looks like

| | |
|---|---|
| ![A call with six people, in dark. Three have their camera on, one is muted, and a green frame shows who is speaking. Below are the buttons for the microphone, sound, sharing your screen and leaving.](docs/pictures/call-dark.png) | ![A panel in a channel, in light: a game server that's running, who plays on it, when it was last backed up, and a chart of its memory this evening, near 3 of 4 GB.](docs/pictures/panel-light.png) |
| **A call,** in dark | **A panel:** a game server, kept up to date by a bot |
| ![A band's channel, in light: messages with replies and reactions, and a poll about which song to open with. Night Bus leads with half of the votes.](docs/pictures/poll-light.png) | ![Game night's scores in a channel, in dark: this month's ladder with Rosa first, a button to start a quiz, and today's results in a word game.](docs/pictures/scores-dark.png) |
| **A poll** among messages, in light | **Scores** from the small games in a channel |

Everyone in the pictures is made up, and the people on camera are drawn.
[How they're made](docs/pictures/README.md).

## What it does today

This is what's on `main`. Some of it is newer than the latest download:
[what each version brought](apps/desktop-gpui/assets/whats-new).

- **Chat:** channels, direct messages, threads and forums. Edit, reply, pin, save, forward,
  schedule and search. Polls, reminders, reactions, custom emoji, stickers and GIFs. Files and
  voice messages. It works offline and sends when you're back.
- **For you:** one list of what needs you, and Catch up to go through the rest.
- **Voice:** rooms you drop into and calls in direct messages, with noise suppression,
  push-to-talk, a volume for each person and a soundboard.
  Talk aside to a few people in it while the rest don't hear you.
  Share a screen, a camera or a terminal.
  A share can have its sound.
  A call goes on while the server restarts.
  On a Mac, a tile of it can float over your other apps.
  Put the tiles where you want them, or make one large with the others in a strip beside it.
  Share only the sound of a program from a Mac or a Windows PC, and whoever presses Listen hears it.
  What someone shares gets quieter while people talk.
  Everyone in the call sees who watches a screen.
- **Panels:** live pages beside a channel's chat, kept by a bot: lists, scores, charts, and logs
  you can watch as they're written. You can make your own with the AI you use, and run it from
  your computer.
- **Games:** the ones your server's admin approved, inside YAPP on a Mac with macOS 27, and in a window of their own elsewhere. A channel sees who
  plays what, and others can play too. **Chess** for two comes with the server, with clocks and moves made
  ahead.
- **Docs:** pages a community writes together, live, in Markdown: with comments, a history, and a say over who
  sees and changes each page. The server's admin turns it on.
- **People:** friends, message requests, profiles and statuses, blocking. Passkeys, two-step
  sign-in and recovery codes. Export your data or delete your account.
- **Running a place:** invites, roles of your own, its own icon, colour and banner, a welcome
  page with rules, reports, word filter, slow mode, time-outs, bans and an audit log.
- **Building on it:** bots in Rust, TypeScript or Python ([make your first](docs/guides/first-bot.md)),
  [examples to copy](examples/README.md), webhooks, cards for GitHub links, and an MCP server so
  [your own AI tools](docs/guides/ai-tools.md) can read what you allow.

## What works where

| | macOS (Apple silicon) | Windows (x86-64) | Linux (x86-64) |
|---|---|---|---|
| Download | Yes, checked by Apple | Yes, not signed yet | Yes |
| Tried by people | Every day | Yes, chat and calls, less than on macOS | **Not on a real desktop yet**; CI opens its window on X11 and Wayland |
| Sharing your screen | Yes | Yes | Built, not tried on a real desktop |
| The sound of what you share | Built, not heard on a real Mac yet; a window's needs macOS 15.2 | Built, not heard on a real PC yet; needs Windows 10 version 2004 or later | Not yet |
| Sharing only the sound of a program | Built, tried with one player but not in a real call yet; needs macOS 14.4, and not from Safari | Built, tried only with a made-up player and not in a real call yet; needs Windows 10 version 2004 or later | Not yet; listening is built, not tried in a real call yet |
| Arranging a call's tiles, and shares that get quieter while people talk | Built, not tried in a real call yet | Built, not tried in a real call yet | Built, not tried in a real call yet |
| Sending your camera | Tried with a real camera on one Mac | Built, not tried with a real camera yet | Not yet; you can watch others |
| A tile of your call over other apps | Yes; not tried yet while you share the whole screen | Not yet | Not yet |
| Sharing a terminal | Yes | Yes, tried on one Windows 11 PC | Built, not tried on a real desktop |
| Talking aside in a call | Tried with made-up sound, not with real microphones yet | Built, not tried with real microphones yet | Built, not tried with real microphones yet |
| Videos that play in the chat | Yes | Not yet; you save them and open them in another app | Not yet; you save them and open them in another app |
| Making your own panel | Yes | Yes, tried on one Windows 11 PC | Built, not tried on a real desktop |
| Games in a window of their own | Yes, on macOS 15 or newer, if your server has games | Built, not tried on a real PC yet; they turn on by themselves once their tests have passed | Not yet; you see who plays |
| Games inside YAPP, beside the chat | Yes, on macOS 27, if your server has games | Not yet; they have their own window | Not yet; you see who plays |
| Chess between two people | Built, played in two windows on one Mac; needs macOS 15 or newer | Built, not tried on a real PC yet; it comes with games there | Not yet; you see who plays |
| Docs | Yes, tried in the app on one Mac, not much used yet | Built, not tried on a real PC yet | Built, not tried on a real desktop |
| Staying on after you close the window | Yes | Yes, tried on two Windows 11 PCs | Not yet; closing it quits YAPP |
| Quick capture (a part of your screen into a message) | Yes | Not yet | Not yet |

The server runs on Linux; [your-own-server.md](docs/your-own-server.md) says how. **If you have a
Linux desktop or a Windows PC, trying YAPP there and telling us what's off is one of the most
useful things you can do** ([Linux](https://github.com/EliasHanken/yapp/issues/26),
[Windows](https://github.com/EliasHanken/yapp/issues/25)).

## Build it yourself

[docs/development.md](docs/development.md) says what to install on macOS, Windows and Linux,
and what to do when something fails. With the tools in place, it's this:

```sh
git clone https://github.com/EliasHanken/yapp.git && cd yapp
scripts/libwebrtc.sh                                        # voice library, downloaded once
docker compose -f deployment/compose.dev.yaml up -d --wait  # the database
cargo build -p yapp-server -p yapp-cli -p yapp-gpui         # slow the first time
scripts/sandbox.sh up                                       # a server of your own, and the app
```

The app opens, signed in as a demo person. On Windows, use Git Bash.

## What's in this repository

| Path | What |
|---|---|
| [`apps/`](apps) | The server, the desktop app, `yapp-cli`, the helpers for shared terminals and panels, and the window of web games |
| [`crates/`](crates) | What they share: the protocol, the client core, calls, the bot kit |
| [`examples/`](examples) | Bots and a web game to copy from |
| [`scripts/`](scripts), [`packaging/`](packaging), [`deployment/`](deployment) | Checks and the sandbox, installers, servers |
| [`benchmarks/`](benchmarks) | How fast it is, measured |
| [`docs/`](docs) | Everything written down |

[Where to look](docs/architecture.md#where-to-look) says which one to open for which change.

## Documents

- [Setting up and working on it](docs/development.md), and [contributing](CONTRIBUTING.md)
- [Your own server in a few steps](docs/your-own-server.md), or [by hand](docs/self-hosting.md)
- [The roadmap](docs/roadmap.md): what's done, now, next and later
- [How it's put together](docs/architecture.md)
- [All documents](docs/README.md), and which one is right when two disagree

## Licensing

The product (server, desktop app, CLI) is licensed under **AGPL-3.0-only**. Shared contract
crates for third-party clients and integrations (such as `domain`, `protocol`, `client-core`
and `yapp-bot`) are licensed under **Apache-2.0 OR MIT**. Each crate's `Cargo.toml` states its
license; license texts are in [`LICENSES/`](LICENSES/). See
[ADR-0001](docs/adr/0001-licensing.md).
