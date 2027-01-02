# Benchmarks

Rules: no number is reported without (a) the exact command, (b) the machine, OS, compiler
and build profile, (c) the frozen input, and (d) the raw output file. Targets are
proposals, not results. Never compare RSS across operating systems as if it were the same
metric. CI regression thresholds are only set after stable multi-run baselines exist.

## Reference machines

| ID | Hardware | OS | Notes |
|---|---|---|---|
| `mac-m5pro` | Apple M5 Pro, 24 GB | macOS 27.0.1 (26A434) | Primary dev machine |
| `win-local` | _founder to fill in_ | Windows | Founder-run via `scripts/xplat/` |
| `win-markus` | AMD Ryzen 7 9800X3D, 32 GB, RTX 2080 Ti | Windows 11 Pro (26300) | Contributor-run via `scripts/xplat/` ([results](raw/win-markus/results.md)) |
| `cloud-small` | A container with 2 of a cloud computer's 4 virtual processors (Xeon, 2.3 GHz) and 4 GB | Linux 6.18 | As small as a rented server (`crowd.md`) |
| `linux-local` | _founder to fill in_ | Linux (record distro, X11/Wayland, GPU) | Founder-run via `scripts/xplat/` |

Every results file also records `rustc -Vv`, the git commit, the build profile and the
display refresh rate.

## M0 desktop targets (proposed, from AGENT.md §12)

| Metric | Stretch | Initial ceiling |
|---|---|---|
| Idle process-tree memory | ≤ 80 MB | ≤ 150 MB |
| Cold launch → interactive cached chat | ≤ 500 ms | ≤ 1 s |
| Cached channel switch p95 | ≤ 50 ms | — |
| Scroll frame time p95 (60 Hz display) | ≤ 16.7 ms | — |
| Idle CPU over 60 s | < 1 % of one core | — |
| Package size | ≤ 25 MB | — |

## Metric definitions

- **Interactive:** the first frame that shows the fixture channel's newest messages and a
  focused composer that accepts input. Each app writes a monotonic timestamp marker
  (`YAPP_MARK interactive <ns>`) to stdout at that frame, measured from process start as
  reported by the OS.
- **Cold launch:** the first launch after a reboot is impractical to repeat, so "cold"
  means the first launch after `sudo purge` (macOS), or after dropping caches (Linux:
  `echo 3 > /proc/sys/vm/drop_caches`). Windows has no reliable equivalent, so we report
  only **warm** there. **Warm** means the median of runs 2–11.
- **Process-tree memory:** the sum over the app process, its children and its attributed
  helper processes. On macOS, WKWebView WebContent/Networking/GPU processes are XPC
  services, not children. They are attributed by diffing the WebKit process set before and
  after launch, with Safari and other WebKit apps closed. We report both RSS and
  `phys_footprint` (`footprint` tool) on macOS, working set and private bytes on Windows,
  and RSS and PSS on Linux. Measured 30 s after "interactive" with no input.
- **Idle CPU:** CPU time delta (user + system) of the process tree over 60 s with no
  input, after a 10 s settle period, divided by wall time.
- **Scroll frame time:** each app's `--bench-scroll` mode scrolls the 100k-message fixture
  channel programmatically at a fixed rate (3000 px/s for 20 s) and records presented-frame
  intervals from the toolkit's frame callback (GPUI) or `requestAnimationFrame` (Tauri).
  Reports p50, p95, p99 and the count of frames over 16.7 ms and 33.4 ms.
- **Channel switch:** `--bench-switch` switches between 10 cached channels 200 times and
  measures command dispatch → first presented frame showing the target channel. Every
  switch is also recorded with its channels, so the times can be read per target
  channel (`switch_by_channel`, below).
- **Thread open:** `--bench-thread` (GPUI, fixture v2) opens the busiest cached thread
  of the open channel (`general`'s 5,000 replies) 200 times, closing it in between, and
  measures command dispatch → first presented frame showing it, as for a switch.
- **Workload parity (GPUI vs Tauri):**
  - **Switch:** both keep a channel's row index across switches and refresh it on a
    revisit (GPUI `views.rs`, Tauri `channel_open`). The first visit builds it.
  - **Scroll:** GPUI fetches rows synchronously while rendering, so a slow fetch shows up
    as a long frame. Tauri fetches rows asynchronously over IPC and draws placeholders,
    so a slow fetch shows up as `blank_frames` (frames with at least one visible
    placeholder) while the frame times stay smooth. Read the two together.
  - **Thread policy:** both read the local SQLite cache synchronously on the app's main
    or UI thread. That is GPUI's render, and Tauri 2's non-`async` commands, which run on
    the main thread. Neither prototype moves cache reads off the UI thread.
  - **Windows:** both release builds use the Windows GUI subsystem, so neither opens a
    console window.
- **Warm summary:** `yapp-bench` records every run, but its `summary` skips the first
  `summary_warmup_runs` runs: 1 for launch (so warm means runs 2–11), 0 for scroll and
  switch. Override with `--warmup`.
- **Typing latency:** keydown → next presented frame with the glyph, via in-app
  instrumentation. Reported, not gated, in M0.

## Frozen inputs

Fixtures come from `crates/fixtures` with a fixed seed. The fixture spec, seed and SHA-256
of the generated database are recorded in `docs/benchmarks/fixtures.md` when generated.
Changing the generator requires a new fixture version.

## Layout

```
docs/benchmarks/
  README.md          this file
  fixtures.md        fixture spec, seed, checksums
  m0-desktop.md      UI comparison results (tables)
  m0-server.md       server load results (tables)
  crowd.md           how many people one small server carries, and what gives way first
  access.md          the rule for who can read a channel, before and after channel bans
  threads.md         fixture v2 against v1: the threads benchmark guard
  share.md           screen sharing: delay, drops, bitrate, CPU, memory, the voice (M2b)
  opening.md         what the first frame of something seen before must have, and its requests
  voice.md           mouth-to-ear delay per noise preset, the join timeline, the by-hand protocol
  raw/<machine>/<date>-<bench>.json   raw outputs, committed
```

## Harness (`yapp-bench`)

`benchmarks/harness` builds `yapp-bench`. It launches a desktop prototype repeatedly and
writes one JSON report per configuration.

```sh
cargo build --release -p yapp-bench
./target/release/yapp-bench desktop --app <exe> --fixture benchmarks/out/fixture-v1.sqlite3 \
  --machine mac-m5pro --runs 11 --out docs/benchmarks/raw/mac-m5pro/<date>-<app>-launch.json
# --mode scroll | switch | thread: the app runs its own --bench-scroll / --bench-switch /
#   --bench-thread benchmark and writes numeric metrics as JSON to $YAPP_BENCH_OUT.
# --webkit: also count com.apple.WebKit.* helpers that appear after launch
#   (WKWebView content processes are not children of the app on macOS).
./target/release/yapp-bench machine   # the machine description stored in every report
```

Launch mode, per run:

1. Spawn the app with `YAPP_FIXTURE`.
2. Record every `YAPP_MARK <name> <ns>` line on stdout until `interactive` appears.
3. Wait 30 s, then sample the process tree: summed RSS, and on macOS summed
   `phys_footprint` from `footprint -f bytes`.
4. Settle 10 s, then measure CPU time over 60 s as a percentage of one core.
5. Kill the app and its descendants.

The report:

- Shape: `{schema: 2, machine_id, machine, app, runs, summary, switch_by_channel}`.
  Schema 2 added `switch_by_channel`, each run's `switches` and the stderr log; the rest
  is as in schema 1.
- `summary` holds median, nearest-rank p95, min, max and n for every metric. With 11
  runs, p95 is the maximum.
- Switch mode: each run keeps its `switches` (`from`, `to`, `painted_ms`,
  `next_frame_ms`, in order), as the app wrote them to `YAPP_BENCH_OUT`.
  `switch_by_channel` pools the counted runs per target channel: `from` (how many
  switches came from each channel), plus `painted` and `next_frame`, each with `n` and
  nearest-rank `p50_ms`, `p95_ms` and `max_ms`. The same table, slowest first, is printed
  to stderr.
- The app's stderr is kept in `<out>.stderr.log` (e.g. `…-gpui-switch.stderr.log`): the
  last 32 KiB of each run (`--stderr-kib`), under a header with the run's outcome. It is
  scrubbed of the home path, user name and host name, as the `scripts/xplat` logs are.
  A line over 64 KiB keeps only its start, marked `[truncated]`.
  A failed or stalled run also prints its last 20 lines with the error.
  `--bench-switch` logs each switch it starts, so a stall shows where it stopped.
- A run whose RSS still reads as 0 after one second of retries omits `memory_rss_mb`
  rather than recording 0.

Checked by `benchmarks/harness/tests/`:

- process-tree discovery;
- mark parsing;
- summary statistics, and per-channel switch statistics (`switches.rs`);
- bounding (`tail.rs`) and scrubbing (`redact.rs`) of the app's stderr;
- end-to-end runs against scripted fake apps: launch and scroll (`proc_tree.rs`), and
  switch, the stderr log and a stalled run (`switch_mode.rs`).

`cargo run --release -p yapp-gpui --example switch_probe -- <fixture copy>` times the
cache side of each switch per channel without a window, where frames can't run
(`notes/switch-general.md`). `--example thread_probe` does the same for opening a
thread (fixture v2), and `-p yapp-fixtures --example search_probe` times local search.

### A real window that moves, and at rest

```sh
cargo build --profile dist -p yapp-gpui --bin yapp-gpui --features drawing-bench
YAPP_FIXTURE=<fixture copy> YAPP_BENCH_OUT=<file.json> target/dist/yapp-gpui --bench-moves
```

It opens the chat and takes about 75 seconds: at rest, with the AI field open, with a made-up agent
at work (the ball turns and the light goes round the field), and while the field grows and shrinks
without a stop, 10 seconds each. For each part it says how many pictures the window drew, how many
that is a second, and the longest time between two. For the last, where every refresh of the screen
has something new, also how many refreshes were `missed`. At rest 0 is right. Leave the window in
front and the computer alone: `in_front` says 0 if it wasn't, and then a ball and a light stand
still (`apps/desktop-gpui/src/bench/moves.rs`).

### Drawing without a window

`--mode scroll` and `switch` need the front of an unlocked screen, and there a frame waits
for the display: one that takes twice as long looks the same until it's late. To compare two
builds, count what a frame costs the processor instead:

```sh
cargo build --profile dist -p yapp-desktop --example drawing --features drawing-bench
/usr/bin/time -l target/dist/examples/drawing <fixture copy>   # -v on Linux
```

It lays out and paints the whole chat 1,200 times while scrolling, 1,200 times standing still and
through 200 channel switches, then pushes the wheel 1,200 times over the chat and over three pages
of Settings (from the event until the frame is painted), adds messages to a list of 100,000, makes
50 profile pictures small and scrolls through lines on a panel, and prints the middle, 95th
percentile and slowest of each. Nothing is shown, and what the graphics card does isn't in it
(`apps/desktop-gpui/src/drawing_bench.rs`). On a Mac, `time -l` adds the instructions, which hardly
move with what else the computer is doing; the times do, so run
the builds in turns, each on a fresh copy of the fixture.

`drawing lines` does only the lines on a panel, and needs no fixture: 60 letters by 14 rows,
scrolling by a line a frame, 1,200 frames each. On 2026-12-25, a release build on a busy Mac
(load 7), the processor's work alone:

| Sheet | Middle | 95th percentile | Slowest | Over 4 ms |
|---|---|---|---|---|
| 200 lines, plain | 0.119 ms | 0.222 ms | 1.018 ms | 0 |
| 200 lines, a new colour every 4 letters | 0.175 ms | 0.305 ms | 0.760 ms | 0 |
| 2,000 lines, plain | 0.136 ms | 0.240 ms | 0.428 ms | 0 |
| 2,000 lines, a new colour every 4 letters | 0.180 ms | 0.301 ms | 0.429 ms | 0 |
| 200 lines of Chinese characters, no two the same | 0.079 ms | 3.560 ms | 6.194 ms | 38 |

The last is made up: a font is looked for once for each character, and 60 new ones come in
with a line. Page Down onto a whole box of them wasn't measured.

`drawing ball <folder>` puts pictures of everything an agent's ball does in a folder. With a
fixture after it, those of a job's page in the chat too, and it prints what a frame of that page
costs, as each move of the ball draws the whole window. Then the agent works for an hour, drawn
by the app's own timers, 30 times a second. On 2027-01-01, a release build on a busy Mac
(load 12), the processor's work alone: 0.35 ms a frame in the middle, 0.66 ms at the 95th
percentile, and over the hour 0.7 % of a core, no more in the last minute than in the first.

`drawing card <folder>` needs no fixture. What an agent made, a thread and a picture open from the
chat and go back: pictures of both ways, dark and light, wide and narrow, and what the frames on
the way cost.

`drawing ai <folder> <fixture>` does the same for the message field that asks an agent: pictures
of it in dark and light and at each moment of its light, a frame as it turns to AI and back, a minute
of each of those moments as the app's own timers have them drawn, and an hour in which the agent
works. On 2027-01-02, a release build on a busy Mac: 0.75 % of a core while the light breathes and
somebody is there, 1.7 to 2.3 % while the agent thinks or builds, 2.9 % over the hour (2.8 before the
light breathed), and nothing at all in the chat, while the agent waits for you, and once nobody did
anything for 30 seconds.

`drawing fields <folder> <fixture>` puts pictures of every other message field in a folder: a
channel's, a thread's and a direct message's, with a command and with code.

`drawing beside <folder>` puts pictures of the panel beside a channel in a folder, with agents at
work and at rest, and people. It needs no fixture, and prints what an hour costs with all of them at
rest and with one at work.

`drawing sends <folder> <fixture>` sends a message to people and one to an agent, dark and light:
pictures of the words on their way to their row, and how long each frame of that takes. On 2027-01-01,
a release build on a busy Mac (load 11 to 13), six times: 0.6 to 1.0 ms a frame in the middle, 1.5 ms at
most at the 95th percentile, and 2.2 ms for the slowest of 3,192.

`drawing gifs <fixture>` adds six GIFs to a chat, one after the other, whose frames stay for 100,
100, 100, 70, 50 and 40 ms (#872), and lets 20 seconds go by on a screen of 60 and of 240 Hz. It says
how many pictures of the window a second that makes, which parts are drawn for them, and what one
drawing costs for everything, for the messages and for a small view. On 2027-01-01, a release build on
a busy Mac (load 10), the processor's work alone, three runs in turns with the build before:

| Screen | GIFs each at their own moment | In step |
|---|---|---|
| 60 Hz | 49.3 pictures a second, 1.3 to 1.6 % of a core | 40.0, 1.0 to 1.3 % |
| 240 Hz | 76.5 pictures a second, 1.7 to 2.4 % of a core | 48.6, 1.2 to 1.7 % |

Of the cached parts only the messages are drawn for them. That takes 0.24 ms in the middle, and the
least one can draw in the window 0.12 ms.

`drawing work <folder>` puts pictures of an agent at work in a folder, from the order in the chat
to what came of it: dark and light, in a wide and a narrow window, and each change on its way in `moves`.
It needs no fixture, and prints what the frames cost in which an agent's ball goes from the field to its
entry, ten times over.

`drawing page` writes in a doc of 48,000 characters in the Docs editor, 300 letters at each
place, each through the window as a key comes and until the frame with it is painted. The
goal is 16 ms. On 2026-12-28, a debug build (`cargo build -p yapp-desktop --example drawing
--features drawing-bench`) on a Windows PC that was building something else, the processor's
work alone:

| Page | A letter in the middle: middle | 95th percentile | Slowest | Opened: middle | Another width: middle |
|---|---|---|---|---|---|
| 2,000 lines | 0.717 ms | 1.113 ms | 2.054 ms | 27.0 ms | 11.7 ms |
| 60 long paragraphs | 1.420 ms | 2.202 ms | 3.958 ms | 20.1 ms | 15.2 ms |
| 2,000 lines of Markdown | 1.159 ms | 1.944 ms | 4.649 ms | 35.0 ms | 19.2 ms |
| One paragraph | 29.131 ms | 36.074 ms | 40.861 ms | 46.7 ms | 41.1 ms |

With a screen reader the first three take 2 to 5 ms a letter, 10.5 at most. The last misses
the goal in a debug build, as all of a paragraph is shaped when a letter in it changes: a
release build hasn't been measured. It also prints what the rule for writing together costs
for one letter (`yapp_domain::DocEdit`): 0.17 ms to put it into the text, and 0.001 ms to move
it past another.

The CPU unit was checked by hand: a busy loop reads about 100% of one core.
