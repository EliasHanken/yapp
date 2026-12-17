# Roadmap

Each milestone ends with a runnable demo, test results, measurements, known limitations and
a go/no-go recommendation. We never start the next milestone automatically. The source of
truth for scope is [`AGENT.md`](../AGENT.md) §13 and §15, extended by the founder's
decisions recorded here. **This file is kept up to date with every milestone, slice and
decision** (founder 2026-12-17).

**Product position** (founder 2026-12-17): *a productivity app's calm, with Discord's fun.*
The look and flows come from apps like Linear, Notion and Superhuman: calm surfaces, keyboard
first, everything reachable in ⌘J, one Activity inbox rather than badges everywhere, side
panels and peeks rather than modals that take over, templates rather than blank pages. The
fun comes from Discord-style community life: voice rooms you drop into, GIFs, stickers and a
soundboard, games in voice, events, bots with personality. Never a copy of either one's
look. Proposed: a per-workspace tone setting, **Focus · Mixed · Play**, that turns the fun
up or down (the [roadmap review](https://claude.ai/artifact/RqmBzE6MCVMNKubS7JY5s8) has the
reasoning and the comparison with other apps).

| Stage | Deliverable and gate | Status |
|---|---|---|
| **M0** | UI comparison + Rust server/client proof: two clients exchange persisted messages, cached history scrolling, reconnect without duplicates, basic permission isolation; documented benchmarks and cross-platform evidence; UI choice in ADR. | **Done** — [plan](plans/2026-12-13-m0.md), [report](reports/m0.md). Founder go 2026-12-13; UI: **GPUI** ([ADR-0008](adr/0008-desktop-ui-framework.md)) |
| M1 | Private chat alpha: accounts, sessions, workspaces, roles, channels, DMs, read state, cache/outbox, attachments, search, basic moderation; documented self-hosting and restore test. [Plan](plans/2026-12-13-m1.md). | **Done except slice 11** ([report](reports/m1.md)): everything in the plan works; the by-hand Windows and Linux checks (#25, #26) are still open |
| M1+ | **Our own dev server: building YAPP in YAPP** (founder 2026-12-14). One small server running the latest `main` with TLS, invite-only, backed up and restore-tested, that the team uses for its own chat and DMs, then voice (M2a) and boards (M4); a "YAPP Dev" desktop build points at it. Doubles as staging. Gate: the M1 go, the threat model reviewed for an internet-facing server, and the founder's approval of the hosting cost (about €5–10 a month). Separate staging and production, signed builds and dev/beta/stable app channels wait for real users. | **Running, Tailscale-only** (2026-12-15): the team's server runs on the founder's Mac, reached only over the founder's tailnet (`tailscale serve`, never public), with voice. A public VPS with TLS waits on the threat-model review (#10) |
| M1.5 | Expression: reactions, workspace custom emoji, sticker packs, inline animated images (GIF/WebP/APNG), GIF picker. **Nobody should have to find a GIF online and paste a link** (founder 2026-12-13). One picker, one search box across emoji, GIFs and stickers, with tabs to narrow it: <br>• **GIFs:** search, trending and categories from a GIF library, plus favorites and recents. Sending one shares it, not a re-upload. <br>• **Context-aware suggestions:** offer GIFs, emoji and stickers matching what you're typing (and, opt-in, the last few messages). Matching runs on the device where possible. Only a short search query reaches the provider, through our server, never the conversation. <br>• **Emoji:** search by name and keyword, skin tones, recents, `:shortcode:` autocomplete in the composer, workspace custom emoji. <br>• **Stickers:** workspace packs and personal ones, made from an image you upload. <br>• **Reactions** use the same picker. <br>**Provider:** Tenor's API was shut down by Google on 30 June 2026 (no new keys since January 2026), so the candidates are Klipy and GIPHY. Check their terms, keys, ads and attribution rules before choosing. Note: copying a GIF in a web browser puts only a still frame (PNG) on the clipboard, so pasted GIFs don't animate. The picker is the real fix. A GIF search provider is called through our server, never from the client, so users' IPs and queries are not handed to a third party. The provider and its terms are checked before adoption, with a self-hostable fallback (workspace and personal GIF collections) so a server works without any third party. | **Done** ([plan](plans/2026-12-14-m1.5.md)): reactions, emoji picker and `:shortcode:`s, workspace custom emoji, animated GIF and WebP, stickers, suggestions, and GIF search through our server (Klipy) with favorites and recents |
| M2a | Voice alpha: WebRTC rooms, push-to-talk, devices, mute/deafen, diagnostics; multi-user and impaired-network tests. Clean audio is part of the basics: noise suppression, echo cancellation, automatic gain. | **Done** ([plan](plans/2026-12-14-m2a.md)): voice channels and DM calls on LiveKit, devices, mute and deafen, diagnostics, sounds, multi-user and bad-network tests, and ML noise suppression (DeepFilterNet3: Off, Standard, Strong). The first call across machines (Mac and Windows over Tailscale) worked on 2026-12-15. Clarity and keyboard-click work continues |
| M2a+ | Mic cleanup and presets, after voice works (founder 2026-12-13): stronger noise suppression that filters out background noise (keyboard, fans, room), adjustable strength, and presets such as quiet room, noisy room and music, with an EQ inside them. All processed locally; a monitor so you hear the result. Not voice changers. Never blocks M2a. | **Partly done**: adjustable ML noise suppression shipped with M2a; presets with an EQ come later ([design note](design/voice-settings.md)) |
| M2a+ | Peer-to-peer file transfer (founder idea 2026-12-13): send a file straight from your device to the other person's, encrypted, never stored on the server, so there's no server size limit and nothing lingers. Both must be online; it reuses voice's WebRTC connection setup (STUN, and a TURN relay when a direct path fails, the relay seeing only encrypted bytes). Server-stored attachments (M1 slice 7) stay the default for everything that should still be there later. | Idea |
| Chat+ | **Threads** (founder 2026-12-15): replies under a message, in a side panel, with their own drafts, unread counts and catch-up after a reconnect. [Plan](plans/2026-12-15-threads.md), [ADR-0015](adr/0015-threads.md). | **Slices 1–3 merged** (#79, #82, #83). Slices 4–8 next, before M4 (founder 2026-12-17), then **forum channels** (a channel where every post is a thread, with a title and tags) |
| Chat+ | **System notifications** for messages, mentions and calls: one banner per burst, clicking it opens the conversation, quiet while you're looking or in Do Not Disturb. | **Merged** (#77) |
| Research | Our own SFU in Rust on str0m (founder 2026-12-14): one binary for self-hosters, permissions enforced where the media flows, deterministic impaired-network tests, forwarding tuned to voice and screen share. Runs alongside the milestones; replaces LiveKit only if it wins side by side. [Write-up](research/own-sfu.md). | Idea |
| M2b | Native screen sharing: window/display selection, receiver, stop controls, adaptive 1080p/60 target, platform capability reporting. Then camera video in voice channels on the same media stack (AGENT.md: camera must not block the share slice). | **Done, founder go 2026-12-17** after testing by hand ([plan](plans/2026-12-15-m2b.md), [report](reports/m2b.md)): share a window or the whole screen (macOS system picker, our own picker on Windows and Linux), the "You're sharing" bar, on-demand watching with Enlarge, Settings → Sharing; tests through a real LiveKit including a bad network; [measurements](benchmarks/share.md) (1080p60 at about 22 ms capture-to-display with generated frames). Shared both ways between macOS and Windows over the dev server on 2026-12-15/16. Your own share as a tile, drawn from what you capture (#113; not on a whole screen on Windows and Linux, which would show itself). Open: a Linux desktop run (#26), system audio and cameras later |
| M3 | Extensibility foundation: scoped bot installs, versioned events, declarative widget, package manifest, permission and quota tests. [Plan](plans/2026-12-15-m3.md), [ADR-0016](adr/0016-extensions.md). | **Slices 0–9 merged**: manifests and installs, the bot gateway and events, commands, buttons and forms, widgets, the Rust SDK, CLI and demo bot (/roll, /standup) with a TypeScript example (#192), the Apps page and Bot badge (#195), security and load tests (#197); apps in the member panel with an app card for everyone (#201). **Slice 10** (the founder and Markus install the demo bot on the shared server) and the report are left |
| M3+ | **Custom bots anyone can code** (founder 2026-12-17): a Developer page in the app (create an app, get its token once, add it to a test server, see deliveries and errors), starter templates in Rust, TypeScript and Python (`yapp app new --template`), a local test mode that replays events. Later: we run small bots in a WASM sandbox (M7) so nobody needs their own server. | Planned |
| **Beta** | **Community beta** (founder 2026-12-17, before M4): strangers can join and stay. A public server with TLS (#10: threat-model review first; the hosting cost of about €5–10 a month needs the founder's yes); signed builds (Apple notarization with the founder's existing developer account, Windows signing) and an **auto-updater** with stable and beta channels; invite links that work for someone new (download, sign up, land in the right channel); moderation for strangers (word filter, slow mode, raid lockdown, report queue, audit-log view); server templates and a welcome/rules page; account export and deletion; opt-in crash reports; a "What's new" panel. | Planned, next after M3 and threads |
| M4 | **Events first, then the full calendar** (reshaped 2026-12-17). Slice 1: events in a channel, one-off and weekly, Interested/Going, a reminder, and Join opening the linked voice channel at the start time. Slice 2: a personal iCal feed so events show in Google and Apple Calendar. Then AGENT.md's calendar: recurrence and exceptions, DST tests, personal calendars, meeting links, workspace templates. Notion Calendar's touches: Join at the right moment, a time-zone overlay, sharing free time. | Not started |
| **Connect** | Brought forward from M8/M9 (founder 2026-12-17): **incoming webhooks** (a secret URL per channel that GitHub and others post to, rate limited, shown as an app) and a **YAPP MCP server** for AI tools (read-only first: search messages you can read, list channels and events; posting needs approval). Both reuse M3's scopes, audit log and kill switch. AI stays optional. | Planned |
| **E2EE** | **End-to-end encryption** (founder 2026-12-17: "definitely"), its own threat-modelled milestone as AGENT.md §11 requires. Phase 1: encrypted DM and group calls through LiveKit's E2EE (frame keys never on the server). Phase 2: encrypted DMs and group DMs on MLS (IETF RFC 9420) with a reviewed library such as OpenMLS; no home-made crypto. Device verification, adding devices, key backup and recovery. An ADR states the trade-offs (server search, bots and AI can't read encrypted conversations; moderation through reports). **No "encrypted" claim before an independent review.** | Planned |
| **Mobile** | **Phone companion** (founder 2026-12-17; AGENT.md said desktop only): read, reply, push notifications (no message content in the push) and join voice, with native SwiftUI and Compose front ends on our Rust client-core. A spec now; building starts after the beta. | Spec next |
| M5 | Studio custom-page vertical slice (leaderboard or event dashboard). **Templates first**: a welcome and rules page (onboarding: pick your roles and channels), an event page, a leaderboard, a poll results board, server stats. Figma's lessons for co-editing later: live cursors, Follow mode, plugins in a sandbox. | Not started |
| M6 | Play vertical slice: isolated 2D runtime, authoritative multiplayer Pong. A short guide so games written in Rust (Bevy, macroquad) compile to our WASM interface; then two first-party games people play in voice (a drawing and guessing game, a turn-based board game). | Not started |
| M7 | Shared Library and collaborative Studio. Run it like Raycast's store: open review, clear guidelines, the permission diff shown on every update. | Not started |
| M8 | Connectors and workflows, **template-first** like Slack's Workflow Builder ("welcome new members", "weekly stand-up") before any node editor. | Not started |
| M9 | Optional AI + MCP. Slack's rule, which matches ours: admins turn it on, it sees only what the user can see, never a hidden call. "Catch me up" on unread is the first feature; a local model is an option. | Not started |
| M10 | Expand video, productivity, visual scripting, richer games by adoption. | Not started |
| Later | Mobile, federation, private E2EE, 3D worlds, multi-region, commercial hosting — each a separate spec. | — |

## Ideas to build, borrowed from the best apps (founder 2026-12-17: "we should have all these")

Each is our own take, never a copy. S = a day or two, M = a slice, L = a milestone. "When"
is the stage above it belongs to.

| From | Idea | In YAPP | When | Cost |
|---|---|---|---|---|
| Superhuman | Every action under 100 ms; hints toward the shortcut when you use the mouse | A 100 ms budget in benchmarks; "Press E to edit" after the third mouse edit | Now | S |
| Superhuman | Remind me if there's no reply; Undo Send | "Remind me" on any message (on scheduled messages); a 5–10 s undo after Send | Beta | S |
| Superhuman | Split inbox, what matters first | One **Activity** inbox: mentions, replies, followed threads, reminders | Threads | M |
| Linear | Instant, optimistic, offline-first sync | Already our outbox and cache; the rule for every new feature | Always | — |
| Linear | An in-app changelog people read | "What's new" after each update, a GIF per feature | Beta | S |
| Notion | Templates gallery; `/` inserts anything | Server templates; Studio templates; `/` already lists commands | Beta, M5 | M |
| Notion Calendar | Join at start time; time-zone overlay; share free time | Events: Join opens voice; times in your zone, the host's on hover | M4 | M |
| Raycast | A reviewed extension store from one public repo | The Library's model: open review, permission diff on updates | M7 | L |
| Figma | Multiplayer cursors; Follow mode; sandboxed plugins | Follow the sharer in a screen share; Studio co-editing; plugin isolation | M2b+, M5 | M |
| Arc | Peek a link without leaving | A link peek popover (through the safe-link check) | Beta | S |
| Obsidian | Local-first; restricted mode until you trust plugins | Apps off until an admin approves (already so); export everything to Markdown | Beta | S |
| Loom | Record your screen and send it as a message | "Record a clip" from the share pipeline: consent first, stored like an attachment | After M4 | M |
| Telegram | Voice messages with waveform and transcription; small install; synced drafts | Voice messages; keep the app small (63 MB now, target 40–60 MB); drafts synced with mobile | Beta, Mobile | M |
| Zulip | A topic on every conversation, calm catch-up | Forum channels plus "Mark topic read" | Threads | M |
| Slack | Huddle in its own window; workflows from templates; AI that respects permissions | Pop a call out into its own window; template-first workflows; permission-bound AI | M2a+, M8, M9 | M |
| Discord | Soundboard, stage events, onboarding questions, AutoMod | Soundboard and stage mode; onboarding through the welcome page; word filter | Beta, M5 | M |
| Things 3 | Calm, purposeful motion | Motion pass #59, all off under reduced motion | Now | S |
| — | Forward a message; stickers and GIF favourites that follow you between servers | Small gaps rivals already fill | Beta | S |
| YAPP | **Focus · Mixed · Play** tone setting per workspace (proposed) | Focus hides the soundboard, stops GIF autoplay, opens on the inbox; Play opens on voice rooms | Beta | S–M |

Order of the first ten, by value for cost: auto-updater and signed builds; finishing
threads; a public server with invites; events with voice Join; moderation for strangers;
incoming webhooks; the Activity inbox; Undo Send and Remind me; voice messages; What's new.

## M0 working decisions (2026-12-13)

- Licensing: AGPL-3.0-only product, Apache-2.0 OR MIT shared contracts ([ADR-0001](adr/0001-licensing.md)).
- UI comparison: GPUI and Tauri + React each built the same workload, timeboxed. Founder chose GPUI on 2026-12-13; the Tauri code is kept at tag `m0` (the end of M0).
- Cross-platform evidence: produced by running the scripts in `scripts/xplat/` on the
  founder's own Windows and Linux machines.
- **Changed 2026-12-13 (M1):** hosted CI on GitHub Actions for Windows and Linux
  (`.github/workflows/ci.yml`: fmt, clippy, cargo deny, tests with Postgres). macOS stays
  local (`scripts/check.sh`) because its runner minutes cost 10x. The xplat scripts remain
  for benchmarks and the manual checks CI cannot do (IME, screen reader, real GPUs).
- Checkpoint: plan and ADR candidates are reviewed before implementation begins.

## Later: business model (founder 2026-12-13)

**Open core** ([ADR-0001](adr/0001-licensing.md) amendment): the core is AGPL and complete
for self-hosters; hosted-service parts (billing, shop, anti-abuse, scaling) may be closed.
The principle: **pay for what costs us something, never for an artificial lock.** Starts
when official hosting launches; nothing here is built in M1.

1. **Community plans** (main revenue): a workspace on our hosting picks a plan sized to
   what it uses: storage and upload size, how long history and files are kept, voice and
   video capacity, **HD/60 fps screen share for groups** (real server bandwidth).
   Self-hosted servers are unlimited. One-to-one calls and shares go peer-to-peer, cost us
   nothing, and stay HD for everyone.
2. **Supporter plan** (personal, cosmetic, around $3–5 a month): avatar borders, animated
   profile effects, profile backgrounds, themes, a supporter badge. **Your look travels
   with you**: a signed entitlement that any YAPP server can choose to honour, self-hosted
   ones included. Cosmetics come from a vetted catalog the app renders, never arbitrary
   uploaded shader code.
3. **Creator marketplace** (after extensions, M3+): themes, sticker packs, cosmetics,
   bots and games made by the community; creators keep most of the revenue (around
   80–85%). AGENT.md keeps payments out of early milestones.
4. **Services for self-hosters**: encrypted off-site backups, voice/video relay (TURN),
   uptime monitoring, one-click updates.
5. **Organisations**: SSO, audit logs, retention controls, support agreements, dedicated
   deployments.

**Never:** ads, selling data, degraded voice quality, paywalled privacy or security, or
anything closed that's needed to talk, work or play.

