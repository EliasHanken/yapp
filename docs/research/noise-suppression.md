# ML noise suppression spike

- Status: done 2026-12-15, on the reference Mac (Apple M5 Pro, 15 cores, 24 GB, macOS
  27.0.1, Rust 1.100.0, release build with the repo's profile). Research and
  measurements only: no product code changed.
- Related: [ADR-0009](../adr/0009-media-sfu.md) (media stack),
  [LiveKit spike](livekit-spike.md), `crates/media-livekit/src/call.rs` (`open_devices`).
- Code: `spikes/noise-suppression/`, only on the branch of
  [#65](https://github.com/EliasHanken/yapp/pull/65), not on `main`: its own Cargo
  workspace like `spikes/livekit/`, so check.sh and CI never build it. Its README has
  the exact commands. Raw numbers: `spikes/noise-suppression/results/`.
- Nothing here opened a microphone or played a sound. Everything ran on WAV files.
- Shipped as M2a slice 10: see [Shipped](#shipped) for what was built, where it
  departs from the recommendation below, and its measurements.
- Followed up after the first real call: Opus's bitrate, key clicks and late frames
  (#114), see [After the first real call](#after-the-first-real-call).

## Verdict

**Ship DeepFilterNet3 (DFN3), run in-process through `tract`, as "Strong". It is the
only open candidate that is in Krisp's class.** On the standard VoiceBank-DEMAND test it
scores **PESQ 3.17**, against 2.36 for the WebRTC suppressor we run today and 2.32 for
RNNoise. Our run reproduces the paper's 3.17 exactly. On our own keyboard, babble, fan
and street mixes at 5 dB SNR it scores **2.40**, against 1.40 (today) and 1.47
(RNNoise). Licences are fine: code and weights are both MIT OR Apache-2.0.

What it costs:

| | DFN3 | RNNoise (nnnoiseless) | WebRTC NS (today) |
|---|---|---|---|
| CPU per 10 ms frame (M5 Pro, one core) | 0.30 ms mean, 0.7 ms p99 (**3 %** of a core) | 0.03 ms (0.3 %) | 0.012 ms (0.1 %) |
| Delay it adds | **30 ms** | 10 ms | 7 ms |
| Binary added (stripped) | **+20.7 MB** (tract ~13 MB, model 8 MB) | +0.6 MB | 0 (in libwebrtc) |
| Peak memory added | +51 MB (model load) | +0.6 MB | 0 |
| Model set-up | 50-60 ms | <1 ms | <1 ms |

The size is the problem. +20.7 MB on an app of about 40 MB is half again. Plan for it:
the model can download on first use of "Strong" (-8 MB), and a later slice can replace
tract with a small purpose-built inference (see section 6).

**Where it plugs in:** the SDK as we have it can't do this without owning audio I/O.
The cleanest path is **a small patch to `webrtc-sys`** that registers a capture
post-processor in libwebrtc's audio processing module (APM). It keeps PlatformAudio and
everything it does well: devices, echo cancellation with the right reference, hot-plug.
The patch touches only the C++ glue `webrtc-sys` compiles on our machine, not the
prebuilt libwebrtc. We should offer it upstream to LiveKit. The alternative is our own
capture and playout through cpal (section 3.2). It works with the SDK unchanged, but it
means owning device I/O on three operating systems, two clocks drifting apart, and the
echo canceller's delay. That is a project, not a slice.

**RNNoise is not worth shipping as a step up.** It removes more noise than today's
suppressor (21 dB vs 9 dB in pauses) but sounds no better by PESQ (2.32 vs 2.36 on
VoiceBank-DEMAND). Its value is as the cheap fallback for "Standard" on weak CPUs.

## 1. Candidates

| | Code licence | Weights licence | Rate | Runtime | Verdict |
|---|---|---|---|---|---|
| **WebRTC NS** (APM, level "moderate") | BSD-3-Clause | n/a (no ML) | 48 kHz | in libwebrtc, already linked | baseline: what `open_devices` turns on today |
| **RNNoise** via [`nnnoiseless`](https://github.com/jneem/nnnoiseless) 0.5.2 | BSD-3-Clause | BSD-3-Clause (Xiph's RNNoise weights, 87 KB, compiled in) | 48 kHz | pure Rust | measured |
| **DeepFilterNet3** via libDF (`deep_filter`, git tag v0.5.6) + [tract](https://github.com/sonos/tract) 0.19.16 | MIT OR Apache-2.0 | MIT OR Apache-2.0 (the README's licence section covers "all code and model weights"; the model is in the repo, `models/DeepFilterNet3_onnx.tar.gz`, 7.98 MB) | 48 kHz | pure Rust (tract) | measured; recommended |
| RNNoise 0.2 (Xiph) | BSD-3-Clause | BSD-3-Clause; retrained on public data only | 48 kHz | C | not measured: no Rust port; one upstream report says it regressed on loud keyboards ([xiph/rnnoise#12](https://gitlab.xiph.org/xiph/rnnoise/-/issues/12)) |
| DFN3 low-latency model (`DeepFilterNet3_ll_onnx`) | MIT OR Apache-2.0 | same | 48 kHz | tract | not measured: a 36 MB model, 4.5x the size, for less lookahead |
| GTCRN, DTLN, NSNet2 (DNS Challenge baseline) | permissive per their repos (not checked here) | same | **16 kHz** | ONNX | not measured: 16 kHz models lose everything above 8 kHz, so we'd need band splitting around them |
| Demucs denoiser (Meta) | CC BY-NC 4.0 | CC BY-NC | 16 kHz | PyTorch | excluded: non-commercial |
| Krisp, NVIDIA Broadcast/Maxine | proprietary | proprietary | | | excluded |

The dependency tree for `rnnoise` + `dfn` passes the repo's own policy:
`cargo deny --manifest-path spikes/noise-suppression/Cargo.toml --no-default-features
--features rnnoise,dfn --config deny.toml check licenses` prints `licenses ok`.

libDF on crates.io is old (0.2.5, 2022, no tract), so the spike pins the GitHub tag
v0.5.6 (2023-08). Upstream main (2026-11) needs tract 0.21. Tract 0.21 releases since
0.21.9 no longer build with it, and its lockfile's 0.21.4 won't resolve today. So a
product slice either keeps v0.5.6 (it works) or vendors libDF's ~1,000-line `tract.rs`.
Either way it is pinned.

### One trap found: libDF's per-frame skipping

With libDF's default `RuntimeParams`, each frame's own SNR estimate picks what runs.
Below -10 dB the frame is **zeroed**, above 30 dB it passes untouched, and above 20 dB
the second stage is skipped. In v0.5.6 that drops VoiceBank-DEMAND from PESQ 3.17 to
**2.07**, and STOI from 0.945 to 0.861, below the noisy input. Upstream fixed it later
(commit 9524a0f, 2023-10: zero only after 5 such frames). The spike's `dfn3` runs the
whole model on every frame (`with_thresholds(-100, 100, 100)`), as DeepFilterNet's own
Python does. That is what reproduces the paper. As a bonus, CPU per frame becomes
steady. `dfn3-skip` keeps the default, to show the difference.

## 2. Quality, measured offline

### Data (downloaded to `~/.cache/yapp/noise-suppression/`, outside the repo)

- **VoiceBank-DEMAND test set** (Valentini-Botinhao, 2017, University of Edinburgh
  DataShare, doi:10.7488/ds/2117). Licence: **CC BY 4.0** (the record's `dc.rights`).
  824 clips at 48 kHz, 2 speakers, 5 noises (bus, cafe, living, office, public square)
  at 2.5-17.5 dB SNR. It is the standard benchmark, so our numbers compare with papers.
- **Our mix set**: 96 clips. VoiceBank clean test speech, mixed at **5 dB SNR** with one
  of 4 noises, 24 clips each. Each clip has 1.0 s of noise alone before the speech and
  0.5 s after, so the noise left in pauses is measured exactly.
  - Noise clips come from **MS-SNSD** (Microsoft, code MIT). Its README gives the clip
    licences: Freesound clips are **CC0**, DEMAND clips are **CC BY-SA 3.0**.
  - **keyboard** = `Typing_1-3`, **babble** = `Babble_1-2`, **fan** =
    `AirConditioner_1-2`, **street** = `Traffic_1` and `Square_1` (DEMAND recordings).
  - These clips are 16 kHz, upsampled, so this set has **no noise above 8 kHz**.
    VoiceBank-DEMAND covers the full band.
  - Built by `scripts/prepare.py` with a fixed seed.
- **Echo set**: 4 clips, each going far end alone, then near end alone, then both
  talking (double talk). It uses a synthetic room (30 ms delay, RT60 0.25 s, -6 dB) and
  fan noise. Used for the pipeline in section 3.

### Metrics (`scripts/evaluate.py`, Python `pesq` 0.0.4 and `pystoi` 0.4.1)

- **Alignment**: each output is first aligned to its clean reference by
  cross-correlation. That lag is the delay column.
- **PESQ**: wide-band (P.862.2) on 16 kHz copies, 1.0-4.6.
- **STOI**: 0-1.
- **SI-SDR**: in dB, at 48 kHz.
- **NR**: input level minus output level, in dB. It is measured over 20 ms frames where
  the clean reference is silent, and capped at 60 dB per clip (60 means silence).
- **Check on the setup**: DeepFilterNet's own Python package (PyTorch,
  `scripts/dfn_reference.py`) scores PESQ 3.16 / STOI 0.945 here; the paper reports
  3.17 / 0.944. RNNoise's 2.32 is also near the published figures.
- **Caveat on SI-SDR**: it is unfair to anything that runs through the APM. Its
  band-splitting filters shift phase, which SI-SDR punishes and listeners don't hear.
  So WebRTC NS's negative SI-SDR is not a real loss; read its PESQ and STOI. With
  nothing switched on, the APM is bit-transparent (`webrtc-bypass`, checked).

### VoiceBank-DEMAND (824 clips)

| | PESQ | STOI | SI-SDR dB | delay |
|---|---|---|---|---|
| noisy input | 1.97 | 0.921 | 8.4 | |
| WebRTC NS (today) | 2.36 | 0.901 | -1.2 ¹ | 6.9 ms |
| RNNoise | 2.32 | 0.919 | 13.1 | 10.0 ms |
| **DFN3** | **3.17** | **0.945** | **19.0** | 30.0 ms |
| DFN3, at most 24 dB taken away | 3.05 | 0.944 | 18.7 | 30.0 ms |
| DFN3, at most 12 dB taken away | 2.68 | 0.940 | 16.2 | 30.0 ms |
| DFN3, libDF's default skipping | 2.07 | 0.861 | 9.0 | 30.0 ms |
| DFN3 in PyTorch (reference, offline) | 3.16 | 0.945 | 18.9 | |

¹ phase, not loudness or quality: see the caveat above.

### Our mix set, 5 dB SNR (24 clips per noise)

PESQ (STOI) by noise, and the noise removed in pauses:

| | keyboard | babble | fan | street | all | NR dB (all) |
|---|---|---|---|---|---|---|
| noisy input | 1.22 (0.811) | 1.20 (0.781) | 1.11 (0.830) | 1.32 (0.874) | 1.21 (0.824) | 0 |
| WebRTC NS (today) | 1.23 (0.802) | 1.32 (0.756) | 1.33 (0.823) | 1.72 (0.859) | 1.40 (0.810) | 9.3 (**keyboard 3.1**) |
| RNNoise | 1.32 (0.841) | 1.40 (0.803) | 1.44 (0.873) | 1.69 (0.890) | 1.47 (0.852) | 20.9 |
| **DFN3** | **2.60** (0.933) | **2.03** (0.848) | **2.28** (0.908) | **2.69** (0.926) | **2.40** (0.904) | 40.2 |
| DFN3, 24 dB limit | 1.88 (0.917) | 1.97 (0.851) | 2.11 (0.902) | 2.59 (0.916) | 2.14 (0.896) | 22.9 |
| DFN3, 12 dB limit | 1.46 (0.886) | 1.59 (0.841) | 1.48 (0.888) | 2.05 (0.906) | 1.65 (0.880) | 11.8 |

This matches the founder's complaint. Today's suppressor removes **3 dB of keyboard**,
and its PESQ on keyboard equals the noisy input's. DFN3 removes 41 dB of it and lifts
PESQ from 1.22 to 2.60. Babble (other voices) is the hardest case for every model.

### Clips to listen to (not played here)

`~/.cache/yapp/noise-suppression/listen/` holds 60 WAVs:
- for 2 clips per noise: `<noise>_<clip>__0-clean`, `__1-noisy`, `__2-webrtc-ns`,
  `__3-rnnoise`, `__4-dfn3-24db`, `__5-dfn3`;
- for 2 echo clips: `echo<k>__0-near-clean`, `__1-mic`, `__2-aec-agc`,
  `__3-aec-rnnoise-agc`, `__4-aec-dfn3-agc`, `__5-dfn3-no-aec`.

Every processed clip is under `~/.cache/yapp/noise-suppression/out/<set>/<candidate>/`
(1.6 GB). Rebuild them with `scripts/run_all.sh`.

## 3. Where it plugs in

### What the SDK gives us (livekit 0.13.0, libwebrtc 0.5.0, webrtc-sys 0.4.0)

- **PlatformAudio** puts capture and playout in libwebrtc's audio device module (ADM).
  The ADM feeds the factory's APM, which echo-cancels against what it plays.
  - The APM comes from `BuiltinAudioProcessingBuilder` with nothing else registered
    (`webrtc-sys/src/peer_connection_factory.cpp:211`).
  - There is no Rust hook between capture and encoder. A sink on the local track gets
    nothing (found earlier).
- **`NativeAudioSource`** takes our frames into the encoder.
  - Its `AudioSourceOptions` (echo_cancellation, noise_suppression, auto_gain_control)
    are **only stored**: `webrtc-sys/src/audio_track.cpp` passes frames from
    `capture_frame` straight to the sinks. No APM touches them.
  - With `queue_size_ms = 0` it takes the fast path, straight to the encoder.
- **`NativeAudioStream`** gives each remote track's decoded 10 ms frames. Without
  PlatformAudio, the SDK's synthetic ADM pulls playout on a 10 ms timer. Our headless
  mode already works this way (`crates/media-livekit/src/headless.rs`).
- **The APM is exposed**: `libwebrtc::native::apm::AudioProcessingModule::new(echo,
  agc, hpf, ns)`, with `process_stream`, `process_reverse_stream` and
  `set_stream_delay_ms`, on 10 ms i16 frames.
  - It is a fresh `BuiltinAudioProcessingBuilder` APM: AEC3, AGC2 adaptive digital, HPF,
    NS at its default level. The NS level can't be set.
  - The spike uses it and it works (section 3.4). We can echo-cancel our own capture if
    we feed it the render reference.
  - `libwebrtc::native::audio_mixer::AudioMixer` and `audio_resampler::AudioResampler`
    are exposed too.
- **The hook inside the ADM path exists in C++ but not in Rust.**
  - `BuiltinAudioProcessingBuilder::SetCapturePostProcessing(std::unique_ptr<CustomProcessing>)`
    is in this libwebrtc build
    (`include/api/audio/builtin_audio_processing_builder.h:67`).
  - `CustomProcessing::Process(AudioBuffer*)` gets the full-band capture on the ADM's
    capture thread.
  - In upstream WebRTC's `ProcessCaptureStreamLocked`, it runs after echo control,
    noise suppression and **AGC2** (`audio_processing_impl.cc`, main).
  - `webrtc-sys` compiles its C++ glue on our machine (`build.rs`: `cxx_build`,
    `src/*.cpp`). So patching it doesn't rebuild or re-download libwebrtc, and
    `scripts/libwebrtc.sh`'s hash check stays as it is.
- **macOS Voice Isolation is not on offer to us.**
  - The Mic Mode menu (Standard / Voice Isolation / Wide Spectrum) appears for apps that
    capture through Apple's voice processing (the VoiceProcessingIO unit, or
    AVAudioEngine with voice processing on), per Apple's WWDC23 session 10235.
  - libwebrtc's macOS ADM is `AudioDeviceMac`. It is a CoreAudio HAL IOProc
    (`deviceIOProc` in `include/modules/audio_device/mac/audio_device_mac.h`; symbols
    present in `libwebrtc.a`). VPIO is used on iOS only (the SDK says so in
    `platform_audio/mod.rs`).
  - cpal 0.18 opens `IOType::HalOutput` (AUHAL) on macOS
    (`host/coreaudio/macos/device.rs:244`), so it doesn't qualify either.
  - Getting Voice Isolation would mean our own VPIO capture. That also gives Apple's AEC
    but takes away our control over processing: the user picks the mode in Control
    Center. The same holds for Windows Voice Clarity: only apps in the Communications
    signal-processing mode get it, and cpal's WASAPI doesn't ask for that mode.
  - So OS processing is a per-platform bonus for later, not the answer.

### 3.1 Recommended: a capture post-processor through a small `webrtc-sys` patch

```
ADM capture thread (libwebrtc, real-time), 10 ms frames at the APM's rate (48 kHz on the Mac)
  mic -> APM: HPF -> AEC3 (render reference from ADM playout) -> [WebRTC NS off] -> [AGC2 off]
      -> CustomProcessing (ours):  ML NS (Off | RNNoise | DFN3) -> AGC2 (a second APM, gain only)
      -> Opus encoder
```

- **The patch** (~150 lines in a fork of webrtc-sys 0.4.0, applied with
  `[patch.crates-io]`):
  - a `CustomProcessing` subclass that calls a Rust callback through cxx with the
    frame's float samples;
  - `SetCapturePostProcessing` on the builder in `peer_connection_factory.cpp`;
  - a Rust API to install, swap and remove the processor.
  - It is generic ("process captured audio before encoding"), so it's a fair PR for
    livekit/rust-sdks, and it would also give us the local level meter and a "hear
    yourself" monitor.
- **Order**: AEC must come before ML NS. The ML model keeps echo, because echo is
  speech. AGC must come after, or it lifts the noise the model then has to fight.
  - The APM runs its post-processor after its own AGC2, so we turn the APM's AGC2 and NS
    off and run AGC2 ourselves inside the processor.
  - Measured: the second APM instance with gain only costs 0.014 ms per frame.
- **Threads and buffers**: none added. It runs inside the existing 10 ms capture
  callback. DFN3 at 0.3 ms mean / 0.7 ms p99 is 3-7 % of that callback's budget on
  this Mac. RNNoise and Off are free. Rare stalls of 20-60 ms appeared in the long
  benchmark while other builds loaded the Mac (load average 8-9). The slice must test
  that on a quiet and a loaded machine, because a stall here is a lost frame.
- **Latency added**: the model's own delay only: DFN3 **30 ms**, RNNoise 10 ms. No
  re-chunking: the ADM already delivers 10 ms. WebRTC NS measured 6.9 ms on its own,
  but that is probably the APM's band-splitting filters. AEC3 uses them too, so don't
  count on getting those 7 ms back. DFN3 also needs the APM at 48 kHz. At other rates the processor
  bypasses (or resamples: to be decided in the slice).
- **What changes for client-core**: one field. `CallControls` gains
  `noise_suppression: NoiseSuppression { Off, Standard, Strong }`, applied by
  `Call::apply` at a frame boundary without reconnecting, like mute. Devices, the
  `CallEngine` port and events stay as they are.

### 3.2 Alternative: our own capture and playout (no SDK change)

```
cpal input callback (OS RT thread) --SPSC ring--> DSP thread (10 ms):
    resample to 48 kHz -> APM.process_stream (HPF + AEC3) -> ML NS -> APM2 (AGC2) -> mute gate
    -> NativeAudioSource::capture_frame (queue 0, straight to the encoder)
remote tracks -> NativeAudioStream (10 ms, paced by the SDK's synthetic ADM timer)
    -> per-person volume, mix -> APM.process_reverse_stream (same DSP thread, via a ring)
    -> SPSC ring (10-20 ms fill target, drift-corrected) -> cpal output callback (OS RT thread)
```

- The offline core of this works: `ns pipeline` (section 3.4).
- **What it costs:**
  - **Two clocks**: remote audio arrives on the synthetic ADM's timer, but the sound
    card plays on its own crystal. The playout ring needs drift correction (adaptive
    resampling or dropping and inserting samples).
  - **AEC delay**: `set_stream_delay_ms` has to come from cpal's timestamps of both
    streams. AEC3 also estimates the delay itself.
  - **Device handling**: listing, hot-plug, default-device changes, Bluetooth HFP's
    rate switch and permissions, rebuilt on cpal for macOS, Windows and Linux.
- **Latency**: cpal's buffer (ask for 480 frames; WASAPI shared mode and PipeWire
  quanta may be 10-21 ms), plus 0-10 ms of re-chunking, plus the resampler (a few ms
  if the device isn't at 48 kHz), plus the model's delay, plus the playout ring.
  Roughly **+15-40 ms on top of the model's delay**.
- **What it gives in return**: full control, a mic test outside calls, and the local
  meter. It is also the base for a VPIO path on macOS (Voice Isolation).
- **What changes for client-core**: the same one field, but `audio_devices()` moves
  from PlatformAudio to cpal, and device ids change format, so saved picks need a
  migration.

### 3.3 Rejected: mirror the playout for the AEC reference

The idea: capture with cpal and our own APM, but keep PlatformAudio for playout and
build the AEC reference by mixing `NativeAudioStream` copies of the remote tracks. This
reference isn't what the speakers play: volume, deafen and the ADM's own timing all
differ. Two playout pipelines is not clean.

### 3.4 Proof: AEC -> ML NS -> AGC on 10 ms frames (`ns pipeline`)

The pipeline uses the SDK's `AudioProcessingModule`.
- Render frames go to `process_reverse_stream`, then the mic frame to `process_stream`
  (HPF + AEC3).
- Then the candidate, then a second APM with AGC2 only.
- Levels are compared before AGC, so its gain doesn't count as noise removed.

| chain | removed, far end alone ² | noise removed | near end alone PESQ / STOI | double talk PESQ / STOI |
|---|---|---|---|---|
| mic (unprocessed) | 0 dB | 0 dB | 1.27 / 0.896 | 1.21 / 0.871 |
| WebRTC NS alone, no AEC | 3.3 dB | 11.9 dB | 1.81 / 0.888 | 1.40 / 0.852 |
| DFN3 alone, no AEC | **4.0 dB** | 47.9 dB | 2.93 / 0.946 | 1.87 / 0.909 |
| AEC | 7.9 dB | 0.3 dB | 1.27 / 0.895 | 1.15 / 0.769 |
| AEC -> RNNoise | 11.8 dB | 43.7 dB | 1.56 / 0.908 | 1.26 / 0.791 |
| AEC -> DFN3, 24 dB limit | 25.9 dB | 24.1 dB | 2.54 / 0.924 | 1.38 / 0.798 |
| **AEC -> DFN3** | **32.0 dB** | 50.5 dB | **2.70 / 0.933** | 1.45 / 0.802 |

² echo plus the fan noise under it, so AEC alone is held down by the noise floor.

- **ML NS without AEC keeps the echo** (4 dB). With AEC in front, the far end is gone
  (32 dB). The order matters, and AEC stays.
- AEC3 at 48 kHz cut the 16-24 kHz band by about 40 dB in our runs. Feeding that to
  DFN3 cost a little (near-end PESQ 2.70 vs 2.93 on the raw mic).
- Double talk suffers mostly from AEC3 itself (STOI 0.871 -> 0.769). It is a synthetic
  room, so real devices may differ.
- Cost per 10 ms frame: AEC3 0.048 ms, DFN3 0.34 ms, AGC2 0.014 ms. The whole chain is
  about 4 % of one core.

## 4. Measurements in detail

- **CPU**: `ns bench <candidate> all-mix.wav 3`: one suppressor over 397 s (39,582
  frames), 3 runs, the first 100 frames dropped as warm-up. The Mac was shared with
  other builds (load average 8-9 on 15 cores), so these are upper bounds.

  | | mean | p50 | p99 | of one core | set-up |
  |---|---|---|---|---|---|
  | WebRTC NS | 11.5-12.0 µs | 10.8 µs | 32-38 µs | 0.12 % | 0.3 ms |
  | RNNoise | 28.9-29.4 µs | 27.1 µs | 70-77 µs | 0.29 % | 0.1 ms |
  | DFN3 | 302-323 µs | 282-290 µs | 610-700 µs | 3.0-3.2 % | 49-63 ms |
  | DFN3, 24 dB limit | 301-328 µs | 280-298 µs | 636-678 µs | 3.0-3.3 % | 47-64 ms |

  DFN3's p99 was 0.31 ms when the Mac was quieter (`results/timing-process.jsonl`).
  The p99 above is load.
- **Size**: the spike's `ns` binary built with one candidate at a time, with the repo's
  release profile (thin LTO, codegen-units 1, debuginfo stripped), then `strip`:

  | features | profile | stripped | added (stripped) |
  |---|---|---|---|
  | none | 0.51 MB | 0.41 MB | |
  | rnnoise | 1.17 MB | 0.98 MB | +0.57 MB |
  | dfn | 23.39 MB | 21.08 MB | **+20.67 MB** |
  | apm (libwebrtc) | 17.05 MB | 12.97 MB | +12.6 MB, but already in the app |

  - DFN3's share is the 7.98 MB compressed model plus about 13 MB of tract.
  - A probe with only `tract-core` + `tract-nnef` + `tract-pulse` (loading the model as
    NNEF instead of ONNX) was still 10.9 MB stripped. So dropping ONNX parsing saves
    little; tract itself is the bulk.
  - It also failed: the pulsed graph's `Delay` op has no NNEF serializer in 0.19, and
    the unpulsed graph's ConvTranspose wouldn't serialize with a symbolic time axis.
- **Memory**: `/usr/bin/time -l` peak RSS, same file. None 88.0 MB (mostly the 76 MB
  WAV), RNNoise 88.6 MB, DFN3 138.9 MB: **+51 MB peak**, mostly the model load (ONNX
  parsing and optimisation). Steady state is not measured.
- **Delay**: cross-correlation of each output with its clean reference, median over
  clips. WebRTC NS 6.9 ms, RNNoise 10.0 ms, DFN3 30.0 ms. That is libDF's
  `(fft_size - hop) + lookahead * hop = 480 + 2 * 480` samples. The paper says 40 ms
  because it also counts the 10 ms frame, which every 10 ms pipeline pays anyway.

## 5. Recommendation

**Model: DFN3** for quality. **RNNoise** as the cheap mode for machines where DFN3
can't keep up.

**User setting, "Noise suppression":**
- **Off**: no suppression (for music or an instrument).
- **Standard** (default): DFN3 with a **24 dB** attenuation limit. That is 96 % of
  DFN3's PESQ on VoiceBank-DEMAND (3.05) and sounds less processed: noise is lowered,
  not gated to silence. On machines that fail a start-up timing check, fall back to
  RNNoise.
- **Strong**: DFN3 with no limit.

Today's WebRTC NS goes away once ML NS is in, but AEC3 stays.

**Plan in slices** (each a PR with tests):

1. **ADR + the webrtc-sys patch.**
   - Fork webrtc-sys 0.4.0 with the capture post-processor hook and use it via
     `[patch.crates-io]`. Open the upstream PR at the same time.
   - Tests: an end-to-end test in media-livekit, like the headless ones but through the
     ADM path, where a processor that negates or zeroes the signal is heard at the far
     end. Plus a unit test for installing and swapping the processor.
2. **`yapp-voice-dsp` crate (Apache-2.0 OR MIT, client side).**
   - Contents: the `Suppressor` trait, RNNoise and DFN3 behind it, the AGC2 stage, the
     setting enum.
   - Tests: offline quality floors on a small frozen clip set, e.g. "DFN3 lifts PESQ by
     ≥ 0.8 on the 5 dB keyboard mix". The PESQ/STOI scores come from a fixture
     generated once, so CI needs no Python; or check SI-SDR / NR in Rust. Also a
     per-frame CPU budget check and the delay (cross-correlation), all on WAVs and no
     devices.
3. **Wire it in.**
   - `CallControls.noise_suppression`, `open_devices` turns APM NS and AGC off when ML
     is on, and the setting goes in the call panel.
   - Tests: client-core state tests for the setting, and a headless call test that the
     setting reaches the processor.
4. **Size.**
   - Download the DFN3 model on first use instead of compiling it in (-8 MB). Fetch it
     over HTTPS from our release assets and check its SHA-256, like
     `scripts/libwebrtc.sh`. RNNoise is used until it arrives.
   - Evaluate f16 weights and a purpose-built DFN3 inference instead of tract. The
     network is convolutions, GRUs and linear layers, about 2 M parameters. Target is
     under +5 MB.
5. **Measure where it runs.**
   - Run the bench on a GitHub Windows and Linux runner, by manual dispatch only, and on
     the oldest machine we support.
   - Set the fallback threshold (e.g. p99 > 2 ms → RNNoise).
   - Real-device listening tests with laptop mics, a USB mic and a Bluetooth headset.

**Risks**
- **Windows / Linux devices**: the ADM handles them today, and the recommended path
  keeps that. Path 3.2 would put all of it on us (WASAPI shared-mode periods, PipeWire
  quanta, PulseAudio latency).
- **Bluetooth headsets**: in call mode (HFP) the mic runs at 16 kHz (mSBC) or 8 kHz
  (CVSD). DFN3 is a 48 kHz model. The APM may then run at 16 kHz, and the processor
  must resample to 48 kHz and back or fall back to RNNoise. Not tested here: no devices
  were opened.
- **Sample-rate conversion**: the patch path inherits the ADM's rate. Path 3.2 needs a
  resampler (libwebrtc's `AudioResampler` is exposed) and its delay.
- **CPU on older machines**: 3 % of an M5 Pro core is roughly 10-20 % of a core on a
  2016-2018 laptop. That is an estimate, not measured: slice 5 measures. RNNoise is the
  fallback (0.3 %).
- **Real-time stalls**: tract allocates during inference. A 20-60 ms stall under load
  was seen. If slice 5 confirms that, move inference to a dedicated thread with one
  frame of slack: +10 ms delay.
- **Maintenance**:
  - libDF is pinned to a 2023 tag, and upstream main doesn't build with current tract.
  - The webrtc-sys fork must be rebased on every livekit bump (small, and gone if
    upstream takes it).
  - Both argue for slice 4's own inference in the long run.
- **Size**: +20.7 MB now, about +13 MB with the model downloaded. Below +5 MB only
  with our own inference, which is a real piece of work with a quality-parity test
  against the PyTorch reference (PESQ 3.16 here).
- **Babble**: other people talking is the weakest case for every model (DFN3 PESQ
  2.03 at 5 dB). Expect a voice in the room to stay partly audible.

## Shipped

M2a slice 10, 2026-12-15. The founder chose the presets and the size: DFN3 compiled in
(+size accepted) as **Strong**, the default; **Standard** is the WebRTC suppressor as
before; **Off** is no suppression. So section 5's 24 dB "Standard" and its download-on-
first-use are not built.

**How it runs** (`crates/media-livekit/src/noise/`):
- The webrtc-sys patch of section 3.1 (`third_party/README.md`): a capture
  post-processor slot in the audio processing every device call's capture goes through,
  and the track's audio processing options set live
  (`AudioTrackInterface::SetAudioProcessingOptions`), so a preset switches mid-call
  without republishing.
- What each preset turns on:

  | | libwebrtc NS | libwebrtc AGC (before our hook) | DFN3, then AGC2 (in our hook) |
  |---|---|---|---|
  | Off | off | on | off |
  | Standard | on | on | off |
  | Strong | off | off | on |

  Echo cancellation is on in all three. For Strong, gain control moves after the model
  (a standalone AGC2), so it doesn't lift the noise first.
- tract allocates while it infers, so DFN3 runs on a thread of its own, one 10 ms frame
  behind, fed through wait-free rings. Per frame the audio thread doesn't allocate (a
  test counts) or take our locks. It does take the hook's own lock (held elsewhere
  only for a swap), wake DFN3's thread (a syscall), spin for at most 2 ms when capture
  hands over several frames at once, and allocate when the capture format changes
  (`src/noise/mod.rs` lists these). A frame whose result isn't back goes out
  unprocessed, delayed as much, so the audio stays continuous. (Since #114 it goes out
  as a stand-in at the suppressor's level, and the wait is 4 ms: see
  [Late frames](#late-frames-114).)
- DFN3's thread runs at the highest priority a program gets without privileges:
  time-critical on Windows (as libwebrtc's audio threads), the top of the normal range
  on macOS. At normal priority, with every core busy (a game, a build) it waited its
  turn and missed about half its frames (Windows CI, and a Mac with spinning threads).
  Linux gives no higher priority without a privilege, so there it stays normal; asking
  rtkit over D-Bus, as PipeWire does, would fix that and is not built.
- What the audio thread decides (on time, a burst waited for, late, the dry frame, which
  result goes where) is tested apart from threads and the clock
  (`src/noise/offload/handover.rs`). The processor goes by an injected clock
  (`src/noise/clock.rs`): its tests (`src/noise/tests.rs`) run on one that stands still
  for what comes out (no frame over budget, DFN3's results always waited for), and on
  one they move for the fallbacks, their thresholds, another chance and gaps in
  capture. So no default test depends on how fast or loaded the machine is.
- Whether a real machine keeps up is a hardware check, run by hand rather than on CI's
  shared machines: the hand-over keeps its deadlines (every frame on time, with every
  core busy, bursts waited for; `noise::offload::hardware`), and the processor at real
  time stays on DFN3 in libwebrtc's hook with the fixture's scores, and on RNNoise for a
  16 kHz headset (`noise::tests::hardware`):
  `cargo test --release -p yapp-media-livekit --lib hardware -- --ignored --test-threads=1`.
- Running again after a pause, a fallback or a gap in capture starts each suppressor
  afresh (silence flushed through it, its delay line emptied): nothing from before goes
  out, and the first 40 ms after are silent.
- A panic in our processor is caught there: it gives up for the rest of the call, so
  libwebrtc's suppressor and gain take over and the app shows Standard.
- Fallbacks, all reported to the app as Standard (`noise_suppression_active()`), which
  Settings shows on Strong's row:
  - Capture at 8, 16 or 32 kHz (a Bluetooth headset in call mode, a 32 kHz USB mic):
    RNNoise, through a polyphase resampler to 48 kHz and back.
  - DFN3 late more than 3 times in a second: RNNoise.
  - RNNoise over 3 ms a frame more than 3 times in a second, or a rate it can't
    resample (44.1 kHz): our processor stands down and libwebrtc's suppressor takes
    over (the Standard chain).
  - DFN3 not loaded yet (the first 80 ms or so of a call or a switch): RNNoise stands
    in, reported as Strong. A model that fails to load leaves RNNoise.
  - Choosing Strong again gives DFN3 another chance.
  - Since Fast voice slice 4, the app is told why (`NoiseFallback`: too slow, a low-rate
    microphone, unavailable) and says so; after "too slow" the processor tries DFN3
    again by itself after 30 s, doubling to at most 5 minutes each time it falls back
    again. The log says so at info.
- Headless calls (bots, tests) put what they send through the same processor.
- Strong takes a steady sine tone for noise (-62 dB on 440 Hz), so the call tests that
  listen for tones run with Off.
- libDF from crates.io pins tract 0.19 (RUSTSEC-2026-0217); we carry upstream main's
  libDF on tract 0.22 instead (`third_party/README.md`). Same scores on the fixture.

**Measured** (reference Mac; `cargo test --release -p yapp-media-livekit --lib
cost_per_frame -- --ignored --nocapture` and the tests named):

| | |
|---|---|
| Desktop app, release, stripped | 40,002,528 bytes before, 61,715,920 after: **+21.7 MB** (tract about 13 MB, the model 8 MB, RNNoise 0.6 MB) |
| DFN3 per 10 ms frame, on its thread | median 0.28 ms, p99 0.59 ms, max 0.84 ms |
| Strong on the audio thread (hand-over, gain) | median 0.06 ms, p99 0.28 ms, while it ran a frame behind; since Fast voice slice 4 it waits for each frame's own result, so about DFN3's own time a frame (spinning for 1 ms, yielding after; at most 4 ms): median 1.45 ms, p99 1.94 at a frame each 10 ms, 15% of the thread's time; median 2.01, p99 3.34 in pairs, 20% (`hand_over_timing`, 2026-12-21, debug profile, under other builds) |
| RNNoise per frame | median 0.03 ms, p99 0.05 ms |
| Delay added: Strong | **40 ms** (DFN3's 30 ms and the frame it runs behind); **30 ms** since Fast voice slice 4, which waits for each frame's own result |
| Delay added: RNNoise fallback | 10 ms (+1.5 ms resampling at 8/16/32 kHz) |
| Delay added: Standard | about 7 ms, as before |
| DFN3 set-up, off the audio path | 76 ms |
| Keyboard at 5 dB SNR (`src/noise/tests.rs`), noise removed in pauses / SI-SDR | DFN3 37.1 dB / 18.0 dB, RNNoise 27.9 dB / 11.6 dB, input 1.7 dB |
| Through LiveKit in Docker (`tests/noise_suppression.rs`), the far side hears | alice's pauses at -85 dBFS with Strong, -30 dBFS with Off; her voice at -18 dBFS both ways |

**Measured on Windows** (#85; `win-markus`: AMD Ryzen 7 9800X3D, 8 cores, 32 GB, Windows 11
Pro 26300, Rust 1.100.0, the same commands, nothing else running):

| | |
|---|---|
| `cargo test -p yapp-media-livekit --lib noise` | 33 passed (4 ignored: the hardware checks and the measurement) |
| Hardware checks (`noise::offload::hardware`, `--ignored --test-threads=1`) | all 3 pass: on time at a frame each 10 ms, on time with every core busy, a burst waited for |
| DFN3 per 10 ms frame, on its thread | median 0.40 ms, p99 0.69 ms, max 3.32 ms |
| Strong on the audio thread (hand-over, gain) | median 0.03 ms, p99 0.15 ms, max 0.74 ms |
| RNNoise per frame | median 0.03 ms, p99 0.04 ms, max 0.18 ms |
| DFN3 set-up, off the audio path | 225 ms |

Strong's row is from before Fast voice slice 4 (#343): since then the audio thread waits
for DFN3's result for the same frame, so it spends about DFN3's own time.

**While a game runs** (#85; the same PC with an NVIDIA GeForce RTX 2080 Ti, commit
`2dc6fdf9`, release, 2026-12-28, Counter-Strike 2 in full screen; before each round the whole
computer was at 29 to 46 % of the processor and 96 to 98 % of the graphics card, and without the
game at 5 to 6 % and 1 to 9 %; three rounds each, the slowest of each number):

| | With the game | Without |
|---|---|---|
| Hardware checks (`noise::offload::hardware`) | 3 of 3 pass in every round | 3 of 3 pass in every round |
| DFN3 per 10 ms frame, on its thread | median 0.40 ms, p99 0.73 ms, max 1.20 ms | median 0.34 ms, p99 0.76 ms, max 2.52 ms |
| Strong on the audio thread (hand-over, waiting for DFN3, gain) | median 0.71 ms, p99 1.11 ms, max 4.19 ms | median 0.54 ms, p99 1.01 ms, max 4.14 ms |
| RNNoise per frame | median 0.03 ms, p99 0.05 ms, max 0.17 ms | median 0.03 ms, p99 0.04 ms, max 0.13 ms |
| DFN3 set-up, off the audio path | 189 ms | 170 ms |
| `hand_over_timing`, once, 3,000 frames, one each 10 ms | none late; median 0.67 ms, p99 1.01 ms, max 1.27 ms | none late; median 0.50 ms, p99 0.91 ms, max 1.36 ms |
| `hand_over_timing`, once, 3,000 frames, pairs each 20 ms | none late; median 0.64 ms, p99 1.07 ms, max 1.34 ms | none late; median 0.49 ms, p99 0.99 ms, max 1.60 ms |

Every frame stayed under 5 ms, and none missed the 4 ms wait. Strong's row is timed on a thread at
normal priority, which other programs can interrupt; `hand_over_timing` has the audio thread's.

**Not tested**: a real microphone through the hook in the device module's audio
processing (the hook itself is tested in a standalone module, and a call's switching
headless); a real Bluetooth headset at 16 or 8 kHz (the resampling path is tested on
WAVs); the gain after DFN3 on real voices; slower machines, where the fallback
thresholds are guesses; a real Linux machine, and Windows under load (CI builds and tests
the patch, tract 0.22 and the model on both, on a shared runner, not a real call; one
Windows PC passes the timing checks, idle and with a game, above).

## After the first real call

2026-12-15, the founder on a Mac and Markus on Windows, over Tailscale: "voice works
nice", but crispness and keyboard sounds "could be done better". Both were looked into
offline and headless, on the reference Mac. No microphone was opened and no real call
was made. Debug build with the repo's optimised DSP crates. Where a call was needed, it
was headless, through a LiveKit in Docker on 127.0.0.1.

### Crispness

**What the audio path does to a voice**, from reading the code:
- **Strong doesn't stack suppressors.** Strong turns off libwebrtc's suppressor and the
  gain control before our hook ([Shipped](#shipped)'s table), so DFN3 gets the raw
  capture after echo cancellation.
  - `open_devices` asks for noise suppression in `configure_audio_processing`, but on
    desktop that only switches the platform's built-in (hardware) effects, and
    `prefer_hardware_processing: false` keeps those off.
  - The device track starts with libwebrtc's suppressor and gain control on. The
    preset's chain is then stored on the track (`SetAudioProcessingOptions`: "accepted
    and stored; active senders reapply them", per libwebrtc's header).
  - As before, this isn't checked with a real microphone.
- **DFN3 barely changes a clean voice.** On clean speech over a -55 dBFS noise floor,
  SI-SDR is 33.5 dB (mean of 96 clips) and the level moves by -0.24 dB (fixture).
- **Echo cancellation costs the top band.** AEC3 at 48 kHz took about 40 dB off 16 to
  24 kHz in the spike (section 3.4). It stays, because echo cancellation does.
- **No resampling at 48 kHz.** Capture at 48 kHz isn't resampled. Only the RNNoise
  fallback resamples, at 8, 16 or 32 kHz.
- **Opus mode is fixed.** libwebrtc encodes mono Opus in its VoIP mode, and the SDK
  offers no way to choose.

**The bitrate.** Opus was thought to run at libwebrtc's speech default. It doesn't:
with no `audio_encoding`, LiveKit's SDK sets a ceiling of 48 kbit/s, its MUSIC preset
(`local_participant.rs`).

Measured with `tests/voice_bitrate.rs`: the fixture's speech, round and round, through
a private LiveKit, 4 s at each ceiling after 3 s to settle. "Sent" is the RTP payload
in libwebrtc's stats. RED carries each packet twice, so it is about double the target.

| ceiling | encoder target | sent | above 8 kHz, heard against said |
|---|---|---|---|
| none (SDK) | 48.0 kbit/s | 94.2 kbit/s | -0.1 dB |
| 24 kbit/s | 24.0 | 48.7 | -0.6 dB |
| 32 kbit/s | 32.0 | 64.0 | -0.6 dB |
| 48 kbit/s | 48.0 | 94.5 | +0.1 dB |
| **64 kbit/s** | 64.0 | 123.7 | -0.2 dB |
| 96 kbit/s | 96.0 | 195.2 | -0.3 dB |

- The encoder runs at whatever ceiling is set.
- No ceiling loses the band above 8 kHz.
- SI-SDR of heard against said came out at 7.5 dB at every ceiling, and as low below
  4 kHz. It measures the jitter buffer's timing and the alignment, not Opus, so it was
  dropped.
- **What these numbers can't say: whether 64 kbit/s sounds clearer than 48.** PESQ and
  ViSQOL weren't available here (their Python packages aren't installed, and installing
  them was not asked for), and nobody listened.

**Built:** `VOICE_BITRATE` = 64 kbit/s, an explicit constant in `call.rs`
(`microphone_publish_options`, tested). DTX and RED stay on.
- Cost: about 30 kbit/s more sent per speaker (94 to 124 kbit/s of payload). Each
  listener receives that much more per speaker they hear.
- It is a listening experiment, and reverting it is one line.

### Key clicks

What Strong did with DFN3 before this:
- **No attenuation limit.** It is 100 dB, which libDF reads as no limit, so there was
  nothing to raise.
- **No post-filter.**
- **Every stage on every frame.**

**Test audio.** Synthetic keys (`src/noise/click_tests.rs`):
- Each key is a press and a release 80 to 120 ms later, at half the amplitude.
- Each click is 4 ms of high-passed noise decaying with a 0.8 ms time constant, peak
  -6 dBFS.
- There is a key every 100 to 200 ms, seeded, so every run is the same.
- They run over the speech fixture, with white noise at -55 dBFS under everything:
  over digital silence DFN3 takes clicks out completely (about 90 dB), which no real
  microphone gives it.

**How each click is measured.** What a click changed in the output is the output with
clicks minus the output without them, over the click's window (the click and 20 ms of
smear). A click counts as "over speech" when the clean speech there is above -40 dBFS.

**Real keyboards, too:** the keyboard fixture, and the spike's mix set (24 clips each
of keyboard, babble, fan and street at 5 dB SNR, already downloaded, outside the repo).

Synthetic clicks and the keyboard fixture (`what_takes_key_clicks_out`):

| | clicks, no one speaking: removed median / least, loudest left | clicks over speech: median / least | speech alone: SI-SDR, level | speech changed (difference below the speech) | keyboard fixture: removed in pauses, SI-SDR |
|---|---|---|---|---|---|
| DFN3, no post-filter (before) | 53.5 / 30.5 dB, -49.3 dBFS | 20.7 / 17.7 dB | 36.4 dB, -0.24 dB | | 37.1 dB, 18.0 dB |
| **post-filter 0.02 (Strong now)** | 56.6 / 30.5 dB, **-53.8 dBFS** | 20.8 / 17.9 dB | 36.3 dB, -0.24 dB | 66.3 dB | **42.9 dB**, 17.9 dB |
| post-filter 0.05 | 57.4 / 30.3 dB, -53.7 dBFS | 20.8 / 17.9 dB | 36.3 dB, -0.24 dB | 61.9 dB | 46.2 dB, 17.8 dB |
| post-filter 0.1 | 57.2 / 30.1 dB, -53.5 dBFS | 20.8 / 17.9 dB | 36.2 dB, -0.24 dB | 59.0 dB | 49.5 dB, 17.7 dB |
| gate 5 dB, hold 200 ms, 20 dB ¹ | 71.2 / **15.6** dB, -43.9 dBFS | 20.7 / 17.7 dB | 35.2 dB, -0.24 dB | | 57.1 dB, 17.7 dB |
| gate 0 dB, hold 200 ms, 20 dB ¹ | 71.2 / 30.5 dB, -49.3 dBFS | 20.7 / 17.7 dB | 35.7 dB, -0.24 dB | | 57.1 dB, 18.0 dB |
| gate 5 dB, hold 100 ms, 20 dB ¹ | 72.7 / 13.1 dB, -43.9 dBFS | 20.7 / 17.7 dB | 35.2 dB, -0.24 dB | | 57.1 dB, 17.6 dB |
| gate 5 dB, hold 400 ms, 20 dB ¹ | 55.5 / 23.6 dB, -47.9 dBFS | 20.7 / 17.7 dB | 35.2 dB, -0.24 dB | | 54.3 dB, 17.7 dB |
| RNNoise | 23.3 / 0.6 dB, -8.4 dBFS | 15.1 / 6.3 dB | 14.0 dB, -0.09 dB | | 27.9 dB, 11.6 dB |

¹ A gate after DFN3 that turns its output down by 20 dB while DFN3's own speech
estimate (its local SNR, about -15 dB with no one speaking and mostly above +5 dB in
words) stays under the threshold, and for the hold after. It opens in 1 ms and closes
over 10 ms. Its code and these rows are in this branch's first commit (`cb32b2b`,
`src/noise/gate.rs`), not on main.

The mix set (`on_the_mix_set`, means of 24 clips each):

| | keyboard: removed in pauses, SI-SDR | babble | fan | street | clean speech alone, SI-SDR (keyboard clips) |
|---|---|---|---|---|---|
| no post-filter (before) | 45.0 dB, 17.7 dB | 32.4, 11.8 | 47.2, 14.1 | 50.0, 17.0 | 33.5 dB |
| **post-filter 0.02 (Strong now)** | **54.1 dB**, 17.7 dB | 38.5, 11.8 | 52.1, 14.1 | 65.3, 16.9 | 33.4 dB |
| post-filter 0.05 | 56.3, 17.7 | 40.9, 11.7 | 53.7, 14.0 | 66.8, 16.9 | 33.4 dB |
| post-filter 0.1 | 58.1, 17.6 | 43.1, 11.6 | 55.0, 13.9 | 67.9, 16.8 | 33.3 dB |
| gate 0 dB, 200 ms, 20 dB ¹ | 60.1, 17.7 | 50.1, 11.8 | 67.1, 14.0 | 70.0, 16.9 | 33.4 dB |

What this shows:
- **Clicks over speech are what's left.** DFN3 takes about 20 dB off a click while
  someone talks (17.7 dB at worst), and no option here changes that. In pauses it
  takes off 30 dB at worst and 54 dB typically.
- **The post-filter is a clear win.** At 0.02 (libDF's own default) it takes 9 dB more
  of a real keyboard out of the pauses (45.0 to 54.1 dB), and 5 to 15 dB more of the
  other noises. The loudest click left in a pause goes from -49.3 to -53.8 dBFS. The
  speech is unchanged within 0.1 dB SI-SDR. Stronger settings add up to 4 dB more and
  start to cost SI-SDR (0.1 to 0.2 dB).
- **The gate is not clearly better.**
  - It takes much more out of pauses (the mix set's keyboard: 60.1 dB).
  - Its worst click gets worse at a 5 dB threshold (15.6 dB removed instead of 30.5):
    a click can open it.
  - It costs the quiet edges of words, which are below -40 dBFS and so outside
    "speech changed": SI-SDR on the fixture drops 0.7 to 1.2 dB.
  - On top of the post-filter (5 dB, 200 ms, 20 dB) its worst click was just as bad:
    15.6 dB removed, -44.0 dBFS left.
  - So it wasn't built.

**Built:** Strong runs DFN3 with its post-filter at 0.02 (`POST_FILTER_BETA` in
`src/noise/dfn3.rs`, tested by
`strong_takes_more_keyboard_out_of_the_pauses_and_keeps_the_speech`). Standard and Off
don't run DFN3, so they don't change. Through LiveKit (`tests/noise_suppression.rs`, one
run), the far side now hears alice's pauses at -90.3 dBFS with Strong (-85 before) and
her voice at -18.3 dBFS (-17.8 with Off).

**Options for clicks over speech, not tried:**
- **A transient detector** on the band above a few kHz that ducks only the click's few
  milliseconds. Plosives (p, t, k) look like clicks, so it needs listening tests.
- **A bigger or newer model.** That runs into the size budget, which is already strained.
- **The OS's own voice processing** (macOS Voice Isolation, Windows Voice Clarity;
  section 3). That means our own capture path.

**Not measured:**
- How any of this sounds to a person.
- PESQ or another perceptual score.
- Real keyboards through a real microphone and the device path.
- Windows and Linux. CI will run the tests there; the numbers are from the Mac.

### Late frames (#114)

2026-12-16, a loopback call on the founder's Mac, Strong, release build of main at #99:
glitchy, clipping-like artefacts in silence, not only while typing. They went away
after switching Strong to Standard and back, and came back about 20 s later. Muting
stopped them.

**The cause of the sound.** When DFN3's result for a 10 ms frame wasn't back in time,
the audio thread sent that frame unprocessed (`offload/handover.rs`). In a pause Strong
sends about -90 dBFS and a quiet room's microphone picks up about -55 dBFS, so each such
frame was a tick, louder still after the gain control that follows. Two paths led there:
- **Late**: the model had a frame's time (7.5 ms) and wasn't done. Counted against the
  fallback budget: more than 3 in a second switch to RNNoise.
- **A burst whose wait ran out**: a frame came right behind the one before, the audio
  thread waited up to 2 ms for the result, and it didn't come. *Not* counted against
  the budget, so these could go on all call without any fallback.

**Built:**
- **A stand-in, never the raw microphone** (`offload/stand_in.rs`). A missed frame goes
  out as its input, as far behind as the results, turned down to no louder than the
  last result. In a pause that is the pause's level, a key click in the missed frame
  too; in speech the voice goes on at about its level. Where what goes out switches
  between a result and a stand-in, the difference fades out over 2 ms, so there is no
  step. After a (re)start the stand-in is silence until a result is back. Weighed and
  not chosen:
  - the input scaled by how much the suppressor took out of the last frame: a click
    in the missed frame comes through at its own level less that (-6 dBFS less 35 dB
    is -41 dBFS, where Strong leaves about -54);
  - the last result again, faded out: never louder, but a 10 ms hole in speech, and a
    repeated frame buzzes.
- **Counted and shown** (`src/noise/frames.rs`): frames handed to DFN3, late, in a
  burst, and stood in for, in lock-free counters on the audio thread. The log sums them
  up at the first stand-in and then at most every 10 s while more go out. The call
  report (Call details) has a line for them: `Noise suppression frames: N to the
  model, L late, B in bursts, S filled in`.
- **A 4 ms wait in a burst**, up from 2 ms (below).

Tests (`offload/handover.rs`, on the test clock and the step-by-step worker, so not
timing-dependent): in a pause with a worker late on chosen frames (including a burst
whose wait runs out, and a -6 dBFS key click in each late frame), every frame out stays
within 3 dB of the suppressor's hiss (before: 69 dB over it); at the joins of a late
frame, the largest sample-to-sample step stays within 4 times a loud 75 Hz voice's own
(before: 204 times, a step of the whole range); speech on time passes untouched, and a
late frame in it keeps its level within 3 dB.

**Why frames were late.** Measured with
`cargo test --release -p yapp-media-livekit --lib hand_over_timing -- --ignored
--nocapture` (new: 3,000 fixture frames through the real DFN3 on its thread, at the audio
thread's priority), on the reference Mac. It was shared with other builds while
measuring (load average 9 to 50), as a real desktop is, so runs vary. No microphone was
opened and no call made.

- **How the audio thread is paced.** libwebrtc's capture on macOS asks the device for
  20 ms at a time (`audio_device_mac.h`: `N_BLOCKS_IO = 2` blocks of `kBufferSizeMs =
  10`), and its capture thread hands those over as two 10 ms frames back to back. So
  every second frame reaches us as a burst, and its deadline is the burst's wait from
  the moment it's handed over, not `LATE_AFTER`. `LATE_AFTER` (7.5 ms) only tells a
  burst from a frame that had its time: with frames 10 or 20 ms apart, it isn't too
  tight. No run had a result later than 7.5 ms.
- **DFN3 is slower paced than back to back.** Back to back (`cost_per_frame`) it now
  takes a median 0.65 ms a frame, p99 0.81 (the Shipped table's 0.28 ms was measured on
  a quieter machine; turning #99's post-filter off measured 0.67 ms, so it isn't that).
  Handed a frame each 10 ms or in pairs each 20 ms, as in a call:

  | runs | DFN3's frame: median, p99, max |
  |---|---|
  | 5 idle, a frame each 10 ms | 0.77 to 1.28, 0.89 to 2.68, 1.06 to 3.05 ms |
  | 5 idle, pairs each 20 ms | 0.78 to 1.41, 0.95 to 2.77, 1.53 to 4.04 ms |
  | 2 with every core busy, each 10 ms | 0.72 to 0.81, 0.93, 1.18 to 1.70 ms |
  | 2 with every core busy, pairs | 0.71 to 0.73, 0.88 to 0.96, 1.28 to 1.50 ms |

  How long the second of a pair had to wait for the first's result, in the last two
  idle runs (1,500 pairs each): median 0.84 and 1.56 ms, max 2.77 and 4.04 ms. The
  old 2 ms wait would have missed **42 and 486** of them (2.8 % and 32 %), each a raw
  frame out; the 4 ms wait missed 0 and 1.

  With every core busy DFN3 is *faster*: the cores run at full clock. A thread that
  works about 1 ms in each 10, on an otherwise light machine, gets a slow core or a low
  clock from Apple's performance controller. So the 2 ms wait, sized for "about half a
  millisecond a frame", covered a median DFN3 frame about twice, and the slowest not at
  all. Raised to 4 ms: room for nearly all of them (one in 3,000 bursts went past), and
  the capture thread still has 20 ms for the pair. It spins that long only in the
  tail; the median wait stays about a millisecond.
- **The thread's priority is granted, and the thread wakes at once.** On macOS
  `raise_priority` sets the top of the normal policy (priority 47); that succeeds (so the
  "runs at normal priority" log line at `offload/mod.rs` doesn't appear). From handing a
  frame over to DFN3's thread starting on it: median 0.01 ms, max 0.08 ms with nothing
  ahead of it in its queue, busy cores or not. A side effect, checked with a small C
  probe: setting the priority that way takes the thread out of macOS's quality-of-
  service classes for good (`pthread_get_qos_class_np` reads unspecified, and asking
  for one afterwards fails with EPERM). In that probe, a thread at default QoS woke
  with p99 5 ms, one at user-interactive QoS p99 8 ms, one at priority 47 p99 0.02 ms;
  so the priority stays.
- **A real-time thread is worse, not better.** As an experiment DFN3's thread used
  Mach's time-constraint policy (period 10 ms, computation 3 ms, constraint 7.5 ms), as
  CoreAudio's own threads do. DFN3 then took a median 1.48 ms a frame paced (p99 2.37,
  max 3.34), and 94 of 1,500 bursts missed the 2 ms wait. Not kept.
- **The process held to the efficiency cores** (`taskpolicy -c background`, the whole
  process throttled as macOS can throttle a background app): 1,958 of 3,000 results
  later than 7.5 ms and 1,720 frames stood in, at a frame each 10 ms. With the
  stand-in that is quiet; the budget then falls back to RNNoise.
- **Not the model's state.** Over 60 s of room noise at -55 dBFS, of -90 dBFS, and of
  digital silence, back to back, DFN3's cost per 5 s stayed between 0.66 and 0.71 ms:
  no slowdown in long pauses (as subnormal numbers could cause).

So the likely story of the founder's call: every second frame waited for DFN3, which on
a lightly loaded Mac sometimes took longer than the 2 ms wait; each miss sent a raw
frame, never counted against the budget. That comes and goes with how the system
schedules and clocks the thread. Switching presets restarts the hand-over, which fits
"gone at once", but the 20 s return isn't explained beyond scheduling. Not proven: no
real call was measured.

**Next:**
- After the next real call on Strong, read the call report's line and the log's
  summaries: they say how many frames were stood in for, and whether late or in bursts.
- **Join the audio device's workgroup** (macOS 11 and later: the device's
  `kAudioDevicePropertyIOThreadOSWorkgroup`, or an `AudioWorkIntervalCreate` interval,
  with `os_workgroup_join`), so Apple's performance controller knows DFN3's thread has
  an audio deadline and clocks it to meet it. This is what Apple recommends for
  auxiliary real-time audio threads; it needs CoreAudio calls and the device libwebrtc
  opened, so it is its own change.

## Sources

- DeepFilterNet3 paper: Schröter et al., "DeepFilterNet: Perceptually Motivated
  Real-Time Speech Enhancement", Interspeech 2023, [arXiv:2305.08227](https://arxiv.org/abs/2305.08227)
  (PESQ 3.17 on VoiceBank-DEMAND, 20 ms window, 10 ms hop, 2 frames lookahead).
- [DeepFilterNet repository](https://github.com/Rikorose/DeepFilterNet), README
  licence section (code and weights MIT OR Apache-2.0).
- [nnnoiseless](https://github.com/jneem/nnnoiseless); [RNNoise](https://gitlab.xiph.org/xiph/rnnoise).
- [tract](https://github.com/sonos/tract) (MIT OR Apache-2.0).
- Valentini-Botinhao, C. (2017). Noisy speech database for training speech enhancement
  algorithms and TTS models. University of Edinburgh, [DataShare 10283/2791](https://datashare.ed.ac.uk/handle/10283/2791). CC BY 4.0.
- [MS-SNSD](https://github.com/microsoft/MS-SNSD) (Reddy et al., 2019): code MIT; noise
  from Freesound (CC0) and DEMAND (CC BY-SA 3.0).
- Apple, WWDC23 session 10235, "What's new in voice processing" (mic modes for apps
  using voice processing).
- Microsoft Learn, `IAudioEffectsManager::SetAudioEffectState` (Voice Clarity / deep
  noise suppression for the Communications signal-processing mode).
- WebRTC `modules/audio_processing/audio_processing_impl.cc` (capture order),
  webrtc.googlesource.com, main.
