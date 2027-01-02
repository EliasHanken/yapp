# Game-grade screen share

Founder's pick, 2026-12-22: 1440p at 120 frames a second, for games. Our code was read on main at
241d408e, GPUI 0.3 and LiveKit's Rust SDK in their source. **To verify** marks what wasn't tried,
**estimate** what was only calculated. Nothing here has been measured yet.

**The short answer: 1440p at 120 isn't worth building now.** Four cheaper things are in the way of a
good game share, and fixing them helps everyone: no sound, 30 fps when YAPP isn't the window in
front, a bitrate meant for text, and no hardware encoding on Windows. Fix those, offer 1080p60 and
1440p60, and let a blind test decide whether 120 is worth its price.

## What you do and see

1. Ada shares a window. YAPP suggests **Games** for a full-screen window and **Text** otherwise;
   Ada can switch.
2. Bo opens it, with its sound, and can move it to a window of its own.
3. If the connection or computer can't keep up, the picture gets softer rather than jerky, and
   YAPP says why.

```
You're sharing Hades   [ Text | Games ]   1440p · 60 fps · 18 Mbit/s   ♪ on   [ Stop ]
                        └ smooth motion; uses more of your upload
Bo       ▸ Ada's game   1440p · 60 fps    [ ♪ ▂▃▅ ]  [ Own window ]  [ Enlarge ]
```

**Goals:** a game looks smooth and has sound; Ada's game keeps its frame rate; YAPP costs nothing
extra when nobody shares.
**Left out:** 4K, HDR, playing someone else's game remotely, 120 fps until the test below passes.
**A failure if** the game itself runs worse, voices suffer, or the server is slow for everyone else.

## What limits us now

| | Today | So |
|---|---|---|
| **Drawing** | GPUI limits a window that isn't in front to about 30 fps (`inactive_frame_interval`), and we never change it (`main.rs`) | Someone watching beside another app sees at most 30 |
| | Every frame redraws the whole app window (`share_frame_came` → `cx.notify()`) | Fine at 60, wasteful at 120; a window of its own fixes it |
| **Sound** | None on any system. The server already allows it (`ScreenShareAudio` in `media/mod.rs`) | Only the app's part is missing |
| **Bitrate** | At most 6 Mbit/s and 1080p60, and frames are dropped before sharpness (`share/encoding.rs`) | Right for text, wrong for games |
| **macOS capture** | Our own ScreenCaptureKit code, fixed at 60 (`FPS`), 55–57 delivered in the [spike](../research/screen-capture.md) | 120 needs a screen with 120, and we don't reach 60 yet |
| **macOS encoding** | VideoToolbox, 4.4–5.3 ms for a 1080p frame | 1440p has 1.78× the pixels: 7.8–9.4 ms (estimate). At 60 there are 16.7 ms a frame, at 120 only 8.3 |
| **Windows capture** | LiveKit's capturer: frames through ordinary memory, then converted (`capture/desktop.rs`) | 1440p is 14.7 MB a frame: 0.9 GB a second at 60, 1.8 at 120. Windows only lets apps ask for a [shorter interval][wgc] since build 26100 |
| **Windows encoding** | **Software only.** LiveKit's NVIDIA and VA-API code is compiled for Linux only (`webrtc-sys/build.rs`). This corrects the spike's section 7 | The processor encodes while the game needs it. The first thing to fix there |
| **Windows watching** | Pictures are converted and uploaded; GPUI's video surface does nothing on Windows (`draw_surfaces` is empty) | Converting alone would take about 36 % of a core at 1440p120, 18 % at 60 (estimate from 1.7 ms at 1080p on the Mac) |
| **Linux** | Hardware encoding only when built with libva or CUDA headers; our CI files mention neither | Not in this plan |

**Codec: stay with H.264.** It's the only one every viewer can decode and our Macs encode in hardware.

| | Who can encode it in our build | Who can decode it |
|---|---|---|
| **H.264** | Mac in hardware; Windows in software today | Everyone |
| HEVC | Mac in hardware (the code is in our build; **to verify** that it's offered) | Macs only. No decoder in the Windows build |
| AV1 | Software only, for all | Everyone, in software; too heavy at these sizes (**to verify**) |

LiveKit's Rust SDK sends no second codec for those who can't decode the first, so one Windows friend
rules HEVC out. H.264 has its own limit: 1440p60 fits level 5.1, but 1440p120 needs 5.2 (864,000 and
1,728,000 blocks a second; the levels allow 983,040 and 2,073,600; the limits are from memory, **to
verify**). Windows' own decoder [stops at 5.1][mfdec]. So 120 would shut out some viewers whatever we
build.

## What it costs

Google advises [17 Mbit/s for 1080p60 and 34 for 1440p60][yt] when streaming H.264 to YouTube; NVIDIA
asks for [a 35 Mbit/s line for 1440p120][gfn]. We pick lower and let the blind test judge.
Per viewer: Mbit/s × 3,600 ÷ 8 = MB an hour. All estimates:

| | Mbit/s | GB an hour, each viewer | Viewer-hours in 20 TB | Viewers on half a core |
|---|---|---|---|---|
| Today, 1080p60 | 6 | 2.7 | 7,400 | 28 |
| **Games, 1080p60** | 12 | 5.4 | 3,700 | 14 |
| **Games, 1440p60** | 20 | 9.0 | 2,200 | 8 |
| 1440p120 | 30 | 13.5 | 1,480 | 5 |

- **Traffic:** the server includes [20 TB a month, then €1 a TB][cx23] before VAT. Friends playing three
  hours on 20 evenings with five watching is 300 viewer-hours: 1.6 TB at 12 Mbit/s, 4 TB at 30. So the
  box carries twelve such groups at 12, or nearly five at 30. Money isn't the problem.
- **Processor:** in [LiveKit's own test][lkb], 16 fast cores at 92 % sent 561,000 packets a second, so
  about 38,000 a core. A 30 Mbit/s viewer takes about 3,400 (1,100 bytes each). Ours has two shared,
  slower cores that also run chat and the database, so half a core is what we dare plan with. **This is
  the limit that bites**, and it's a guess until measured.
- **Network speed** of the server isn't on the pages we read (**to verify**).
- **Homes:** Ada uploads once, whatever the number of viewers, but 20–30 Mbit/s is more than many
  home lines send. Lossy viewers get repair packets, a quarter to a half more ([research](../research/share-loss.md)).

**Who may use it:** whoever may share, for free; AGENT.md rules out paid quality. The operator sets the
highest bitrate for the server (12 Mbit/s unless changed). It comes with the pass, and the app
obeys. LiveKit has [no limit for one track][lkc], so a changed app could send more, as it can today.

## Ways to build it

| Way | Verdict |
|---|---|
| **A Games mode on what we have**, 60 fps, then Windows hardware | **Picked.** Most of the gain, on every machine |
| 1440p120 from the start | Mac to Mac at best: needs a 120 Hz screen at both ends, a fast line, and a new viewer on Windows |
| HEVC for the same quality at fewer bits | Shuts out Windows viewers |

- **Games mode:** 1080p60 at 12 Mbit/s, or 1440p60 at 20 where the server allows it. Gives up
  sharpness before frames, and is marked as motion, not screen content. Text mode stays as it is.
- **Windows encoding:** Media Foundation, which uses the [graphics card's own encoder][mfenc] from any
  maker, through the `windows` 0.62 crate we already have. LiveKit's SDK takes frames we encoded
  ourselves (`VideoEncoderBackend::PreEncoded`). **To verify first:** that it passes on requests for a
  full picture and for a lower bitrate. If not, no go. The other way, each maker's own kit, is three
  pieces of work.
- **Windows capture:** our own code, keeping the picture on the graphics card up to the encoder.
- **Sound:** macOS gives it with the picture, our own left out. Windows can [leave out one
  program's sound][loop] from build 20348; older ones share without sound.
- **Idle cost:** the app draws only when a frame arrives. With no share open there must be no timer, no
  second window and no capture; a test counts redraws over 60 s and expects none.
- **Protocol, `share.quality.v1`:** `share_max_kbps` in the media pass; `mode` in the share's state, so
  viewers see "Games". Without it, today's 6 Mbit/s.

## Measure first

With what the repo has: `share_bench.rs` (sizes added, and a busy, game-like pattern: today's bars use
only 1.7 Mbit/s), `share_impaired.rs`, and the capture spike with its own window. Everything on one
Mac first.

| # | Number | On | It's worth it if |
|---|---|---|---|
| 1 | **Blind test**, the same minute of a game: 1080p60 at 6 and 12, 1440p60 at 20, 1440p120 at 30 | Founder and two friends, a 120 Hz screen | At least two of three pick 120 over 1440p60, twice. **If not, 120 is dropped here** |
| 2 | Frames captured, sent and drawn; encode time; delay | The reference Mac (M5 Pro) | ≥ 58 of 60 drawn, or ≥ 115 of 120; half the encodes under 8.3 ms for 120 |
| 3 | The game's own frame rate, with and without the share | That Mac; a Windows gaming PC | At most 3 % lost |
| 4 | Processor when sharing and when watching | That PC, before and after slice 6 | Under 10 % of one core to send |
| 5 | LiveKit's processor and packets for each viewer | A copy on one CX23, at 6, 12, 20 and 30 | Half a core carries five viewers |
| 6 | Voice delay and loss while sharing | Same runs | No change we can measure |
| 7 | Battery | The Mac, unplugged; needs the founder's password | Written down, no limit yet |

Tests 1 to 3 can use files and local runs. Test 5 needs a rented server for an hour (about €0.01), so
the founder's yes. No speed is claimed anywhere until these are in `docs/benchmarks/share.md`.

## Privacy, abuse and the other states

- **Sound can carry other people:** a voice call in another app would be shared. The bar says "♪ on"
  with one click to turn it off, and a whole-screen share starts without sound.
- **Notifications and passwords** are as visible as in any share today; Games mode suggests one window.
- **Load:** the operator's limit, at most 25 people in a room (`MAX_VOICE_PARTICIPANTS`), and frames sent only to those who opened it.
- **Blocked people** and private rooms: the same rules as sharing now.
- **Accessibility:** the mode is a labelled choice, never colour alone; sound has its own volume.
- **Offline or reconnecting:** the share stops as today and never starts again by itself.

## Slices

| # | What | Size |
|---|---|---|
| 1 | Full frame rate when YAPP isn't in front, while a share is open; the redraw test | half a day |
| 2 | Sound with a share on macOS, and its volume | 1 day |
| 3 | Measure: new sizes, game-like pattern, tests 1 to 3 on the Mac | 1 day |
| 4 | Games mode, the operator's limit, `share.quality.v1` | 1 day |
| 5 | A share in its own window | 1 day |
| 6 | Windows: hardware encoding, trial and go or no-go first | 1 day |
| 7 | Windows: capture that stays on the graphics card | 1 day |
| 8 | Windows: sound with a share | 1 day |
| Later | Windows: watching without the copy (needs work in GPUI) · 1440p120, only if test 1 says so | |

Slices 1–4 are three and a half days and most of the value. Clips need slice 2; clips on Windows
need 6 and 7.

## Questions for the founder

1. **What do you want most: the number, or games that look good?** (a) Games mode at 60 fps first, 120
   only if the blind test passes. (b) 1440p120 between Macs straight away. *Pick: (a).* It costs not
   being able to say "120"; (b) costs about a week for the few with a 120 Hz screen and a fast line.
2. **How much may one share use on our public server?** (a) 12 Mbit/s: 1080p60. (b) 20: 1440p60.
   (c) 30. *Pick: (a)* until test 5 is done. It costs 1440p there for now; more risks slowing chat and
   calls for everybody when several groups play. Self-hosters choose for themselves.
3. **Whose Windows gaming PC can we test on, for about an hour twice?** (a) A friend's, with a build we
   send. (b) One you buy or rent. (c) None: Windows stays as it is. *Pick: (a).* Without one I can't
   build slices 6–8 responsibly.

**Decided here:** H.264 only; Text stays the default; softer before jerky in Games; no 4K or HDR.

**Since then (#1064, 2027-01-01):** instead of a mode there are three sizes, measured first: Smooth
(1080p60, up to 10 Mbit/s, for everybody until there's a choice in the picker), Sharp (1440p60, up to
12) and 4K (30 a second, up to 20, from a Mac only). Whoever runs the server sets the most a share may
use: `--max-share-mbit`, which comes with the pass as `share_max_kbps` (`share/encoding.rs`). One
picture goes to everybody, in the largest size somebody watching can use, and a step smaller while
pictures get lost (`share/steps.rs`).

[wgc]: https://learn.microsoft.com/en-us/uwp/api/windows.graphics.capture.graphicscapturesession.minupdateinterval
[mfdec]: https://learn.microsoft.com/en-us/windows/win32/medfound/h-264-video-decoder
[mfenc]: https://learn.microsoft.com/en-us/windows/win32/medfound/h-264-video-encoder
[loop]: https://learn.microsoft.com/en-us/windows/win32/api/audioclientactivationparams/ne-audioclientactivationparams-process_loopback_mode
[yt]: https://support.google.com/youtube/answer/2853702?hl=en
[gfn]: https://www.nvidia.com/en-us/geforce-now/system-reqs/
[cx23]: https://www.hetzner.com/cloud/cost-optimized
[lkb]: https://docs.livekit.io/transport/self-hosting/benchmark/
[lkc]: https://github.com/livekit/livekit/blob/v1.14.0/config-sample.yaml
