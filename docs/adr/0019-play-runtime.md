# ADR-0019: YAPP Play, the game runtime

- Status: proposed (draft, 2026-12-18). Forks 2, 3 and 7 are settled by the measurements
  in the plan's slice 0.
- Date: 2026-12-18
- Deciders: founder, founding engineer
- Plan: [docs/plans/2026-12-18-play.md](../plans/2026-12-18-play.md)

## Context

The founder brought Play forward on 2026-12-18, to 5th after the beta (roadmap, "Build
anything inside YAPP"). People write games and interactive apps that friends play
together in a voice room, and the developer keeps their own backend.

AGENT.md §15.2 sets the bounds:
- An isolated, lazy-loaded experience host behind a supervised IPC boundary.
- Separate CPU, memory and GPU quotas, timeouts and crash recovery.
- Never load untrusted native code.
- Wasmtime/WIT as the candidate for sandboxed logic.
- Deny ambient filesystem, sockets, microphone, clipboard and secrets.
- A pop-out window is acceptable for the first slice.
- Server-authoritative sessions, and never trust a client's score.
- No general-purpose engine.

§15.6 names the first demo (authoritative two-player Pong, reconnect, verified scores,
and a crash and a quota breach that leave voice and chat alone). It also gives the stop
rule: if games hurt idle budgets or cross-platform use, the runtime stays optional and
out of process.

What we have:
- **ADR-0016's extension model:** manifest, admin approval, immutable versions, signed
  webhooks.
- **ADR-0018's signed update manifest.**
- **The call:** it lives in the app's process (ADR-0009).
- **Drawing:** a GPUI app that draws screen shares from frames (`share_video.rs`).
- **Dependencies:** `wgpu` 31 in the lockfile (through GPUI). Wasmtime and winit are not.

## Decision

1. **Runtime.**
   - Games are WebAssembly components built against our WIT package `yapp:play`.
   - The package has two worlds: `client` (input in; a 2D draw list, sound cues and
     session messages out) and `sim` (player inputs in; snapshots, events and leaderboard
     submissions out).
   - No WASI filesystem, sockets or environment: a component that imports anything else
     is refused at load.
   - Both worlds run in **Wasmtime**:
     - the client in a separate `yapp-play` process the app supervises;
     - the sim on the server, on its own task pool.
   - **Limits:**
     - epoch interruption for a frame or tick budget;
     - fuel for sims, so a given set of inputs costs the same work each time;
     - a `ResourceLimiter` for memory;
     - caps on draw lists, textures, decoded assets, message sizes, input rates and tick
       rates.
   - Wasmtime features named here are *to verify* against its documentation for the
     pinned version.
2. **`yapp-play` is its own binary, fetched on first use.**
   - It comes as a component in the signed update manifest (ADR-0018), verified the same
     way, so the base app's size and idle cost don't change for people who never play.
   - It has no network, no session token, and a clean environment. All of its traffic is
     frames on a pipe to the app.
   - The supervisor restarts it at most three times in five minutes, then says "This game
     keeps stopping" and offers nothing more until the next session.
3. **The SDK is our own small 2D API first.**
   - `yapp-play-sdk`: an immediate-mode API in macroquad's spirit, plus `client` and
     `sim` macros, over the WIT world.
   - Bevy comes later as an adapter: `bevy_ecs` with our draw list as its render plugin,
     not Bevy's renderer.
   - macroquad itself is not wrapped: its graphics backend expects GL, which the sandbox
     doesn't give (*to verify*).
4. **A developer's backend is reached through a relay on our server.**
   - The manifest declares HTTPS hosts, and the admin approves them at install.
   - The server forwards only to those hosts:
     - only to public addresses, checked at connect against DNS rebinding;
     - capped in size and rate;
     - without cookies or the player's session.
   - It adds a header signed with the app's secret, carrying the installation, a
     per-game pseudonymous player id and a timestamp.
   - Direct connections from `yapp-play` come later, as an opt-in capability that says
     at install that the host sees the player's address.
5. **What a game may store with us: leaderboards, nothing else.**
   - Boards are declared in the manifest and scoped to the installation (one workspace),
     keeping each player's best score.
   - **Only a sim submits a score.**
   - Everything else is the developer's, at their own backend.
6. **Sessions belong to a voice channel.**
   - Anyone in the channel can start one, join a free seat, or watch. A session ends when
     the channel empties or an admin ends it, and the end is audited.
   - Play traffic uses its own WebSocket path, gated on `play.v1`.
     - Inputs carry sequence numbers. Reliable events and lossy state are separate kinds.
     - A dropped player keeps their seat for 30 s and resumes from a full snapshot.
   - Voice never depends on the game: the call is in the app, the game in another
     process.
7. **Drawing: a pop-out window first.**
   - The pop-out is `yapp-play`'s own winit and wgpu window.
   - Docking the game into the voice room's stage, by copying frames into GPUI as screen
     shares already are, follows only if slice 0 measures it within budget. The pop-out
     stays as the fallback.
8. **The first game is Pong**, authoritative, with client-side prediction of your own
   paddle. Then a party game for up to eight players, with text and turns.
9. **Play is an operator's choice.** It is on for our server and opt-in on self-hosted
   servers. Sims use the operator's CPU, and the admin's usage view shows it.

## Alternatives considered

- **Web pages in a webview** (Discord's Activities).
  - Lost because AGENT.md forbids rendering untrusted HTML.
  - A webview adds a browser's attack surface and memory to a lean app.
  - Its limits are hard to test the way Wasmtime's are.
- **Native plugins (dynamic libraries).** Ruled out by AGENT.md: never load untrusted
  native code.
- **Game code inside the app's process,** in Wasmtime. Lost because a runaway game would
  share the app's memory, GPU and frame time with chat and voice. It would also be
  isolated by one layer only.
- **A smaller interpreter only (wasmi) for the client.**
  - Kept as slice 0's comparison: smaller, but much slower for 60 fps games (*to verify*).
  - Wasmtime's Pulley interpreter is the middle option.
- **Direct connections to the developer's backend by default.**
  - Lost because they show every player's IP address to whoever wrote the game.
  - They also take away the operator's caps and the admin's off switch.
  - The relay costs bandwidth and latency, so direct stays as a later opt-in.
- **A key-value store per game with us.** Lost on scope: the founder wants developers to
  keep their own database, and a store is a quota, backup and privacy surface we don't
  need.
- **Sessions over the chat gateway.** Lost because a busy game would share a queue with
  messages. A separate path and task pool isolate them (AGENT.md §15.2).
- **LiveKit data channels for session traffic.** Deferred: WebSocket is enough for 60 Hz
  Pong and party games (AGENT.md: start modest). Data channels or QUIC are benchmarked
  only when a game needs them.

## Consequences

- **Easier:**
  - One runtime, Wasmtime, on both sides.
  - Games install and are approved like bots.
  - A crash or a quota breach is a message, not a broken call.
  - The base app stays at its size and idle cost.
- **Harder:**
  - Developers learn our SDK rather than any web framework, so first-party games and the
    template have to show what's possible.
  - The relay is new server code with SSRF risk, which its tests and T74 cover.
  - Wasmtime is a large dependency to keep updated with its advisories.
- **Self-critique:**
  - **Pop-out first** may feel less "together" than an in-call view. If slice 0's numbers
    allow, docking should come sooner than slice 7.
  - **Downloading `yapp-play` on first use** adds a wait the first time someone presses
    Play, and a second signed artifact per release.
  - **Fuel-metered sims** run slower than unmetered ones (*to verify* how much).
  - **Leaderboards only** may be too little for games that want saved progress without a
    backend. If the first developers ask for it, a small, capped, per-player store is
    the next thing to weigh.
- **Revisit when:**
  - slice 0's numbers are in (forks 2, 3 and 7);
  - a game needs lower latency than WebSocket gives;
  - developers ask for Bevy or for storage;
  - 3D is wanted, which needs its own ADR.
