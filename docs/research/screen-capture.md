# Screen capture and display spike (M2b slice 0)

- Status: done 2026-12-15, on the reference Mac (Apple M5 Pro, 15 CPU cores, 16 GPU
  cores, 24 GB, macOS 27.0.1, Rust 1.100.0, the repo's release profile). Research code
  only: no product code changed.
- Related: [M2b plan](../plans/2026-12-15-m2b.md), [ADR-0009](../adr/0009-media-sfu.md),
  [ADR-0008](../adr/0008-desktop-ui-framework.md), [LiveKit spike](livekit-spike.md).
- Code: [`spikes/screen-capture/`](../../spikes/screen-capture/), its own Cargo workspace
  like `spikes/livekit/`, so check.sh and CI never build it. Raw numbers:
  `spikes/screen-capture/results/`.
- Privacy: the spike only ever captured a window it opened itself, chosen by its own
  window id and checked against its own PID. It never captured a display or another
  app's window. The few frames saved for this report show only the test window and were
  not committed.

## Verdict

**The whole path works on macOS, cheaply, with hardware H.264 and no copies on the CPU.**
A window of ours, captured with **our own ScreenCaptureKit code** (not the SDK's
capturer), goes as an NV12 `CVPixelBuffer` straight into libwebrtc, is encoded by
VideoToolbox, crosses a local LiveKit, is decoded by VideoToolbox into another NV12
`CVPixelBuffer`, and that buffer is exactly what GPUI's `surface` element draws. At
1080p60 that costs about **6 % of one core to send and 3–4 % to receive** (plus 8–13
points of WindowServer), with a **capture-to-receive delay of 31–39 ms p50 and 41–76 ms
p95** on loopback, on a busy Mac.

Three things did not go to plan, and they change the slices:

1. **The SDK's capturer is the wrong tool on macOS.** libwebrtc 0.5 uses ScreenCaptureKit
   only for displays and for the system picker. Its *window* capturer is the old
   `CGWindowListCreateImage` one: BGRA frames on the CPU, 10–15 ms per frame to grab and
   convert, more CPU in our process and in WindowServer, and 51–58 fps at a 60 target.
   Our own ScreenCaptureKit code is about 150 lines and does better on every count.
2. **Drawing in GPUI is proven up to the GPU, not on screen.** The screen was locked for
   the whole spike (the founder was away), and GPUI draws nothing while the screen is
   locked or its window is covered. I checked instead that every received frame turns
   into Metal textures exactly the way GPUI's renderer does it (every frame, 0.2–0.9 ms
   each). Seeing it on screen, and the delay up to the display, needs an unlocked
   screen: one short session, with or without the founder.
3. **Software VP8 at 1080p is not usable.** It took 0.4 to 2 cores and, when the Mac was
   busy, fell to a few frames a second with seconds of delay. H.264 through the hardware
   encoder is the only codec here that holds 1080p60 cheaply. That makes H.264 decoding
   on Windows and Linux watchers a question to answer early (section 7).

**The founder was not needed.** Screen Recording was already granted to Terminal, which
this session runs in, and capturing a window of one's own process needs no permission at
all on macOS 14.4+ (section 5). No prompt appeared and no setting was touched.

## 1. What was built

| Part | What it does |
|---|---|
| `share` | Opens the test window, captures that window only, publishes it to LiveKit as a screen share (`TrackSource::Screenshare`, one layer, no simulcast) with `NativeVideoSource` |
| `share --capture sck` | Our own ScreenCaptureKit stream ([`src/sck.rs`](../../spikes/screen-capture/src/sck.rs)): `SCShareableContent.getCurrentProcessShareableContent` (this process's windows only), the window whose id and owning PID are ours or a refusal, an `SCStream` at 1920×1080, NV12 full range (`420f`), queue depth 5. Each frame's `CVPixelBuffer` goes to libwebrtc with `NativeBuffer::from_cv_pixel_buffer`, with no copy |
| `share --capture sdk` | The SDK's `DesktopCapturer` (window type, picker off), our window looked up by id in its list; BGRA frames converted to I420 with libyuv, then `NativeVideoSource` |
| Test window | 960×540 points on the Retina display (1920×1080 pixels): moving colour bars, a big frame counter and clock, and a 48-cell time code (40 bits of wall-clock ms, 8 bits of check) along the top. Drawn with Core Animation layers on a ~100 Hz timer ([`src/layers.rs`](../../spikes/screen-capture/src/layers.rs)), because GPUI doesn't draw while the screen is locked; a GPUI version is there too (`--content gpui`) |
| `watch` | The second participant, headless or with a GPUI window. Reads the time code from every received frame's luma plane, so the delay covers drawing, compositing, capture, encode, the SFU, decode. Counts frames, gaps and unreadable frames, and reads libwebrtc's inbound stats |
| `watch --metal-check` | Turns every received `CVPixelBuffer` into Metal textures exactly as GPUI's `surface` does (`gpui_platform_apple` `metal_renderer.rs`: plane 0 as `R8Unorm`, plane 1 as `RG8Unorm`, through a `CVMetalTextureCache`) |
| `watch --window --draw surface\|image` | Draws the share with `surface(pixel_buffer)`, or converts each frame to BGRA and draws it as a `RenderImage` |
| `scripts/measure.py`, `run_all.sh`, `table.py` | Run a scenario, sample CPU time, memory and GPU, and print the table below |

## 2. Numbers

**Conditions.** Apple M5 Pro, macOS 27.0.1. Sender and watcher are two processes on
the same Mac; LiveKit `v1.14.0` in Docker on 127.0.0.1 (`--dev`), so the network adds
nothing and loses nothing. Source: the spike's test window, 1920×1080 pixels on the
built-in Retina display, content changing about 100 times a second (moving bars and the
time code: harder than text, easier than video). Published as one 1920×1080 layer,
screen-share source, max 4 Mbit/s at 30 fps and 6 Mbit/s at 60. **The screen was locked
throughout**, and other sessions were building and testing on the same Mac: the 1-minute
load average was 20–36 on 15 cores (last column). Each run is 40 s; CPU and GPU are
averaged over its middle 28 s.

- **CPU** is percent of one core, from each process's CPU time. The sender's figure
  includes drawing the test window (3.1 % alone: `baseline-layers`). WindowServer and
  replayd are the system's side of capture and compositing, measured system-wide
  (WindowServer was 36 % with only the test window, inflated by the lock screen's
  animated wallpaper).
- **GPU** is IOAccelerator's "Device Utilization %" for the whole Mac (12 % with only
  the test window). There is no per-process GPU number without `sudo powermetrics`,
  which I didn't use.
- **Memory** is the physical footprint (`footprint`) at the end of the run, which is what
  Activity Monitor shows.
- **Delay** is from the moment the test window drew a frame to the moment the watcher
  received it decoded: drawing, compositing, capture, encode, SFU, jitter buffer, decode.
  Not up to the display (section 3).
- **Missing frames** counts frames that never arrived, against the target rate, over the
  run (time codes are unique per frame). It includes ScreenCaptureKit delivering about
  57 fps at a 60 target (section 4); libwebrtc itself dropped none and lost no packets.

| Run (capture, codec, fps) | Captured / received fps | Missing | Delay p50 / p95 / p99 ms | Encode / decode ms per frame | Sender CPU | Watcher CPU | WindowServer / replayd CPU | GPU (system) | Sender / watcher MB | Mbit/s | Load |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Test window only (baseline) | – | – | – | – | 3.1 % | – | 36 % / 0 % | 12 % | 15 / – | – | 21 |
| **ScreenCaptureKit, H.264, 30** | 29.3 / 29.5 | 25 of 1,203 | **36 / 50 / 63** | 4.8 / 2.5 (VideoToolbox) | 6.7 % | 2.5 % | 44 % / 1.4 % | 14 % | 29 / 18 | 1.26 | 21–27 |
| **ScreenCaptureKit, H.264, 60** | 55.4 / 54.9 | 208 of 2,400 | **39 / 76 / 99** | 5.3 / 3.4 (VideoToolbox) | 9.6 % | 4.1 % | 49 % / 2.9 % | 16 % | 25 / 21 | 1.60 | 29–34 |
| ScreenCaptureKit, H.264, 60, Metal check | 56.4 / 56.1 | 157 | 39 / 62 / 93 | 5.1 / 2.8 | 9.0 % | 6.6 % | 49 % / 3.0 % | 16 % | 25 / 35 | 2.04 | 28–33 |
| ScreenCaptureKit, H.264, 60, GPUI window (surface) | 56.4 / 56.0 | 160 | 32 / 42 / 58 | 4.5 / 2.1 | 9.2 % | 3.9 % | 47 % / 2.8 % | 16 % | 25 / 72 | 1.92 | 25–32 |
| ScreenCaptureKit, H.264, 60, GPUI window (image) | 56.7 / 55.8 | 132 | 32 / 42 / 267 | 4.5 / 2.6 | 8.7 % | 10.9 % | 47 % / 2.6 % | 16 % | 26 / 100 | 1.96 | 19–23 |
| ScreenCaptureKit, VP8, 30 | 26.0 / 23.5 | 249 | 14 / 142 / 655 | 10.5 / 1.6 (libvpx) | 63 % | 4.7 % | 44 % / 1.5 % | 14 % | 100 / 37 | 1.49 | 31–36 |
| ScreenCaptureKit, VP8, 60 | 49.3 / 31.3 | 1,143 | 26 / 34 / 473 | 8.6 / 1.3 (libvpx) | 111 % | 5.8 % | 46 % / 2.3 % | 16 % | 102 / 37 | 1.80 | 24–27 |
| SDK capturer, H.264, 30 | 28.6 / 28.2 | 74 | 40 / 59 / 85 | 4.8 / 2.2 | 11.0 % | 2.2 % | 50 % / 0 % | 14 % | 31 / 18 | 1.12 | 22–31 |
| SDK capturer, H.264, 60 | 57.8 / 57.6 | 100 | 32 / 41 / 56 | 4.4 / 1.7 | 15.4 % | 3.5 % | 55 % / 0 % | 16 % | 34 / 22 | 1.90 | 27–29 |

The GPUI-window rows did not draw (locked screen); they measure the watcher with a GPUI
window open, and for "image" the per-frame conversion to BGRA (1.7 ms a frame here). The
full table with every column is in `spikes/screen-capture/results/table.md`, and each
run's JSON next to it.

**Run-to-run variation.** The whole matrix ran three times; only the third run's files
are committed (the first two had measurement-script faults: a sampling window that ran
past the end of the processes, and App Nap, see section 4). Across the three, the H.264
rows agreed: at 60 fps the sender took 9.0–9.6 % of a core, the watcher 3–4 %, delay
p50 31–39 ms and p95 41–76 ms; at 30 fps p50 33–36 ms. **VP8 did not agree with itself:**
the sender took 44 % to 200 % of a core, and twice it fell to 4–11 fps received with
delays of seconds while the Mac was busy. Its encoder reported CPU as the limit.

**What it costs, in short (1080p60, H.264, ScreenCaptureKit):** about 6 % of one core
in the sender beyond drawing the window, 3–4 % in the watcher, about 13 points more
WindowServer CPU and 3 % replayd, about 4 points more GPU for the whole Mac (rough: the
counter is system-wide), 10–25 MB of memory per side beyond the process's own, and
about 2 Mbit/s for this content.

## 3. GPUI display path

- **`surface` fits the decoder's output exactly.** GPUI 0.3's `surface` takes a
  `CFRetained<CVPixelBuffer>` (macOS only). Its Metal renderer accepts one format,
  `kCVPixelFormatType_420YpCbCr8BiPlanarFullRange` (`420f`), and makes textures through a
  `CVMetalTextureCache`, which needs the buffer to be IOSurface-backed. On macOS the SDK
  decodes H.264 with VideoToolbox (`RTCDefaultVideoDecoderFactory`), and every received
  frame was a native buffer: `420f`, 1920×1080, IOSurface-backed.
  `NativeBuffer::get_cv_pixel_buffer()` hands it out without a copy (it does not retain
  it: retain before keeping it).
- **Checked up to the GPU, not on screen.** `--metal-check` made the two plane textures
  the way GPUI does for every frame of a 60 fps run: all succeeded (2,246 of 2,246 in the
  committed run), at 0.2–0.9 ms a frame (a cache lookup, no copy). The screen was locked for the
  whole spike, and GPUI draws nothing then (the window's display link stops), so `frames_drawn` stayed 0 and
  the delay up to the display is **not measured**. Estimate: one to two display frames
  more than the receive delay (8–17 ms at 120 Hz), so about 45–55 ms p50 at 1080p60.
- **VP8 frames can't use `surface`.** libvpx decodes to I420 in memory. Drawing it needs
  either a copy into an NV12 `CVPixelBuffer` from a pool, or the image path.
- **The image path works but costs memory traffic.** Converting a 1080p frame to BGRA
  (`to_argb`) took 0.6–4 ms depending on load (1.7 ms in the committed run) on the
  receiving thread, and the watcher's CPU went from 4 % to 11 %, before GPUI even
  uploads the frame to its atlas (not measured). A
  `RenderImage` per frame must be dropped with `window.drop_image` or it stays in the
  atlas. Reading a native buffer on the CPU also made the watcher's RSS climb to about
  2 GB while its physical footprint stayed at 95–97 MB: the IOSurface pages were mapped
  into the process, not leaked. Footprint is the number to watch on macOS.
  (Corrected 2026-12-23: they were leaked, one a frame, by an autoreleased wrapper in the
  SDK, and a share froze after 16,384 of them. Fixed in our copy; watch the number of
  IOSurface regions in `footprint` as well.)
- **Frame-rate limits in GPUI to know about.** A window that isn't focused draws at most
  30 fps by default (`WindowOptions::inactive_frame_interval`; low power mode the same).
  A share viewer must set it to `None` or the share plays at 30 fps whenever YAPP isn't
  the front app. And a GPUI window that is covered, minimised or on a locked screen
  draws nothing, so **sharing YAPP's own window while it's covered sends a frozen
  picture.**
- On Windows and Linux there is no `surface`: frames would go through the image path
  (or a later GPUI change), so the conversion and upload cost above is theirs to measure
  on #25/#26.

## 4. What works on macOS, and what doesn't

| Piece | Result |
|---|---|
| ScreenCaptureKit window capture, our code (`objc2-screen-capture-kit` 0.3.2) | Works. 29.3 fps at a 30 fps target, 55–57 fps at 60 (see below). Frames are `420f`, IOSurface-backed |
| The SDK's `DesktopCapturer`, window type | Works, but it is `CGWindowListCreateImage` (the symbols in `libwebrtc.a`: `window_capturer_mac.o` imports it; ScreenCaptureKit is used only by `ScreenCapturerSck`, for displays and the picker). Pull-based: we call `capture_frame()` on a timer. Grab plus BGRA→I420 took 10–15 ms a frame, it reached 51–58 fps at a 60 target, and it cost more: sender 11–15 % of a core against 7–10 %, WindowServer about 6 points more. Our floating, untitled test window wasn't in its list; once it had a title and the normal window level it was (which of the two mattered wasn't isolated) |
| The SDK's capturer, screen type | ScreenCaptureKit (`ScreenCapturerSck`). Not tried: displays were off limits |
| The SDK's capturer, generic type with the system picker | ScreenCaptureKit with `SCContentSharingPicker` (macOS 14+). Not driven: it needs a person's click (section 5) |
| `NativeVideoSource` with native `CVPixelBuffer` frames | Works. `NativeBuffer::from_cv_pixel_buffer` takes over one reference (webrtc-sys calls `CVPixelBufferRelease`), so pass it `CFRetained::into_raw` |
| H.264 encode | VideoToolbox, `power_efficient_encoder: true`, 1920×1080 sent, 4–6 ms a frame, two key frames per run, no quality limitation under 4–6 Mbit/s caps |
| H.264 decode | VideoToolbox, native `CVPixelBuffer` out, 2–3 ms a frame. libwebrtc dropped no frames and lost no packets (loopback); it counted 0–2 freezes per run on the busiest runs |
| VP8 encode/decode | libvpx, software. See section 2: not viable at 1080p |
| `-ObjC` linker flag | Not needed: the VideoToolbox encoder and decoder ran without it (the LiveKit spike expected it might be) |
| App Nap | With the screen locked, macOS napped the sharing process after about 28 s, its timers fell to a few a second and the SDK capturer to 8 fps. An active `SCStream` prevents it by itself; the SDK path and a GPUI-drawn source don't. The spike now holds an `NSProcessInfo` activity (user-initiated, latency-critical) while it runs; the app should do the same for the length of a share |
| Frames short of 60 | ScreenCaptureKit delivered 55–57 fps against a 60 fps minimum interval, with content changing about 100 times a second, every run. The rest of the pipeline lost nothing (received = captured). Not explained yet; worth checking with GPUI content on an unlocked screen |

## 5. Permissions

**What happened here.** Checked first without prompting: `CGPreflightScreenCaptureAccess()`
returned `true` in every process the spike started. Those processes' responsible app is
**Terminal**, which has Screen Recording (they were started from a shell inside Claude
Code, which runs in Terminal). No prompt appeared at any point, nothing was clicked and no System
Setting was changed. The founder was not needed.

**Our own window needs no permission at all.** The capture path uses
`SCShareableContent.getCurrentProcessShareableContent` (macOS 14.4+), which Apple's header
describes as content "available to capture by current process without user consent via
TCC". So the spike's own-window capture would have worked even without Terminal's grant.
I could not prove that here, because the grant was already there.

**For the app**, without the picker:
- Listing other apps' windows (`SCShareableContent` in full, or the SDK's source list) and
  capturing them needs Screen Recording for **YAPP's own bundle** (`dev.yapp.desktop`, and
  separately `dev.yapp.desktop.dev` for the dev build). macOS asks once; the person has
  to allow it in System Settings and restart the app.
- **Trap for testing:** anything run from Terminal inherits Terminal's grant, so the
  prompt never shows. Permission flows must be tried from the `.app` bundle.
- Since macOS 14 the system also shows its own screen-sharing indicator in the menu bar
  (the "Video" item with a live preview and controls) for every `SCStream`; WWDC23
  "What's new in ScreenCaptureKit" describes it. Not observed here (locked screen).

**With the picker** (`SCContentSharingPicker`, macOS 14+):
- The person picks a window, an app or a display in the system's own UI; the app gets
  an `SCContentFilter` and never sees a list of windows. Apple presents the picker as the
  consent, so the app shouldn't need the Screen Recording grant. **Not verified here**
  (this Mac already has the grant for Terminal, and a picker needs a person's click).
  Slice 3 has to verify it on a user account or Mac where YAPP has no grant.
- **libwebrtc can do it:** `DesktopCapturerOptions::new(Generic)` with
  `set_sck_system_picker(true)` (the default) on macOS 14+ makes `CreateGenericCapturerSck`;
  `start_capture(None, …)` presents the picker, and its choice becomes the filter
  (`ScreenCapturerSck::NotifySourceSelection`). But frames then come the SDK's way:
  BGRA `DesktopFrame`s read on the CPU, pulled with `capture_frame()`, converted to I420.
- **Our own code can do it better:** `objc2-screen-capture-kit` 0.3.2 has
  `SCContentSharingPicker` (its default features include it). The picker hands back an
  `SCContentFilter`; we build the same `SCStream` as `src/sck.rs` with it, and keep the
  NV12, no-copy path measured here. This is what slice 3 should do.
- Either way it needs a person, so it was not driven in this spike.

## 6. Size

Release builds with the repo's profile (thin LTO, one codegen unit, line tables kept),
then fully stripped with `strip`. The sender binary links LiveKit, GPUI and the test
window in every variant; Cargo features turn the two capture paths on and off.

| `share` built with | Repo profile | Fully stripped | Added (stripped) |
|---|---|---|---|
| Neither capture path | 34.31 MB | 26.94 MB | – |
| Our ScreenCaptureKit code | 34.69 MB | 27.24 MB | **+0.30 MB** |
| The SDK's `DesktopCapturer` | 34.62 MB | 27.19 MB | +0.25 MB |
| Both | 34.72 MB | 27.26 MB | +0.32 MB |

**For the app:** `yapp-gpui` already links LiveKit (with libwebrtc's video codecs and
VideoToolbox glue) and GPUI. Built today it is 52.8 MB with the repo profile and 41.0 MB
fully stripped. Screen sharing on macOS adds our ScreenCaptureKit code and its bindings,
**about 0.3 MB** measured; the desktop capturer for Windows and Linux about 0.25 MB more
(measured on macOS; the Windows and Linux objects will differ). ScreenCaptureKit,
CoreMedia and VideoToolbox are system frameworks. No new download or prebuilt is needed:
the libwebrtc the app pins already has all of it.

New crates for the app: `objc2-screen-capture-kit` and `objc2-core-media` 0.3.2 (from the
same `objc2` project GPUI already uses; Zlib OR Apache-2.0 OR MIT), and `objc2-metal` only
if we check textures ourselves (GPUI already depends on it).

## 7. Windows and Linux, from the SDK's source

From `webrtc-sys` 0.4.0's `desktop_capturer.cpp` (what `DesktopCapturer::new` sets) and
LiveKit's build scripts for the prebuilt libwebrtc (`webrtc-sys/libwebrtc/build_*.sh` on
`livekit/rust-sdks` main; the pinned tag `webrtc-a6e4448` should match, but check each
prebuilt's `desktop_capture.ninja` on the machine). Nothing here was run on Windows or
Linux.

| | Windows (#25) | Linux (#26) |
|---|---|---|
| Screen | Windows Graphics Capture (`allow_wgc_screen_capturer`), DXGI duplication allowed as fallback (`allow_directx_capturer`) | PipeWire (`allow_pipewire`, built with `rtc_use_pipewire=true`), or X11 (`rtc_use_x11=true`, X libraries loaded lazily) |
| Window | WGC window capturer (`allow_wgc_window_capturer`). It leaves the app's own windows out of the list (`enumerate_current_process_windows(false)`), so YAPP can't share itself there | X11: XComposite. Wayland: only through the portal (generic) |
| Generic (system picker) | Not available (`Generic` is macOS and Linux only in the Rust API) | The XDG desktop portal's ScreenCast dialog over PipeWire, `start_capture(None, …)`. Needs LiveKit's `glib-main-loop` feature (it runs a GLib main loop when `WAYLAND_DISPLAY` is set); our app doesn't enable it today |
| Frames | CPU BGRA `DesktopFrame` (WGC's texture mode `allow_wgc_using_texture` isn't set), so BGRA→I420 on the CPU as in our `sdk` path | CPU BGRA, the same |
| Yellow capture border | `wgc_require_border` is left false; per Microsoft's documentation Windows 10 draws the border anyway and Windows 11 can omit it (not tried) | – |
| H.264 encode | Software only (OpenH264, going by the `rtc_use_h264` build flag). Corrected on 2026-12-22: `webrtc-sys/build.rs` compiles the NVIDIA code (`USE_NVIDIA_VIDEO_CODEC`) for Linux only | NVENC, VA-API, or software |
| H.264 decode | NVIDIA decoder, or the internal FFmpeg one only if it actually has H.264: the SDK probes it and stops advertising H.264 when it doesn't ("desktop prebuilts link an FFmpeg without the H.264 codec", in `video_decoder_factory.cpp`) | The same |
| Draw in GPUI | No `surface` element: the image path | The same |

What to check on #25/#26 with this spike's approach: the capturer's frame rate and CPU at
1080p60 on a real window, whether the watcher's log says "Internal H264 decoder is
unavailable", and the image path's CPU and GPU cost.

## 8. Risks

| Risk | Why | What to do |
|---|---|---|
| **Watchers that can't decode H.264** | We want H.264 (hardware) from Macs; the Rust SDK 0.13 has no backup codec, and Windows/Linux prebuilts may not advertise an H.264 decoder | Check on #25/#26 first thing. If missing: publish VP8 from those senders and accept the CPU, add a VP8 backup layer upstream, or ship a decoder that has H.264 |
| **Software VP8 at 1080p** | 0.4–2 cores and unstable under load here | Don't use it for 1080p screen content on the Mac; if a platform must, cap it lower (e.g. 1080p15 or 720p30) and measure |
| **GPUI stops drawing when covered or locked** | Display-link driven | The viewer is fine (it's what the person looks at), but sharing YAPP's own window while it's covered freezes. Low priority; say so in the capability report |
| **Unfocused viewer at 30 fps** | `inactive_frame_interval` default | Set it to `None` on the window that shows a share |
| **App Nap** | Napped after ~28 s with the screen locked; `SCStream` prevents it, other paths don't | Hold an `NSProcessInfo` activity for the length of a share |
| **Reference counting at the FFI edge** | `from_cv_pixel_buffer` consumes a reference; `get_cv_pixel_buffer` doesn't retain | Wrap both in one small safe function each, with a test that runs a few hundred frames under a leak check |
| **The picker's permission story is unverified** | Couldn't test without a user who lacks the grant | Slice 3 tries it on a clean account before building UI on it |
| **ScreenCaptureKit gave 57 fps, not 60** | Seen in every run, cause unknown | Re-measure with GPUI content on an unlocked screen in slice 5; set `minimumFrameInterval` a bit below 1/60 if it's a rounding issue |
| **Measurements under load** | Other sessions were building and testing on the Mac (load average in the table); VP8 and the slow paths were the most affected | Slice 5 benchmarks on a quiet machine, several runs each |
| **macOS display and capture APIs change yearly** | `CGWindowListCreateImage` is already deprecated; ScreenCaptureKit gains features each year | Keep capture behind our own small interface, one implementation per platform |

## 9. Recommendation for slices 1–3

**Slice 1 (who may share, the pass):** unchanged. Add `screen_share` (and later
`screen_share_audio`) to the sources the pass allows; the spike's tokens used
`canPublishSources: ["screen_share"]` and LiveKit accepted it.

**Slice 2 (sharing engine):**
- On macOS, **capture with our own ScreenCaptureKit code**, not the SDK's capturer: an
  `SCStream` with `420f` output at the source's size (cap 1920×1080), frames to
  `NativeVideoSource` as native buffers. Move `src/sck.rs` into a small platform module
  behind a `ScreenSource` trait (start with a filter, stop, frames out, errors out), with
  the window/display picking kept out of it.
- On Windows and Linux, start with the SDK's `DesktopCapturer` behind the same trait
  (WGC, PipeWire portal, X11); measure there before writing our own.
- Publish **H.264** with `TrackSource::Screenshare`, no simulcast at first,
  `MaintainResolution` (the SDK's default for screen shares), max 1080p and 60 fps,
  around 4–6 Mbit/s. Decide VP8 vs H.264 per sender only after the #25/#26 decoder check.
- Hold an App Nap activity while sharing. Stop the stream when the share stops, the call
  ends or the window closes (`SCStreamDelegate`'s `didStopWithError` should report the latter; not tried).
- Frames to the UI: hand the decoder's `CVPixelBuffer` (retained) to GPUI on macOS; I420
  or BGRA elsewhere. Keep only the newest frame (as `NativeVideoStream`'s queue of one
  already does).

**Slice 3 (in the app):**
- macOS: our own code with `SCContentSharingPicker`, as the plan says, but first verify
  on an account without the Screen Recording grant that it really needs none. If it
  does need it, the first share shows the system prompt and our "what happened" text.
- Watching: `surface()` on macOS, with `inactive_frame_interval: None` on the window.
  Windows/Linux: the image path, measured there.
- The capability report (Settings → This device) can say: macOS 14+ window, app or
  display through the system picker, hardware H.264; Windows and Linux to be filled in
  from #25/#26.

**Before slice 2 starts, one short session at an unlocked Mac** (the founder or me, a few
minutes, no permission changes): run `watch --window --draw surface` and
`share --content gpui` to see the share drawn and to measure capture-to-display delay;
commands in section 10.

## 10. How to reproduce

From `spikes/screen-capture/`, with the libwebrtc that `scripts/libwebrtc.sh` unpacked:

```sh
export LK_CUSTOM_WEBRTC=$PWD/../../.libwebrtc/webrtc-a6e4448   # or the main checkout's copy
cargo build --release
cargo test --release --lib        # the time code round-trips and reads back from a plane

# LiveKit for the spike only: 127.0.0.1, dev key (livekit.yaml is in this folder)
docker run -d --name yapp-spike-livekit \
  -p 127.0.0.1:37890:7880 -p 127.0.0.1:37891:37891 -p 127.0.0.1:37892:37892/udp \
  -v "$PWD/livekit.yaml:/livekit.yaml:ro" \
  livekit/livekit-server:v1.14.0 --dev --bind 0.0.0.0 --node-ip 127.0.0.1 --config /livekit.yaml

./scripts/run_all.sh              # every scenario above, about 9 minutes; results/*.json
python3 -I scripts/table.py       # the full table

docker rm -f yapp-spike-livekit
```

One scenario by hand (`--display 2` is the built-in Retina screen on the reference Mac):

```sh
./target/release/watch --fps 60 --seconds 30 &
./target/release/share --content layers --capture sck --codec h264 --fps 60 --seconds 30 --display 2
```

**The session still to do, at an unlocked screen** (draws on screen; no permission
changes, nothing captured but the spike's own window):

```sh
./target/release/watch --fps 60 --seconds 30 --window --draw surface --display 3 --out surface.json &
./target/release/share --content gpui --capture sck --codec h264 --fps 60 --seconds 30 --display 2
```

`surface.json` then has `display_delay_ms` (drawn time code to GPUI's render) and
`frames_drawn`. Repeat with `--draw image`.
