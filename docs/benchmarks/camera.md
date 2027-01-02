# Camera effects measurements (camera plan slice 5)

What blur and backgrounds cost on the reference Mac, measured through the real stage
(`crates/media-livekit/src/camera/stage.rs`, the one door to the camera's track) with the
test camera and generated frames. No real camera, no call, no encoder: this is the
effect's own cost. Plan: `docs/plans/2026-12-21-camera.md`, slice 5; the spike's numbers:
in `docs/research/camera-effects.md` on the spike's own branch, not on `main`.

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
the newest mask, and copying the result into the encoder's buffer. A frame doesn't wait
for its mask here. (Since 2026-12-30 it may on macOS 12 and later, for Apple's outline, 20 ms
at the longest: `docs/research/camera-edges.md`. These numbers are our model's.) The CPU figures include the mask thread (10 masks × ~21 ms ≈ 21% of a core),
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

Since 2026-12-23 the edge follows the picture, which costs about 1 to 1.5 ms more a frame.
Those numbers, and how good the edge is, are in
[docs/research/camera-edges.md](../research/camera-edges.md); to measure the edge again
(drawn people only, no camera):

```sh
YAPP_EDGE_PICTURES=/some/folder cargo test --release -p yapp-media-livekit --lib measure_camera_edges -- --ignored --nocapture
```

## Finding you by Windows ML (#1021)

On Windows 11 the model can also run on the Windows ML that's part of Windows
(`src/camera/effects/windows_ml/`), on one thread of the processor. It's off in the app
(`ON` in that folder's `mod.rs`) until an ordinary laptop's numbers are here. This measures it
beside `tract` in about a minute, with drawn pictures only: no camera, no window, no network.

```sh
cargo test --release -p yapp-media-livekit --lib measure_outline_by_windows -- --ignored --nocapture
```

For a laptop that doesn't build YAPP, build it elsewhere:

```sh
cargo test --release -p yapp-media-livekit --lib --no-run
```

The last line names a file, `yapp_media_livekit-….exe` somewhere under `target\release`. Copy
it to the laptop as `camera-cost.exe`, close big programs, and in PowerShell, once plugged in
and once on battery:

```
.\camera-cost.exe measure_outline_by_windows --ignored --nocapture | Tee-Object outline.txt
```

It says the processor's name, whether it's plugged in, and whether an outline stays under the
goal of 16 ms.

# Drawing nine cameras (camera plan slice 7)

What a new picture of a camera costs the app's UI thread, before and after each video
became a view of its own (`apps/desktop-gpui/src/share_video.rs`, `sections.rs`). Before,
every picture drew the whole app again; after, it draws that video, and the rail, the
sidebar, the messages and what's beside them are handed back as last drawn.

## Conditions

| | |
|---|---|
| Machine | `mac-m5pro`: Apple M5 Pro, 24 GB, macOS 27.0.1, rustc 1.100.0 |
| Scene | The whole shell in a 1440×900 window: a voice channel with 300 messages, nine cameras on the stage |
| Pictures | Generated, 480×270 BGRA, no camera and no call |
| Measured | From handing a picture over to the window drawn again, one picture a draw: 100 rounds of nine, 900 draws, after a warm-up |
| Build | `dev`; and `release` with LTO off and 16 codegen units, for a shorter build |
| When | 2026-12-22, one run each |
| Machine load | Other builds on the same Mac, not recorded: read small differences as noise |

## Numbers

| Build | | median | p95 | p99 | max |
|---|---|---|---|---|---|
| release | before | **0.83 ms** | 1.21 | 1.47 | 1.59 |
| release | after | **0.38 ms** | 0.57 | 0.67 | 1.10 |
| dev | before | 5.15 ms | 14.39 | 15.75 | 19.56 |
| dev | after | 1.88 ms | 2.20 | 2.53 | 3.25 |

Nine cameras at 30 pictures a second are 270 a second. Were each drawn on its own, as
measured here, that is about 22% of the UI thread before and 10% after (release medians).
On screen several pictures share a draw, which lowers both; a real draw costs more, which
raises both.

## What these numbers can't tell

- **The real app on screen.** GPUI's test platform has no GPU and doesn't shape text as
  macOS does, so a real draw costs more, and the messages skipped would count for more.
- **macOS' own pictures.** Those are drawn by GPUI's `surface`, not as an image; the
  pictures here are BGRA.
- **Mirroring your own view.** It moved from the UI thread to the camera's capture thread;
  the pictures measured here are others', and it isn't part of either number.
- **With a screen reader on** nothing is skipped: GPUI doesn't keep what a cached view
  tells one.

## How to run it

```sh
YAPP_MEASURE_CAMERAS=1 CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
  cargo test --release -p yapp-gpui nine_cameras_is -- --nocapture
```

# A popped-out tile (call stage, "a friend over your game")

What a new picture of a camera costs the app's UI thread when its tile is popped out into
a window of its own (`apps/desktop-gpui/src/pop_out`), beside the same picture drawn on the
stage. Popped out, the picture draws its own small window and nothing of the main one.

## Conditions

| | |
|---|---|
| Machine | `mac-m5pro`: Apple M5 Pro, 24 GB, macOS 27.0.1, rustc 1.100.0 |
| Scene | The whole shell in a 1440×900 window: a voice channel with 20 messages, you and one other person in the call, their camera on. The tile is 320×180 points |
| Pictures | Generated, 640×360 BGRA, no camera and no call |
| Measured | From handing a picture over to the windows that need it drawn again, one picture a draw: 1000 pictures after 20 to warm up |
| Build | `dev` |
| When | 2026-12-25, one run |
| Machine load | Other builds on the same Mac, not recorded: read small differences as noise |

## Numbers

| Where the picture is drawn | Main window | median | p95 | p99 | max |
|---|---|---|---|---|---|
| on the stage | in front | 0.403 ms | 0.562 | 0.830 | 1.091 |
| in the popped-out tile | in front | **0.019 ms** | 0.022 | 0.066 | 0.212 |
| in the popped-out tile | hidden | **0.019 ms** | 0.020 | 0.026 | 0.112 |

The tile was drawn once for every picture in both of its rows (counted), the main window
not at all (`pictures_go_to_the_tile_also_while_the_main_window_is_hidden` holds that).

## What is received

Not measured, but held by tests of what the call is asked for
(`a_popped_out_camera_is_asked_for_once_at_its_windows_size`, and `to_receive`'s in
`crates/client-core/src/call/camera.rs`): a popped-out camera is asked for once, at the
pixels its window covers. At the default 320×180 points that is the 320×180 layer on a
display of one pixel a point and the 640×360 layer on a Retina display; the 1280×720 layer
only for a tile at its widest on a Retina display. With the main window hidden it is the
only camera received; with the tile's own window out of sight, none is. A new size is
asked for 300 ms after the tile's corner comes to rest.

## What these numbers can't tell

- **The real app on screen.** GPUI's test platform has no GPU, so nothing here says what
  the second window costs the graphics card, or the game under it.
- **macOS' own pictures.** Those are drawn by GPUI's `surface`; the pictures here are BGRA.
- **Decoding and the network.** No call ran: what a smaller layer saves there wasn't
  measured for the tile.
- **A release build.** Only `dev` was run.
- **How often it draws.** A window that isn't the one with the keyboard is drawn at most
  about 30 times a second (GPUI's own limit for windows that aren't active), which a tile
  over a game always is. Not seen on a screen.

## How to run it

```sh
YAPP_MEASURE_POP_OUT=1 cargo test -p yapp-gpui --lib popped_out_camera_is_measured -- --nocapture
```
