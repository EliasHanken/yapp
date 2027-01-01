# Screen shares under heavy loss: why they froze, and the fix

Status: built (FlexFEC repairs for watchers while they lose packets, plus a keyframe
backstop). Evidence:
`tests/share_impaired.rs` in CI, with the per-second diagnostics from #217, and the runs
below.

## What was seen

At 20% loss on what LiveKit sends (netem on the SFU's egress), bob watched alice's
1280×720 test pattern. In one CI run (#222):

- no frame decoded in any of the 6 seconds sampled, while about 313 kbit/s kept arriving;
- no keyframe decoded, and only 2 PLIs sent in 6 s;
- 50 to 60 NACKs a second.

Other CI runs stalled for 2 to 3 s and then recovered, or didn't stall at all. At 5%
loss and with 150 ± 30 ms delay the share kept going. On a Mac, with Docker Desktop, 20%
loss didn't stall it; 35% stalled it the same way (8 s without a frame, NACKs at about 65
a second).

## Why no keyframe got through

1. **One unrecoverable packet freezes the picture until the next keyframe.** H.264 delta
   frames depend on the frame before. NACK recovers most losses, but at 20% each
   retransmission is lost one time in five too, and LiveKit stops resending a packet
   after a few tries. Over hundreds of packets a second, some packet stays lost every
   few seconds. Every frame after it then can't be decoded. The bytes keep arriving (the
   313 kbit/s), but nothing decodes: that's the 0 fps.
2. **The receiver asks for a keyframe late.** libwebrtc's receiver sends a PLI only after
   it has gone a while with no decodable frame: about one PLI per 3 s here (2 in 6 s).
   This is inferred from the counts, not checked in libwebrtc's source (not in our tree).
3. **LiveKit throttles PLIs to the sharer.** `pli_throttle` is 1 s for a single-layer
   (high quality) track, so at best one keyframe a second reaches the SFU.
4. **The keyframe is the biggest frame there is.** It is many packets, and all of them must
   arrive, through NACK, before it decodes. At 20% loss it often didn't complete before
   the next stall.

Not the cause:
- Congestion control pausing the track. `allow_pause` defaults to false in LiveKit 1.14,
  and our single-layer track is always forwarded.
- Our encoding choices (H.264, one layer, keep resolution). Those make frames fewer, not
  undecodable.

## Options, for our case

Our case is one sharer, a few watchers, and a single H.264 layer with a 1080p ceiling,
chosen so that text stays sharp. The loss that hurts is usually on one watcher's leg
(bad Wi-Fi).

| Fix | Helps how | Cost | Chosen |
|---|---|---|---|
| **Downstream FlexFEC** (SFU → watcher): `rtc.flexfec.downstream_enabled` in LiveKit 1.14, and the watcher asks per track (`RemoteTrackPublication::set_fec_protection`, minimum Medium), only while it loses packets | Repairs lost packets without a round trip, keyframes included | A quarter to a half more of the watcher's downlink while it loses packets, nothing on a clean network (measured below). Some SFU CPU (XOR) | **Yes** |
| **Ask for a keyframe as soon as the picture stalls** (watcher): pause and resume the subscription, so the SFU asks the sharer for one (since LiveKit 1.8.4) | Recovery about 1 s into a stall instead of about 3 s | One more keyframe per stall, at most one every 2 s | **Yes, as the backstop** |
| Upstream FlexFEC (sharer → SFU) | The same, for loss on the sharer's own uplink | More upload | Later: not what the tests or reports show |
| Periodic keyframes (every 1 to 2 s) | A recovery point without a request | Large for screens: a still slide costs almost nothing, keyframes a lot | No |
| Simulcast, a lower layer under loss | Smaller frames, fewer packets per keyframe | Two or three encodes on the sharer, and unreadable text | No |
| A lower bitrate cap | Fewer packets per keyframe | Blurrier text for everyone, always | No |

## What was built

- **Repairs, only while needed**: a watched share starts without them. The app asks
  LiveKit for FlexFEC at `FecProtection::minimum(Medium)` (a repair packet per four
  packets at least, more when loss is high) once more than 2% of the share's packets
  were lost over the last 3 s, measured over at least 50 packets, or at once when the
  picture stalls. It stops asking after 30 s with loss measured under 0.5%; too few
  packets to measure (a still screen) counts as unknown, never as quiet. Loss is
  libwebrtc's: packets expected less packets received, which goes down when a
  retransmission or late packet arrives, so only the expected or received count going
  down means the stream started over. The gap between the
  two thresholds and the 30 s wait keep it from turning on and off around a threshold
  (`crates/media-livekit/src/share/repairs.rs`, a pure function with unit tests; wired
  in `share/watch.rs`). LiveKit sends repairs only with
  `rtc.flexfec.downstream_enabled: true` in its config (the tests' config,
  `deployment/hetzner/livekit.yaml`, and docs/self-hosting.md). The SDK's libwebrtc
  advertises `flexfec-03` (its field trials), so the subscription negotiates it.
- **Backstop**: every 250 ms a watched share's totals are read (frames decoded, bytes
  received, packets lost). If no frame has decoded for 1 s while bytes still arrive and a
  packet is missing since the last one, the subscription is paused for 100 ms and resumed, and the SFU then asks the sharer for a keyframe. This
  happens at most once every 2 s (`crates/media-livekit/src/share/stall.rs`, a pure
  function with unit tests). A still screen sends next to nothing, so it never counts
  as stalled, and nor does a picture that's only slow to arrive
  ([below](#slow-is-not-lost)). The SDK tells the media server of `set_enabled` only when the track it
  holds changes state, so a track that replaced a paused one (resubscribed, or
  reconnected) would leave the server's pause standing. Every new reader, and the end
  of every pause, restates the subscription (its size, which carries "enabled" and
  keeps the repairs). `share_impaired` watches again six times during 35% loss and
  checks the share comes back.
- **The test's budget**: from the moment the network turns bad, no more than 3 s in a row
  without a frame, and at least 5 fps on average at 20% loss (it was 2). The per-second
  lines now also show the repair packets, and each row shows what they cost.

## Measured

Mac (Docker Desktop, netem on LiveKit's side), the same 720p30 test pattern. Mean over
the 6 s sampled after 4 s of settling:

| | Before | Backstop only | Repairs always, and backstop | Repairs under loss, and backstop |
|---|---|---|---|---|
| 35% loss, fps (runs) | 0.2 (8 s without a frame) | 5.3, 6.1, 8.5, 15.3, 19.6 | 11.8, 12.1, 19.8, 29.9 | 11.8, 15.3, 20.6, 21.6, 22.8 |
| 35% loss, seconds without a frame, of 10 | 8 | 2 to 5 | 1 to 3 | 0 to 4 (never more than 2 in a row) |
| 20% loss, fps | 30.6 (didn't stall on the Mac) | | 22.8, 28.6 | 31.0 |
| 20% loss, NACKs a second | 7 to 25 | | 4 to 12 (outside a stall) | 5 to 14 |

The "under loss" 35% runs started with repairs off (the scenario alone), so they include
the switch reacting: repairs began within the first second of loss (1 to 8 repair
packets in it) and were at full rate in the second.

What the repairs cost (bob's downlink for the share, the repair packets included):

| Network | Without | Repairs always | Repairs under loss |
|---|---|---|---|
| loopback | 376 kbit/s | 566 kbit/s, +52% | 376 kbit/s, none |
| 5% loss | 375 kbit/s | 552 kbit/s, +50% | 536 kbit/s, +52% |
| 150 ± 30 ms delay | 516 kbit/s | 695 kbit/s, +39% | 695 kbit/s, +40% (still on: 30 s after the 5% loss) |
| 20% loss | 375 kbit/s | 494 kbit/s, +47% | 479 kbit/s, +53% |

So on a clean network they cost nothing. When loss starts they cost what they always did:
more than the 25% asked for, because repairs are rounded up to whole packets per frame.
This test pattern is about two packets a frame at 30 fps, so it gets one repair a frame,
about 50%. A share that sends more per frame (a busy 1080p screen, 1 to 3 Mbit/s) gets
close to the 25% floor. Only the watcher losing packets pays, only on their own downlink,
and for 30 s after the loss ends. The sharer's upload doesn't change.

Adaptive protection (`FecProtection::adaptive()`, no floor) was tried too. It sent no
repairs at 5% loss, almost none at 35% (3%), yet 28% with only delay. It is not usable
as LiveKit 1.14 does it.

## Slow is not lost

Until 2027-01-01 the backstop didn't look at whether a packet was missing: a second of
packets with nothing decoded was enough. But a 1080p screen's keyframe is 200 KB and more,
which takes 3 s at 600 kbit/s. So somebody on a slow line who pressed Watch had the keyframe
thrown away on its way, and a new one asked for, every 2 to 3 s: packets came in all the
time, none was lost, and no picture was shown. Now it asks only while a packet is missing,
and once it has asked, only if another one goes missing after that.

The ask itself, or what comes of it, can get lost too, on a line that's clean from then on.
So after 15 s of packets with nothing decoded it asks all the same, then after 30 s more, 60
and so on. It doubles so that a picture that takes longer than 15 s is cut off once and not
every time. Repairs don't start with such an ask, as nothing is lost.

Time from pressing Watch to the first picture of a 1080p screen of text, on a line that
makes packets wait but loses none (`tc htb` with a long queue, on Linux):

| Line | Before | After |
|---|---|---|
| 4 Mbit/s | 3 of 3, in 0.6 s | 3 of 3, in 0.6 s |
| 2 Mbit/s | 3 of 3, in 1.2 s at most | 3 of 3, in 1.1 s |
| 1 Mbit/s | 2 of 3; one not within 30 s | 3 of 3, in 2.2 s at most |
| 600 kbit/s | 8 of 9, in 22 s at most; one not within 30 s | 9 of 9, in 3.6 s, once 9.6 s |
| 400 kbit/s | 0 of 9 within 30 s | 9 of 9, in 5.4 s at most |

A busy computer does the same as a slow line. With about a third of a processor for both
people, `each_of_two_shares_is_sent_and_received_only_while_opened` failed 3 of 6 times
before, with a share opened and no more than a few pictures of it in 20 s, and 0 of 6 after.

With real loss nothing changed: `share_impaired` on Linux passed three times of three with
either, at 30 fps up to 20% loss. At 35%, over 18 samples of 15 s, it was 14.0 fps before
and 15.5 after, which is within what one run differs from the next.

## Risks and what to watch

- CI's Linux runs are where the stall showed. The Mac's decoder didn't stall at 20%, so
  the budget there is checked by CI; the 35% runs above stand in for it on a Mac.
- On a link that loses around 1% all the time, repairs that went on stay on (loss never
  drops under 0.5% for 30 s). That's deliberate: such a link is the one they help.
- The pause before resuming is 100 ms. If frames arrive during it, libwebrtc turns them
  black. During a stall nothing decodes, so none have been seen.
