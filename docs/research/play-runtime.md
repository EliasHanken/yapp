# Play runtime spike (Play slice 0)

- Status: measured 2026-12-19. Research code only: nothing in the app changed.
  - The reference Mac: Apple M5 Pro, 15 cores, 24 GB, macOS 27.0.1, one built-in display.
  - Windows and Linux: GitHub's hosted runners (4 cores, x86-64, **no GPU**), from the
    `play-spike` workflow on the spike's branch.
  - Rust 1.100.0, the repo's release profile.
- Related: [Play plan](../plans/2026-12-18-play.md),
  [ADR-0019](../adr/0019-play-runtime.md), AGENT.md §15.2 and §15.6.
- Code: [`spikes/play-runtime/`](../../spikes/play-runtime/), its own Cargo workspace like
  `spikes/livekit/`, so `check.sh` and the `ci` workflow never build it. Raw numbers:
  `spikes/play-runtime/results/`.
- Crates: Wasmtime 51.0.2, wasmi 2.0.6, winit 0.30.13, wgpu 31.0.1. The founder approved
  them for this spike only. Each needs a fresh yes before it enters the app.

## Verdict

**The runtime the plan chose holds: Wasmtime compiling with Cranelift, in its own
process.** It is far smaller than the plan feared, it starts in milliseconds, and every
misbehaving game was stopped on all three systems. The stop rule (AGENT.md §15.6) is not
triggered: nothing here touches the app's idle cost or breaks a platform.

Five things did not go to plan. Section 4 gives the numbers behind each.

1. **"Pulley only" is not a small build.** Cranelift produces Pulley's bytecode, so a
   build that can load a stranger's game carries the whole compiler. It is then as big
   as the native build and 18 to 27 times slower. Pulley has no place on the desktop.
2. **Size is not the risk.** `yapp-play` with Wasmtime is 9 to 13.5 MB stripped, not
   tens of MB. Downloading it on first use is still right, because the app is over its
   own size budget today.
3. **On macOS the native compiler needs a broad entitlement.** Under the hardened runtime
   it runs only with `allow-unsigned-executable-memory`. That belongs on `yapp-play`
   alone, never on the app.
4. **A one-frame kill budget is too tight.** A game stopped after 16 ms dies on a slow
   machine for being slow. The stop budget should be several frames.
5. **The game doesn't need a GPU or a window of its own.** The spike tried a third way
   to draw that the plan didn't list: the game sends its draw list and the app paints
   it. On the Mac that cost the app nothing measurable at 2,000 sprites, and the game
   process shrank from 210 MB of memory to 4 MB. On the Windows runner, with no GPU, it
   cost the app about a quarter of its frames, a little more than the other two ways
   did. I propose it replaces the pop-out as the first way to draw (section 5, fork 7),
   with that risk named.

What the spike could not tell: how fast Windows and Linux draw. The runners have no GPU,
so their drawing numbers show only that each path works there.

## 1. The table

One column per machine. Sizes are MB (1 MB = 1,000,000 bytes). "–" means not measured
there.

<!-- summary:begin -->
| | Mac (M5 Pro) | Windows runner | Linux runner |
|---|---|---|---|
| **1. Size**, stripped (gzipped), MB |  |  |  |
| Wasmtime with Cranelift | 9.0 (3.5) | 13.5 (4.5) | 12.4 (4.4) |
| … compiling on all cores | 9.1 (3.6) | 13.6 (4.6) | 12.5 (4.4) |
| … with Pulley as well | 9.1 (3.6) | 13.5 (4.5) | 12.5 (4.4) |
| Wasmtime, Pulley only, no compiler | 1.4 (0.6) | 1.6 (0.7) | 1.6 (0.7) |
| wasmi | 1.6 (0.6) | 1.7 (0.7) | 1.8 (0.7) |
| Wasmtime with Cranelift, window and renderer | 13.1 (5.3) | 20.7 (7.2) | 20.1 (7.5) |
| wasmi, window and renderer | 5.7 (2.4) | 9.0 (3.4) | 9.6 (3.8) |
| **2. Start**, process start to first frame, ms |  |  |  |
| Wasmtime, no window, p50 | 4.6 | 8.5 | 4.4 |
| wasmi, no window, p50 | 2.0 | 3.8 | 0.9 |
| Wasmtime, in a window, p50 (first run) | 363.2 (1272) | 104.9 (491) | 83.6 (1451) |
| Compiling a 1 MiB game: Wasmtime, one core | 322 | 722 | 674 |
| … on all cores | 34 | 274 | 258 |
| … wasmi (translating) | 10 | 16 | 16 |
| **The game's own work per frame**, with its limits on |  |  |  |
| 2,000 sprites, µs: Wasmtime native | 12 | 22 | 22 |
| … wasmi | 50 | 73 | 60 |
| … Pulley | 265 | 415 | 402 |
| A heavy step (Life, 256 × 256), ms: Wasmtime native | 1.32 | 1.48 | 1.46 |
| … wasmi | 6.21 | 11.17 | 12.87 |
| … Pulley | 30.12 | 39.41 | 31.32 |
| **3. Pop-out**, 2,000 sprites, Wasmtime native |  |  |  |
| Drawn by | Apple M5 Pro (Metal, IntegratedGpu) | Microsoft Basic Render Driver (Dx12, Cpu) | llvmpipe (LLVM 20.1.2, 256 bits) (Vulkan, Cpu) |
| Frames a second | 59.6 | 11.0 | 211.0 |
| All CPU work per frame, µs | 292 | 598 | 4094 |
| GPU pass, ms | 0.63 | 84.50 | 4.01 |
| CPU, % of one core | – | 186.1 | 279.5 |
| Memory, MB (footprint on macOS, else resident) | 210.0 | 53.0 | 128.4 |
| The app stand-in's frames a second, alone | 58.5 | 59.9 | – |
| … beside the pop-out | 59.9 | 53.0 | – |
| Its frame interval alone, ms p50 / p95 / p99 | 16.7 / 24.4 / 33.3 | 15.8 / 30.9 / 31.7 | – |
| … beside the pop-out | 16.7 / 16.9 / 24.7 | 16.2 / 32.1 / 33.3 | – |
| **4. Embedded by frame copy**, 720p60 over shared memory |  |  |  |
| The app stand-in's frames a second | 59.7 | 53.3 | – |
| Its frame interval, ms p50 / p95 / p99 | 16.7 / 24.7 / 25.7 | 16.1 / 31.8 / 32.4 | – |
| Game: draw and read back + hand over, ms | 1.27 + 0.08 | 95.65 + 0.20 | – |
| App: copy out of shared memory, ms | 0.11 | 0.19 | – |
| Produced to picked up, ms p50 / p95 | 10.1 / 13.5 | 108.4 / 128.0 | – |
| Game frames never shown | 27 of 601 | 0 of 102 | – |
| App / game memory, MB | 144.0 / 194.0 | 69.7 / 45.4 | – / – |
| **Embedded by draw list**, painted by the app (not in the plan) |  |  |  |
| The app stand-in's frames a second | 59.8 | 45.5 | – |
| Its frame interval, ms p50 / p95 / p99 | 16.7 / 19.9 / 25.2 | 16.4 / 32.0 / 32.4 | – |
| Produced to picked up, ms p50 / p95 | 14.4 / 16.3 | 8.5 / 15.9 | – |
| Game frames never shown | 30 of 601 | 162 of 603 | – |
| App / game memory, MB | 177.0 / 4.4 | 56.8 / 13.1 | – / – |
| **6. Sandbox** |  |  |  |
| Misbehaving games stopped | 22 of 22 | 22 of 22 | 22 of 22 |
| A well-behaved game ran afterwards | 4 of 4 | 4 of 4 | 4 of 4 |
| An endless loop stopped after, ms (16 ms budget) | 24.1 | 23.9 | 16.9 |
<!-- summary:end -->

How to read it:
- **Drawing on Windows and Linux is software.** Windows used WARP and Linux lavapipe.
  Their frame rates say nothing about a player's machine.
- **The Mac's on-screen rows were taken while a game was running on the same GPU.** The
  frame-interval tails (p95, p99) include that, and a sampling tool that paused each
  process for about 0.1 s every half second. The medians are sound.
- **The sampler weighs on the runners too.** On Windows it starts a PowerShell every
  half second, on four cores already busy drawing in software.
- **Memory is the physical footprint on macOS and resident memory elsewhere.** Compare
  it within a column, not across.
- **Windows binaries can't be stripped further:** the linker keeps symbols in a separate
  file, and the C runtime is linked in statically, as in the app.

## 2. What was built

- **`host`, a stand-in for `yapp-play`.** One WebAssembly engine per build, so each
  binary's size is that engine's:
  - Wasmtime with Cranelift, and the same compiling on all cores;
  - Wasmtime with Pulley as well;
  - Wasmtime with Pulley and no compiler;
  - Wasmtime with its default features, to show what choosing features saves;
  - wasmi.

  With the `window` feature it adds a winit window and a wgpu sprite renderer.
- **`embed-host`, a stand-in for the app.** A GPUI window with 40 rows of text that
  change every frame. It times its own frames alone, beside the pop-out, showing the
  game's copied frames, and painting the game's draw list itself.
- **The test games** are written as WebAssembly text, so no wasm toolchain was
  installed:
  - bouncing sprites, drawn with one host call each or as one list;
  - a 256 × 256 Game of Life step, as a heavy game;
  - a 1 MiB game of 2,000 functions, for load time;
  - five that misbehave.
- **For Wasmtime the games are components** importing only `draw` and `draw-list`. wasmi
  has no component model, so it runs the same code as core modules with a hand-made ABI.
- **The limits:** 64 MiB of memory, a 16 ms frame deadline by epoch interruption, or
  fuel.

## 3. Method and limits

- **Start** is timed from just before the process is spawned to its first frame, over 21
  runs (11 with a window). "First run" is the first launch after a build; later runs are
  warm. A disk-cold start was not measured: it needs `sudo purge`.
- **Frame times** are the game's `frame` call alone, 600 frames after a warm-up. The
  pop-out's "all CPU work" adds encoding and submitting the draw.
- **Embedded by frame copy:** the game renders 1280 × 720 off screen at 60 fps and reads
  the pixels back. They cross as BGRA in shared memory (or a pipe). The stand-in copies
  them into a GPUI `img`, as `share_video.rs` does for a screen share off macOS.
- **Embedded by draw list:** the game has no GPU. Each frame it writes 20 bytes per
  sprite down a pipe, and the stand-in paints them as GPUI quads or images.
- **"Produced to picked up"** runs from the game finishing a frame to the app's next
  frame using it. The two 60 Hz clocks are not in step, so anything under 16.7 ms is
  "within one frame".
- **Idle (question 5) was answered by construction.** The app links nothing from Play,
  and `yapp-play` runs only while a game does. Slice 1 adds the supervisor to the app,
  with a test that the app's size and idle numbers don't move.
- **Not the real app.** The stand-in has no call, no chat list, no images. The app's own
  frame time with a game docked is a slice 1 test.
- **One machine per system,** and the Mac is a fast one.

## 4. Findings

### Size

- **Cranelift is most of Wasmtime.** On the Mac the build without a compiler is 1.4 MB
  and the build with it 9.0 MB.
- **Choosing features saves 3.9 MB.** Wasmtime as `cargo add` gives it is 12.9 MB.
  Slice 1 should take only `runtime`, `cranelift`, `component-model`,
  `parallel-compilation` and `std`.
- **A window and renderer add 4.1 MB on the Mac** and 7 to 8 MB on Windows and Linux
  (winit and wgpu).
- **As a download** the whole of `yapp-play` is 5.3 MB on the Mac and about 7.5 MB on
  Windows and Linux, gzipped.
- **The app today:** the copy installed on this Mac is 70.4 MB, over the 64 MB budget in
  `packaging/size-budget.env`. Bundling `yapp-play` would add another 13 to 30 %.

### Start and loading

- **Without a window, start is 1 to 9 ms** on every engine and system.
- **With its own window, start is dominated by the GPU.** On the Mac: 363 ms at the
  median of ten warm starts, 475 ms at worst, and 1.3 s for the first launch. In one
  start the game was ready after 3.5 ms, the window after 67 ms and Metal after 201 ms.
  That meets the plan's 500 ms warm target with little room. The runners, drawing in software, took 84 to 105 ms warm and 0.5 to
  1.5 s the first time.
- **Compiling is the cost that grows with the game.** A 1 MiB game takes Cranelift 0.3 s
  on one core of the Mac and 0.7 s on a runner's. On all cores it takes 34 ms on the
  Mac's fifteen and about 0.27 s on a runner's four, for 0.1 MB more binary. wasmi
  translates the same game in 10 to 16 ms.
- **NaN canonicalisation** (for sims) adds about half again to compile time. On a
  float-heavy frame it added 3 to 16 %, with one Windows reading of 55 % that the same
  code in the other build didn't repeat.

### Speed

- **Any engine runs a simple game.** On the Mac, 2,000 moving sprites cost the game
  12 µs a frame natively, 50 µs in wasmi and 265 µs in Pulley, against a 16,700 µs
  frame. Native code was 2.7 to 4.1 times faster than wasmi across the three machines.
- **Only native code runs a heavy one.** With limits on, the Life step takes 1.3 to
  1.5 ms natively, 6 to 13 ms in wasmi (4.7 to 8.8 times slower) and 30 to 39 ms in
  Pulley.
- **Pulley is slower than wasmi everywhere:** 5 to 7 times on the sprite game and 2.4
  to 4.8 times on Life. Its opt-in faster loop (`pulley_assume_llvm_makes_tail_calls`),
  tried on the Mac only, made the sprite game about a fifth faster and Life no faster.
- **What limits cost on native code:**
  - Drawing as one list: nothing measurable.
  - The tight Life loop on the Mac: epoch interruption 2.4 times and fuel 3.6 times
    (0.54 ms to 1.32 and 1.97 ms). On the x86-64 runners: 1.4 and 1.6 times.
  - A call per sprite: nothing on the runners. On the Mac one build read 71 µs against
    39 µs with the epoch limit and the other build 48 against 38, so that row is noisy.
  - In wasmi, fuel costs 1 to 25 % on Life.
- **One list is cheaper than a call per sprite,** by 3 to 4 times natively (12 against
  39 µs for 2,000 on the Mac). Even 20,000 separate calls cost 0.4 to 0.9 ms, so an
  immediate-mode SDK is affordable; it should still hand the host one list a frame.

### Sandbox

- **Every misbehaving game was stopped** on every engine and system, 22 runs on each
  machine: an endless loop (by deadline and by fuel), endless allocation, 1 GiB of
  starting memory, endless recursion, and an import the host doesn't offer. A
  well-behaved game ran afterwards each time.
- **Refused at load, before any code ran:** the unknown import and the oversized
  memory.
- **Stopped in under 2 ms:** allocation and recursion.
- **The endless loop was stopped after 17 to 24 ms** for a 16 ms budget. The spike
  counts 1 ms sleeps, which run long. Slice 1 should set the deadline from a clock.
- **The budget itself is wrong** (verdict 4). Pulley's Life step takes over 16 ms and
  was killed by the frame deadline in the spike's own bench: the sandbox working as
  built, on a game that was only slow.

### The macOS hardened runtime

The app ships with the hardened runtime, and its entitlements file allows the microphone
and nothing else. Ad hoc signed the same way:

| Engine | Entitlement | Runs |
|---|---|---|
| wasmi | none | yes |
| Wasmtime, Pulley | none | yes |
| Wasmtime, native | none | no (killed) |
| Wasmtime, native | `com.apple.security.cs.allow-jit` | no (killed) |
| Wasmtime, native | `com.apple.security.cs.allow-unsigned-executable-memory` | yes |

`allow-jit` is not enough because Wasmtime 51 doesn't map its code with `MAP_JIT` (no
use of it in its source). Notarisation with this entitlement is *to verify* on a real
release build; it is one Apple documents for JIT compilers.

### Drawing: three ways

All at 2,000 sprites on the Mac, where the display paced everything at 60 fps. Memory is
the macOS physical footprint.

| | Pop-out: own window | Embedded: frames copied | Embedded: draw list |
|---|---|---|---|
| Who draws | `yapp-play`, with wgpu | `yapp-play`, then GPUI shows the picture | the app, with GPUI |
| Cost per frame | 0.3 ms of CPU, 0.6 ms of GPU | 1.3 ms to draw and read back, 0.1 ms to hand over, 0.1 ms to copy in the app | not separable from the app's frame |
| The app's frame interval, p50 / p95 | 16.7 / 16.9 ms | 16.7 / 24.7 ms | 16.7 / 19.9 ms |
| Alone, for comparison | 16.7 / 24.4 ms | | |
| Game frames never shown | none | 27 of 601 | 30 of 601 |
| Game process memory | 210 MB | 194 MB | 4.4 MB (1.6 MB with wasmi) |
| Start | 363 ms (first: 1.3 s) | as the pop-out | 5 ms |
| `yapp-play`, stripped | 13.1 MB | 13.1 MB | 9.0 MB |
| Crates the app would gain | none | none | none |
| Crates `yapp-play` needs | wasmtime, winit, wgpu | wasmtime, wgpu | wasmtime |

- **The frame copy is within the plan's budget** on this Mac: about 1.5 ms a frame
  against 4 ms, and within one frame of delay.
- **The draw list held 60 fps up to 20,000 quads** on the Mac.
- **On the Windows runner, drawn in software, every way cost the app frames.** The
  stand-in ran at 60 fps alone, 53 beside the pop-out, 53 with copied frames and 46
  painting 2,000 quads itself (52 in the run with wasmi). At 20,000 quads it fell to
  13 fps. The first CI run read 57 alone and 47, 49 and 46, so the three ways were
  level there. On a machine with no GPU the draw list is at best level with the others
  and at worst twice as dear for the app, and a cap on the list is what protects it.
- **With no GPU, the game's own renderer suffers more than the app does.** On that
  runner the game took 96 ms to draw and read back a frame, so the embedded picture ran
  at 10 fps. Sent as a draw list, the game's frames reached the app within one frame,
  and the app showed about three in four of them.
- **Game process memory on the Windows runner:** 53 MB with its own renderer, 13 MB
  without (4 MB with wasmi). The 200 MB saving is a macOS figure.
- **Linux has no embedded numbers.** On the runner's virtual screen (Xvfb) GPUI drew the
  stand-in's first frame and was never asked for another, in both runs. The pop-out, in
  winit, ran. Whether that is Xvfb alone is *to verify* on a real Linux desktop.
- **The frames "never shown"** in both embedded ways are two 60 Hz clocks out of step:
  the app sometimes sees two game frames in one of its own.
- **A GPU process of its own costs about 200 MB of footprint on macOS** before the game
  allocates anything.
- **GPUI doesn't draw a covered window.** A docked game pauses its drawing when the app
  is hidden, which is what we want. The game's logic keeps running in its own process.

## 5. ADR-0019: proposed decisions

### Decision 1, the runtime: keep Wasmtime, with four changes

- **Chosen:** Wasmtime with Cranelift on both sides, as the ADR says.
- **Why:**
  - With limits on it is 3 to 9 times faster than wasmi and about 20 times faster than
    Pulley.
  - It is 9 to 13.5 MB, not tens.
  - It has the component model, so one WIT package serves the client and the sim.
- **Change 1: the features are pinned** to `runtime`, `cranelift`, `component-model`,
  `parallel-compilation`, `std`. No Pulley, no cache, no WASI.
- **Change 2: on macOS, `yapp-play` gets its own entitlements file** with
  `allow-unsigned-executable-memory`. The app's file stays as it is, and a release check
  fails if the app ever gains it.
- **Change 3: budgets.**
  - A frame over 16 ms is a dropped frame.
  - A frame over 250 ms stops the game.
  - `init` gets 2 s.
  - Deadlines come from a clock, not from counted ticks.
- **Change 4: the draw import takes a list.** The SDK may offer immediate-mode calls and
  send one list a frame.
- **Self-critique:**
  - The entitlement is the broadest of the JIT ones. A compiler bug in `yapp-play` is
    easier to exploit with it than without. The process has no token, no network and no
    files, which is what bounds that.
  - Apple silicon is a tier 2 target for Wasmtime (less fuzzing than x86-64).
  - Compile time grows with the game. Parallel compilation hides it on many cores. A
    4-core machine waits about 0.27 s per MiB, so about a second for a several-MiB game
    (*to verify* with a real one).
- **The fallback is wasmi,** if the entitlement is refused or a platform forbids
  generated code:
  - **For it:** 1.6 MB, no entitlement, loads a 1 MiB game in 10 ms. Its README lists
    two outside audits of earlier versions (0.31, and 0.36 to 0.38).
  - **Against it:** no component model, so we would write our own ABI and bindings. Fuel
    is its only limit. Heavy games run 5 to 9 times slower.
- **Pulley is dropped.** The ADR's "middle option" is the worst of both.
- **Revisit when:** Wasmtime maps code with `MAP_JIT` (then `allow-jit` is enough), a
  mobile client is planned (iOS forbids generated code), or a real game's compile time is
  felt.

### Fork 2, a separate binary fetched on first use: confirmed

- **Chosen:** as the ADR says.
- **Why:** the app is already over its size budget, and Play would add 9 to 20 MB that
  most people never use. The download is 3.5 to 7.5 MB, a few seconds once.
- **Added reason:** the macOS entitlement. A separate binary is the only way to keep it
  off the app.
- **Self-critique:** the first Play of a release waits for a download, and each release
  signs and publishes one more artifact per platform.

### Fork 3, the SDK: confirmed, built earlier

- **Chosen:** our own small 2D API first, Bevy later as an adapter, macroquad not
  wrapped.
- **Why, from the numbers:**
  - A host call per sprite is affordable, so an immediate-mode API costs nothing.
  - A Bevy-sized game is where compile time and the heavy-game numbers start to matter.
    That is a reason to wait for one, not to rule it out.
- **Change (agreed with the founder 2026-12-19):** Pong is written with the SDK as the
  SDK grows, instead of by hand first. Slice 4 becomes the CLI, the template and docs.
- **Needs a yes:** the `wasm32` Rust target (an install) and `wit-bindgen` as a direct
  dependency of the SDK. The spike avoided both by writing games as text.
- **Not measured:** whether macroquad can run in the sandbox. Still *to verify*.

### Fork 7, drawing: the app paints the game's draw list

- **Chosen (a change to the ADR):** `yapp-play` has no window and no GPU. It sends a
  capped draw list each frame, and the app paints it with GPUI. The game shows docked in
  the voice room's stage, or in a second window of the app.
- **Why:**
  - The game is docked from the first slice, which the ADR's own self-critique wanted
    sooner than slice 7.
  - `yapp-play` needs neither winit nor wgpu: 4 to 8 MB smaller, a start of 5 ms
    instead of 363 on the Mac, and 40 MB (Windows runner) to 200 MB (Mac) less memory.
  - Text comes from the app's fonts for free. A renderer of our own would need a text
    stack.
  - Slice 1 loses its renderer and slice 7 mostly disappears.
- **What it costs:**
  - **The game's drawing runs on the app's frame.** The list is capped (proposed: 3,000
    items and a bound on total painted area), and the app skips the game's list when its
    own frame is late.
  - **The game can draw only what GPUI paints:** rectangles, rounded shapes, lines and
    paths, text, images. GPUI 0.3's `paint_image` takes no rotation, and there are no
    custom shaders. Paths and text at volume are *to verify*. Pong and a drawing game
    need neither.
- **Later, if a game needs more:** a renderer of our own in `yapp-play`, shown by frame
  copy. The spike measured that path within budget on the Mac, so it stays open. The WIT
  draw world is written so either painter can serve it.
- **Self-critique:**
  - This is measured on one fast Mac with a real GPU, and in software elsewhere. The
    one machine with no GPU is where it did worst for the app: in one of two runs a
    quarter of the app's frames at 2,000 quads, against a tenth for the other two ways.
    A slow Windows laptop may show the same. The real-Windows run in section 7 is there
    to find out before slice 1 builds its stage element, which comes last in the slice.
  - It moves the "GPU quota" of AGENT.md §15.2 from a process boundary to a cap on a
    list. A list that passes the cap but is still slow to paint is the case to test
    adversarially.
- **Revisit when:** a game needs rotation, shaders or more than the cap; or the app's
  frame time test fails on a slow machine.

### 3D: a picture item now, GPU 3D in its own ADR

The founder asked on 2026-12-19 where 3D went. The plan leaves it to its own ADR.

- **Proposed for slice 1:** one more draw item, "show this picture": pixels the game
  drew itself, capped in size. A game can then do software 3D inside the sandbox with no
  GPU access. The spike moved a 1280 × 720 picture between processes in 0.1 ms and
  copied it in the app in 0.1 ms. How fast a software rasteriser runs in Wasmtime was
  not measured.
- **GPU 3D** needs a renderer in `yapp-play` and games' own shaders reaching the GPU
  driver. That is a new attack surface with its own threat model and outside review. Its
  ADR is written after Pong and the party game ship.
- **Self-critique:** if GPU 3D is wanted within the next few slices, the ADR's original
  fork 7 (a window and renderer in `yapp-play`) builds the piece it needs, and this
  proposal does not.

## 6. Slice 1, as the numbers shape it

Smaller than planned: no renderer, no window, no winit.

- **`crates/play-wit`:** `yapp:play@0.1.0`, world `client`.
  - `draw` takes one list of items a frame: rect, rounded rect, line, text, image, and
    a picture of the game's own pixels.
  - The rest as planned: `input`, `time`, `random`, `session`, `log`.
- **`apps/play` (`yapp-play`):** Wasmtime with the pinned features.
  - Limits: the store limiter (64 MiB by default), the budgets of decision 1, and a
    linker holding only our imports.
  - The link to the app: length-prefixed, versioned frames on a pipe; draw lists capped
    at 64 KiB (about 3,000 items); a heartbeat.
- **App side, `client-core/src/play`:** the supervisor, as planned. No Wasmtime in the
  app.
- **App side, GPUI:** a `play_stage` element that paints the newest list and drops late
  ones, in the voice room and as its own window.
- **macOS packaging:** `packaging/macos/YAPP-Play.entitlements`, and the release check
  that the app's entitlements don't grow.
- **Test games** stay as WebAssembly text until the SDK's toolchain has its yes.

Key tests, beyond the plan's:
- `a_slow_frame_is_dropped_and_a_stuck_one_stops_the_game`
- `a_draw_list_over_the_cap_is_refused_and_the_game_goes_on`
- `the_app_skips_the_games_list_when_its_own_frame_is_late`
- `the_app_binary_has_no_wasmtime_and_no_new_entitlement`
- `the_apps_idle_cpu_and_memory_are_unchanged_with_play_built` (question 5, measured)

Order after slice 1, as agreed 2026-12-19: sessions (2), Pong written with the SDK (3),
the CLI and template (4), a drawing-and-guessing party game (5), the developer's backend
(6). Slice 7 is kept only as "a renderer of our own, when a game needs one".

## 7. Needs the founder

- **Fork 7:** the app paints the draw list (proposed), or `yapp-play` keeps its own
  window and renderer as the ADR says.
- **Crates for the app's workspace:** `wasmtime` with `cranelift` and
  `parallel-compilation`. With the proposal above, `winit` and `wgpu` are not needed.
- **The entitlement** on `yapp-play` for macOS.
- **A real Windows machine** for one run of the spike before the docked view is promised
  there. A friend's PC would do: `scripts/measure.sh <name> sizes headless windowed`.
- **Later, with the SDK:** the `wasm32` target and `wit-bindgen`.

## How to reproduce

```sh
cd spikes/play-runtime
scripts/measure.sh mac-m5pro sizes headless hardened pulley-tail
scripts/measure.sh mac-m5pro windowed     # opens windows in front for about three minutes
scripts/table.py results/mac-m5pro
scripts/table.py --summary results/mac-m5pro results/ci-windows-x64 results/ci-linux-x64
```

Windows and Linux: push to `spike/play-runtime`; the `play-spike` workflow runs the same
script and uploads `results/<machine>/`.
