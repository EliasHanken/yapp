# Screen-share measurements (M2b slice 5)

These measurements show what a screen share costs and how late it arrives. They were
taken on the reference Mac with **generated frames**, not a real screen capture: a real
capture needs the founder at the Mac (macOS asks for permission), so ScreenCaptureKit
isn't in these numbers. Read "What these numbers can't tell" before quoting any of them.
Plan: [plans/2026-12-15-m2b.md](../plans/2026-12-15-m2b.md), slice 5.

## Conditions

| | |
|---|---|
| Machine | `mac-m5pro`: Apple M5 Pro (15 cores), 24 GB, macOS 27.0.1 (26A434) |
| Build | `cargo test --release` (release profile with debug info), rustc 1.100.0, commit `f74b554` plus this branch |
| Media server | LiveKit v1.14.0 in Docker Desktop 29.9.3 (`--dev`), on loopback, with no network impairment |
| Call | YAPP's server and two headless participants in **one process**, talking to that LiveKit |
| Shared | `TestPattern`: grey bars moving 8 px a frame, with a time stamp in the top-left corner. It sends 1920×1080 at 60 and at 30 fps, and 1280×720 at 30 fps, as one H.264 layer. On macOS, H.264 is encoded and decoded by VideoToolbox |
| Phases | 40 s each, 2 rounds per size, on 2026-12-16 between 00:24 and 00:46 UTC |
| Machine load | Other agents were building on the same Mac. Load averages at the start of each run were 3 to 36 (recorded in the raw file) |

Raw output: [raw/mac-m5pro/2026-12-16-share-bench.txt](raw/mac-m5pro/2026-12-16-share-bench.txt).

## How it measures

`crates/media-livekit/tests/share_bench.rs` (its header has the details):

- alice shares the pattern and sends a 100 ms tone burst every second; bob watches.
- Each frame is stamped with the wall clock just before it goes to libwebrtc
  (`capture::stamp`: 48 bits of microseconds as black and white squares, with a
  checksum). Bob's app takes each decoded frame when `ClientEvent::ShareFrame` says one
  is waiting, reads the stamp back, and records how old it is.
- Everything runs in one process, so CPU is split by phase:
  - **call**: the voice call only;
  - **painting**: a second pattern generating frames into nowhere;
  - **sharing**: alice shares and nobody watches;
  - **watching**: bob watches as well;
  - **call again**: the share has stopped.

  The process CPU time comes from `ps` and memory from `footprint`. Comparing "call"
  with "call again" shows how much the baseline drifts.
- Frame counts, bitrate and drops come from libwebrtc's stats, through `CallStats`'
  share video (#121).

## Results

**Capture-to-display delay.** This is the time from the stamp to bob's app holding the
decoded frame. All frames were taken, and every stamp read back.

| Share | Round | p50 | p95 | p99 | max |
|---|---|---|---|---|---|
| 1080p60 | 1 | 22.2 ms | 29.9 ms | 32.0 ms | 62.5 ms |
| 1080p60 | 2 | 22.4 ms | 34.4 ms | 39.8 ms | 79.4 ms |
| 1080p30 | 1 | 23.5 ms | 26.1 ms | 27.1 ms | 62.5 ms |
| 1080p30 | 2 | 38.3 ms | 43.9 ms | 45.1 ms | 78.3 ms |
| 720p30 | 1 | 20.6 ms | 22.7 ms | 24.0 ms | 53.4 ms |
| 720p30 | 2 | 25.2 ms | 27.6 ms | 28.7 ms | 75.7 ms |

The p50 was 21–25 ms in five runs out of six. One 1080p30 run was 38 ms throughout. We
don't know why: that run started at a load average of 13.

**Frames and drops.** Each run lasted 40 s, at about 2,340 frames at 60 fps and 1,170 at
30 fps.

| Share | Sent | Not encoded (sender's drops) | Received and decoded | Dropped by the decoder | Taken by the app |
|---|---|---|---|---|---|
| 1080p60 | 60.0 fps | 0–1 | 60.0 fps | 0 | 60.0 a second |
| 1080p30 | 30.0 fps | 0 | 30.0 fps | 0 | 30.0 a second |
| 720p30 | 30.0 fps | 0–1 | 30.0 fps | 0 | 30.0 a second |

The frames sent and decoded per run matched to within 2. The two counts are sampled a
moment apart, so a difference that small isn't a loss.

**Bitrate**, for this pattern only (see below):

| Share | Mean | Highest 1 s sample |
|---|---|---|
| 1080p60 | 1.67 Mbit/s | 1.80 Mbit/s |
| 1080p30 | 0.84 Mbit/s | 0.95 Mbit/s |
| 720p30 | 0.39 Mbit/s | 0.52 Mbit/s |

**CPU**, as a percentage of one core for the whole process: YAPP's server, both clients
and their voice. The costs are differences between phases, round 1 / round 2:

| Share | Call alone | Generating frames | Sender (sharing − painting) | Watcher (watching − sharing) | Drift (call again − call) |
|---|---|---|---|---|---|
| 1080p60 | 5.7 / 5.8 | −1.5 / −0.1 | +5.1 / +3.3 | −0.4 / +2.0 | −0.4 / −0.8 |
| 1080p30 | 5.4 / 4.8 | +0.7 / +1.0 | −1.2 / +1.8 | +3.3 / +5.3 | +0.4 / +4.7 |
| 720p30 | 8.4 / 9.7 | +0.6 / 0.0 | +3.2 / +2.4 | −0.6 / +2.2 | −2.8 / −0.1 |

With the baseline drifting by up to 5 points, all this says is that **sending and
watching a 1080p60 share each cost at most about 5 % of one core** on this Mac. Their real
size is somewhere below the noise. That fits encoding and decoding on VideoToolbox, not
the CPU. The process stayed under 15 % of one core with everything running.

**Memory** (process footprint): 23–44 MiB with the call alone, and 31–69 MiB while
watching. Per run that is −5 to +25 MiB. The extra memory wasn't given back after the share
stopped ("call again": 30–70 MiB). That is the allocator keeping freed memory, not
necessarily a leak: tests/sharing.rs checks that no task, thread, track or watch is left.

**The voice while sharing.**
- Bob's loss of alice's audio was 0.00 % in every phase of every run.
- Mean jitter was 0.0–2.5 ms.
- In four runs, the median time until each burst was heard stayed within 1.5 ms across
  all five phases.
- In the two 1080p60 runs it moved by about 20 ms. In round 1 it fell from 65 to 45 ms
  when the share started, and stayed there. In round 2 it rose from 56 to 76 ms during
  "painting" only, with no share, and came back. Neither step was sharing making the
  voice later. They look like the jitter buffer settling at another level.
- In short: no effect of sharing on the voice's loss or delay could be measured. The
  burst delay includes the headless talker's fixed queue, so it is for comparing
  phases, not a mouth-to-ear figure (M2a measured that: [research/livekit-spike.md,
  section 11](../research/livekit-spike.md)).

**Over a bad network** (`tests/share_impaired.rs`, the same 720p30 share with netem on
LiveKit's side; it runs in CI):

| Network | Mac, Docker Desktop | CI, Linux (#121) |
|---|---|---|
| loopback | 30.0 fps, 383 kbit/s | 29.9 fps, 367 kbit/s |
| 5 % loss | 29.9 fps | 29.9 fps |
| 150 ± 30 ms delay | 29.9 fps | 29.8 fps |
| 20 % loss | 30.4 fps | 16.1 fps |

In every row the share kept its size (1280×720) and the voice was still heard.

At 20 % loss a share could freeze for several seconds on Linux: a packet lost for good
stops the picture until the next keyframe, and libwebrtc asks for one only after about
3 s. Since then a watched share that loses packets gets repair packets (FlexFEC), and a
stalled one asks for a keyframe after 1 s; the test now requires frames again within 3 s and at
least 5 fps at 20 % loss. What that changed, and costs, is in
[research/share-loss.md](../research/share-loss.md).

## Against the slice 0 spike's real capture

The slice 0 spike did capture with ScreenCaptureKit, on the same Mac. It used a window
of its own, so no permission was needed, but the screen was locked. Its numbers are in
`docs/research/screen-capture.md`, section 2, on the `research/screen-capture` branch
(draft PR #78, not merged yet: code on main already refers to that document).

- At 1080p60 its delay was 39 ms p50 and 76 ms p95, against 22 ms p50 here. Its delay
  starts when the window drew a frame, so it also includes compositing and capture.
- ScreenCaptureKit delivered 55–57 of 60 frames a second.
- The sender cost about 6 % of one core and the watcher 3–4 %, plus 8–13 points of
  WindowServer.
- The GPU, for the whole Mac, was at about 16 %.

Those runs went through the spike's own code, not the app's, so they are a guide, not a
measurement of M2b's code.

## A page that stood still and is then scrolled (#1064)

`scrolled_after_a_rest_1080p`, 2027-01-01, on an Apple silicon Mac mini: a drawn page of small text
that hands over nothing while it stands still, as macOS does, and is scrolled now and then.
1080p60 at up to 6 Mbit/s, through a LiveKit, 12 seconds of each, three rounds before and after the
last picture was sent again meanwhile (`share/resting.rs`). Other work ran on the Mac at times.

| | Before | After |
|---|---|---|
| Scrolled while a mark blinks: late, p50 | 1.30–1.49 s | 0.19–0.20 s |
| The same, p95 | 1.86–2.01 s | 0.25–0.36 s |
| First picture for who opens it while still | none within 20 s | 0.29–0.34 s |
| Still and watched: sent | nothing | 0.15 Mbit/s |
| Still and watched: both apps, of one core | 6–7 % | 12–17 % |

At 5, 10 and 15 pictures a second it was still 0.9 to 1.5 s late, and at 30 about 0.4 s (one round
each).

## What these numbers can't tell

- **ScreenCaptureKit's cost and delay.** A real capture spends its own time and power,
  and delivers each frame some time after the screen changed. None of that is here. The delay above starts when a frame
  is ready, not when the screen changed.
- **The real capture path.** ScreenCaptureKit hands IOSurface-backed NV12 frames straight
  to the hardware encoder. The pattern makes I420 frames in memory, which libwebrtc has
  to hand to VideoToolbox. The two paths cost different amounts, in either direction.
- **GPU, media engine and power.** These weren't measured: that needs
  `sudo powermetrics`. VideoToolbox's work doesn't show in process CPU.
- **Drawing.** The delay stops when the app holds the decoded frame. GPUI draws it at the
  next refresh (up to 8 ms at 120 Hz, 17 ms at 60 Hz), and then the compositor and the
  display add their own delay.
- **Real content.** The pattern is simple and compresses well. Text, UI detail,
  scrolling and video cost more bits, up to the share's cap of 6 Mbit/s at 1080p, and
  may make the encoder drop frames. These bitrates are not a forecast for real use.
- **A real network, and more watchers.** Everything here is on one machine over
  loopback, with one watcher and no TURN relay. LiveKit's forwarding cost isn't measured.
  (Its container showed 0.2–0.6 % CPU in a single reading after each run.)
- **Windows and Linux** weren't measured. **4K and AV1** weren't tried. Nothing here
  claims either.

## Rerunning it

Start a LiveKit as in the header of `crates/media-livekit/tests/calls.rs`. Then, from the
repository root:

```sh
YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
  YAPP_TEST_LIVEKIT_SECRET=secret YAPP_BENCH_SECONDS=40 \
  cargo test --release -p yapp-media-livekit --test media_livekit share_bench:: -- --ignored \
  --nocapture --test-threads=1
```

That runs all three sizes, about 3.5 minutes each. Run it twice for two rounds. Close
other heavy work first, and note the load average (`sysctl vm.loadavg`).
