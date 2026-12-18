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

## Where we are, and what's next (updated 2026-12-18)

**The big picture.** The foundation is built: chat, threads, expression (GIFs, emoji,
stickers), voice, screen share and the extension platform (bots, commands, widgets) all
work and are merged (M0–M3). We're now in the **Community beta**, the step that lets
people outside the team install YAPP, keep it updated, join from a link and be safe there.
After the beta, the order is: connect YAPP to other tools, events, encryption, then
Studio, phones and games.

The beta has **two gates**, so friends can test long before strangers arrive:

| Gate | What it means | Needs | When (estimate) |
|---|---|---|---|
| **Friends beta** (closed) | Friends install a signed YAPP, get updates on their own, join from an invite link, and a moderator can act on a report | Slices 0–4 and 5a below, the single-instance hand-over, and the founder's steps | Code about **20–21 December**; then the founder's steps and half a day to deploy and smoke-test |
| **Community soft launch** (strangers) | A capped wave of strangers for 2–4 weeks | Also slices 5b–10: the peace-keeping tools, templates and welcome page, export and delete, crash reports, What's new / Undo Send / Remind me / Forward, measurements on the box | About **early January**, at today's pace, with three agents in parallel |

### Community beta, slice by slice ([plan](plans/2026-12-17-beta.md), lands with #211)

| | # | Slice | Status |
|---|---|---|---|
| ✅ | 0 | Threat-model review for a public server, ADR-0017, Settings › About | Merged (#214) |
| ✅ | 1 | The Hetzner server as reviewable files (provision, deploy, backups, playbook) | Merged (#215). **Founder:** buy the server, `hcloud context create yapp`, domain |
| ✅ | 2 | Signed builds: notarized macOS, Windows and Linux releases, size gate | Merged (#222). **Founder:** `notarytool` credentials |
| 🟡 | 3 | Auto-updater, stable and beta | Manifests, the check, the download merged (#231–#233); swap-in (#234), Settings › About with Restart (#235), signing and publishing (#236) in review. **Founder:** the update signing keys |
| 🟡 | 4 | Invite links that work for a newcomer | Sign-up links merged (#239, #242); the invite page (#244), recovery codes (#247), `yapp://` links (#250) in review; the single-instance hand-over (a link opens the running app on Windows and Linux) next |
| 🔨 | 5a | Report and review (moderator role, report queue, audit-log filters) | Server half built, PR today; the app half next |
| ⬜ | 5b | Keep the peace: word filter, slow mode, time-outs, raid lockdown | After 5a |
| ⬜ | 6 | Templates and the welcome/rules page | Not started |
| ⬜ | 7 | Export and delete your account | Not started |
| ⬜ | 8 | Opt-in crash reports | Not started |
| 🔨 | 9 | What's new, Undo Send, Remind me, Forward | Undo Send merged; Forward, Remind me and What's new in review, each its own PR |
| ⬜ | 10 | Measure on the box, rehearse a restore, the founder's walk | After 1–9 |
| ⬜ | 11 | Soft launch (founder: the go, moderators, the first link) | Last |

**Also in flight:** threads slice 8, screen-reader names and focus (#243), and moving
through messages by keyboard (#245); forum channels' app half (1b, after #245; the server
half merged in #248); code blocks that render, with one smart Code action (#252); Emoji 16
and 17 on Windows (#240); Tayo's image zoom (#219) and person menu (#220), to review.

**Left from M3:** slice 10 (the founder and Markus install the demo bot on the shared
server and someone on another computer runs `/roll` and `/standup`) and the report (#211).

### After the beta, in order

Rough sizes (S = a day or two, M = a slice, L = a milestone); dates follow once the beta's
real pace is known.

| | What | Why this place | Size |
|---|---|---|---|
| 1 | **Soft launch and its fixes** | Two to four weeks with real people; their reports reorder everything below | runs alongside |
| 2 | **Connect and the Developer page**: incoming webhooks, the Developer page and bot templates (M3+), then a read-only YAPP MCP server | Custom bots already work (M3's SDKs and CLI); this makes them easy for anyone. Reuses M3's scopes and audit log | M + M + M |
| 3 | **App panels**: a bot owns a live page in a channel (see Build anything inside YAPP) | Dashboards for a home, a server, a game: the declarative widgets we have, grown into a page. Small, and safe by design | M |
| 4 | **M4 slice 1–2**: events with voice Join, then an iCal feed | Communities run on events; Join opens the voice room at the start time | M + S |
| 5 | **YAPP Play, brought forward** (from M6): the sandboxed runtime, a first game, a Rust SDK | The founder's call (2026-12-18): people coding games and apps for YAPP is the fun that makes it ours. See Build anything inside YAPP | L |
| 6 | **The Activity inbox** and **voice messages** | The two biggest "calm" and "fun" gaps left from the ideas list | M + M |
| 7 | **Share, together** stages 1–2, and **send a file directly** | Both ride on WebRTC data channels | M + M + M |
| 8 | **E2EE**: encrypted calls (LiveKit E2EE), then DMs on MLS | Its own threat-modelled milestone; no "encrypted" claim before an outside review | L |
| 9 | **M5 Studio templates**, then **Mobile** | Welcome, event and leaderboard pages; phones after the desktop settles (founder 2026-12-17) | L + L |
| 10 | M7 Library, M8 workflows, M9 optional AI, M10 | As before | L each |

Items 3, 5 and 7 moved up on 2026-12-18, with the founder's yes; E2EE moved from 6th to
8th as a result. The Play spec (sandbox, SDK, first game) is written during the beta so
building can start right after it.

### Founder steps before the friends beta

1. Make the two update signing keys on the Mac (about 10 minutes, guided).
2. `notarytool store-credentials` for notarized macOS builds (the Developer ID
   certificate is already in the keychain).
3. Buy the Hetzner server and a domain, then `hcloud context create yapp`.
4. Set the three repository variables the release workflow names.

## Stages

| Stage | Deliverable and gate | Status |
|---|---|---|
| **M0** | UI comparison + Rust server/client proof: two clients exchange persisted messages, cached history scrolling, reconnect without duplicates, basic permission isolation; documented benchmarks and cross-platform evidence; UI choice in ADR. | **Done** — [plan](plans/2026-12-13-m0.md), [report](reports/m0.md). Founder go 2026-12-13; UI: **GPUI** ([ADR-0008](adr/0008-desktop-ui-framework.md)) |
| M1 | Private chat alpha: accounts, sessions, workspaces, roles, channels, DMs, read state, cache/outbox, attachments, search, basic moderation; documented self-hosting and restore test. [Plan](plans/2026-12-13-m1.md). | **Done except slice 11** ([report](reports/m1.md)): everything in the plan works; the by-hand Windows and Linux checks (#25, #26) are still open |
| M1+ | **Our own dev server: building YAPP in YAPP** (founder 2026-12-14). One small server running the latest `main` with TLS, invite-only, backed up and restore-tested, that the team uses for its own chat and DMs, then voice (M2a) and boards (M4); a "YAPP Dev" desktop build points at it. Doubles as staging. Gate: the M1 go, the threat model reviewed for an internet-facing server, and the founder's approval of the hosting cost (about €5–10 a month). Separate staging and production, signed builds and dev/beta/stable app channels wait for real users. | **Running, Tailscale-only** (2026-12-15): the team's server runs on the founder's Mac, reached only over the founder's tailnet (`tailscale serve`, never public), with voice. A public VPS with TLS waits on the threat-model review (#10) |
| M1.5 | Expression: reactions, workspace custom emoji, sticker packs, inline animated images (GIF/WebP/APNG), GIF picker. **Nobody should have to find a GIF online and paste a link** (founder 2026-12-13). One picker, one search box across emoji, GIFs and stickers, with tabs to narrow it: <br>• **GIFs:** search, trending and categories from a GIF library, plus favorites and recents. Sending one shares it, not a re-upload. <br>• **Context-aware suggestions:** offer GIFs, emoji and stickers matching what you're typing (and, opt-in, the last few messages). Matching runs on the device where possible. Only a short search query reaches the provider, through our server, never the conversation. <br>• **Emoji:** search by name and keyword, skin tones, recents, `:shortcode:` autocomplete in the composer, workspace custom emoji. <br>• **Stickers:** workspace packs and personal ones, made from an image you upload. <br>• **Reactions** use the same picker. <br>**Provider:** Tenor's API was shut down by Google on 30 June 2026 (no new keys since January 2026), so the candidates are Klipy and GIPHY. Check their terms, keys, ads and attribution rules before choosing. Note: copying a GIF in a web browser puts only a still frame (PNG) on the clipboard, so pasted GIFs don't animate. The picker is the real fix. A GIF search provider is called through our server, never from the client, so users' IPs and queries are not handed to a third party. The provider and its terms are checked before adoption, with a self-hostable fallback (workspace and personal GIF collections) so a server works without any third party. | **Done** ([plan](plans/2026-12-14-m1.5.md)): reactions, emoji picker and `:shortcode:`s, workspace custom emoji, animated GIF and WebP, stickers, suggestions, and GIF search through our server (Klipy) with favorites and recents |
| M2a | Voice alpha: WebRTC rooms, push-to-talk, devices, mute/deafen, diagnostics; multi-user and impaired-network tests. Clean audio is part of the basics: noise suppression, echo cancellation, automatic gain. | **Done** ([plan](plans/2026-12-14-m2a.md)): voice channels and DM calls on LiveKit, devices, mute and deafen, diagnostics, sounds, multi-user and bad-network tests, and ML noise suppression (DeepFilterNet3: Off, Standard, Strong). The first call across machines (Mac and Windows over Tailscale) worked on 2026-12-15. Clarity and keyboard-click work continues |
| M2a+ | Mic cleanup and presets, after voice works (founder 2026-12-13): stronger noise suppression that filters out background noise (keyboard, fans, room), adjustable strength, and presets such as quiet room, noisy room and music, with an EQ inside them. All processed locally; a monitor so you hear the result. Not voice changers. Never blocks M2a. | **Partly done**: adjustable ML noise suppression shipped with M2a; presets with an EQ come later ([design note](design/voice-settings.md)) |
| M2a+ | Peer-to-peer file transfer (founder idea 2026-12-13): send a file straight from your device to the other person's, encrypted, never stored on the server, so there's no server size limit and nothing lingers. Both must be online; it reuses voice's WebRTC connection setup (STUN, and a TURN relay when a direct path fails, the relay seeing only encrypted bytes). Server-stored attachments (M1 slice 7) stay the default for everything that should still be there later. | Planned: "Send a file directly", after the beta (see below) |
| Chat+ | **Threads** (founder 2026-12-15): replies under a message, in a side panel, with their own drafts, unread counts and catch-up after a reconnect. [Plan](plans/2026-12-15-threads.md), [ADR-0015](adr/0015-threads.md). | **Slices 1–7 merged** (#79, #82, #83, #210, #213, #218, #221, #230, #237): replies in a side panel, also send to the channel, following with unread and a Threads list, keyboard access, deleted roots kept. Slice 8 (#243) and moving through messages by keyboard (#245) in review. **Forum channels**: the server half merged (#248), the app half next |
| Chat+ | **System notifications** for messages, mentions and calls: one banner per burst, clicking it opens the conversation, quiet while you're looking or in Do Not Disturb. | **Merged** (#77) |
| Research | Our own SFU in Rust on str0m (founder 2026-12-14): one binary for self-hosters, permissions enforced where the media flows, deterministic impaired-network tests, forwarding tuned to voice and screen share. Runs alongside the milestones; replaces LiveKit only if it wins side by side. [Write-up](research/own-sfu.md). | Idea |
| M2b | Native screen sharing: window/display selection, receiver, stop controls, adaptive 1080p/60 target, platform capability reporting. Then camera video in voice channels on the same media stack (AGENT.md: camera must not block the share slice). | **Done, founder go 2026-12-17** after testing by hand ([plan](plans/2026-12-15-m2b.md), [report](reports/m2b.md)): share a window or the whole screen (macOS system picker, our own picker on Windows and Linux), the "You're sharing" bar, on-demand watching with Enlarge, Settings → Sharing; tests through a real LiveKit including a bad network; [measurements](benchmarks/share.md) (1080p60 at about 22 ms capture-to-display with generated frames). Shared both ways between macOS and Windows over the dev server on 2026-12-15/16. Your own share as a tile, drawn from what you capture (#113; not on a whole screen on Windows and Linux, which would show itself). Open: a Linux desktop run (#26), system audio and cameras later |
| M3 | Extensibility foundation: scoped bot installs, versioned events, declarative widget, package manifest, permission and quota tests. [Plan](plans/2026-12-15-m3.md), [ADR-0016](adr/0016-extensions.md). | **Slices 0–9 and 11 merged**: manifests and installs, the bot gateway and events, commands, buttons and forms, widgets, the Rust SDK, CLI and demo bot (/roll, /standup, /remind) with a TypeScript example, the Apps page and Bot badge, security and load tests, apps in the member panel, and the new composer with typed command options and replies that update in place. **Left:** slice 10 (the demo bot on the shared server, used from another computer) and the report (#211) |
| M3+ | **Custom bots anyone can code** (founder 2026-12-17): a Developer page in the app (create an app, get its token once, add it to a test server, see deliveries and errors), starter templates in Rust, TypeScript and Python (`yapp app new --template`), a local test mode that replays events. Later: we run small bots in a WASM sandbox (M7) so nobody needs their own server. | Planned |
| **Beta** | **Community beta** (founder 2026-12-17, before M4): strangers can join and stay. A public server with TLS (#10: threat-model review first) on **one Hetzner Cloud server** (founder 2026-12-17 approved about $5–10 a month; see the decision log), run from the `hcloud` CLI; signed builds (Apple notarization with the founder's existing developer account, Windows signing) and an **auto-updater** with stable and beta channels; invite links that work for someone new (download, sign up, land in the right channel); moderation for strangers (word filter, slow mode, raid lockdown, report queue, audit-log view); server templates and a welcome/rules page; account export and deletion; opt-in crash reports; a "What's new" panel. | **In progress**: slices 0–2 merged, 3–5a in review or being built; see the table at the top |
| M4 | **Events first, then the full calendar** (reshaped 2026-12-17). Slice 1: events in a channel, one-off and weekly, Interested/Going, a reminder, and Join opening the linked voice channel at the start time. Slice 2: a personal iCal feed so events show in Google and Apple Calendar. Then AGENT.md's calendar: recurrence and exceptions, DST tests, personal calendars, meeting links, workspace templates. Notion Calendar's touches: Join at the right moment, a time-zone overlay, sharing free time. | Not started |
| **Connect** | Brought forward from M8/M9 (founder 2026-12-17): **incoming webhooks** (a secret URL per channel that GitHub and others post to, rate limited, shown as an app) and a **YAPP MCP server** for AI tools (read-only first: search messages you can read, list channels and events; posting needs approval). Both reuse M3's scopes, audit log and kill switch. AI stays optional. | Planned |
| **E2EE** | **End-to-end encryption** (founder 2026-12-17: "definitely"), its own threat-modelled milestone as AGENT.md §11 requires. Phase 1: encrypted DM and group calls through LiveKit's E2EE (frame keys never on the server). Phase 2: encrypted DMs and group DMs on MLS (IETF RFC 9420) with a reviewed library such as OpenMLS; no home-made crypto. Device verification, adding devices, key backup and recovery. An ADR states the trade-offs (server search, bots and AI can't read encrypted conversations; moderation through reports). **No "encrypted" claim before an independent review.** | Planned |
| M5 | Studio custom-page vertical slice (leaderboard or event dashboard). **Templates first**: a welcome and rules page (onboarding: pick your roles and channels), an event page, a leaderboard, a poll results board, server stats. Figma's lessons for co-editing later: live cursors, Follow mode, plugins in a sandbox. | Not started |
| **Mobile** | **Phone companion**, after the desktop app is finished and stable (founder 2026-12-17: "finish this off then mobile later", so we don't maintain two front ends while the app still changes a lot). Read, reply, push notifications (no message content in the push) and join voice, with native SwiftUI and Compose front ends on our Rust client-core. Until then the only rule: client-core stays free of desktop-only code, so the phone can reuse it. | Later, after M5 at the earliest |
| M6 | Play vertical slice: isolated 2D runtime, authoritative multiplayer Pong. A short guide so games written in Rust (Bevy, macroquad) compile to our WASM interface; then two first-party games people play in voice (a drawing and guessing game, a turn-based board game). | Not started |
| M7 | Shared Library and collaborative Studio. Run it like Raycast's store: open review, clear guidelines, the permission diff shown on every update. | Not started |
| M8 | Connectors and workflows, **template-first** like Slack's Workflow Builder ("welcome new members", "weekly stand-up") before any node editor. | Not started |
| M9 | Optional AI + MCP. Slack's rule, which matches ours: admins turn it on, it sees only what the user can see, never a hidden call. "Catch me up" on unread is the first feature; a local model is an option. | Not started |
| M10 | Expand video, productivity, visual scripting, richer games by adoption. | Not started |
| Later | Federation, private E2EE, 3D worlds, multi-region, commercial hosting — each a separate spec. | — |

## Decision log

The founder lets me pick the recommended option at each fork (2026-12-17), as long as every choice is written down here with why, what could go wrong, and when to look again. A better path, once seen, is raised with its cost. Money, accounts, public posts and security claims still need the founder's yes.

| Decision | Chosen | Why | Self-critique: what could be better or go wrong | Revisit when |
|---|---|---|---|---|
| Play before E2EE (founder 2026-12-18) | After the beta: Connect and the Developer page, app panels, events, then **Play** (WASM sandbox, Rust SDK, a first game), and E2EE after the inbox and Share, together | People building games and apps inside YAPP is what makes it ours and brings people back; app panels and Play share the developer story | Encrypted calls and DMs come later, which some privacy-minded beta users will ask for; Play is a big platform promise we can't easily break once others build on it, so its spec must be careful | If the soft launch's users ask for encryption more than for games, or the Play spec finds the sandbox too costly |
| Two beta gates (2026-12-18) | A closed **friends beta** after slices 0–4 and 5a; the **community soft launch** after slices 5b–10 | Friends can test updates, invites and reports days earlier, and their findings shape 5b–9 before strangers arrive | Friends forgive what strangers won't, so the friends beta can make the app look readier than it is; moderation without slow mode or lockdown is fine among friends but not in public | When the friends beta has run a week, or before the first link to strangers |
| Mobile timing | After the desktop app is finished and stable (after M5 at the earliest) | One front end to change while the design still moves; the founder's call | Beta users will want phone notifications, and some may drift away without them. A cheap bridge would be an email digest of mentions. client-core must stay portable or the phone gets expensive later | Beta feedback ranks "phone" as the top ask, or M5 is done |
| Beta hosting | One **Hetzner Cloud** server (CX23: 2 vCPU, 4 GB, 20 TB traffic, about €6 a month; the ARM CAX11 if the CX23 is sold out), in the EU, run from the `hcloud` CLI. Postgres and LiveKit on the same box, nightly encrypted backups to separate storage, SSH only over Tailscale | Cheapest box with enough memory for the server, Postgres and LiveKit; lots of included traffic for voice and screen share; a complete CLI; plain VMs with UDP, which LiveKit needs (app platforms like Fly.io handle UDP media awkwardly) | One box is one point of failure. Screen share with many viewers will saturate 2 shared vCPUs. Hetzner raised prices in 2026 and its cheapest plans sell out. DigitalOcean (`doctl`) is the fallback, at roughly 2× the price for the same memory | Calls stutter, or more than about 30 people are active at once: move LiveKit to its own box |
| Beta before M4 | Community beta right after M3 and threads | Real people find real problems; the auto-updater and signed builds make every later release cheaper | It delays features friends would enjoy (events). Opening to strangers early raises the moderation and security load | Beta has run for 2–4 weeks |
| Threads before beta | Finish threads slices 4–8, then forum channels | Threads are half-built; strangers in busy channels need them | Forum channels could wait until after the beta to ship it sooner | If threads 4–8 take more than a week |
| Connect before E2EE | Webhooks and an MCP server first | Cheap, useful from day one (GitHub, AI tools) | MCP hands workspace data to AI tools: it must be read-only, opt-in per workspace, and see only what the user can see. Done wrong it is a leak | Before Connect starts: a threat-model review |
| E2EE order | Encrypted calls first (LiveKit E2EE), then encrypted DMs (MLS) | Calls are the cheaper half; MLS is the standard for groups | We may not call anything "end-to-end encrypted" without evidence: an independent review costs money we haven't priced | When phase 1 works: price the review |
| Windows signing | Microsoft's cloud code signing (or a standard certificate if that isn't available to us) | Unsigned installers scare beta testers away (SmartScreen) | The price and eligibility have to be checked when we get there; not verified yet | Start of the beta |
| Auto-updater | Our own minimal updater (ADR-0018, [spike](research/auto-updater.md)): an ed25519-signed manifest per channel and platform with a current and next key compiled in, a version floor plus a serial stored per channel and platform, an expiry, SHA-256 and size per download, `codesign --verify` before the macOS swap, atomic rename | Neither maintained option checks our key on every platform as documented: Velopack's feed is unsigned and adds a .NET toolchain; Sparkle has no Linux, needs two native integrations and weakens signing after 20 days by default. Ours adds no crates and enforces rollback and freeze protection | We own the most dangerous code in the app; no deltas (about 34 MB per macOS update); the macOS edge cases Sparkle solved (quarantine, translocation, read-only folders) are ours to find | Full downloads hurt; Velopack documents signatures with our key; a swap bug reaches a tester; before 1.0 (outside review, threshold signing) |
| Intel Macs in the beta | Apple silicon only: the macOS release is built for arm64 (docs/ops/releasing.md) | A universal build needs two extra downloads (the `x86_64-apple-darwin` Rust target and libwebrtc for it) and more build time per release; beta testers are likely on M-series Macs | A tester on an Intel Mac can't join | A tester asks |
| Composer look | "Composer, ours": a calm raised surface, YAPP's keyboard character kept | The founder found the outline cheap and the pure AI look not ours | Every extra tool in the row costs calm. If people don't use a tool, it should move into + | After 2 weeks of use |
| Media stack | LiveKit now; our own SFU (str0m) stays research | Working voice and screen share fast | A dependency we don't control; self-hosters run two services | When self-hosting feedback arrives |
| AI | An AI decision record before any AI feature (M9) | Privacy and trust come first; it needs admin opt-in | Rivals ship AI now; the ⌘J Actions spot is reserved so it slots in without a redesign | When Connect's MCP server ships |
| Who makes sign-up links | **Owners of workspaces an instance admin allowed** (`yapp-server admin allow-sign-up`), while the operator runs `--workspace-sign-up`. Corrects 2026-12-17's "workspace owners only" after review of #239. Admins keep join-only links | Anyone with an account may make a workspace and own it, so "owner" alone let any account mint accounts, and everyone they invited could do the same: invite-only became open. An instance admin's leave is the real trust boundary; the owner check stays so the right person in an allowed workspace holds the power | The operator runs a CLI command per workspace, with no admin UI yet. **Self-critique:** the design treated workspace roles as trust without asking how one gets the role; the threat row named "an owner adds accounts" but never "who can become an owner". Ask that of every role-gated power | An admin UI for instance settings arrives, or many workspaces ask |
| Slice 4 in five PRs | 1. Sign-up links and landing channels on the server; 2. the app (invite form, landing); 3. the invite page; 4. recovery codes; 5. `yapp://` links and installers | Each one is reviewable alone and lands working: the server's rules first, each behind `onboarding.v1` | Until PR 2, owners can't make sign-up links from the app (only the API), and recovery codes come after people can sign up through owners' links | Never: the order follows what depends on what |
| Sign-up ceiling counts only sign-ups that worked | A place is held per attempt and given back unless an account is made (`sign_up_ceiling.rs`), not the login limiter's capped forgiving | The ceiling stops a raid; counting failed attempts would let one stranger with bad codes lock everyone out for the hour | Many concurrent attempts with good codes can each hold a place for a moment and be refused while they're in flight | Sign-ups at the ceiling are seen in practice |
| Separate ceilings for workspace links | Workspace sign-up links: 10 an hour per workspace, 30 for all together; the operator's invites count against neither; a place is held only after the link is found usable. Corrects one shared ceiling (review of #239) | One busy or abusive workspace link could use up the hour and lock the operator out of inviting; a bad-code flood could hold places for a moment | Two numbers to tune instead of one. **Self-critique:** a shared ceiling was the first thing that worked; the question "whose hour does this use up?" came only in review | The beta's sign-up numbers show 10 is too low or too high |
| Recovery codes hashed with SHA-256, not argon2 | Ten codes of 80 random bits, stored as SHA-256 and found by an index, as the slice 4 design says (2026-12-17, PR 4). The coordinator's brief preferred argon2 when it's in the workspace (it is) | A slow hash protects low-entropy secrets; 2^80 random guesses are out of reach even offline. Salted argon2 would mean fetching the account's codes and paying a password hash for each of up to ten per attempt, a CPU lever for anyone sending wrong codes | A database thief with the hashes could test guesses fast, though 80 bits makes that useless. **Self-critique:** I followed the design over a direct brief; the reasoning is in `recovery.rs` so a reviewer can overturn it in one place | Codes get shorter than 80 bits, or a reviewer prefers a keyed hash (HMAC with a server secret) |
| Recovery limited per address and per (address, username) | Like signing in; never per username alone (security review of PR 4) | A per-username key let anyone lock an owner out of recovery by sending wrong codes for their name; with 80-bit codes the address's limit is what bounds guessing | Someone with many addresses gets many tries, still hopeless at 80 bits. **Self-critique:** I copied the design's "per username" without asking who it could be used against | Codes get shorter, or abuse shows up |
| Recovery codes live in Settings › Account | Next to the password, not under Safety as the design said | Safety holds blocked people; the password and the codes that replace it belong together | One more thing on the Account page | People don't find them |
| New recovery codes work only once confirmed as saved | Every new batch, the sign-up one included, waits 15 minutes for `POST /v1/account/recovery-codes/confirm` after "I saved them"; only then do they work, and the old unused ones end. Only the latest batch waits; confirming again is fine. When the server counts no saved codes, the app shows "Make your recovery codes" (new codes, with the password, and "Later") once per account on a device; after that only a quiet dot on Settings › Account, until codes are made (founder, 2026-12-18; signing out forgets that it asked, with the rest of the device's data). A hint saved with the session only shows the step sooner (reviews of PR 4). Accounts made before recovery codes are asked once too | Quitting before saving, or an app that crashed, must never swap codes someone has for ones nobody kept; the server's count of codes left stays true | One more call and table column; a step before the chat that asks for the password. Sign-up codes going pending is a step past the review, which asked only for "Make new codes" | People press "Later" forever: then a nudge in Settings |
| How a `yapp://` invite asks | One card over whatever screen is up: the host largest and the only line naming a server, the workspace's name (made plain) on its own line, then one acting button. A server the app doesn't use first gets "This invite is for <host>, not <current>" and "Continue to <host>", isn't contacted before it, and is never offered signing in; signed in to another server, the card only says so. The name comes from a new `POST /v1/invites/preview` (the page's rule and limit, the code in the body), which the design didn't have. "Open in YAPP" on the page for macOS, Windows and Linux, the last two since the single-instance hand-over (PR 5 and its reviews) | The host is the one part a link can't fake; opening a stranger's server leaks your address to it; "sign in" on a server a link brought is a password-phishing path; the app needed the name the design asks for | Another unauthenticated endpoint (limited with the page). Someone with an account on another server can't follow a join-only link from a signed-out app: they sign in there themselves first | People find two steps for a new server tiresome, the preview gets abused, or several accounts per app arrive |
| A second start of the app on Windows and Linux | Hands its `yapp:` arguments to the running copy and ends (a new crate, `yapp-single-instance`): `File::try_lock` on `instance.lock` in the server's folder (`data_dir/instances/<hash>`, so copies for different servers still run side by side); a 0600 socket there with a same-user check at both ends on Unix; on Windows a named pipe with a random name written to the folder, Windows' default access, remote clients refused, and the name used only in the shape the crate makes. Up to four starts are read at once, each in its own task. The running copy parses each line with `parse_app_link`; a hand-over without links only brings the window forward (GPUI's `activate`, which restores a minimized window on Windows). A start whose hand-over fails tries the lock again for 3 seconds, then runs alone and takes the lock once free. macOS keeps its own delivery (Launch Services sends links to the running app). No `AllowSetForegroundWindow` and no Wayland activation token (both need `unsafe` or what GPUI lacks) | The composer agent's design and its review; one copy per server folder also keeps two copies from sharing a cache; the default pipe access already gives write to the creator only, so no `unsafe` security descriptor | Administrators and LocalSystem can still write to the pipe (they can do anything to the user anyway), and the pipe doesn't check who connected, so another local user can hold a read slot for a second. On Wayland the window may only ask for attention. A copy that hangs for over 3 seconds still leads to two copies until it ends. A duplicate invite card is possible if the running copy took the links but its answer was lost. Only tested on Windows by CI | A Windows build is tried by hand, Wayland users report the window not coming forward, or another app on the same computer must reach YAPP |
| The dev build doesn't claim `yapp://` | Only the release app's `Info.plist` has `CFBundleURLTypes` (PR 5) | Two apps claiming one scheme leaves macOS to pick, and links meant for the installed app could open a dev build; the dev build is tested by passing a link as its argument | Testing the real click path needs the release build | A second scheme for dev (`yapp-dev://`) is worth it |
| Workspace sign-up links stop entirely when the flag is off | Also for joining with an existing account, not only for making accounts | One switch that stops every owner-made sign-up link is simpler to reason about in an incident | Someone with an account who got a sign-up link can't use it to join while the flag is off; the owner makes them a join link | Owners report it |
| Landing channel checked twice | Must be a public channel of the workspace when the invite is made, and still public when used (else the app's default) | A channel made private after the link was made must not be opened to newcomers | None known | — |
| Forum slice 1 in two PRs | 1a: protocol, server and the migration (with the tag, lock and guidelines columns, so the schema changes once); 1b: client-core and the desktop | Each half is reviewable alone, and 1a lands the contract 1b builds on | Until 1b, a forum made on the server is invisible in our own app (client-core doesn't claim `forum.v1` yet), so 1a is checked by tests only | 1b is in review |
| `forum_post` on every forum root | The server puts `forum_post` on a post's root for every app, not only `forum.v1` ones | An app without forums keeps no message of a forum channel (#228), so the field never reaches anything that reads it; gating it would mean a feature check in every place a `MessageDto` is built | If a later change lets an older app see forum messages (say a read-only stand-in, open question 4), this must become gated | A forum stand-in for older apps is built |
| Forum post rate limit | Its own limiter (`ForumPosts`, 10 an hour per person) checked before `Messages`, not a count in the database | Same shape as the other limits; no new table | In memory, so it resets on a restart (T51's residual); a refused post's `ForumPosts` count still stands | Abuse shows up in a forum |
| `forum.post_updated` frame | Waits for the slice that first changes a title, tag or lock (slices 2 and 5) | Slice 1 can't change any of them, and a frame with no sender is dead code | None for slice 1 | Slice 2 |
| YAPP Play's shape (proposed, ADR-0019) | Wasmtime on both sides, out of process: the game's `client` in a separate `yapp-play` binary fetched on first use (no network, no token, supervised), its authoritative `sim` on the server with fuel and a tick cap. Our own small 2D SDK first, Bevy as an ECS adapter later. A developer's backend through our relay to declared hosts; leaderboards the only storage with us, submitted by the sim. Sessions belong to a voice channel, on their own WebSocket. A pop-out window first, docking only if measured within budget. Pong first, then a party game | AGENT.md §15.2 and §15.6; keeps the base app's size and idle cost; a crash or runaway game never touches the call; no player IP to developers by default | Pop-out may feel less together than Discord's in-call Activities; our own SDK is less familiar than web frameworks; the relay is new SSRF-prone code; leaderboards-only may be too little for saved progress; Wasmtime's size is unmeasured | Slice 0's numbers, a game needing lower latency, or developers asking for Bevy or storage |
| Long lines in a code block (#252) | Wrap, whitespace kept | Message text already wraps everywhere and is selectable across rows; a sideways scroller per block would need its own non-wrapping layout and scroll state | Wrapped code is harder to read where indentation matters (deep nesting, ASCII tables) | People paste wide code and complain |
| The Code key (#252) | ⌘⇧C, as in the issue (Slack's key); ⌘E still works with a selection | One smart Code action, so one key; ⌘E kept so nobody's habit breaks | Two keys for one action is a little clutter | When the keyboard shortcuts page is written |
| Mentions and custom emoji in a code block (#252) | Not drawn in a block; a message with a block shows custom emoji as text | Nothing in a block is formatting, as the design says; drawing emoji images around a box needs the emoji renderer to learn blocks | The server still notifies `@name` inside a block (it reads mentions from the whole text); custom emoji in the words of a message with a block show as `:name:` | Someone is pinged by code, or asks for emoji next to code |
| Undo Send's hold | In the outbox (`outbox.held_until_ms`, cache v26), text alone, the device's choice (Off, 5 s, 10 s; 5 s until changed). Undo takes it back until the outbox picks it, which marks it as on its way inside the same writer, so a message on its way is never also taken back, whatever the clock does; its text goes back into the composer (first, with anything typed since after it). Quitting during the hold sends it on the next start. A GIF (sent at once) first lets the holds in its channel go and waits for them, so it never overtakes text. The toast is timed from the hold's start on the steady clock and goes 0.4 s before it ends | The outbox already makes sends durable and offline-safe; a hold there needs no server change and reaches nobody before it ends | A reply or "also in the channel" choice isn't restored with the text, only the text. A second send replaces the first's toast, so only the latest can be undone from it. A GIF sent during a hold ends that hold early. The hold also delays a message when offline would have queued it anyway | People ask to undo older sends, or for the reply to come back too |
| Slice 5a in two PRs | 1. The moderator role, the power table, reports and audit filters on the server; 2. the app (role picker, report sheet, Reports tab, audit filters) | Same split as forums: the server's rules are reviewable alone and land with their tests | Until part 2 lands nobody can report from the app, and moderators see no queue | Part 2's PR |
| Outranking applies to deleting messages too | **Kept by the founder (2026-12-18).** Deleting someone's message needs `DeleteOthersMessages` and outranking its author, for admins as for moderators: an admin no longer deletes the owner's or another admin's message | One rule for every action on a person (the plan's "`delete_message`, `ban`, `remove` switch to `may` plus `outranks`") | A behaviour change for admins: cleaning up after another admin now needs the owner, and an owner who is away leaves it standing | An admin asks for it |
| Reports from private channels | **Founder (2026-12-18):** a message report is shown only to moderators who can read its channel, checked when the queue is read, when its count is sent and when a report is opened to resolve. If no moderator can read the channel, it goes to the admins and the owner instead (who see it even if they aren't in the channel). Reports about people reach every moderator | Reporting must not open a private channel to moderators who aren't in it; routing up keeps a report from going unread | Visibility is decided at read time, so adding a moderator to the channel later moves the report away from the admins; an admin not in the channel can't see a report a moderator there could, and the owner and admins still read a private message they couldn't before when no moderator can | Private channels get their own moderators, or someone finds the routing confusing |
| Reports with no moderators | **Kept for now by the founder (2026-12-18).** A message in a direct conversation, or anything sent `to_instance`, goes to the server's admins (`GET /v1/admin/reports`), who can only dismiss it | Conversations have no moderators; instance admins have no workspace powers to act with | The server's admins can't delete an illegal message from the queue yet; they must ask the workspace or act in the database | Before the beta opens to strangers |
| Who lifts bans | **Founder (2026-12-18):** moderators ban and see the ban list; only admins and the owner lift a ban (`Power::LiftBan`) | A ban is the heaviest thing a moderator does; lifting it is a judgement for those above them | A moderator's own mistaken ban waits for an admin or the owner, and the person stays out meanwhile | Moderators ask to undo their own bans: then lifting your own ban within an hour |
| Reports about the staff | Nobody sees or opens a report about themselves; moderators see only reports about members; reports about moderators and admins go to the admins and the owner, and closing any report, dismissing included, needs outranking its subject; a report about the owner goes to the server's admins (security review of 5a) | A moderator must not bury a report about themselves or a peer, and nobody in a workspace outranks its owner | An admin sees a report about a fellow admin but only the owner can close it; a report about the owner reaches server admins who can only dismiss it for now | Workspaces ask for a way to handle reports about their owner themselves |
| Old audit entries of deleted messages | Not backfilled with their channel: readers who can't manage channels don't see `message_deleted` entries written before 0044 (security review of 5a) | The old entry names its channel only as text, and a renamed channel or a reused name would attach it to the wrong one, which could show a private channel's name | Moderators lose sight of deletions from before the upgrade; admins and the owner still see them all | A moderator needs that history |
| Resolving in one transaction | Resolving locks the report's whole group (in id order, so two claims can't deadlock), runs the action in that same transaction through its own checks (`delete_message_in`, `remove_member_in`, `ban_in`), then closes the group and writes the audit entry, all committed together; frames and file deletion follow the commit. Groups are keyed by a `subject` set when the report is made (the message, or the person), so deleted accounts don't merge groups (reviews of #265) | Two workers resolving at once must not both act, a report must never close without its audit entry or its action, and a resolve must need only one database connection, so a busy pool can't deadlock | The group's row locks are held while the action runs (short: a few queries) | Actions ever reach outside the database |
| Forward's mark | A copy made by the server (`POST /v1/channels/{id}/forwards`, `forward.v1`) of the text, GIF and stickers (each sticker copied as a new attachment where it goes), posted as the forwarder's own message. It needs read access to the original and post access where it goes; either missing is `not_found`. Marked `forwarded: {from}` with the source channel's name only when every current reader of the target can read the source (a public channel's readers are its workspace's members, anywhere else its own members), and never for a conversation. No link, id or original author is kept. Files other than stickers, polls and call records aren't forwarded, and a copy isn't edited. A copy's `@name`s mention no one (no badge, no notification, not in Your mentions): they were written for the original's readers | The plan asks for "Forwarded from #channel" with no link. A name the target's readers can all see already tells them nothing new, so naming it only then is the line that can be checked. A copy on the server (not a client re-post) means the client never has to hold or upload the original's stickers, and one check covers every app | The name is fixed when it's forwarded: someone added later to a private target, or a public source made private later, can see a name they can't open (the name only, never its messages). Without the original author a reader can't tell whose words they were, only who forwarded them. Files can't be forwarded yet. A forward into a forum or a thread isn't offered | People ask to see who wrote it, to forward files, or to forward into a thread |
| Where moderators work reports in the app | A Reports section at the top of the Members panel's moderation part, with a count on the Members button; each group resolves with Dismiss, Delete message, Remove or Ban, the last three asking first (5a's app half) | The panel already holds the bans and the log, so moderators find everything in one place, and it needed no new shell surface for the friends beta | A busy workspace may want its own tab with closed reports and filters; the panel grows long | Moderators ask for history, or a queue outgrows the panel |
| Reporting to the server's admins from the app | Not offered yet: the report sheet always goes to the workspace's moderators (a conversation's message goes to the server's admins by itself) | One choice fewer in a sheet people open upset; the server takes `to_instance` already | Something illegal reported in a workspace whose moderators are the problem has no way round them | An admin asks for it, or the first instance report is filed |
| Remind me | Kept on the server (`reminders.v1`), one per person and message, brought due by the scheduled messages' loop: so it comes due once, even with every app closed, and its state is the same on every device. A due reminder stays until you clear it (Done in the **Reminders** place in the sidebar, which counts the due ones, or "Clear reminder" in the message's More › Remind me…). Each device tells of a coming-due once (a notification, even with YAPP in front, not under Do Not Disturb or with notifications off), remembered in the cache (v28) so a restart doesn't tell again, nor a reminder missing from one read and back (a told one is forgotten 30 days after it's gone from the list); clearing it anywhere takes the notification away everywhere. The toast's Undo clears a new reminder, puts back one that was moved, and isn't offered when the moved one was due. A change made on this device is held at once, and a read of the list that began before it is read again, so it can't put the old list back. "Only if nobody replies" is for your own messages: at its time, a later message by another person (not a bot) in the channel, or a reply in its thread or the thread it's in, drops it. A reminder on a message you can't read any more, or that was deleted, is never listed and is dropped at its time. The `reminders.changed` frame carries nothing: each device reads the list again, as its app may be sent it | Built on what already keeps scheduled messages and brings them out at their time, so there's one clock, one restart story and one place for the rules. A frame without the list means the list is always read with the reader's own features and access checked at that moment | The Reminders place is its own row until the Activity inbox exists: "in Activity" (the founder's words) waits for that inbox, which will hold it. Every device with the app open shows the notification, not only the one you're at (each takes it away when you clear it anywhere). "Only if nobody replies" counts any later message in the channel, even about something else, which in a busy channel drops it often; it's best in a conversation or a thread. A notification click on a reply only in a thread opens the channel, not the thread | When the Activity inbox is built, or people ask to snooze, repeat, or only notify the device they're at |
| What's new | After an update, a sheet with that version's notes, once: at the first start of a version that has notes, when this device last showed an older one. The notes are Markdown in `apps/desktop-gpui/assets/whats-new/<version>.md`, compiled in (no network); the sheet shows headings, points and paragraphs as plain text, no links or images. Which version was shown is a small file in the data folder (`whats-new-seen`), for the device, not an account. A first install shows nothing and notes its version; an app that was used before this existed counts as updated, so 0.0.1's notes show once. It's noted as shown when it opens, so Esc, "Got it" or quitting all count. Settings › About has "What's new" to open it again. A test fails if the app's version has no notes, so a release says what's new in it | Bundled and plain is the calmest and safest: nothing to fetch or track, nothing in the notes can reach out. Per device because the app updates per device, and the sheet shows before the account matters | A release can't change its notes after shipping (a fix is the next version's notes). Without text styling a note can't stress a word; `**` and backticks are taken out. A version bumped without notes fails the tests, a small cost every release. The research's idea of a GIF per feature (Linear) waits: text only for now | When releases go out often enough that notes need images, or people miss notes they dismissed |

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
| Figma | Multiplayer cursors; Follow mode; sandboxed plugins | Follow the sharer in a screen share; viewers' pointers on a share (see Share, together); Studio co-editing; plugin isolation | M2b+, M5 | M |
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

### Build anything inside YAPP (founder idea, 2026-12-18)

The founder's vision: people code their own things and run them inside YAPP, not only bots
that post messages. Games friends play in a voice room, a dashboard for a smart home, a bot
that watches a server and acts on what it sees, even a block-building world written in
Rust. **The developer runs their own backend and database**; YAPP is the place where people
meet it. Three layers, cheapest first:

| Layer | What a developer makes | How it runs | Status |
|---|---|---|---|
| **Bots** | Commands, buttons, forms, replies, scheduled posts | The developer's server talks to ours over the bot gateway (M3) | **Done**: Rust and TypeScript SDKs, `yapp app` CLI, the demo bot. The Developer page and templates make it easy (M3+) |
| **App panels** | A live page in a channel: charts, lists, statuses, buttons, forms, images. A home dashboard, a CI monitor, a game server's player list | The bot sends a declarative layout and updates it; the app draws it with our own components. No code from the developer runs on your computer | Next after Connect: M3's widgets grown into a page |
| **Play** | Games and interactive apps with their own drawing: a party game in voice, a board game, a 2D world; 3D later | Compiled to WebAssembly (Rust first, through Bevy or macroquad; other languages that target WASM later), run by Wasmtime in a separate process with CPU, memory and GPU limits. It reaches only the hosts it declares (its own backend), through us; never the disk, the mic, the clipboard or your session. A crash or a runaway game never touches chat or voice | AGENT.md's M6, brought forward to 5th after the beta (founder 2026-12-18) |

A big game (a full Minecraft-like) would also work as its own app, outside YAPP: **Play
together** gives it "Sign in with YAPP", invites from a voice room and presence ("Bob is
playing…"), so YAPP is where friends gather even when the game lives elsewhere.

Why WASM and not web pages (Discord's Activities are web pages in a frame): AGENT.md rules
out rendering untrusted HTML and loading untrusted native code, a webview would add a
browser's attack surface and its memory to a lean app, and WASM gives us hard limits we
can test. The cost: developers learn our SDK instead of using any web framework, so
adoption is slower; first-party games and good templates have to show what's possible.

The spec: [docs/plans/2026-12-18-play.md](plans/2026-12-18-play.md) and
[ADR-0019](adr/0019-play-runtime.md) (draft, 2026-12-18) answer the questions below,
some after slice 0's measurements.

Open questions for the spec: embedded in the window or a pop-out window first (AGENT.md
allows a pop-out for the first slice); how a game's backend is reached (a relay through
our server, or direct to declared hosts); what a game may store with us (leaderboards
through scoped APIs, never a database); review and signing before a game is installable
outside its developer's own workspace (M7 Library); 2D first, 3D when budgets hold.

### Send a file directly (peer to peer)

The idea from 2026-12-13, now placed (item 7 above). Attachments stay the default: they're
there later, on every device, for everyone in the channel. **Send directly** is for what
attachments can't do: a file bigger than the server's limit (a video, a game build) goes
from your computer straight to theirs, encrypted end to end, stored nowhere. Both must be
online; it resumes after a drop; it's offered when a file is over the limit and the
person is online, and from a DM's + menu. It uses a WebRTC data channel (STUN, and a TURN
relay when there's no direct path, which costs our server bandwidth but sees only
encrypted bytes). It saves self-hosters disk space too. Risks: malware travels as easily
as anything else (the same warnings as attachments), and it shows each side's IP address
to the other unless the relay is forced, so it's DMs with people you know, with a "use the
relay" switch.

### Share, together (founder idea, 2026-12-18)

A screen share people can work in together, not only watch: Discord has none of this, and
Zoom's and Teams' versions are clumsy. Three stages, each useful alone. Nothing is built
yet; it comes after the beta.

| Stage | What | How | Cost |
|---|---|---|---|
| 1. Point | Each viewer's pointer on the share as a small named dot in their colour; a click sends a "ping" ripple that fades. Plus Figma's Follow mode (already in the table above) | Viewers send positions as fractions of the frame over the call's data channel (bytes, not video). Every viewer draws them over the video; the sharer sees them in a transparent, click-through overlay window over the shared screen | M |
| 2. Draw | The sharer turns on draw mode; viewers draw strokes that fade after a few seconds; the sharer clears everything with one key | The same channel and overlay. The sharer can turn it off at any time, and it's off by default | M |
| 3. Remote help | The sharer lets one named person use their mouse and keyboard, to help with a problem | Input injected by the OS: CGEvent with the Accessibility permission (macOS), SendInput (Windows), XTest or the RemoteDesktop portal (Linux). 100–200 ms through the SFU is fine for helping, not for games | L |

Remote help is the riskiest feature we could build: "let me control your computer" is the
most common tech-support scam. If we build it, the guard rails are the feature:

- Only the sharer grants it, to one named person, for this share. Never from a link, never
  to someone they've only just met, never by default.
- A banner that can't be missed, "Bob is controlling your computer", with a timer.
- The sharer's own mouse or keyboard always wins, and Esc ends control at once.
- Control ends by itself after a few minutes, and every grant is logged.
- Password fields and the system's security dialogs stay out of reach.
- Its own ADR and threat-model section before any code.

Open questions: the overlay on Wayland (no global always-on-top windows; maybe only inside
the viewer there); whether marks show in a recording or only live; how a pointer reads on
a share scaled down for a slow viewer. Stages 1 and 2 build what stage 3 needs (the data
channel and the overlay), so remote help waits until pointers show people want to act on
each other's screens.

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

