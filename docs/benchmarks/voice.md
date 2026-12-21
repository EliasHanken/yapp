# Voice: mouth-to-ear delay and joining (Fast voice)

How long a voice takes from one person's microphone to the other's ear, stage by stage,
and how long joining takes. The Fast voice plan's rule (docs/plans/2026-12-20-fast-voice.md,
"Measurement") applies: **no speed claim without a measurement**. Nothing here compares
YAPP with Discord. Only the by-hand protocol below can do that, run on the same devices
on the same day, and it hasn't been run yet.

The first numbers come from the reference Mac. They use injected audio and no devices,
on loopback. Read "What these numbers can't tell" before you quote any of them.

## Conditions (first numbers, 2026-12-21)

| | |
|---|---|
| Machine | `mac-m5pro`: Apple M5 Pro, 24 GB, macOS 27.0.1 |
| Build | `cargo test` debug profile (as CI runs it), rustc 1.100.0, `main` at `7f23a730` plus this branch |
| Media server | LiveKit v1.14.0 (linux/arm64, `--dev`, `crates/media-livekit/tests/livekit.yaml`) in Docker Desktop 29.9.3 on 127.0.0.1, no network impairment |
| Call | A talker and a listener in **one process**, so there's one clock; headless, with no microphone and no speaker |
| Machine load | Other agents were building on the same Mac. Load averages were 3 to 5 (in the raw file) |

Raw output: [raw/mac-m5pro/2026-12-21-voice-rig.txt](raw/mac-m5pro/2026-12-21-voice-rig.txt).
Baseline for the regression check: [raw/mac-m5pro/2026-12-21-voice-baseline.json](raw/mac-m5pro/2026-12-21-voice-baseline.json).

## How it measures

**The sound** (`crates/media-livekit/tests/support/onset.rs`) is silence with a 100 ms
burst every half second. Each burst is a held vowel: a 160 Hz buzz with twelve
harmonics, about -9 dBFS at its peak. It's voiced on purpose: noise suppression keeps it
as it would keep a voice, whereas a pure tone or a click is what Strong is built to
remove. An **onset** is the first sample louder than 2,000 after at least 100 ms without
one. A reading is therefore as fine as one sample (21 µs), not one 10 ms frame. Each
burst starts at a different place in its frame.

**Each preset's processing alone** (`src/noise/delay_tests.rs`, a normal unit test that
runs in every `cargo test`) sends the bursts through each preset's chain with no call, and
compares onsets out with onsets in. There are two kinds of chain, matching the two ways
calls run:
- **Device calls**: libwebrtc's audio processing as each preset sets it, with our
  processor in its capture hook. Echo cancellation is always on. Standard adds libwebrtc's
  suppressor. Off and Standard keep libwebrtc's gain control. Strong runs DFN3 and then
  our own gain control. The test uses a standalone audio processing module, so the device
  module's own module may be configured slightly differently.
- **Headless calls** (bots, and the rig): our processor alone.

DFN3's results are always waited for, so this measures the chain's delay, not whether a
machine keeps up with it.

A filter that reshapes the vowel's rising edge could move where it crosses the threshold
without delaying the sound. So wherever noise gets through (every chain but Strong,
which takes noise out), the test checks each onset reading by cross-correlation of
white-noise bursts: the lag at which the whole waveform out best matches the one in. It
asserts the two agree within 1 ms. The vowel can't serve as its own check: it repeats
every 6.25 ms, so a filter that shifts its harmonics' phases moves its correlation peak.
Tried, it read 4.6 ms over the onset for every part, the high-pass filter included.

**The rig over LiveKit** (`crates/media-livekit/tests/mouth_to_ear.rs`):
- A talker joins through our call engine, headless, with each preset in turn. It hands
  libwebrtc one frame every 10 ms with no queue, as a microphone does (`Pace::Live`).
- A listener in the same room times each burst. Each delay runs from the burst's first
  loud sample going in to its first loud sample coming out. A talker's frame counts as
  starting when it's made; a listener's counts as starting when it arrives.
- Next to each number the rig reports the listener's jitter buffer (libwebrtc's
  `jitterBufferDelay`, `jitterBufferTargetDelay` and `jitterBufferMinimumDelay`, each
  divided by `jitterBufferEmittedCount`, over the measured bursts), any concealed audio,
  and DFN3's frames and stand-ins on the talker's side.
- Each run has 3 bursts that aren't measured, then 16 that are.

What a reading **includes**:
- our processing as headless calls run it;
- libwebrtc taking the frame;
- Opus encoding into 20 ms packets, with DTX and RED as in the app;
- the network to LiveKit and back (loopback and Docker's port forwarding);
- LiveKit forwarding the audio;
- the jitter buffer and decoding;
- playout pulling 10 ms frames.

What it **leaves out**: microphone and speaker buffers, echo cancellation, and Bluetooth.
Headless Off and Standard are the same path, because a headless call has no libwebrtc
audio processing. Standard's own cost therefore comes from the offline numbers.

**The join timeline** (`join_timeline` in the same file) does five joins. In each,
someone is already in the room, and the talker joins through our engine saying the vowel
from the start. It records the time from "join" to each of these steps:
- the pass minted (locally here; in the app it's the server's join answer);
- the call connected (our `connect`, with the microphone published in the join request);
- the listener: track subscribed, first audio frame, first loud sample.

The steps inside the SDK's `Room::connect` (signalling, ICE, DTLS, first packet) aren't
separated. The SDK doesn't expose them. libwebrtc's stats, which do show ICE and DTLS
state, are cached for 50 ms, which is longer than the whole connect on loopback. A first
version polled them every 2 ms: answer, ICE and DTLS all read the same instant, and "first
packet sent" came after the listener had already heard it.

For real joins, our engine now logs its own split at info (`call connected`, with
`devices_ms` and `room_ms`), and the SDK logs "connection setup took N ms". Start the app
from a terminal with `RUST_LOG=warn,yapp_media_livekit=info,livekit=info` to see both.

## Results

### Each preset's processing alone (offline, the same on any machine)

| Preset | Device call: onset | Device call: noise cross-correlation | Headless call |
|---|---|---|---|
| Off | 4.96 ms | 5.33 ms | 0 |
| Standard | 10.96 ms | 11.33 ms | 0 (sent as it is) |
| Strong | 44.96 ms | — (noise is removed) | 40.00 ms |

Onsets are medians of 6 bursts, after 2 that weren't measured. Each spread is under
0.05 ms.
- **Strong adds 40 ms.** That's DFN3's 30 ms (its window and look-ahead) plus the 10 ms
  its hand-over adds, exactly as the plan's budget read it from the code.
- **Echo cancellation adds about 5 ms.** The plan estimated about 0 for it. Two
  independent readings agree on it, within 0.4 ms. The test takes libwebrtc's audio
  processing apart (onset, then noise cross-correlation):
  - echo cancellation alone: 4.96 ms, 5.33 ms;
  - libwebrtc's suppressor alone: 6.96 ms, 7.33 ms;
  - the high-pass filter alone: 0.96 ms, 1.33 ms.

  An earlier one-off probe (in the raw file) found both together at 10.96 ms, and gain
  control adding nothing measurable.

  So on a device call Off costs about 5 ms, Standard about 11 ms, and Strong about 45 ms.

### Mouth to ear over LiveKit (loopback, no devices)

Three full runs, back to back:

| Run | Off | Standard (headless: same as Off) | Strong |
|---|---|---|---|
| 1 | 49.6 ms (46.0–64.9) | 47.7 (46.1–48.5) | 89.3 (87.9–101.3) |
| 2 | 50.4 (48.9–58.8) | 56.7 (53.4–59.6) | 92.7 (90.6–94.3) |
| 3 | 54.6 (51.5–56.0) | 51.7 (50.5–54.0) | 93.7 (92.5–96.1) |

Each cell is the median of 16 bursts, with their range. No burst was missed and nothing
was concealed. DFN3 ran on all 845 frames of each Strong run and filled in 1 or 2 of them.

All 14 runs together (runs 6–8 kept only Strong's line; all in the raw file):

| | Runs | Median of the run medians | Run medians, lowest to highest |
|---|---|---|---|
| Off | 11 | 50.3 ms | 43.1–56.0 ms |
| Standard (headless: same as Off) | 11 | 48.8 ms | 45.5–56.7 ms |
| Strong, DFN3 running | 13 of 14 | 92.0 ms | 84.5–96.8 ms |

In one Strong run (run 5), DFN3 didn't run during the measured bursts. That run read
61.6 ms, which is Off's delay plus RNNoise's 10 ms: Strong had fallen back to RNNoise.
- The likely reason is the "too slow" rule: more than 3 late frames in 100 send the rest
  of the call to RNNoise. This was a debug build on a busy machine. That's a guess, not
  checked.
- That run came before the rig printed what the engine reported, so we don't know whether
  the engine said it fell back.
- The next 9 runs didn't repeat it. The rig now prints `ran` and fails if Strong is
  reported while DFN3 didn't run.

The engine's connect took 22–31 ms in all but two runs, and 71–73 ms in those two
(both Strong).

The spread of single readings, over the 48 bursts of runs 1–3 (the runs whose every
delay is in the raw file):

| | 10th percentile | Median | 90th percentile | Lowest–highest |
|---|---|---|---|---|
| Off | 48.9 ms | 51.3 ms | 56.0 ms | 46.0–64.9 ms |
| Standard (headless: same as Off) | 47.4 ms | 51.8 ms | 57.1 ms | 46.1–59.6 ms |
| Strong | 88.9 ms | 92.7 ms | 94.8 ms | 87.9–101.3 ms |

What the runs show:
- **Through LiveKit, without devices: about 50 ms (per-run medians 43–57 ms).** The
  spike's frame-based reading was 48–49 ms.
  - **The first bursts measured often read high.** In 13 of the 36 rows kept, the
    highest reading is more than 8 ms above that run's median. In runs 1–3, where every
    delay was kept, those high readings are the first 2–3 measured bursts, at 8–15 ms
    over the rest. The jitter buffer is probably still settling after the 3 bursts not
    measured. That's a guess. The medians aren't moved by 2–3 readings of 16, but the
    90th percentile and the highest are. Lengthening the warm-up is left to slice 4,
    which compares against these numbers.
  - **From one run to the next the median moves by up to 13 ms** (Off: 43.1–56.0). The
    cause isn't measured. One possibility is where the talker's 10 ms ticks, Opus's
    20 ms packets and the listener's 10 ms pulls line up in each call.
  - Compare runs by their medians over several runs, never by one run.
- **Strong costs about 40 ms over LiveKit too.** Its median of medians is 41.7 ms above
  Off's, which matches the offline 40.00 ms. Within single runs the gap ranges from 34.0
  to 48.5 ms (the 10 runs where both ran with DFN3). DFN3's own delay is fixed, so the
  spread comes from elsewhere; the run-to-run movement above is the likely part.
- **A known bias, not measured:** the listener's time is taken when its task gets the
  frame, so any lag in scheduling that task adds to each reading.
- **The jitter buffer holds about 30 ms even on a clean network.** Its average delay was
  30.0–37.1 ms. Its target was 20 ms in most runs, the same as the minimum libwebrtc
  reported. 2 of the 36 readings kept in the raw file were higher, at 27 and 30 ms. The plan estimated
  15–25 ms. Apart from Strong, it's the biggest stage we can tune (slice 4).

### Join timeline (loopback)

Each step's time after "join": the median over 5 joins in each of 3 runs.

| Step | Run 1 | Run 2 | Run 3 |
|---|---|---|---|
| Pass minted (locally) | 0.1 ms | 0.1 | 0.1 |
| Call connected (signalling, ICE, DTLS) | 24.2 | 23.6 | 23.6 |
| Listener: track subscribed | 44.5 | 44.0 | 43.8 |
| Listener: first frame | 52.6 | 53.9 | 51.3 |
| Listener: first loud sample | 69.7 | 71.0 | 69.3 |

On loopback, joining is about 25 ms to connect and 70 ms until the other person hears
you. The other side subscribes about 20 ms after the connect. Its first frames come out
quiet for about 17 ms. That's probably its jitter buffer filling, but it's a guess. On a real server each round trip
adds to the connect: the app's log lines above show it for real joins. The plan's tier-2
pre-warming waits on those numbers from the shared server.

### Instant join, tiers 0 and 1 (slice 5)

The plan's "Instant join": the app gets ready when a join looks likely (the pointer on a
voice room or its Join button), and a join lists the devices and gets ready while its
request is on its way. Raw output:
[raw/mac-m5pro/2026-12-21-voice-prewarm.txt](raw/mac-m5pro/2026-12-21-voice-prewarm.txt).
Same machine and LiveKit as above, debug build, 2026-12-21 04:25–04:38 UTC, with another
agent building (load averages 2.5 to 5).

**What the rig can show.** Its joins are headless: there's no device module, and the
media server is on loopback, an address with no name to look up. So of what tier 0 does,
the rig sees DFN3 loaded ahead, and libwebrtc started. Tier 1's overlap is in
client-core, before the pass exists. The rig starts at the pass, and the client-core
tests check the overlap with fakes, not by timing it.

**Off, before and after** (`join_timeline`, 5 runs of 5 joins each; median of the run
medians, then run medians lowest to highest):

| Step | Before (main) | After (this branch) |
|---|---|---|
| Call connected | 24.3 ms (23.3–24.6) | 23.5 ms (22.6–29.0) |
| Listener: track subscribed | 43.7 (41.9–44.6) | 42.0 (40.8–51.1) |
| Listener: first frame | 49.6 (45.0–53.5) | 46.3 (44.1–52.1) |
| Listener: first loud sample | 70.8 (69.8–71.1) | 70.5 (63.5–78.6) |

Nothing that tier 0 or tier 1 changes is in these joins. The rows match within the run-to-run
spread, as they should: the change doesn't slow the path it doesn't touch. After's run 2
was slower on every step (connected 29.0, heard 78.6). Load was higher then (4.5).

**Strong, cold and prepared** (`join_timeline_strong`, new: 3 runs of 5 cold and 5
prepared joins, alternately; cold takes main's path, as nothing is loaded ahead):

| Step | Cold (as main) | Prepared |
|---|---|---|
| Call connected | 23.1 ms (23.1–24.2) | 25.3 ms (23.5–26.0) |
| Listener: track subscribed | 43.6 (43.0–46.3) | 48.1 (44.9–50.6) |
| Listener: first frame | 47.5 (45.5–52.5) | 53.8 (53.2–56.8) |
| Listener: first loud sample | 81.3 (80.3–81.4) | 107.7 (107.6–111.6) |
| Audio sent before DFN3 took over | **270 ms** (260–270; single joins 250–300) | **0 ms** (single joins 0–10) |
| Getting ready, ahead of the join | — | 272.9 ms (270.0–273.2; single 252–322) |

What it shows:
- **Prepared, Strong runs from the first word.** Cold, a join's first quarter second
  went out through RNNoise while DFN3 loaded. In this debug build that took 250–300 ms.
  The code's estimate for a release build is about 60 ms. Not measured here.
- **The first word is heard 26.4 ms later** (107.7 against 81.3), with no single
  cause. Most of it fits Strong's own delay running from the start (40 ms against
  RNNoise's 10: what every later word of a cold join costs too, once DFN3 takes over).
  The rest isn't explained. The connect reads 2.2 ms later and the subscription 4.5 ms
  later, and from subscription to first sound the gap is 21.9 ms (59.6 against 37.7),
  less than the 30 ms that delay alone predicts. Unmeasured. One possibility is DFN3's
  raised-priority thread competing for the CPU in a debug build from the first frame,
  which cold joins don't run then. Tier 0 doesn't make a Strong join heard sooner. It
  makes it sound as Strong does from the start.
- **Starting libwebrtc with nothing holding it took 92.8, 93.4 and 99.6 ms** the first
  time in each process, then under 1 ms (0.6–0.9) for the next two. The costly part is
  once per process. Tier 0 moves it off the first join of a run, and so does anything
  else that starts libwebrtc first (Settings › Voice listing devices). The device
  module's own start (124 ms the first time, on the reference Mac, `devices.rs`) needs
  real devices, so the rig can't time it. Nor can it time the media server's name
  lookup.

**By hand, for what the rig can't see.** Start the app from a terminal with
`RUST_LOG=warn,yapp_media_livekit=info,livekit=info,yapp_client_core=debug`. On the first
join of a run, with and without resting the pointer on the room for a second first,
compare `call connected` (`devices_ms`, `room_ms`) and "connection setup took". Keep an
eye on the menu bar while hovering: no orange microphone dot and no permission prompt
should appear. That's the one thing this slice checked only by reading the code (plan,
"Decided while building 5").

## For the plan's latency budget

These rows can replace estimates in the plan's "Latency budget" table. All were
**measured locally on `mac-m5pro`, loopback, no devices**:

| Stage | Plan's estimate | Measured |
|---|---|---|
| Echo cancellation, AGC (libwebrtc's audio processing) | ~0 ms | **~5 ms** (echo cancellation; onset 4.96, noise cross-correlation 5.33; standalone module, offline) |
| Standard's suppressor | — | **+6 ms** over Off (offline; both readings) |
| Strong (DFN3) | 40 ms (code) | **40.0 ms** offline; +41.7 ms over LiveKit (medians of 11–13 runs) |
| Jitter buffer, clean | ~15–25 ms | **30–37 ms** average delay; 20 ms target (27 and 30 ms in 2 of the 36 readings kept) |
| The middle (framing to playout), no processing | 48–49 ms (frame-resolution) | **~50 ms** (per-run medians 43–57 ms: 22 readings, 11 runs × Off and Standard), to the sample; single readings p10–p90 47–57 ms |
| Joining, loopback | — | connected **~24 ms**, heard by the other **~70 ms** |

## How to run it

**Locally**, start a LiveKit as at the top of `crates/media-livekit/tests/calls.rs`.
Then, from the repository root:

```sh
# Each preset's processing alone (no LiveKit needed; also part of every `cargo test`)
cargo test -p yapp-media-livekit --lib delay_tests -- --nocapture

# The rig and the join timelines (about 45 s)
YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
  YAPP_TEST_LIVEKIT_SECRET=secret YAPP_RIG_MACHINE=mac-m5pro \
  cargo test -p yapp-media-livekit --test mouth_to_ear -- --ignored --nocapture \
  --test-threads=1
```

Settings for the rig:
- **`YAPP_RIG_OUT=<dir>`** also writes each JSON report to a file in that directory.
- **`YAPP_RIG_BASELINE=<file>`** fails the run if any median is more than 1.5 times its
  baseline. Use a JSON report from the same machine, such as
  `docs/benchmarks/raw/mac-m5pro/2026-12-21-voice-baseline.json`. Paths are read from the
  repository root.
- **`YAPP_TEST_NETEM_CONTAINER`** also runs Strong over ±30 ms of jitter and over 5% loss
  on what LiveKit sends. It needs the netem helper from `tests/impaired.rs`'s header.

**In CI**, the Linux job runs the rig and the join timeline after the full test run, in
the step that already holds LiveKit and the netem helper. That adds about a minute. Look
for the `RIG-JSON` lines in that step's log. The step doesn't set a baseline: the CI
runner needs a baseline of its own, recorded after a few runs. The first runs' JSON lines
are the start of that.

The JSON has one object per test. For the preset run:
- each run has a `key` (`path/network/preset`, such as `livekit/clean/Strong`);
- the median, minimum, 90th percentile, maximum and every delay, in ms;
- missed bursts;
- the jitter buffer's average delay, target and minimum, and the share of concealed audio;
- DFN3's frames and stand-ins;
- the engine's connect time.

The join timeline has each step's readings, in ms; `join_timeline_strong` has each
step's cold and prepared readings, and libwebrtc's start. Later slices compare against these:
slice 4 (jitter buffer and Strong's hand-over), slice 5 (join), and slice 7 (the direct
path, a second `path` in the same report).

## By hand, on real devices (and Discord, the same way)

This measures what the rig can't: real microphones, speakers, Bluetooth and the network.
It's also the only basis for any comparison with Discord. It needs two computers, a phone
and about 15 minutes. The founder runs it; record the results in a new section below.

**Setup**
1. Put two computers, A and B, side by side in a quiet room. Note each one's model, OS
   version, microphone and speaker or headset by name, wired or Bluetooth, and its
   network (Wi-Fi or Ethernet, and which server: the shared dev server over Tailscale,
   or another).
2. Both join the same YAPP voice channel. **Mute B** so nothing loops back. Set A's noise
   suppression to **Strong** (the default) for the first run. Turn B's speaker up so its
   copy of the sound is clearly audible.
3. Place a phone about 30 cm from both A's microphone and B's speaker, the same distance
   from each if you can. Record with the phone's voice recorder (uncompressed or the
   highest quality it offers).
4. Note A's round trip from Call details.

**The clicks**
5. Make a sharp click right next to A's microphone, 10 times, about 2 seconds apart. Two
   spoons or a clapper work well.
6. Stop the recording. Repeat steps 5–6 with A on **Off**.

**Discord, the same way, the same day**
7. With the same computers, devices, positions and room, put both in a Discord voice
   channel with B muted. Note Discord's version, its noise suppression setting (Krisp on
   or off), its echo cancellation setting and the voice region it shows. Repeat steps 5–6.

**Reading the recording**
8. Open each recording in an audio editor (Audacity works).
9. For each click, find where the click starts and where B's speaker's copy starts.
   Zoom in until you see single samples, select from one onset to the other, and read
   the selection's length. That's mouth to ear, minus the difference in air path: sound
   takes about 2.9 ms per metre.
10. Report the median and the range of the 10 clicks, per app and per preset.

**Optional**
- Repeat with a Bluetooth headset on B. This shows how much Bluetooth adds on these
  devices.
- To also time joins on the real server, start both apps from a terminal with
  `RUST_LOG=warn,yapp_media_livekit=info,livekit=info` and copy the `call connected` and
  `connection setup took` lines.

**Template**

| Date | App and build | Preset / setting | A (device, wired?) | B (device, wired?) | Network and server | Round trip | Median | Range |
|---|---|---|---|---|---|---|---|---|
| | YAPP `<commit>` | Strong | | | | | | |
| | YAPP `<commit>` | Off | | | | | | |
| | Discord `<version>` | Krisp on/off | | | | | | |

Rules for using the result: quote both apps' numbers together, with the devices and the
network. Never quote one alone as "faster".

## What these numbers can't tell

- **No devices.** Microphone buffers, speaker buffers and Bluetooth aren't in any of
  these numbers. The plan estimates they add tens of milliseconds wired, and hundreds on
  Bluetooth. Only the by-hand protocol measures them.
- **Loopback only.** There's no real network. On a real server, each leg to the SFU adds
  its one-way delay and the connect adds round trips.
- **Bad networks on this Mac aren't measured yet.** The impaired profiles need the netem
  helper container. CI runs them; their first numbers will be in the CI step's log.
- **Headless Standard measures nothing of Standard.** The offline numbers are its cost.
- **The device-call chains use a standalone audio processing module.** The device
  module's own module could be configured differently.
- **The listener's scheduling lag** adds to every reading over LiveKit (above). It isn't
  measured.
- **Debug build, on a busy machine.** The delays are the pipeline's, not the CPU's.
  - Strong can fall back to RNNoise when a debug build can't keep up. The rig then
    reports "Standard" in its `ran` column, rather than a Strong number that isn't.
  - DFN3 filled in 0–3 frames per run here.
- **The direct path isn't measured.** It doesn't exist yet: slice 7 adds it to the same
  rig.
