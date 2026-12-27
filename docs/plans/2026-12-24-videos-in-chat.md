# Videos play in the chat

For [#517](https://github.com/EliasHanken/yapp/issues/517) and [#536](https://github.com/EliasHanken/yapp/issues/536).
**Approved 2026-12-24**, both decisions as picked, under the founder's go for the recommendations.
**Measured** is a throwaway trial (branch `feat/videos-in-chat`), on an M5 Pro busy with
builds, off screen, without a sound device. **To verify** is what nobody has tried. Windows was measured on 2026-12-27.

**The short answer:** the system's own decoders, no new crate. A small reader of our own first rewrites every
video, which also takes the hidden notes out. Windows decodes in a second process; macOS does that already.

## 1. Decoding

| Way | Verdict |
|---|---|
| **The system's**: `AVAssetReader` on macOS, Media Foundation's source reader on Windows | **Picked.** H.264 and AAC on both, licensed by the system. We pull frames and sound, so we decide the pace, the memory and where the sound goes (`AVPlayer` would play it past the call's echo cancellation) |
| libwebrtc's decoders | No AAC, no MP4 reader, and no H.264 in its Windows and Linux builds |
| FFmpeg or GStreamer | New crates and libraries, LGPL or GPL, megabytes. Windows has about 4 left |

**New features, nothing new in `Cargo.lock`** (Zlib, Apache-2.0 or MIT, as now):
- `objc2-av-foundation`: `AVAsset`, `AVAssetReader`, `AVAssetReaderOutput`, `AVAssetTrack`,
  `AVVideoSettings`, `objc2-core-foundation`. `objc2-core-media`: `CMTimeRange`.
  `objc2-avf-audio`, now named directly: `AVAudioSettings`. `objc2-core-video`: `CVPixelBufferPool`.
- `windows` 0.62: `Win32_System_Com_StructuredStorage`, `Win32_System_Variant` (to jump),
  `Win32_System_JobObjects`, `Win32_Security` (the process). Looked up when needed, as for the camera, so
  Windows N still starts.

| Measured on macOS, at the video's own pace | Our CPU, of one core | The system's decoder |
|---|---|---|
| 1080p30 / 1080p60 H.264, with sound | 2.7 % / 3.7 % | 2 % |
| 4K30 HEVC handed over at 1080p, no sound | 2.2 % | 2 % |
| 1080p30 HEVC in HDR, turned upright | 7.5 %, 146 MB | 2 % |

Since then every video takes the plain way: we turn pictures ourselves (`turned.rs`), for every system the
same, and the system brings HDR down to BT.709 because we ask for that. Both used to go through an
`AVVideoComposition`; all pixels of 1,300 HDR pictures (HLG and PQ) came out the same without. Decoded as fast
as it goes, a turned 1080p picture takes 2.0 ms and 34 MB (1.8 ms and 145 MB before), of which 2.1 ms rather
than 1.2 of our own processor time; a 4K one 2.1 ms rather than 5.2. A jump to just before the next key picture,
ten seconds after the last, takes 0.23 s at 1080p and 0.55 s in 4K.

Every frame was the `420f` buffer GPUI's `surface` draws without a copy. The first came after 0.13 to 0.32 s
(2.2 s the very first time); a jump took 40 to 50 ms, 190 at worst. **GPUI's shader reads BT.601, and HD video
is mostly BT.709:** red 200,40,40 came out as 185,21,41. Asked for BT.601, the reader gave 199,38,39.

**Windows** draws through `img`, so we ask for BGRA at the size shown, 960 pixels along the longer side at
most. GitHub's Windows machines decode H.264 and AAC, so the tests play videos there.
A file's edit list says which part of it plays, and keeps sound and pictures in step. GitHub's Windows follows it
but gives the first sound several times over; Windows 11 26H2 ignores it. So Windows gets a copy
without one, and we cut what it decodes ourselves (`apart/cutting.rs`). A video whose list joins several parts
with something left out between them doesn't play there. HEVC, which iPhones record by default, needs
an add-on many PCs lack: the card says so and offers Save…. So it does for H.264 with more than 8 bits or finer
colours than usual, which some screen recorders write, and HEVC in 4:2:2, from some cameras.

**One real PC has played them** (2026-12-27, Windows 11 26H2, Ryzen 7 9800X3D, with the HEVC add-on): made-up
videos, playing, pausing, jumping, by mouse and keyboard, turned, minimized and scrolled away. Sixteen known
colours came out within 2 of 255, in BT.709 and BT.601, H.264 and HEVC; HDR a little darker than on a Mac. **To
verify:** a phone's video, sound that's heard, one played in a call, Windows 10, a weaker PC. Release build,
1080p at 9 Mbit/s without sound, for 14 s each, while other builds ran:

| Measured on Windows | YAPP, of one core | Its decoder, of one core | Memory of the decoder |
|---|---|---|---|
| 1080p30 H.264 | 11 to 13 % (2 % idle) | 40 % | 283 MB |
| 1080p60 H.264 | 13 to 15 % | 68 to 70 % | 282 MB |

The decoder doesn't use the graphics card, on purpose. The first picture came 0.22 to 0.49 s after the press, a jump
took 0.20 to 0.30 s. **Still switched off for everyone:** videos are files to save, unless YAPP is started with
`YAPP_TRY_VIDEOS=1`, until the founder decides whether that waits for slice 6 (section 2.3).

**Linux** has nothing to count on: picture, length and Save….

## 2. Safety

1. **Our reader first**, `crates/video-file`, bounded and fuzzed like `ogg-opus`. It checks an MP4 or MOV and
   writes a new one with only what it knows: one picture track (H.264, HEVC), one sound track (AAC), and their
   samples. The receiver does it again, whatever the server said, so no crafted container reaches the system's
   parser, where Media Foundation has had [a hole][talos]. (Signal's `mp4san` refuses MOV, and is a new crate.)
2. **Limits:** 25 MB, 10 minutes, 4096 by 2304 pixels, 60 frames a second (63 by the file's own times: phones' clocks are uneven), four frames waiting. None
   for 5 seconds ends it. Sound is AAC-LC or HE-AAC, 1 to 8 channels, 8 to 96 kHz. Files that leave their size to
   their pictures (`avc3`, `hev1`) stay files; in the others the system deals with a size that changes all the same.
   Files with a stretch at another speed than it was recorded at stay files too.
3. **A process of its own.** Apple's Video Toolbox [decodes in a sandboxed one][apple], and we saw it work. We
   know of no such promise on Windows, so there YAPP starts itself again as a decoder: no window, pipes, a cap on
   memory, gone when YAPP is. No size, no crate. Measured on macOS at 1080p30: at the chat's size **5.1 % of a
   core instead of 2.5**, at full size 11.7 instead of 2.7, and about 0.03 s to start. Worth it: a crash ends a
   video, not your call. **It protects the call, not the computer:** until slice 6 that process has the person's own
   rights, and code that took it over could do what they can. The threat model says so, and slice 6 comes before
   any public server.
4. **Damaged files:** 300 damaged copies of two videos, read on macOS without our reader in front: none crashed or hung,
   the slowest took 3 s, the largest process 59 MB. Random damage isn't an attack; that's what 1 and 3 are for.
5. **Nothing before a press** but the still picture, checked like any other. A file that points outside itself is
   refused, and the system is told to follow nothing.
6. **The server** reads the container with the same crate and never decodes. It states length, size and codec;
   what doesn't pass stays a plain file. Still a download, never inline.
7. **Who watched** is told to nobody. Files in a message request stay shut.

## 3. The still picture and the length

- **The sender's app makes the still**, a JPEG of at most 1280 pixels and 300 KB. Made by the receiver, it would
  mean downloading and decoding a stranger's video unasked. The length is the server's.
- **`videos.v1`:** `AttachmentDto.video {duration_ms, width, height, codec, still}`, and `PUT` and `GET
  /v1/attachments/{id}/still`. It's deleted, forwarded, exported and reported with its video.
- **Older apps and bots** send a plain file. The server recognises it, so it plays, from a dark card with name
  and length. Older apps show a file with Save….

## 4. Hidden notes (#536)

Yes, without re-encoding, for MP4 and MOV: the rewriting is the cleaning. Place, device, dates, titles and cover
go, and so do all other tracks with their samples: phones and action cameras can keep positions **in a track of
their own**. What we can't clean (WebM, MKV, AVI, MP4 in fragments) asks first, as a photo does. **Weak spot:**
notes inside the picture stream stay. **To verify** with files from real phones.

**Added after the security review:** only the picture and the sound that are on go, since a track that's off is
something the sender doesn't know of. Two sounds that both play ask first, rather than one being dropped unsaid.
Sound alone goes as it is, unless it names a place or holds something that isn't sound. A yes counts for the file
as it was. **Later:** taking the encoder's and the camera's messages (SEI) out of the picture stream itself. **Known loss:** the brightest light and the screen an HEVC
video in HDR was made for, if nothing but its setup (`hvcC`) says so. What's beside the setup (`mdcv`, `clli`) or in the stream stays.

## 5. How it behaves

| | |
|---|---|
| Keys | Space plays and pauses, ←/→ five seconds, Home, End, M sound off, F full window, Esc back |
| Volume, full window | One volume for all videos, kept on this device. The picture viewer learns to play |
| One at a time | In the whole app, voice messages included |
| Out of sight | Scrolled away, window hidden, screen locked, asleep: it pauses and keeps its place |
| In a call | Never into the call. First your microphone is off while it sounds, as with voice messages. Later through the call's mixer, which has **one** place for our own sound, mono, only while someone is heard: it needs a second beside the soundboard's, and the speakers when the last voice leaves |
| Reduced motion | Nothing moves before a press, for anyone; the controls then don't fade |
| Screen readers | "Video from Ada, 24 seconds. Play", and the place as a slider |
| Light theme, 560×400 | Controls on a dark strip in both themes, never narrower than 240 px |

**The whole file first**, with progress and Stop. Our downloads have no range requests, and phones often write
the index last. 25 MB takes 4 s at 50 Mbit/s.

## 6. Slices

| # | What | Tested, without real devices |
|---|---|---|
| **1** | **Videos lose their hidden notes**: `video-file`, cleaning on send, asking when it can't. All three systems, no protocol change | Made-up files for every box, damage, a fuzz run; samples byte for byte the same |
| **2** | **They play** on Mac and Windows: server check, dark card, jump, keys, microphone off, the Windows process | One-second fixtures: frames, colours, turning, jumps. The pretend speakers. A decoder that hangs, crashes or lies. Windows on GitHub, if its machines have Media Foundation (**to verify**) |
| 3 | The still, in composer and message | Server tests as for pictures; old and new apps |
| 4 | Bigger videos (decision 1) | Length and size, before and after |
| 5 | The call's mixer, volume, full window | `PlayoutMix`, without a device |
| 6 | The Windows process without rights, and with a list of the handles it gets (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`), now every one that can be passed on. **A condition for public servers** | It tries to open a file and a connection, and can't |

In 2 the Mac half can merge first, with Save… on Windows meanwhile. Each slice updates the threat model.

## 7. Decided

1. **Videos over 25 MB**, about 20 seconds of good 1080p. (a) Keep the limit; YAPP offers to send a smaller
   one, 720p in H.264: over a minute fits, and iPhone videos then play on every PC. (b) A limit of 100 MB,
   on a server with 40 GB for everything. **(a)**. *Revisit when* people
   turn the smaller one down, or files get a disk of their own.
2. **Linux.** (a) Picture, length and Save… for now. (b) Playing through GStreamer: new crates, and packages people
   may have to install. **(a)**. *Revisit when* someone on Linux asks for it.

[talos]: https://talosintelligence.com/vulnerability_reports/TALOS-2019-0912
[apple]: https://developer.apple.com/videos/play/wwdc2020/10090/
