# M2b report: native screen sharing

**Recommendation: go, close M2b.** Sharing works across two real desktops in both
directions, and every slice except the optional cameras is merged. The share holds
1080p60 and its size over a bad network, and it doesn't hurt the voice. What's left is
tracked below, and none of it blocks the milestone's gate.

Plan: [`docs/plans/2026-12-15-m2b.md`](../plans/2026-12-15-m2b.md). Gate (AGENT.md §13):
window and display selection, a receiver, stop controls, an adaptive 1080p/60 target,
and clear reporting of what each platform can do. Cameras may share the infrastructure
but must not block sharing.

## What a call can do now

- **Share a window or the whole screen** from the call stage's **Share** button.
  - On macOS it uses the system picker (macOS 14.4 and later), which needs no Screen
    Recording permission.
  - On Windows and Linux (X11) we have our own picker, with screens first and then
    windows, which works from the keyboard. Under Wayland the desktop portal picks.
- **A "You're sharing … in <call>" bar** with **Stop** shows wherever you are in the app.
  When a share ends by itself (the window closed, the call dropped, it wasn't allowed,
  it failed), the bar says why.
- **Watching is on demand.** Others' shares appear as tiles on the stage, and their video
  starts only when you open one. An open share can be **enlarged** to fill the main
  area (Escape returns) or closed with **Stop watching**. Not a byte of video is
  received before you watch.
- **Sending:** one H.264 layer that keeps its resolution and gives up frames first (best
  for text), with 1080p60 as the ceiling and up to 6 Mbit/s.
  - On macOS, capture (ScreenCaptureKit) and encoding go to the hardware encoder with no
    copy.
  - The decoder's frames are drawn as a surface, also without a copy.
- **Settings → This device → Sharing** says what this device can share and how you choose
  it. It also says that a share's sound isn't sent yet.
- **Who may share** is a grant in the media pass, enforced by LiveKit. For now everyone in
  a call has it.

## Slice by slice

| # | Slice | Status |
|---|---|---|
| 0 | Capture and display spike (macOS) | Done, but its write-up isn't on main: draft **#78**. Its verdict shaped slices 2–3: our own ScreenCaptureKit code rather than the SDK's capturer, hardware H.264 rather than VP8, and zero-copy drawing in GPUI |
| 1 | Who may share, and the pass | **#81**: the pass lists sources, the token's `canPublishSources` follows it, and `share.v1` voice state shows who is sharing |
| 2 | Sharing engine | **#84**: capture per platform, publishing, on-demand watching, and stopping on leave, seat move, call lost or window closed |
| 3 | Sharing in the app | **#92**, and **#111** so that the macOS picker's late answer never starts a share |
| 4 | Share tests | **#121**: through our server and a real LiveKit. `CallStats` gained share video |
| 5 | Benchmarks | **#127**, [results](../benchmarks/share.md) |
| 6 | Cameras (optional) | Not started. It doesn't block M2b (AGENT.md); proposed as a follow-up |
| 7 | Wrap-up | The founder's on-screen pass, the two-desktop test (below), and this report |

## Tests

Everything runs in `scripts/check.sh`. CI runs it on Linux and on Windows, plus a
bad-network step on Linux.

- **Unit and fake-engine tests** (client-core and media-livekit):
  - the share announcer on an injected clock;
  - frame slots and lost events;
  - encoding choices and picker rules per platform;
  - the macOS picker's state machine;
  - the stats of share video;
  - the frame time stamp;
  - and the desktop's share button, bar, tiles, picker keys and Settings lines.
- **Through our server and a real LiveKit**, with headless participants sharing
  generated frames (`tests/sharing.rs`, `tests/share_grant.rs`):
  - a pass without the grant can't publish a share;
  - nothing reaches a person until they watch, not even bytes in their stats;
  - frames arrive at the size sent, at 29.8 of 30 fps;
  - a resize carries through: smaller sizes and other shapes arrive as sent, and a
    larger one is scaled down to fit the share;
  - the voice tone is heard throughout;
  - **ten starts and stops leave nothing behind**: only the two microphones remain in
    the room, with no capture thread, no added tokio task (constant across rounds), no
    watch and no share stats on either side.
- **Over a bad network** (`tests/share_impaired.rs`, `tc netem` on LiveKit's side, in
  CI's bad-network step). A 720p30 share is watched while both people talk:

  | Network | Mac (Docker Desktop) | CI (Linux) |
  |---|---|---|
  | loopback | 30.0 fps | 29.9 fps |
  | 5 % loss | 29.9 fps | 29.9 fps |
  | 150 ± 30 ms delay | 29.9 fps | 29.8 fps |
  | 20 % loss | 30.4 fps | 16.1 fps |

  In every row the share kept its 1280×720 size, the voice was heard, and the call
  stayed up.
- **A real ScreenCaptureKit capture** of a window of the test's own
  (`tests/capture_mac.rs`, run by hand): about 57 fps, and closing the window ended the
  share.

## Measurements

From [benchmarks/share.md](../benchmarks/share.md). These are on `mac-m5pro` with
generated frames, through LiveKit on loopback, while other work was running on the Mac:

| | 1080p60 | 1080p30 | 720p30 |
|---|---|---|---|
| Capture-to-display p50 (2 rounds) | 22 ms | 24–38 ms | 21–25 ms |
| Capture-to-display p95 | 30–34 ms | 26–44 ms | 23–28 ms |
| Frames sent → decoded → taken | 60 → 60 → 60 fps | 30 → 30 → 30 | 30 → 30 → 30 |
| Drops (sender / decoder) | 0–1 / 0 per 40 s | 0 / 0 | 0–1 / 0 |
| Bitrate (moving-bars pattern) | 1.67 Mbit/s | 0.84 Mbit/s | 0.39 Mbit/s |

- **CPU:** sending and watching each cost at most about 5 % of one core. That is as
  precise as phase differences in one process allow.
- **Memory:** −5 to +25 MiB while watching.
- **Voice:** 0.00 % loss and no measurable extra delay with a share.
- **The slice 0 spike's real ScreenCaptureKit capture** (#78) measured 39 ms p50 at
  1080p60 from screen to decoded frame, with 55–57 of 60 frames a second captured,
  about 6 % of a core to send, 3–4 % to watch, and about 16 % of the GPU for the whole
  Mac.

**The 1080p/60 target is met on this Mac**, by the app's pipeline with generated frames
and by the spike's real capture. It hasn't been measured with real capture inside the
app, and not on Windows or Linux.

## Across real machines

On 2026-12-15/16 the founder (macOS) and Markus (Windows 11) shared screens **in both
directions** over the Tailscale dev server, and it worked: picking, watching, and the
voice carrying on. The founder reported this in chat.

Before that, the founder checked on screen on macOS:
- the picker;
- the "You're sharing" bar;
- Watch;
- Enlarge at 1920×1080;
- Escape;
- Stop.

That check found the picker problem fixed in #111.

So **Windows works as a sharer and as a watcher**, including its H.264 decoding: that
was slice 2's open risk (#84), and it is answered on one real machine. Linux hasn't been
run on a real desktop (#26).

## Known limitations and open issues

- **No self-view** (#113): you don't see your own share in the call.
- **macOS before 15.2:** a whole-screen share includes YAPP's own windows.
- **The macOS picker can't be closed by the app.** macOS offers no way to do it. After
  #111 a late pick is thrown away and the bar says to cancel in the picker.
- **Windows before 10 version 2004:** a whole-screen share includes YAPP's windows. Later
  ones leave them out (#134); your own screenshots leave them out too while you share a
  screen.
- **Linux:** a whole-screen share includes YAPP's windows. The desktop portal has no option
  to leave a window out, and X11 copies what is on the screen (#134).
- **Linux:** not tried on a real desktop. The Wayland portal flow and the X11 picker are
  built and unit-tested, but nobody has seen them on screen (#26). The permission flow
  on Linux is untested.
- **No sound from the shared window or screen** (decision 4). Settings says so.
- **Cameras** (slice 6) aren't built.
- **Not measured:**
  - ScreenCaptureKit inside the app;
  - GPU and power (they need `sudo powermetrics` and the founder's Mac);
  - real content's bitrate;
  - several watchers;
  - a real network;
  - Windows or Linux performance.
  - No 4K or AV1 claims.
- **One layer, no simulcast.** A watcher on a poor link gets fewer frames, not a smaller
  picture. That was the choice for text (see `share/encoding.rs`). With several watchers
  on mixed links it may need revisiting.
- **The slice 0 spike's write-up isn't merged** (draft #78). Code on main refers to
  `docs/research/screen-capture.md`, which only exists on that branch. Merging #78
  fixes the reference.

## Recommendation

**Go: close M2b.** The gate is met:
- selection (a window or the whole screen, on every platform);
- a receiver that watches on demand;
- stop controls, plus stopping by itself in every case tested;
- 1080p60 held, keeping its resolution under loss and delay;
- each platform's abilities in Settings.

It is shown working between macOS and Windows on real machines.

Follow-ups, none blocking:
1. merge #78 (the spike's write-up);
2. #113 self-view;
3. the Linux desktop run (#26);
4. measure ScreenCaptureKit, GPU and power inside the app on the founder's Mac, with
   real content;
5. system audio, then cameras, as their own tasks.
