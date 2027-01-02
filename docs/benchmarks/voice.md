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
| Strong | 34.96 ms (44.96 before slice 4) | — (noise is removed) | 30.00 ms (40.00 before slice 4) |

Onsets are medians of 6 bursts, after 2 that weren't measured. Each spread is under
0.05 ms.
- **Strong adds 30 ms since slice 4 (40 ms before).** That's DFN3's 30 ms (its window
  and look-ahead). Before slice 4 its hand-over added 10 ms, exactly as the plan's budget
  read it from the code; now the audio thread waits for each frame's own result. A
  model that only delays by 30 ms reads exactly 30.00 ms through the hand-over by both
  onset and noise cross-correlation (`Strong hand-over, 30 ms model` in the test).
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

### Slice 4: before and after (loopback, clean)

Three sets of 12 runs of the preset rig, the same LiveKit, Mac and build settings, 16
readings a run kept (192 singles a preset). Raw:
`raw/mac-m5pro/2026-12-21-voice-rig-slice4.txt`.
- **Before**: the rig's branch at `808f8d1f`.
- **After, first push**: the same-frame hand-over, *and* the jitter buffer's delay manager
  trial (`forget_factor:0.98,resample_interval_ms:200`), which that build set on every
  factory, so on the listener's NetEq too. Fast accelerate was **off** there: the rig's
  listener connected with the SDK's default options. (The raw file's header first said
  it was on; corrected.)
- **As it ships**: the same-frame hand-over only. Since the review the tuning (trial and
  fast accelerate) is off unless `YAPP_VOICE_NETEQ_TUNING=1` (`crates/media-livekit/src/
  neteq.rs`).

| Preset | Median of 12 run medians: before / after, first push / as it ships | Run medians | Singles p10–p90 |
|---|---|---|---|
| Off | 51.1 / 50.9 / **50.9** ms | 45.9–57.8 / 47.1–53.3 / 40.6–58.0 | 45.6–57.8 / 47.0–54.1 / 44.9–58.3 |
| Standard | 50.8 / 49.6 / **54.4** ms | 43.7–57.2 / 44.8–54.7 / 45.6–60.4 | 45.8–57.5 / 45.3–54.5 / 45.9–59.7 |
| Strong | 95.1 / 84.8 / **86.9** ms | 87.8–98.3 / 79.9–90.1 / 72.2–89.5 | 89.9–98.0 / 79.3–89.7 / 72.8–89.2 |

- **Strong is about 10 ms faster, as the offline test says it should be.** Within each
  run, Strong minus Off: median 43.3 ms (35.4–50.2) before; 33.9 ms (26.7–43.0) after
  the first push; 33.9 ms (15.7–42.7) as it ships. The offline chains say 40 → 30.
- **Off and Standard didn't move** beyond the run-to-run spread (Standard's 54.4 as it
  ships is inside the spread of all three sets). On a clean network the jitter buffer
  tuning isn't expected to change much: its target stayed at 20 ms, and its average
  delay at about 30 ms in all three sets.
- **With the trial on, the spread looked narrower and Off's first readings no longer
  read high** (first 3 readings' median against the rest: 55.3 vs 49.9 before, 51.0 vs
  50.9 with the trial, 55.8 vs 50.8 as it ships, without it). One possible reason: with
  the 200 ms resample interval the target leaves its 80 ms start sooner. That's a guess:
  12 runs a set at load averages of 2–6 from other builds can't tell it from chance.
- **What the tuning is for isn't measured here.** It's meant to bring the buffer back
  down within seconds after a spike of jitter (the defaults remember about 30 s; these
  about 10 s). The review's counterpoint: a short burst of jitter spans 2.5 times as
  many intervals, so it weighs 2.5 times as much and may raise the target more. That
  needs the jittery and lossy profiles through `tc netem`, which this Mac didn't run
  (its helper image needs a package install). CI's Linux job runs the rig twice, the
  second time with `YAPP_VOICE_NETEQ_TUNING=1`; the tuning stays off until those
  numbers show it helps.
- DFN3 filled in 3 of about 10,150 frames in each set since the hand-over changed (one
  each in 3 runs), 0 of 10,140 before. The audio thread now waits up to 4 ms for each
  result rather than taking the one before; a frame not back in time goes out as a
  stand-in (the input turned down to the suppressor's level). 3 in 10,000 is about one
  every 34 s of a call, under other agents' builds. Too few to fall back (that takes
  more than 3 late in 100 frames).
- **What the wait costs** (`hardware::hand_over_timing`, the same Mac, debug profile,
  load average 4–5): the audio thread spends 15% of its time in the hand-over at a frame
  each 10 ms (0 of 3,000 missed) and 20% with frames in pairs each 20 ms, as macOS
  captures (11 of 3,000 missed; DFN3's frame median 1.98 ms, p99 3.23, max 7.66).
- No fallback in any run: Strong ran as chosen throughout.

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

### Direct, beside the server (slice 7a, loopback)

2026-12-23, the reference Mac under other builds, debug profile. One call between two
headless engines, noise suppression off, 20 words each way (`tests/direct.rs`
`two_headless_calls_go_direct_on_loopback_and_back_to_the_relay`). Unlike the rig above,
the listener is our own engine, too.

| What is heard, in this order | Run 1: median (range) | Run 2: median (range) |
|---|---|---|
| Through the server | 53.3 ms (48.0–55.4) | 50.9 ms (50.3–52.5) |
| Through the server, a direct connection beside it | 51.1 ms (48.5–53.1) | 49.1 ms (47.3–68.1) |
| Direct | 52.0 ms (39.2–55.3) | 52.0 ms (51.6–53.7) |
| Through the server again | 52.2 ms (50.1–55.2) | 48.8 ms (46.6–49.3) |

**No difference on loopback**, as expected: the server is on the same computer, so there
is no second leg to save. What a direct call saves is the way to the server and back, and
that takes two computers and a real server to measure (owed). The medians differ by a few
milliseconds either way, which is how far runs differ here anyway.

A path cut without a warning was noticed after 62–79 ms (four readings). Cut in the middle
of a word, that word and the four after it were each heard, none broken in two by a
silence of 100 ms.

### Joining, from the click

How long joining a voice room takes for the person who clicks, before and after Fast voice
slice 5 (2026-12-24). `tests/instant_join.rs` has bob's whole client and call engine in a
process of its own, YAPP's server, a real LiveKit, and alice in the room, talking, with the
test camera on. A relay on loopback holds everything back, both ways and to both servers,
for the round trip named. In ms after the click: the median, and in brackets the least and
the most.

| Way | Join | Build | In the call | Others hear you | You hear them | Their camera |
|---|---|---|---|---|---|---|
| `ws://`, 0 ms | first | before | 437 (254–603) | 475 (290–645) | 486 (285–655) | 576 (356–758) |
| `ws://`, 0 ms | first | after | 48 (43–84) | 92 (80–127) | 98 (78–149) | 216 (153–260) |
| `ws://`, 0 ms | later | before | 52 (37–169) | 103 (73–219) | 96 (73–210) | 110 (75–265) |
| `ws://`, 0 ms | later | after | 48 (38–259) | 96 (76–305) | 88 (75–314) | 106 (76–306) |
| `ws://`, 40 ms | first | before | 602 (490–848) | 770 (652–1030) | 728 (619–987) | 1180 (689–1834) |
| `ws://`, 40 ms | first | after | 258 (252–277) | 426 (419–468) | 388 (378–424) | 482 (453–1257) |
| `ws://`, 40 ms | later | before | 253 (245–338) | 424 (407–520) | 378 (363–475) | 420 (370–1227) |
| `ws://`, 40 ms | later | after | 217 (181–323) | 390 (348–543) | 356 (328–494) | 388 (315–1212) |
| `ws://`, 120 ms | first | before | 850 (777–1144) | 1194 (1119–1547) | 1142 (1070–1439) | 1956 (1620–2036) |
| `ws://`, 120 ms | first | after | 508 (498–679) | 876 (845–1074) | 804 (775–980) | 1676 (1632–1847) |
| `ws://`, 120 ms | later | before | 502 (495–761) | 850 (842–1184) | 792 (774–1058) | 1567 (835–1776) |
| `ws://`, 120 ms | later | after | 382 (370–602) | 739 (715–959) | 676 (655–949) | 1436 (699–1487) |
| `wss://`, 0 ms | first | before | 607 (484–782) | 648 (528–826) | 654 (524–836) | 746 (640–946) |
| `wss://`, 0 ms | first | after | 88 (44–163) | 148 (95–236) | 138 (91–232) | 272 (148–1045) |
| `wss://`, 0 ms | later | before | 245 (209–443) | 292 (245–483) | 302 (244–508) | 305 (253–502) |
| `wss://`, 0 ms | later | after | 48 (37–95) | 104 (75–157) | 92 (74–175) | 112 (75–170) |
| `wss://`, 40 ms | first | before | 893 (637–1328) | 1060 (802–1473) | 1008 (758–1473) | 1358 (1093–1781) |
| `wss://`, 40 ms | first | after | 314 (292–383) | 482 (460–584) | 441 (411–530) | 569 (475–1380) |
| `wss://`, 40 ms | later | before | 475 (431–653) | 646 (600–890) | 598 (553–871) | 664 (564–1603) |
| `wss://`, 40 ms | later | after | 236 (228–285) | 406 (389–499) | 364 (346–428) | 434 (351–1171) |
| `wss://`, 120 ms | first | before | 1147 (950–1474) | 1497 (1298–1871) | 1431 (1235–1851) | 1551 (1306–2057) |
| `wss://`, 120 ms | first | after | 630 (623–814) | 984 (968–1183) | 916 (894–1112) | 1782 (1754–2019) |
| `wss://`, 120 ms | later | before | 851 (731–1138) | 1196 (1079–1539) | 1134 (1021–1428) | 1834 (1065–2265) |
| `wss://`, 120 ms | later | after | 487 (481–639) | 836 (826–989) | 776 (753–938) | 1549 (781–1667) |

Raw: [raw/mac-m5pro/2026-12-24-voice-join.txt](raw/mac-m5pro/2026-12-24-voice-join.txt).

- **First**: the first join of an app that was opened 8 s ago and has never been in a call,
  so it doesn't know yet where the media server is. 6 readings a row.
- **Later**: the three joins after it, 18 readings a row. An app that is opened again still
  knows the address, so its first join is somewhere between the two.
- `wss://` is what people have; `ws://` is a server at home. YAPP's own server is reached
  without TLS in every row.
- **Conditions**: `mac-m5pro` as above, release builds of the same commit without and with
  the change, six pairs in turn. Others were building on the Mac: load averages of 7 to 17,
  noted per run in the raw file. Noise suppression is off, so Strong's own delay comes on
  top (above).
- **The `wss://` rows before the change** use a copy of the SDK's opener (livekit-net 0.2.0)
  in the test, step for step, that also trusts the test's certificate: the SDK's own can't
  be told to.

Where the time went before, each measured by itself in a process of its own:

| What | First time in a run | After that |
|---|---|---|
| libwebrtc's factory | 111–132 ms | 1 ms |
| The SDK's client for web requests, made with its first connection and not used by it | 137–164 ms | 0 |
| Reading the system's 159 certificate authorities, for each `wss://` connection | 132–182 ms | the same |

And the connection was opened after the seat was given: a round trip for TCP, and one more
for TLS. Now the first row is done 5 s after you're online, the second not at all, the third
once, and the connection is opened beside asking for the seat, from the second join on.

**What being ready costs**, in a process that does nothing else (3 runs): 100–184 ms on a
thread of its own, once, and 4.8 MB more physical footprint (3.6 to 8.4 MB). 22 MB more are
resident, most of which should be libwebrtc's code read in from disk. An app without calls
does none of it.

**The camera's picture** comes about with the sound in some joins and 600 to 900 ms after it
in others: at 40 ms in 17 of 48 joins before and 15 after, at 120 ms in 29 and 35. Nothing
was changed about it here; the next section is about that.

**What this can't tell**: opening a real microphone, a real server, a network that loses
packets, Windows and Linux.

### The camera's first picture (2026-12-25)

The same rig: how many of someone's pictures come more than 400 ms after their sound when you
join. Before: the app tells the size it draws once the track is there. After: it also says which
layer fits as it asks for the track.

| Round trip | LiveKit | Late, before | Late, after | Median after the sound, before / after |
|---|---|---|---|---|
| 0 ms | as it comes | 0 of 48 | 0 of 48 | 13 / 12 ms |
| 40 ms | as it comes | 7 of 48 | 7 of 48 | 15 / 25 ms |
| 120 ms | as it comes | 34 of 48 | 23 of 48 | 778 / 124 ms |
| 0 ms | small layer asked for sooner | 0 of 32 | 0 of 32 | 17 / 13 ms |
| 40 ms | small layer asked for sooner | 3 of 32 | 2 of 32 | 24 / 31 ms |
| 120 ms | small layer asked for sooner | 8 of 32 | 0 of 32 | 369 / 277 ms |

Raw: [raw/mac-m5pro/2026-12-25-camera-first-picture.txt](raw/mac-m5pro/2026-12-25-camera-first-picture.txt).

- **Over a long way the change helps, near by it changes nothing.** At 120 ms it held whichever
  went first (17 and 12 of 24, 17 and 11 of 24), and the late ones came 569 ms after the sound
  instead of 790 (medians).
- **Why a picture is late** (what the joiner's side received, and LiveKit's log): LiveKit sends
  from the moment it answers, and over a long way the first key frame can be here before that
  answer is dealt with. It's lost whole: what's counted begins in the middle of the picture, and
  nothing can be decoded. We ask for another within some 60 ms, but it took about 700 ms. LiveKit
  passes on such asks only so often: once in 500 ms for the small layer and once a second for the
  largest, unless `rtc.pli_throttle` says otherwise.
- **"Small layer asked for sooner"** is that setting at 100 ms for the small layer alone
  (`low_quality: 100ms`). Shares and large pictures keep LiveKit's own limits. The app's change is
  what makes tiles ask for the small layer. Our server's LiveKit config has this setting. Its
  rows were measured after the others, not in turn with them. What it costs when watchers lose
  packets is in the next section.
- **LiveKit may still begin with the largest layer**, if a key frame of it comes first, and
  changes to the small one 0.6 to 1.3 s later.
- **Conditions**: as above, but one build for both, with a switch in it. Load averages of 5 to 12,
  and 23 at one point of the last pair.
- In 4 of the 96 joins at 120 ms with LiveKit as it comes (three before, one after) the media
  server refused the call's pass once, and the call came 3 to 17 s later. They count here by
  their picture against their sound, as all do. That isn't about the camera. Since then: the
  server had asked LiveKit to take them out as they left by themselves, and that reached them
  once they were back (ADR-0009). It no longer does.

### Watchers who lose packets (2026-12-25)

What asking for key frames sooner costs (`rtc.pli_throttle.low_quality: 100ms`, LiveKit's own
is 500 ms): one sender with their camera on, and 2 or 8 people who watch it small, 320×180.
Everyone is 40 ms from LiveKit and back. Three runs of each setting, 20 s for each line of a run.
Each cell is the lowest and highest of its runs, for 2 and 8 watchers together.

| Lost | LiveKit | Key frames a second | Sender sends | Sender's CPU | Freezes a minute, each | Of the time frozen |
|---|---|---|---|---|---|---|
| 1 to 5 % | as it comes | 0 | 93 to 100 kbit/s | 23 to 36 % | 0 to 0.4 | 0 to 0.2 % |
| 1 to 5 % | 100 ms | 0 | 94 to 97 kbit/s | 23 to 30 % | 0 to 0.4 | 0 to 0.2 % |
| 20 % | as it comes | 0 | 94 to 101 kbit/s | 23 to 31 % | 6.0 to 7.9 | 3.2 to 4.1 % |
| 20 % | 100 ms | 0 | 95 to 97 kbit/s | 23 to 33 % | 4.9 to 7.5 | 2.2 to 4.0 % |

Raw: [raw/mac-m5pro/2026-12-25-camera-watchers-losing-packets.txt](raw/mac-m5pro/2026-12-25-camera-watchers-losing-packets.txt).

- **The setting costs nothing we could measure here.** Lost packets are sent again in time, so
  in the runs counted nobody asked for a key frame, and how often they may be asked for never
  mattered. The key frames it speeds up are the first ones, as someone joins. So our server has it.
- **What this doesn't show**: what it costs when key frames are asked for all the time. By the
  setting that's at most ten a second instead of two, of the small layer alone. Nor packets lost
  in bursts (these are lost at random), nor packets lost on the sender's side.
- **Left out**: two lines of run 3 (100 ms; 5 % with 8 watchers and 20 % with 2), where the
  sender sent 2.2 Mbit/s. That was a fault in the app, which could ask for the largest picture for
  a small tile once packets were lost. It came with both settings when looked for by itself, and
  is fixed in runs 5 and 6.
- **Conditions**: a painted camera that moves and has grain, H.264 from the Mac's encoder,
  everyone on one Mac, load averages of 4 to 17. CPU is of one core, for the sender's whole call.
  Key frames are those that watchers decoded.

### Muting and unmuting (loopback, 2026-12-23)

`call/mute_tests.rs`, headless calls that hand over 10 ms at a time as a microphone does, noise
suppression off, 60 times each. The word starts as the mute or unmute returns. "Late": one
message in two to LiveKit is held up for 0.3 s, as after a lost packet.

| | Muting the track alone | The gate shut first |
|---|---|---|
| Heard after a mute, on time | 0 of 60 | 0 of 60 |
| Heard after a mute, late | 31 of 60, 9 ms of it (8 to 9) | 0 of 60 |
| A word right after an unmute, until it's heard | 141 ms (87 to 154) | 137 ms (82 to 152) |
| The same, how much of its 200 ms is heard | 116 ms (98 to 176) | 116 ms (105 to 179) |

So a word of 200 ms said right on unmuting loses some 80 ms, as it did before. Why isn't looked
into. What the device takes to start again comes on top, and isn't measured.

How it ends: over the first 5 ms the last sample before the mute settles to zero, along half a
cosine, then zeros. It carries nothing said after the mute, and no step in it is larger than the
sound's own (`gate.rs`'s tests).

The same through Strong alone, offline, with a held vowel: the gate changes nothing you could hear
(30.0 ms with and without, within 0.2 dB). But where capture stops while you're muted, as it's
meant to on a device, Strong starts afresh, and the first 200 ms come out about 15 dB softer than
where it goes on. That was so before the gate.

## Alone in a call, with Strong (2027-01-01, #547)

Nobody else is there to hear it, so Strong's large model rests and RNNoise stands in until
somebody comes. The whole test process, as a share of one core, three rounds of 6 s each:

| | Processor |
|---|---|
| Off: no suppression at all | 4.8 to 5.0 % |
| Strong with its large model, as before | 47.8 to 51.2 % |
| Strong with the large model at rest | 6.5 to 6.8 % |

A headless call with a steady tone (`Pace::Live`) through LiveKit 1.14.0 on the same machine: a
Linux container with 4 cores of a 2.1 GHz Xeon, a release build without link-time optimisation.
So neither libwebrtc's echo cancellation nor the devices are in it, and a faster processor
takes less for the model. Not measured in the app on a Mac or on Windows.

## For the plan's latency budget

These rows can replace estimates in the plan's "Latency budget" table. All were
**measured locally on `mac-m5pro`, loopback, no devices**:

| Stage | Plan's estimate | Measured |
|---|---|---|
| Echo cancellation, AGC (libwebrtc's audio processing) | ~0 ms | **~5 ms** (echo cancellation; onset 4.96, noise cross-correlation 5.33; standalone module, offline) |
| Standard's suppressor | — | **+6 ms** over Off (offline; both readings) |
| Strong (DFN3) | 40 ms (code) | **30.0 ms** offline since slice 4 (40.0 before); over LiveKit +33.9 ms over Off in the same run (median of 12 runs, as it ships; 43.3 before) |
| Jitter buffer, clean | ~15–25 ms | **30–37 ms** average delay; 20 ms target (27 and 30 ms in 2 of the 36 readings kept) |
| The middle (framing to playout), no processing | 48–49 ms (frame-resolution) | **~50 ms** (per-run medians 43–57 ms: 22 readings, 11 runs × Off and Standard), to the sample; single readings p10–p90 47–57 ms |
| Joining, loopback | — | connected **~24 ms**, heard by the other **~70 ms** |

## How to run it

**Locally**, start a LiveKit as at the top of `crates/media-livekit/tests/calls.rs`.
Then, from the repository root:

```sh
# Each preset's processing alone (no LiveKit needed; also part of every `cargo test`)
cargo test -p yapp-media-livekit --lib delay_tests -- --nocapture

# The rig and the join timeline (about 30 s)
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

**Joining, from the click** needs a LiveKit whose media port isn't the one it gives out: see
the top of `crates/media-livekit/tests/instant_join.rs`.

**In CI**, the job `Linux tests (media)` runs the rig and the join timeline after its
tests, as it already holds LiveKit and the netem helper. That adds about a minute. Look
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

The join timeline has each step's readings, in ms. Later slices compare against these:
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
- **The direct path is measured on loopback only** (above), where it can't be faster.
