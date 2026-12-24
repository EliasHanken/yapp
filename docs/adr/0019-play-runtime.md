# ADR-0019: YAPP Play, the game runtime

- Status: accepted (founder, 2026-12-24), with its crates. Slice 1 is built. Not decided, and so left out: internet or a
  maker's own server for games, strangers' games, an outside audit.
- Date: 2026-12-18, rewritten 2026-12-24
- Deciders: founder, founding engineer
- Spec: [docs/plans/2026-12-24-play-box.md](../plans/2026-12-24-play-box.md), interface:
  [play-box.wit](../plans/2026-12-24-play-box.wit). Measurements: branch `spike/play-runtime`,
  [`docs/research/play-runtime.md`](https://github.com/EliasHanken/yapp/blob/32d7a4f9c/docs/research/play-runtime.md)

## Context

People write games that friends play together in a voice room. AGENT.md §15.2 sets the bounds: an isolated host behind a
supervised boundary, quotas for processor, memory and drawing, crash recovery, no native code from strangers, nothing
ambient (files, sockets, microphone, clipboard, secrets), sessions decided by the server, no engine of our own.

Since the first draft:
- The spike measured engines, sizes, start, drawing and misbehaving games on three systems.
- The founder said yes (23 December) to the Mac permission on the box alone, and to fetching the box separately.
- [ADR-0021](https://github.com/EliasHanken/yapp/issues/513) gives web games a window of their own. This one stands for games whose result
  can be believed.
- Wasmtime's record of 2026 holds dozens of security fixes. One was an escape from the sandbox on Apple's kind of
  processor (RUSTSEC-2026-0096).

## Decision

1. **Games are WebAssembly components in Wasmtime with Cranelift**, on both sides. The version is a long-term one,
   48.0.x, supported for 24 months, where 51, which the spike used, gets two. Features: `runtime`, `cranelift`,
   `component-model`, `parallel-compilation`, `std`. No WASI, async, threads, GC or cache. Rules are metered by fuel, with
   every NaN the same, so a replay ends the same everywhere; screens by the clock. A security release of Wasmtime
   is a release of ours, within days.
2. **A game is two plain functions**, `rules.step` and `screen.frame`: what happened goes in, what to do comes out. The one
   thing it may call is `log`. A component that asks for more is refused when it's loaded.
3. **`yapp-play` is a program of its own**, never a part of the app or of the server. It runs `screen` on the player's
   computer and `rules` in a service beside the server, with a user of its own, no network and no files.
4. **Two walls.** The operating system's own sandbox stands around Wasmtime, and is up before the box sees a game's first
   byte. A system where it can't stand gets no box. On macOS the box alone gets `allow-unsigned-executable-memory`.
5. **The app draws** a list of shapes, texts, buttons and fields the game gives it, and asks for a picture only when it's
   about to paint. Buttons and text fields are the app's own.
6. **The server decides.** Rules run there once, and tell each seat what it may know. Traffic has a WebSocket for each
   table, apart from the chat's and from LiveKit.
7. **One list of games, one container and one approval with web games**, by SHA-256. No signature by the maker. Our public
   server offers only games we have looked at.
8. **The box is fetched the first time someone plays**, and checked against a SHA-256 that is built into the app.
9. **Results go to bots** as `game.finished`. Games store nothing with us, and have no internet, in the first version.

## Measured

The spike has engines, sizes, start and drawing on three systems. The trial for the spec added, on the Mac (M5 Pro, busy
with other builds, 24 December, 51.0.2, code not kept):

| What | Result |
|---|---|
| A picture of 3,000 blocks: out of the game / packed / unpacked, median | 0.04 / 0.02 / 0.03 ms, 69 KB |
| The same with 3,000 texts of 20 letters | 0.12 / 0.04 / 0.08 ms, 138 KB |
| 100 tables of 1 MB in one process | 106 MB |
| The Mac's wall, denying everything: putting it up / then compiling and drawing a tiny game | 9 to 11 / 6 to 9 ms |
| Behind it: read a file, list the home folder, write, connect, start a program | All refused |
| Signed on this Mac under the hardened runtime, with the permission / without | Runs / ended by the system |
| Compiling one function of 77 KB made to be hard | Passed 512 MB in 0.4 s |
| … of 1.5 MB | 53 s |
| … a check inside the box, 50 times a second, limit 512 MB, 7 runs | Ended itself each time, at 514 to 554 MB |

Slice 1 on **48.0.12**, the same Mac, still busy with other builds (`apps/play/examples/measure.rs`):

| What | Result |
|---|---|
| `yapp-play` as it would be released, without symbols / packed with gzip | 7.8 MB / 3.2 MB (51 in the spike: 9.1 / 3.6) |
| Pong's file, both halves in Rust | 64 KB |
| The program there, with its wall up | 11 to 15 ms; 230 the first time, when macOS looks at a new program |
| Compiling Pong's two halves and starting them | 59 to 100 ms |
| A picture of Pong, asked and answered over the pipe, median / slowest of 600 | 0.02 / 0.09 ms, 537 bytes at most |
| Memory while it plays | 16 MB |

Not measured yet: the app's frames in a call with and without a game, and the box's use of the processor while it plays at
the screen's own pace. Both need the app on a screen.

## Alternatives considered

- **A window and renderer of the game's own** (the first draft). Lost on the numbers: 210 MB against 4, 363 ms against 5
  to start, and three more crates. It comes back only for a game the list can't draw.
- **Copied pictures instead of a list.** Within budget on the Mac, but the game needs a graphics card's driver, which is
  a wider way out, and text would need our own fonts there.
- **Rules inside the server.** Lost: strangers' code beside everyone's messages, and the server's own hardening
  (`MemoryDenyWriteExecute`) forbids generated code.
- **One player's computer decides, or all compute the same.** Cheaper for the server. Lost: the first can cheat, and in the
  second every computer holds the secrets. AGENT.md asks for the server.
- **wasmi, a small interpreter.** 1.6 MB and no permission needed, but 5 to 9 times slower on heavy games, and it has no
  components. It stays the way out if the Mac permission is ever refused. **Pulley** lost: as large as the compiler, slower than wasmi.
- **LiveKit's data channels.** Lossy and quick, but a second road into every room. Only if a lost packet is felt.
- **A relay to the maker's own server; Bevy; leaderboards; storage.** Cut from the first version. The relay is the part
  most easily used against inside networks, and no planned game needs any of them.
- **The box inside the app.** 13.5 MB on Windows, and 2.5 are left of 110.

## Crates

| Crate | Version | Licence | In `Cargo.lock` today | Where |
|---|---|---|---|---|
| `wasmtime`, and what it brings (with the rows below: 42 crates we didn't have) | =48.0.12 | Apache-2.0 WITH LLVM-exception | **No** | `yapp-play` only |
| `wit-component` | 0.254 | Apache-2.0 WITH LLVM-exception, Apache-2.0 or MIT | Comes with Wasmtime | `yapp-play-pack`; the box's tests, with `wit-parser` and `wasm-encoder` beside it |
| `wit-bindgen` | 0.60 | the same | 0.57.1, through others | Inside games only. 0.60 is the one that reads the interface with the same parser as Wasmtime 48 |
| `postcard` | 1.2.0 | MIT or Apache-2.0 | Yes | The pipe |
| `png` | 0.18.1 | MIT or Apache-2.0 | Yes | `yapp-play` |

Also Rust's `wasm32-unknown-unknown` target, for whoever builds games. The licences are ones `deny.toml` already allows.
The walls on Linux may need `landlock` and `seccompiler`, or none; slice 2 says so before it adds any.

## Consequences

- **Easier:** a crash is a line of text, a game can be replayed from what went in, games are docked in the call from the
  first day, and the app's size and idle cost stay.
- **Harder:** another program to build, sign and fetch on each system, a service more on the server, and Wasmtime's fixes to follow.
- **Weak spots:**
  - The app's own painting carries the game. Nobody has measured an ordinary Windows computer.
  - The Mac's second wall uses a call (`sandbox_init`) Apple marks as deprecated.
  - Wasmtime doesn't bound compiling. The box's own clock and memory check does, and approval tries each game first.
  - Games are flat, in one shape, with the parts we give them. Makers who want an engine will prefer web games.
- **Revisit when:** a game needs more than the list, a delay is felt, a system refuses generated code, or 3D is wanted
  (its own record).
