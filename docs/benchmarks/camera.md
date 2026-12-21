# Camera effects measurements (camera plan slice 5)

What blur and backgrounds cost on the reference Mac, measured through the real stage
(`crates/media-livekit/src/camera/stage.rs`, the one door to the camera's track) with the
test camera and generated frames. No real camera, no call, no encoder: this is the
effect's own cost. Plan: `docs/plans/2026-12-21-camera.md`, slice 5; the spike's numbers:
[research/camera-effects.md](../research/camera-effects.md).

## Conditions

| | |
|---|---|
| Machine | `mac-m5pro`: Apple M5 Pro (15 cores), 24 GB, macOS 27.0.1 |
| Build | `cargo test --release` (release profile with debug info), rustc 1.100.0, branch `feat/camera-effects` on `09624e0a` |
| Model | MediaPipe Selfie Segmenter (landscape), as published, converted in memory and run on tract 0.22.6, one thread |
| Frames | 1280×720 I420: generated gradients with per-pixel noise (sections 2), or `TestCamera`'s moving bars at 30 fps (section 3) |
| Masks | 10 a second (the ladder's first step) |
| When | 2026-12-21, 21:51 to 21:58 local, one run |
| Machine load | Other work on the same Mac: load averages 2.3 to 3.1 |

Raw output: [raw/mac-m5pro/2026-12-21-camera-effects-bench.txt](raw/mac-m5pro/2026-12-21-camera-effects-bench.txt).

## Numbers

| What | Measured | Plan's target |
|---|---|---|
| One mask (`Selfie::segment`, one thread), 300 runs | median **20.9 ms**, p99 22.2, max 22.5 | ≤ 10 ms median, ≤ 20 p99; fails > 33 |
| Time a frame spends in the stage, strong blur (420 frames paced at 30 fps) | median **2.6 ms**, p99 5.0, max 5.9 | compositing ≤ 4 ms median |
| … light blur | median 2.6 ms, p99 5.3, max 6.0 | — |
| … image background | median 1.5 ms, p99 4.1, max 4.3 | — |
| … no effect | median 0.01 ms | — |
| Whole process, test camera 720p30 into the stage for 20 s, strong blur | **27.1%** of one core | ≤ 35% of one core |
| … light blur | 27.1% | — |
| … image background | 24.5% | — |
| … no effect (the test camera painting, libwebrtc's source) | 0.7% | — |
| Resident memory of the bench process, effect on | 84–87 MB (the whole test binary, model loaded) | — (not the effect's own) |

The time in the stage is what the effect adds to the picture's delay: converting the
frame to I420, handing the mask thread its small input when one is due, compositing with
the newest mask, and copying the result into the encoder's buffer. A frame never waits for
its mask. The CPU figures include the mask thread (10 masks × ~21 ms ≈ 21% of a core),
compositing at 30 fps and the test camera's own painting.

## What these numbers can't tell

- **The mask misses its 10 ms target**, as in the spike (17.8 ms then, 20.9 ms here, on a
  loaded machine). That's why masks start at 10 a second, not 15. The whole effect stays
  inside its budget of 35% of a core.
- **Memory of the effect alone** isn't separated from the test process; the spike
  measured 23–25 MB for a whole process running the model.
- **Windows, other Macs, a real camera, a real call** (the encoder, voice's late frames
  with the effect on): not measured here.
- **Mask quality** on a real person: by hand, with the founder's photos.
- **Installed size**: not measured. The model adds its 250,177 bytes; `tract-onnx` was
  linked for DeepFilterNet3 already, and what the camera's code adds beyond the model
  isn't known.

## How to run it

```sh
cargo test --release -p yapp-media-livekit --lib bench_camera_effects -- --ignored --nocapture
```
