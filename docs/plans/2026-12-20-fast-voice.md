# Fast voice, 2026-12-20 (after-beta item 2a)

Roadmap row 2a and the decision log's "Fast voice and direct calls (2026-12-20)": measure
mouth-to-ear first and show a live ping on each person's tile; a low-latency mode (10 ms
frames, a jitter buffer that stays small on a clean network); a Bluetooth warning in
Settings › Voice; **instant join** (connect while you hover a voice channel); **direct 1:1
calls**, peer to peer and on the LAN when you share a network, through the relay otherwise.
The founder's words: Discord between two people on one LAN feels like 1–2 s, partly the
Bluetooth headset, "but it's not insta anyways, that's my point".

This is a design only. Every claim below is either read from the code (with a path),
**measured** (with where), an **estimate**, or **to verify**. Nothing was run for this doc.

## Intent

Voice that feels like being in the same room. That means taking out every millisecond we
own, measuring the ones we don't, and telling people honestly when their headset is the
problem. Direct calls also lay the plumbing that Send directly (2c) and, later, our own
SFU reuse.

## Goals

- A number for mouth-to-ear delay, from a rig that runs without hardware (CI or locally),
  and a by-hand protocol for real devices that also measures Discord the same way.
- Every stage we control shorter: frame size, jitter buffer, noise suppression's
  hand-over, connection setup.
- People see their delay: a live number on each tile, a per-stage breakdown in Call
  details, and a warning when a Bluetooth device adds hundreds of milliseconds.
- Joining a voice channel feels instant: no visible "connecting" on a good network.
- A 1:1 call between two people who know each other goes device to device when it can
  (same LAN, same tailnet, later the open internet), and quietly stays on the relay when
  it can't.

## Non-goals

- Group calls peer to peer. Mesh costs every sender one upload per listener; the SFU is
  right for three or more.
- Direct screen share or video in v1. A share in a direct call still goes through the SFU.
- Building libwebrtc ourselves. We patch the glue (`third_party/webrtc-sys`), not the
  prebuilt library (`scripts/libwebrtc.sh`), so device buffers inside libwebrtc's device
  module stay out of reach for now.
- A TURN server for calls (see "Direct 1:1 calls": the SFU is the relay).

## Anti-goals (never)

- **No speed claim without a measurement**: no "lower latency than Discord" anywhere
  (site, release notes, UI) until the by-hand protocol below has numbers for both on the
  same devices.
- **Never open the microphone on hover.** Pre-warming must not start capture or light the
  OS's microphone indicator.
- No silent quality trade: the app never switches noise suppression off by itself to
  save milliseconds.
- No third-party STUN (Google's or anyone's): it hands every caller's IP to someone else.
- No "end-to-end encrypted" claim for direct calls: our server relays the DTLS
  fingerprints, so a hostile server could put itself in the middle (the E2EE row of the
  roadmap stands).
- No IP address shown to someone the person hasn't chosen to talk to.

## Today's pipeline

| Step | Where | What it does today |
|---|---|---|
| Join | `apps/server/src/voice.rs` `join` | Checks read access, takes a seat in the hub, rechecks rights, mints a pass (`media::grant`) in the same answer |
| Pass | `apps/server/src/media/mod.rs`, `media/livekit.rs` `admit` | HS256 token, one room, 60 s (`GRANT_TTL`), `canSubscribe`, `canPublishSources` from rights, `canPublishData: false` |
| DM calls | `apps/server/src/calls.rs` | A conversation's call is its voice room; rings for 30 s; 5 starts per 5 min |
| Connect | `crates/client-core/src/call/driver.rs` `connect` | Reuses the join's pass (`voice::media_grant`), lists devices, `engine.connect` within `CONNECT_TIMEOUT` |
| Devices | `crates/media-livekit/src/call.rs` `open_devices` | libwebrtc's device module (`PlatformAudio`), AEC, AGC and NS on (`configure_audio_processing`) |
| Room | `call.rs` `LiveKitCall::connect` | `Room::connect` with the microphone in `publish_tracks`; the SDK's default is one peer connection (`single_peer_connection: true`, livekit 0.13 `room/mod.rs`), so the track rides on the join request |
| Encode | `call.rs` `microphone_publish_options` | Opus at 64 kbit/s ceiling, DTX and RED on (the SDK's defaults, checked in a test); 20 ms packets (`tests/mouth_to_ear.rs` header) |
| Noise | `crates/media-livekit/src/noise/` | Strong (the default, `client-core/src/call/noise.rs`) is DeepFilterNet3 in libwebrtc's capture post-processing hook, after echo cancellation |
| Stats | `crates/media-livekit/src/stats.rs` | Round trip from the selected ICE pair (else RTCP), per-person jitter, loss and bitrate from `inbound-rtp`; read about once a second (`client-core/src/call/stats.rs`), shown in `apps/desktop-gpui/src/call_details.rs` |

What we can configure from our side, and how:

| Knob | Today | How we'd change it |
|---|---|---|
| Opus frame (ptime) | 20 ms | No SDK option. libwebrtc takes the frame from the `ptime` in the other side's SDP (**to verify** at a6e4448). The SDK already munges SDP (`peer_transport.rs`: stereo, NACK), so 10 ms on the SFU path means patching the SDK too (a third vendored crate). On our own peer connection we write both SDPs |
| DTX, RED | On | `TrackPublishOptions { dtx, red }` |
| In-band FEC | libwebrtc's default `useinbandfec=1` (**to verify** in our SDP) | SDP |
| Jitter buffer | NetEq defaults | Field trials, which our glue already sets per factory (`webrtc-sys/src/peer_connection_factory.cpp` `CreateEnvironment`). Registered in our prebuilt (`gen/experiments/registered_field_trials.h`): `WebRTC-Audio-NetEqDelayManagerConfig`, `-NetEqDecisionLogicConfig`, `-NetEqSmartFlushing`, `-AdaptivePtime`. The delay manager's tunables are named in the header (`modules/audio_coding/neteq/delay_manager.h`: `quantile` 0.95, `forget_factor` 0.983, `resample_interval_ms` 500, `use_reorder_optimizer`, `ms_per_loss_percent` 20); the trial string's syntax is **to verify**. Also `RTCConfiguration::audio_jitter_buffer_fast_accelerate` and `_min_delay_ms` and `RtpReceiverInterface::SetJitterBufferMinimumDelay` exist in the headers but aren't in our Rust bindings (a small glue addition) |
| Device buffers | libwebrtc's ADM | Out of reach without building libwebrtc. Measured cadence: on macOS capture arrives as two 10 ms frames every 20 ms (`noise/offload/mod.rs`) |
| AEC, AGC, NS | AEC always; NS and AGC per preset (`call.rs` `set_chain`) | Already live-switchable |
| DFN3 delay | 30 ms model + 10 ms hand-over | See "Low-latency mode" |

## Latency budget

Wired headset or built-in devices, macOS, both people on one LAN with the server there
too, Strong on. "Measured" is from `docs/research/livekit-spike.md` §11; everything else
is an estimate until slice 1.

| Stage | Today | Basis | Target |
|---|---|---|---|
| Microphone buffer (OS and ADM) | ~20 ms | Estimate; the 20 ms capture cadence on macOS is seen in code comments | 10–20 ms (to verify if reachable) |
| Echo cancellation, AGC (APM) | ~0 ms added | Estimate: works in place on each 10 ms frame | 0 |
| Strong noise suppression (DFN3) | **40 ms**; **30 ms** since slice 4 (measured: `noise/delay_tests.rs`) | Code: `noise/dfn3.rs` `delay()` = 3 frames (window overlap + 2 look-ahead), plus one frame of hand-over (`noise/mod.rs`) until slice 4 | 30 ms (same-frame hand-over); Standard 0, RNNoise 10 |
| Opus framing and look-ahead | 22.5 ms | 20 ms packets (code) + Opus's 2.5 ms look-ahead (codec spec) | 12.5 ms (10 ms frames) |
| Network, both legs through the SFU | ~1–2 ms on a LAN | Measured 0–1 ms round trip on loopback | ~1 ms, one leg (direct) |
| SFU forwarding | <1 ms | Estimate | 0 (direct) |
| Jitter buffer (NetEq) | ~15–25 ms clean; +25 ms at ±30 ms jitter | Estimate: what's left of the measured 48–49 ms loopback; the +25 ms is measured | ~10–15 ms clean, back down within seconds after a spike |
| Decode, mix, playout pull | ~5–10 ms | 10 ms pulls (code) | same |
| Speaker buffer | ~10–20 ms wired | Estimate | same |
| **Total, wired** | **≈ 115–160 ms** (estimate) | The middle (framing to playout) is **measured: 48–49 ms** on loopback without devices | **≈ 70–100 ms** with Strong, **≈ 60–75 ms** with Standard (estimate) |
| Bluetooth output (A2DP) | +100–250 ms | Estimate, commonly reported, not measured by us | Warn |
| Bluetooth headset mic in call mode (HFP) | +20–60 ms and 16 kHz audio | Estimate; the 16 kHz fallback is in code (`noise/mod.rs`) | Warn |

Over the internet the two SFU legs dominate (one-way to Hetzner from Central Europe is an
estimated 10–30 ms each). Discord, even on one LAN, sends both people's audio to one of
its own regional servers and back, so two internet legs plus a Bluetooth headset explain
much of what the founder feels (an explanation to check with the by-hand test, not a fact).

## Measurement

**The automated rig.** `crates/media-livekit/tests/mouth_to_ear.rs` already exists
(ignored, run by hand against a LiveKit in Docker): a talker hands libwebrtc a 10 ms
frame every 10 ms with a 1 kHz burst out of silence each second, a listener notes the
first loud frame; one process, one clock. Measured 48–49 ms median on loopback, 223 ms
with `delay 150ms 30ms`. Slice 1 grows it into the rig:

- **Through our processing**: headless calls send through `CaptureNoise` too (`lib.rs`
  docs: Strong runs the same model there), so the rig runs once per preset (Off,
  Standard, Strong) and shows each preset's cost in milliseconds, not by reading code.
- **Finer readings**: the onset to the sample (the first sample over the threshold inside
  the frame, not the frame), so a reading is better than 10 ms.
- **Per stage**: alongside the end-to-end number, the listener's
  `jitterBufferDelay / jitterBufferEmittedCount` and `jitterBufferTargetDelay` (both in
  `third_party/libwebrtc/src/stats.rs`), so changes to NetEq show up where they happen.
- **Both paths**: the same test over LiveKit and over a direct peer connection (slice 7;
  host candidates work on loopback, so no network is needed).
- **Bad networks**: reuses `tests/support/netem.rs` (clean, ±30 ms jitter, 5% loss).
- **Where it runs**: locally by hand, and as one more step in the Linux CI job that
  already starts LiveKit for `impaired.rs` (about 30 s more). It records numbers in
  `docs/benchmarks/voice.md` and a raw file under `docs/benchmarks/raw/`, and fails only
  on a loose regression (median above 1.5× the recorded baseline), never on one noisy run.

It can't include real devices: CI has none, tests never open a microphone, and a virtual
loopback device would be an install. Real calls can report what the OS says instead:
libwebrtc's `media-playout` stats carry `totalPlayoutDelay` and `totalSamplesCount`
(`AudioPlayoutStats` in `stats.rs`), the device module's own estimate of output delay.
Whether our build emits it for the ADM is **to verify**; if it does, it's the speaker
row of the budget for each person, Bluetooth included.

**The join timeline.** Join is measured the same way: timestamps for click, join
answered, devices open, signalling connected, peer connection connected, first packet
sent, and first audio heard on the other side. Today's only number is from the
five-person test (connected 0.28–0.32 s after the first joined, every pair heard within
0.91–0.92 s, loopback, with a 100 ms tone detector in the way).

**By hand, on real devices.** Two computers in one call, side by side, B muted. A phone
records from about 30 cm, between A's microphone and B's speaker. Someone makes a sharp
click near A (two spoons, a clapper) ten times, two seconds apart. In any audio editor,
the gap between each click and its copy from B's speaker is mouth-to-ear (minus about
3 ms per metre of air). Report median and range, the devices by name, wired or
Bluetooth, and the network. Then the same with Discord, same devices, same room, same
day. That pair of numbers is the only basis for any comparison we ever make. A
checklist goes in `docs/benchmarks/voice.md`.

## Features

### Ping on tiles

- **Your own tile**: your round trip to the media server (the selected ICE pair's
  `currentRoundTripTime`, already read in `stats.rs` `round_trip`), as "12 ms".
- **Each other person's tile**: about how long their voice takes to reach you, network
  and buffer: their round trip / 2 + yours / 2 + your jitter buffer delay for their
  stream. Hover says what it's made of and that devices aren't included. In a direct
  call it's the pair's round trip / 2 + the buffer, and the tile says "Direct" (or
  "Direct · same network" when the selected pair is two host candidates).
- Colours follow `CallQuality`'s existing lines (150/400 ms, M2a slice 5).
- **Their round trip has to come from them.** Options:
  - *A. Through our server (recommended).* `PUT /v1/voice/ping {rtt_ms}` at most every
    5 s while in a call, clamped to 0–5000; the server sends a batched `voice.pings`
    frame to the other seat holders of that room only (not every reader of the
    channel). Same authz and limits as voice, works unchanged for direct calls and a
    future own SFU, and gives diagnostics "their connection or yours" (own-sfu.md, item
    5). Cost: one small request per person per 5 s (6 a second at 30 people in voice).
  - *B. LiveKit participant attributes.* Needs `canUpdateOwnMetadata` in the pass, which
    lets a client rewrite its LiveKit name and metadata; changes T22 and doesn't carry
    to direct calls or our SFU.
  - *C. LiveKit data messages.* Needs `canPublishData`, which T22 keeps off on purpose:
    anyone could then send anything to the whole room.
- Call details grows rows: jitter buffer (ms), device delay as the OS reports it (if
  available), path (Relay, Direct, Direct · same network), frame size.

### Low-latency mode

**Recommendation: automatic, not a toggle.** A toggle asks people to understand jitter.
The app picks the shortest safe settings for the path it's on and says what it chose in
Call details ("Low delay: 10 ms frames, direct on your network"). A "prefer stability"
switch comes only if people on poor networks ask.

Concrete parameters, each landing only with a before/after number from the rig:

1. **Jitter buffer, every call.** NetEq already adapts; the aim is that it shrinks back
   fast after a spike instead of keeping a high target for long. Field trials in our
   glue: a lower `forget_factor` and `resample_interval_ms` in
   `WebRTC-Audio-NetEqDelayManagerConfig`, `WebRTC-Audio-NetEqSmartFlushing` on, and
   fast accelerate (`audio_jitter_buffer_fast_accelerate`, a binding to add). No
   minimum delay. Exact values chosen by the rig on clean, jittery and lossy profiles.
2. **10 ms frames** where the path is clean: direct calls whose selected pair is on the
   same network, or whose round trip is under 30 ms with under 1% loss. Chosen when the
   direct connection comes up, through one renegotiation on the already-connected path
   (we write both SDPs). SFU calls stay at 20 ms until the direct-call numbers show the
   win is worth patching the SDK.
3. **On a direct LAN path, RED off and in-band FEC on.** RED doubles every packet to
   cover single losses on lossy links; a LAN doesn't lose packets, and with 10 ms frames
   RED covers only 10 ms anyway.
4. **Strong's hand-over in the same frame.** Today the audio thread hands DFN3 frame N
   and sends the result for N−1 (`noise/offload`), which adds 10 ms. Instead it can wait
   for N's own result for up to about 3 ms (it already spins up to 4 ms in a burst,
   `handover::BURST_WAIT`; DFN3 takes about 1 ms a frame), falling back to the
   stand-in. Saves 10 ms; costs spinning about 1 ms of every 10 on the audio thread
   (an estimated 10% of a core during calls) and more stand-ins on slow machines. The
   hardware checks in `noise/offload/mod.rs` decide it.
5. **Show the cost of each preset** in Settings › Voice under noise suppression: "Strong:
   removes typing and clicks; adds about 30 ms" once the rig has the number.

Trade-offs on lossy networks: a smaller buffer means more late packets and more
concealment (robotic sounds) on jittery Wi-Fi; NetEq grows again on jitter, so the risk
is the first second after a spike. 10 ms frames double the packet rate: about +16–20
kbit/s of header overhead per stream (IPv4, UDP, RTP and SRTP headers, estimate), more
per-packet airtime on Wi-Fi, twice the packets per stream on the SFU. That's why 10 ms is
for clean paths only, and why it's re-checked on each new path.

### Bluetooth warning

What we already know: a headset's microphone in call mode captures at 16 kHz, which
Strong already detects to fall back to RNNoise (`noise/mod.rs`, test
`a_16_khz_headset_gets_rnnoise_through_resampling`), and Settings › Voice already shows a
macOS-only note about call quality. Since 23 December that note comes only while a
Bluetooth headset is both microphone and speakers, with a button for the computer's own
microphone (`AudioDevices::dulled_headset`).

Detecting the transport, with what we link:

| OS | How | Status |
|---|---|---|
| macOS | CoreAudio's `kAudioDevicePropertyTransportType` (`Bluetooth`, `BluetoothLE`) on the device's `AudioObjectID`, which is the number libwebrtc lists our devices under (`media-livekit/src/devices.rs` docs). `objc2-core-audio` is already in the tree through cpal's `coreaudio-rs` | Built for the lists (`media-livekit/src/core_audio.rs`); the delay warning isn't |
| Windows | cpal 0.18 (already a desktop dependency for sounds and the mic test) fills `DeviceDescription::interface_type` with `Bluetooth` for `BTHENUM` endpoints (`host/wasapi/device.rs`). Matching cpal's device to libwebrtc's by endpoint id | Code read; whether cpal's id is the endpoint id is **to verify** |
| Linux | cpal here builds ALSA only (no `pulseaudio` or `pipewire` feature), so no transport. v1 uses the 16 kHz capture signal for the microphone; Bluetooth speakers alone go undetected | A cpal feature would be a new dependency: ask first |

Where it shows: Settings › Voice next to the device picker ("Bluetooth adds about 0.1–0.3
s of delay. For the fastest voice, use a wired headset or your computer's speakers."),
and once per call as a quiet line in Call details. Never a modal. If the OS's reported
playout delay is available, the line uses the real number.

### Instant join

Where the time goes is unknown until slice 1's join timeline. What can be warmed, by cost:

| Tier | What | Server cost | Saves (estimate) |
|---|---|---|---|
| 0, local | Start the device module (`PlatformAudio::new`, 124 ms the first time in a process on the reference Mac, `devices.rs`; never starts capture), load DFN3 (about 60 ms and 50 MB at peak, `dfn3.rs`), resolve the media host's DNS | None | ~100–200 ms on the first join of a session |
| 1, click | Do in parallel what's serial now: the device list refresh and opening devices while the join request is in flight | None | ~10–50 ms |
| 2, warm room | On hover, connect to the LiveKit room **hidden, with nothing to subscribe or publish**; on click, the server takes the seat and grants publish and subscribe through LiveKit's `UpdateParticipant` | A LiveKit participant and peer connection per hover | WebSocket, TLS, join and ICE/DTLS: a few round trips, ~100–400 ms on a real network |
| — | Opening the microphone early | — | Never (anti-goal) |

**Recommendation: tiers 0 and 1 now; tier 2 only if the timeline shows the connect
phase over ~150 ms on the shared server.** Tier 2's bounds if built: after a 300 ms
dwell on a joinable voice row or its Join button (or keyboard focus); one warm room per
device; dropped 15 s after the pointer leaves; at most 10 warm-ups a minute per user,
counted by the server; a server-wide cap on warm participants; only for channels the
person may join. The warm pass grants `hidden`, no `canSubscribe` and no publish, so even
a modified app can't listen in. Our 15 s room check (`media::reconcile`) must learn
warm occupants or it evicts them. Whether LiveKit lets `UpdateParticipant` lift `hidden`
and grant subscribe on a live participant is **to verify**. LiveKit's own
`Room::prepare_connection` only picks a LiveKit Cloud region (`livekit/src/room/mod.rs`)
and does nothing for self-hosted servers.

**Decided on 2026-12-24, after measuring** (docs/benchmarks/voice.md, "Joining, from the
click"): neither the warm room nor any connection on hover or focus. Nothing leaves the
app before you join, and it stays that way. What a join gets instead: the media library
and signalling's TLS are made ready once, a few seconds after you're online, and the
connection signalling needs is opened on the click, beside asking for the seat, with
nothing sent over it. What that leaves on the table, so nobody has to work it out again:

- *Opening that connection on hover or focus* would hide what's left of it after the
  click: about one round trip to the media server, two with TLS. It needs no change to the
  server or the protocol. It would tell the media server's host that this address is about
  to join something.
- *The warm room* would hide the rest of the connect too (LiveKit's join, ICE and DTLS),
  several round trips. It needs a pass of its own, a change to the server and to the room
  check, and a participant on LiveKit for each person resting on a room.

Look again only if joins on a real server still feel slow; the app's log says where the
time went ("in the call", "call connected").

**DM calls get warm time for free**: the callee's app runs tier 0 while it rings, and
tier 2 (when built) on answer-hover, since ringing already says "you're about to talk".

`WebRTC-IceHandshakeDtls` (SPED, `enable_warp` in our factory) folds DTLS into ICE and
saves a round trip; whether LiveKit's server speaks it is **to verify**. On a direct
connection both ends are our libwebrtc, so it can be on there (**to verify** it's
complete at a6e4448).

### Direct 1:1 calls

**Who may go direct.** Only a call in a one-to-one conversation, with both people in it,
when all of these hold, checked by the server:
- neither membership is a pending or ignored request (`dm_requests`), and no block either
  way (`blocks::blocks_direct`);
- "you already talk": each of you has sent a message in this conversation (stricter than
  DM safety's "accepted", which the default `dm_from = workspaces` grants anyone in a
  shared workspace), or you're friends once 2b lands;
- neither has "Direct connections: Never (always use the relay)" (Settings › Privacy;
  default "Friends and people I talk to", the other choice "Friends only").

Nothing direct starts until both have joined the call: ringing someone never reveals
their address. Both apps check their own setting again before gathering candidates.

**How a call goes direct.**
1. The call starts on LiveKit exactly as today. That path is the relay, always there.
2. The server's join answer says `direct: offered` when the rule holds. The person with
   the lower user id offers (no glare).
3. Each app opens its own peer connection from the same libwebrtc factory LiveKit uses
   (`LkRuntime::instance().pc_factory()`), so it shares the device module, echo
   cancellation and our noise hook (registered on that factory's audio processing,
   `third_party/README.md`). Audio only, plus a data channel. The vendored `libwebrtc`
   crate exposes everything needed (`peer_connection.rs`: offers, answers, candidates,
   `add_track`, `get_stats`, `restart_ice`).
4. **Signalling through our server**: `POST /v1/calls/{conversation}/signal` with an
   opaque blob (SDP or candidates, at most 8 KB, at most 30 a minute per call), relayed
   as a `call.signal` frame to the other person's seat session only, under feature
   `calls.direct.v1`. The gateway is server-to-client only today (`ClientFrame` has
   just `Hello`), so client-to-server goes over HTTP like every other action. v1
   doesn't trickle: host candidates gather in milliseconds, so one complete offer and
   one answer.
5. **Make before break.** When the direct path carries audio both ways, each listener
   plays the direct stream and silences the relayed one locally; each talker then stops
   sending on LiveKit (the publication stays, muted). For a moment both paths carry
   audio, so the new one's jitter buffer is already full and the switch is seamless
   apart from skipping the difference in delay (a few tens of ms at most).
6. **Falling back**: on ICE disconnection, rising loss, or a round trip worse than the
   relay's, the talker unmutes the LiveKit publication at once and the listener switches
   back. The muted publication makes that about one round trip to the SFU plus a buffer
   refill (estimate 100–300 ms of gap when the direct path dies suddenly; none when it
   degrades slowly, since we resume the relay before switching).

Two things to verify first (slice 7 starts with them): LiveKit's mute disables the RTC
track itself, so the direct path needs **its own track from the same source**; and
libwebrtc (LiveKit's fork) stops capture once every sent track is muted (`lib.rs` docs),
which must not happen while the direct track sends. Also that remote audio on our own
peer connection plays through the same device module (expected, since the factory's
audio state mixes every receive stream).

**Which addresses.** v1: host candidates only, no STUN. That covers one LAN and one
tailnet (a Tailscale `100.x` address is a host candidate), which is the founder's case and
the friends test's. v2: server-reflexive candidates from **a STUN responder in
`yapp-server`** (binding requests only, RFC 8489; no crypto involved; a few hundred lines
with a fuzz test; rate limited per source address; on UDP 3478) for direct calls across
the internet. No TURN: when no direct path works, the call simply stays on the relay.

**LAN discovery and mDNS.** Browsers hide host addresses behind random `.local` names;
that needs an mDNS responder, which native libwebrtc only has when the embedder provides
one (`rtc_base/network.h` `MdnsResponderProvider`). We don't, so our host candidates
carry real local addresses (**to verify** by reading candidates in a test). The privacy
rule above is what limits who sees them. We set `disable_link_local_networks` (a binding
to add) and skip loopback.

**macOS Local Network permission.** Connecting to an address on the local network shows
macOS's Local Network prompt, and needs `NSLocalNetworkUsageDescription` in
`packaging/macos/Info.plist` (it has only the microphone's string today). If denied, LAN
candidates fail and the call stays on the relay or goes through a tailnet. Whether the
prompt also covers Tailscale addresses is **to verify**. The prompt should come at the
first direct call, not at launch.

**What switching costs.** Nothing on the way in (no renegotiation: the paths are
separate connections), a few seconds of double upload during the overlap (one more Opus
stream, ~64–100 kbit/s with RED), and the fallback gap above. The LiveKit connection stays
up for presence, screen share and fallback; muted, it carries almost nothing.

## Privacy and security

- **IP exposure** is the price of direct, and the rule above decides who pays it: only
  people you talk to, only after both join, with "Never" for anyone who wants it. Host
  candidates also expose local and VPN addresses and, on IPv6, often a public address.
- **TURN**: none for calls. That also means no open-relay risk and no new relay
  bandwidth. Send directly (2c) will need one, see below.
- **STUN**: our own, never a third party's. It answers anyone who asks, so it's rate
  limited, answers only binding requests, and its replies are barely larger than the
  request (no useful amplification).
- **Signalling**: the server relays opaque blobs between the two seats of one call, so
  it can't be used to reach anyone else; size and rate caps bound abuse. Candidates from
  the other side make our libwebrtc send connectivity checks to addresses they choose,
  a small probe into one's own LAN that browsers accept too; capped at 20 candidates per
  call, and only from someone you already talk to.
- **The warm room** (tier 2) grants nothing: hidden, no subscribe, no publish.
- **Ping values** from others are untrusted numbers: clamped, never shown as text they
  wrote.

### Threat-model row draft (T8x, number at merge)

Voice pings became T81 (slice 2a) and direct calls T82 (slice 6, server side); this draft
stays for what the later slices add to those rows.

| T8x | Fast voice and direct calls (`calls.direct.v1`, `voice.ping`, docs/plans/2026-12-20-fast-voice.md): a caller learning the other's IP addresses (public, local, VPN, IPv6); signalling used to flood or reach someone outside the call; crafted SDP or candidates aimed at libwebrtc's parsers or at hosts on the victim's LAN; the STUN responder used for reflection or to fingerprint the server; the server putting itself in the middle of a direct call; a hidden warm connection used to listen in; hover spam loading the media server; spoofed ping numbers |
|---|---|
| **Planned** | Direct only in a one-to-one call with both joined, no block or pending request, each having written in the conversation (or friends), and neither on "Never"; both apps re-check their own setting before gathering. Signals relayed only between the two seats of that call, ≤ 8 KB, ≤ 30 a minute, ≤ 20 candidates; feature-gated. No TURN; our own STUN, binding only, rate limited per address. Link-local and loopback not gathered. Warm passes: hidden, no subscribe, no publish, one per device, 10 a minute, a server-wide cap, known to the room check. Pings clamped and sent only to seat holders of that room. No E2EE claim. |
| **Residual** | Anyone you talk to and call learns your addresses unless you choose "Never". Our server could swap DTLS fingerprints (no E2EE until verified keys exist). libwebrtc parses SDP from a peer (as it does from LiveKit today). A peer can make your app probe 20 addresses of their choosing. The STUN port is one more open port (T47). |
| **Tests (to write)** | `apps/server/tests/direct_calls.rs`: `direct_is_offered_only_between_two_people_who_talk`, `a_block_a_request_or_never_means_relay_only`, `signals_reach_only_the_other_seat`, `signals_are_capped_in_size_and_rate`, `an_app_without_the_feature_gets_no_offer`; `media-livekit/tests/direct.rs`: `two_headless_calls_go_direct_on_loopback_and_back_to_the_relay`, `never_gathers_nothing_and_sends_no_signal`; STUN responder fuzz and rate-limit tests; warm pass claims test if tier 2 is built. |

## Approaches for the main forks

**Fork 1: how direct calls are built.**
- *A. LiveKit's P2P mode.* There isn't one: no P2P in the Rust SDK or its protocol crate
  (searched `livekit-0.13.0` and `livekit-protocol-0.11.0`); a LiveKit room always goes
  through the SFU.
- *B. Our own libwebrtc peer connection beside LiveKit (recommended).* Same factory, so
  echo cancellation, devices and DFN3 come for free; the bindings exist; signalling is
  one route and one frame; the relay is the call we already have. Cost: a second
  connection to manage, the switch logic, and two-track handling to verify.
- *C. str0m on the client.* str0m is sans-IO WebRTC without the device module, echo
  cancellation or codecs, which all live inside libwebrtc's factory here. We'd rebuild
  the audio pipeline. str0m belongs on the server (own-sfu.md), not here.

**Fork 2: what the fallback relay is.**
- *A. The LiveKit call we're already in (recommended).* No new service, no TURN to run
  or secure, the switch is a mute.
- *B. TURN (LiveKit's embedded TURN or coturn).* Needed for files later; for calls it
  adds a service, port 443 contention with Caddy (`deployment/hetzner/livekit.yaml`
  keeps TURN off for that reason), and an open-relay risk, to replace a path we have.

**Fork 3: low-latency mode.**
- *A. Automatic per path (recommended)*, explained in Call details.
- *B. A toggle.* Simple to build, but people turn it on on bad Wi-Fi and hear robots.
- *C. Always on.* 10 ms frames everywhere cost bandwidth and SFU packets for little on
  far servers; needs the SDK patch.

**Fork 4: instant join.**
- *A. Local pre-warm and parallel steps now, warm room only if measured worth it
  (recommended).*
- *B. Warm room now.* Probably the biggest saving on a far server, but it puts load on
  LiveKit for every hover and touches the pass, the room check and T22.
- *C. Stay connected to the last voice channel's room in the background.* Instant
  rejoin, but a standing connection per idle person.
- Settled on 2026-12-24: A, without the hover part. See "Decided" under Instant join.

**Fork 5: where the ping comes from.** A, through our server (recommended); see "Ping on
tiles".

## How this sets up Send directly and our own SFU

- **Send directly (2c)** reuses the eligibility rule and setting ("Direct connections"),
  the signalling route (generalised: a `purpose` of `call` or `file`), the peer
  connection setup, the STUN responder and the Local Network handling. What it adds: a
  data-channel-only connection outside calls, resumable chunks, and a fallback. Calls fall
  back to the SFU; files have no SFU path that keeps the SFU from reading them (LiveKit
  terminates DTLS), so 2c needs TURN or encryption of its own: its plan decides.
- **Our own SFU (item 10)** gets the rig as its side-by-side harness (own-sfu.md R5
  measures "the delay the server adds"), the ping and per-stage numbers as its
  diagnostics, the field-trial knobs, and a client that already manages a peer
  connection of its own: the start of own-sfu.md's client option B. Server-side, the
  `MediaBackend` port is untouched; the direct route sits beside it in `calls.rs`.

## Slices

Each a squash PR; the audit after each, the two-step level for 6–7 (they touch who learns
whose address).

| # | PR | Size |
|---|---|---|
| 1 | `test(media): mouth-to-ear rig and join timeline` (presets, sample onset, jitter buffer stats, the Linux CI step, `docs/benchmarks/voice.md` with the baseline and the by-hand protocol) | M |
| 2a | `feat(server): voice pings` (`PUT /v1/voice/ping`, `voice.pings` to seat holders, limits, tests) and client-core's per-person delay (round trips, jitter buffer, path) | S |
| 2b | `feat(desktop): ping on tiles and delay in Call details`, walked on screen | S |
| 3 | `feat(desktop): Bluetooth warning` (transport on macOS and Windows, the 16 kHz signal everywhere, Settings › Voice and Call details lines) | S–M |
| 4 | `perf(media): a jitter buffer that shrinks back, and Strong's same-frame hand-over` (field trials in the glue, fast accelerate binding, before/after from the rig; presets' cost in Settings) | M |
| 5 | `perf(voice): joining a room waits for less` (tier 0 once you're online, not on hover; tier 1's connection on the click; timeline before/after) | S |
| 6 | `feat(server): direct calls, eligibility and signalling` (setting, rule, `POST /v1/calls/{id}/signal`, `call.signal`, `calls.direct.v1`, goldens, tests) | M |
| 7a | `feat(media): a direct peer connection beside the call` (own track from the same source, host candidates, the two checks above first, `tests/direct.rs` on loopback) | M |
| 7b | `feat(client-core): going direct and back` (offer rule, switch policy with make before break, tested with the fake engine as devices are) | M |
| 8 | `feat(desktop): direct calls` (Direct badge, Settings › Privacy choice, `NSLocalNetworkUsageDescription`), walked on screen between two machines on one LAN and one tailnet | S |
| 9 | `perf(media): 10 ms frames on clean direct paths` (renegotiation, RED off on LAN, numbers) | S–M |
| 10 | `feat(server): STUN for direct calls across the internet` (responder, limits, fuzzing, firewall row) | M |
| — | Instant join tier 2 (warm room): decided against on 2026-12-24, see Instant join | — |
| 11 | `perf(media): send nothing nobody hears` (see Saving when nobody's listening below; proposed 2026-12-21) | S–M |
| 12 | `fix(media): a word said right after an unmute is heard whole` (see The start of a word below; proposed 2026-12-23) | S to find out |

Order: measure first, then what everyone feels (ping, Bluetooth, buffers, join), then
direct. 9 and 10 can swap.

### Slice 4 notes (#343)

- **Same-frame hand-over: shipped.** Strong adds 30 ms, not 40 (offline,
  `noise/delay_tests.rs`); over LiveKit its median of 12 run medians went from 95.1 to
  84.8 ms (`docs/benchmarks/voice.md`). The audio thread waits up to 4 ms for each
  frame's result: it spins for the first millisecond and yields its core after. On the
  reference Mac under other builds (`hand_over_timing`, debug profile) that is 15% of
  the audio thread's time at a frame each 10 ms (0 of 3,000 missed) and 20% in pairs
  (11 of 3,000 missed, DFN3 max 7.66 ms). Windows' measured DFN3 maximum (3.32 ms) is
  close to the wait, and the check wasn't re-run on Windows or Linux.
- **Linux priority: a concern to check.** DFN3's thread can't get a raised priority on
  Linux without a privilege (it stays normal), while the audio thread that waits for it
  runs at libwebrtc's. On a loaded machine the waiting thread could keep DFN3's off its
  core; the yield after a millisecond is meant to prevent that, unmeasured. Linux
  hardware numbers are owed.
- **Jitter buffer tuning: built, off until netem numbers.** The delay manager's field
  trial (in the webrtc-sys glue) and fast accelerate (a new binding) both stay off unless
  `YAPP_VOICE_NETEQ_TUNING=1` (`crates/media-livekit/src/neteq.rs`). On the clean
  loopback the trial changed nothing measurable, and it's for after spikes of jitter. The
  review's point: with the shorter resample interval a short burst of jitter weighs
  about 2.5 times as much, so the target may rise more after one. CI's Linux job now
  runs the rig a second time with the tuning on (jittery and lossy profiles through
  `tc netem`). It's turned on only if those numbers show it helps.
- **Strong's fallback (4b): shipped.** The app is told why (`NoiseFallback`); after
  "too slow" the processor tries again after 30 s, doubling to 5 minutes, back to 30 s
  after 10 minutes of Strong without trouble, and the app hears of a try only once it
  has held for a second.

### Slice 6 notes

Built, server side only: the setting, the rule, the offer, signalling, `calls.direct.v1`
(`apps/server/src/direct_calls/`, `apps/server/src/hub/direct.rs`,
`crates/protocol/src/direct_calls.rs`, threat model T82). Chosen, why, the self-critique,
and when to look again:

1. **The setting**: `users.direct_connections` (`talk` by default, `friends`, `never`;
   migration 0063), read and written at `GET`/`PUT /v1/account/direct-settings`
   (`{"connections": …}`), shaped like `dm-settings`. Named for connections, not calls,
   so Send directly can use the same choice. In the export, reset on deletion.
2. **"You already talk"**: each of the two has a message of their own still standing in
   this conversation. A call's record (written under the caller's name) and a deleted
   message don't count; a reply in a thread does. *Critique:* the check scans the
   conversation for one message by each person, with no index of its own; fine at one
   read per join and per signal. *Revisit* if a long one-sided conversation shows up in
   slow queries.
3. **The rule is one function**, `direct_calls::eligible`, a query for the facts and a
   small table over them (unit-tested). Friends may connect without having written; if
   either chose "friends only", friendship is the only way; "never" on either side wins.
4. **The offer**: `direct: offered` in the join's answer for whoever joins second, and
   a new frame, `call.direct {channel_id, direct: "offered"}`, to the device holding the
   other seat. *Why a frame of its own, not the voice state:* `voice.joined` goes to
   every reader's every device as one encoded frame, and an offer is for one device.
   Each time a seat is taken again (rejoining, another device) the offer is made again;
   the app treats that as "the old direct connection is over, start again".
5. **Both apps must speak it**: an offer is made only when both seats' devices have a
   gateway connection that named `calls.direct.v1` (and the joining request named it
   too), since signals arrive over the gateway. Otherwise one side would offer into
   nothing.
6. **Signals**: `POST /v1/calls/{conversation}/signal {"signal": "<string>"}`, relayed as
   `call.signal {channel_id, from, signal}`. A string rather than JSON, so "opaque" and
   "8 KB" mean something exact; the apps choose what goes in it. The rule is read again
   at every signal, rather than remembering that an offer was made: a block, "never" or
   an ended friendship stops signals at once, and a setting eased during a call lets
   them pass without a new offer (the app still checks its own setting). *Revisit* in 7b
   if the app wants an offer to be the only way in.
7. **One answer for every refusal**: `404 not_found`, the same bytes for not in the
   call, the other only being rung, a group, an old app, never, friends only, a request
   and a block.
8. **Limit: its own kind, `RateLimitKind::CallSignals`, 30 a minute per person** across
   their devices, counted before anything is looked up. An offer a join causes counts
   against the joiner's same limit (review fix: joining a call going on isn't limited,
   and each offer tells the other app to start again); over it the join still works, on
   the relay, and nothing is offered. *Why per person, not per call
   and sender:* a person holds one seat, so it is at least as strict, and leaving and
   rejoining doesn't refill it. *Critique:* a new limit kind needed two words in the
   desktop app (`errors.rs`, `settings/safety.rs`).
9. **The 20-candidate cap is not on the server.** A signal is opaque here, and counting
   `a=candidate` lines would be guessing at a format slice 7 owns. The receiving app
   counts (`direct_calls::MAX_CANDIDATES`); slice 7a must.
10. **The app doesn't name the feature yet.** The app sends every name in
    `version::FEATURES`, so adding `calls.direct.v1` there would have made today's app
    claim it. `version::SERVER_ONLY_FEATURES` holds it back (`app_features()` is what
    client-core sends now); slice 7b removes it from that list when the app can go
    direct. Client-core ignores the two new frames until then.
11. **Not built here**: the server doesn't tell the other side when the rule stops
    holding during a call (the next signal is refused; a block ends the call; "never" is
    the changing app's own to act on), and doesn't tie signals to one call's id (a late
    signal from an earlier call in the same conversation is the app's to drop).

**What slice 7b must do because of this slice** (done: "Slice 7b notes"):

- (a) Send or handle a `call.direct` "withdrawn" value when a setting flips to "never"
  or a friends-only friendship ends during a call. Today the server only refuses the
  next signal, so a direct path already up would last until the call ends. Older apps
  read a value they don't know as "stay on the relay".
- (b) Never answer a `call.signal` on arrival without the app's own check (its setting,
  and that it is in that call with that person): signals pass whenever the rule holds,
  whether or not an offer was made.
- (c) Enforce `MAX_CANDIDATES` on what the other side sends.
- (d) Remove `CALLS_DIRECT` from `SERVER_ONLY_FEATURES`, so the app names the feature.
  Put back when it was merged ("Switched off" below).

### Slice 7a notes

**The checks asked for first:**

- *A track of its own from the same source:* holds. With the room's track muted the direct
  one goes on, and the other way round (`direct/tests.rs`).
- *Capture stops when every sent track is muted:* read, not seen. libwebrtc's header
  (`webrtc_voice_engine.h`, `OnChannelMuteStateChange`) says it takes the mute of all send
  channels together, so a direct track that sends keeps capture running. Without a
  microphone there's no capture to watch: look at it on a real Mac. Both tracks are muted
  together here, so nothing depends on it.
- *Remote audio on our own connection plays through the same mixer:* holds; the gates on
  both streams are called from it.

**Decided here:**

1. **The change is made in playout** (`direct/gate.rs`), between each stream's jitter
   buffer and the mixer, where voices are evened out. Both streams are always decoded, so
   either can be heard from one frame to the next. *Weak spot:* the two are a few
   milliseconds apart, so a change skips or repeats that much, and for up to 20 ms both
   are heard, one fading in and one out (the other choice was a short silence). It waits for
   a pause of 100 ms, for 3 s at most. Then it comes with the first sound on
   the new way, never from a word into silence. *Revisit* if someone hears it.
2. **A beat every 20 ms over a data channel** tells whether the path is alive (80 ms
   without one: it isn't), as a pause in a voice sends next to nothing and ICE takes
   seconds. *Weak spot:* its cost is an estimate, some tens of kbit/s each way, never measured; and a busy
   computer that misses 80 ms goes back to the relay for nothing.
3. **The relay is held against the direct way** while that plays: 150 ms of sound there
   and none here, and the relay takes over, whatever the reason.
4. **The SDP is filtered, not written by us.** libwebrtc writes it, and one filter cuts it
   down both ways (`direct/sdp.rs`). No C++ change was needed to leave out link-local
   addresses.
5. **Deafened, their direct voice still arrives** and is thrown away. *Why:* stopping it
   takes a renegotiation. *Revisit* with slice 11 (send nothing nobody hears).
6. **While the room reconnects the direct way goes on**, and ends if they aren't in the
   room once it's back. *Why:* it may be the only way they're heard.

7. **While a direct connection exists, only sounds with a playout processor are played**
   (`OnlyProcessed`, in our mixer hook; since `arriving.rs` that holds in every call, from the
   first one on). *Why:* libwebrtc plays sources nobody announced,
   and looking at the stats each second leaves time to be heard. *Weak spot:* it holds for
   the whole process, so any new kind of sound in a call must get a processor, or it's
   silent.
8. **Addresses only to who is in the room**, with a microphone or not. While the room
   reconnects it can't say who is, so a new try is refused then. *Weak spot:* client-core
   has to try again afterwards.

9. **A try that can't begin leaves the connection there is as it was**; one that begins ends
   the one before without news of its own. client-core closes the one it has when the other
   side offers anew, as they have given up theirs by then, but not while the room
   reconnects: the offer waits until it's back.
10. **You close, and your voice goes on for 100 ms**, so they can change to the relay's copy
    without a gap; someone who left or was removed gets silence at once. *Weak spot:* a
    block closes too, so it has those 100 ms; the relay's copy goes to them until the server
    has ended the call, which is no sooner.
11. **What they send is held to a shape line by line**, stricter than libwebrtc's parser, so
    it has nothing of theirs to log. *Weak spot:* a later libwebrtc that writes a line
    differently is refused, and that call stays on the relay; the tests with a real
    description show it when it's updated.

**What slice 7b must know:** the engine never goes direct by itself. It says
`DirectNews::Works`, `Quiet` (back on the relay already) or `Over`; client-core decides
when to `listen`, and how long to wait after a `Quiet`.

### Slice 7b notes

A call between two people goes direct by itself, and comes back
(`crates/client-core/src/call/direct/`, `call/driver/direct.rs`). `course.rs` decides, from
what happened and the time alone, so each order of events is a unit test; the driver
carries it out.

**How it goes:** the server offers it once both are in the call. The lower user id makes
the offer. Once the connection works it's listened to after a second. If it breaks, the
engine is back on the server's copy by itself; the next try, or the next time it's listened
to, waits 5 s, then twice as long each time up to 5 minutes, and from 5 s again once it has
held for a minute. The same covers a microphone that was replaced in the room, which ends
the connection for a moment, and someone who keeps offering anew.

**Decided here:**

1. **A signal is `{"v": 1, "id": …, "kind": "offer" | "answer", "sdp": …}`.** The id names
   one try. *Why:* a late or repeated signal must not count. *Weak spot:* an offer first
   delivered in a later call with the same person is answered; it heals by itself.
2. **Your setting is read from the server for each try**, not kept in the app. *Why:* it may
   have changed on another device. *Weak spot:* one more request before a call goes direct.
3. **What you take back ends here first.** "Never", "friends only", a block and an ended
   friendship close this end before the server is told, and nothing is made or sent until it
   has answered. *Weak spot:* blocking someone else holds a try under way back for a few
   seconds; and where the new state still allows it (friends only, with a friend), it's
   direct again after 5 s.
4. **The server withdraws only what it offered**, and says so to both seats. An offer lives
   with the two seats, so it goes with them. It's looked at after a change of setting,
   an ended friendship, and a deleted message of theirs. (A conversation both have accepted
   never becomes a message request again.) *Revisit* if "already talk" gets a record of its own.
5. **10 seconds without the room.** While the room reconnects the direct connection may be
   the only way to be heard. A removal, someone leaving or a block comes from YAPP's server
   and ends it all the same, and a moderator's mute reaches the muted person's own app that
   way. An app that ignored the mute would be heard until the room is back.
   The server ends a lost device's call after 30 s; most reconnects take a few. After 10 s
   it ends, and it's silent until the room is back. The 10 s count from when the SDK notices
   the break, not from the break. *Revisit* with numbers from real networks.
6. **A try waits up to 10 s for someone who has a seat but isn't in the room yet**, instead of
   failing and waiting its turn. Most calls would otherwise go direct 5 s late.
7. **Deafened, their voice still arrives directly and nothing of it is played** (7a's
   decision 5 stands): stopping it takes a renegotiation.
8. **Others are told your round trip to the server**, also while you hear someone directly,
   since each hears you their own way. Your own tile shows the way you hear.
9. **Call details' "Path" says which way**: "Through the server", "Direct, on the same
   network" or "Direct". It's about what you hear; the other person may hear you the other
   way.
10. **A withdrawal always reaches the other seat.** A seat remembers that it was offered a
    direct connection. Replaced without a new offer, however the join ended, the other seat
    hears `withdrawn`; and a device whose gateway connection comes back is told
    `still_offered` or `withdrawn`. *Why a third word:* `offered` starts a connection
    again, which every short loss of the gateway would do. *Weak spot:* a join's answer
    that is lost on the way leaves that app with a connection the other side has closed;
    it ends by itself once nothing comes.
11. **A signal that finds nobody is tried again** after the usual wait. The server's 404
    says nothing about why, and the other device may only be offline for a moment; what
    ends it for good is `withdrawn`. *Weak spot:* where the rule ended without a word
    (decision 4) an app goes on trying, every 5 minutes at the slowest.

**Release notes:** the server before the app. A server with slice 6 alone offers a direct
connection to any app that names the feature, and never says when that is over.

A ban from a workspace doesn't end a call in a conversation, direct or not: a conversation is
in no workspace. A removed account does.

### Slice 8 notes: the choice, and switched off

**Switched off.** `calls.direct.v1` is in `version::SERVER_ONLY_FEATURES` again, and that's the
only switch. *Why:* no test here can prove it between two real computers on a real network.
While it's there the app doesn't name the feature, so our server offers nothing, and the driver
drops whatever is said of a direct connection anyway
(`an_app_that_doesnt_speak_it_never_goes_direct_whatever_it_is_told`). The tests of going direct
name the feature themselves, so they run all the same.

**Settings › Privacy › Who can connect to me directly**: friends and people I talk to, friends
only, never. It says beside the choices that the other person can see your network address. It
shows only where calls can go direct, so not at all while it's switched off. What counts for
whoever hasn't chosen is one constant, `DirectConnections::DEFAULT`; the server stores a choice
only once it's made, so it knows who hasn't. **For the founder before it's switched on:** which
default, and whether a call says so the first time.

**Hardened before it's switched on.** Their offers are taken 5 s apart at the soonest, the latest
only. Blocking someone, ending a friendship or choosing again sends them nothing more directly
from that moment, without the 100 ms a connection that ends is otherwise kept for. libwebrtc's own
log stays at warnings whatever `RUST_LOG` says, and a signal prints only its length.

**The Mac's question.** `NSLocalNetworkUsageDescription` is in `Info.plist`. macOS asks the first
time the app reaches for a computer on the local network, and not because the text is there; a
server on your own network can make it ask too, with or without direct calls. *To verify* on a
real Mac: that it asks at the first direct call, that "Don't Allow" leaves the call on the
relay, and whether it asks for Tailscale's addresses.

**Going back when the path breaks isn't free of a gap.** The relay's copy is always there, so
what it costs is the time to notice: 80 ms without a beat, or 150 ms of sound on the relay with
none directly. By design about 80–150 ms of a voice can go missing; on loopback a cut was
noticed after 62–79 ms. That replaces slice 7's estimate of 100–300 ms above, and "no lost word"
stays to be seen on real networks.

**On a computer that keeps stalling a call stays on the relay, or goes back to it.** Nothing is lost
by that: the relay's copy is the one heard. Beats that stop for 80 ms end the direct way until they
have been steady for 500 ms again, the app waits 5 s before it listens again (each time longer, up
to 5 minutes), and the change waits for a pause of 100 ms on both ways, or for 3 s without one. So
someone who never pauses, on a computer that stalls every few seconds, is never heard directly. A
connection that stalls from the start is kept as well (since 2027-01-01): only one that brought no
beat at all in 20 s is given up. Before, it was ended and made anew again and again. Beats are
counted from a fixed start, not from the last one: with timers as coarse as Windows' (16 ms) they'd
come every 31 ms otherwise, and one late beat could be taken for a break.

**Found on the way: someone on a slow computer never heard who came later**, on the relay, with
or without direct calls (2026-12-24, by a test that failed on Linux). A call offers eight sections,
and until the media server answers, libwebrtc looked for addresses for each. A slow computer took
the answer late, so its next offer listed 264. LiveKit (1.14) refuses one that long without
telling the app, and the SDK (0.13) then waits for an answer for good. Our calls now use one
transport from the first offer on (`max_bundle`, third_party/README.md), so each address is listed
once. *Weak spot:* an offer refused for another reason still leaves the SDK stuck until the call is
joined again.

**While YAPP's server restarts** (ADR-0013) the call goes on, and so does the direct connection:
the room still says who's there, and ends it when they leave or after 10 s without the room. The
new server has offered nobody anything, so each side ends it as its seat comes back, on the
relay's copy without a gap, and it's offered anew, by the same rule, once both have theirs and
a connection to hear it on. Until the new server has said who is in the call an app begins
nothing, and answers no offer that waited from before.
*Why not keep it:* whoever is back first can't know whether the other may still be there, nor
whether the rule still holds. *Weak spot:* some seconds on the relay after each restart.
*Revisit* if people notice them. Someone who doesn't come back, or may not, isn't connected to
again.

**Not built:** the Direct badge on tiles, 10 ms frames (9), and the address service (10). Without
that one only addresses a computer knows itself are tried: **two homes over the internet stay on
the relay**, unless both have IPv6 that lets the other in.

#### Trying it with two people

Both need a computer with an app built with `CALLS_DIRECT` taken out of
`SERVER_ONLY_FEATURES`, and headphones. The server needs this version, and no change.

On one home network (both on the same Wi-Fi or cable; no guest network, which keeps computers
apart):

1. Be friends, or have both written in your conversation. Open Settings › Privacy: "Who can
   connect to me directly" is on "Friends and people I talk to" for both.
2. One calls, and before the other answers, look at Call details: Path says "Through the
   server".
3. Answer. A Mac may ask about the local network: allow it. Within some seconds Path says
   "Direct, on the same network", for both. Note the round trip before and after.
4. Talk for a few minutes, sometimes both at once. Listen for a doubled voice, a click or a lost
   word as it changes.
5. Mute, talk, unmute, then deafen and undeafen: nothing is heard while muted, on either side.
   Mute the other person for yourself: silent at once.
6. Turn one computer's Wi-Fi off in the middle of a sentence, and on again. Then change it to a
   phone's network: the call goes on and Path says "Through the server".
7. One chooses "Never" during the call: both are back on the server at once, and the call goes
   on. Choose the first again and call anew: it goes direct.
8. Change the microphone and the headset during a direct call, and share a screen with sound.
9. End the friendship and block each other in two more calls: the first goes back to the server
   unless you've both written there, the second ends.
10. Restart YAPP's server during a direct call: both go on hearing each other. Within some
    seconds Path says "Through the server", and "Direct" again soon after.
11. On the Mac, choose "Don't Allow" for YAPP under Local Network in System Settings, start the
    app again and call: it stays on the server, with sound.

With Tailscale: both in one tailnet, in two homes, and the same steps. Path says "Direct,
on the same network" there too, as both addresses are the computers' own. `tailscale status`
says whether Tailscale itself goes direct or through a relay of its own, which is slower than ours.

Two homes without Tailscale: call, and check that Path stays "Through the server" and that
nothing else is different. That's all there is to see until the address service exists.

## Open questions for the founder

1. **Strong costs about 40 ms (30 after slice 4).** Keep it as the default and show its
   cost, or make Standard the default for speed? *Recommendation: keep Strong, show the
   cost.* Clean audio was the M2a promise, and 30 ms is less than a Bluetooth headset adds.
2. **Who gets direct calls by default**: "Friends and people I talk to" or "Friends
   only"? *Recommendation: friends and people I talk to* (both have written in the
   conversation), so it works before 2b ships.
3. **A UDP port for STUN on the public server** (3478, no extra cost, one more open port
   on the Hetzner box). Yes for slice 10?
4. **The by-hand comparison** needs your devices, a Discord account and ten minutes with
   someone on your LAN, after slice 1. That's the only way we'll ever say "faster".

## Biggest risks

- **The milliseconds we own may not be the ones people feel.** Devices and Bluetooth
  likely add more than everything we can cut (30–60 ms of an estimated 115–160 ms wired,
  300–400 ms on Bluetooth). The warning and the measurement are what make that honest.
- **Tuning a prebuilt libwebrtc by field trials.** Parameter syntax is unverified, trials
  are per factory (every call at once), and a LiveKit bump can change or drop them; the
  rig catches regressions, not causes.
- **Two paths in one call.** Double audio, a clipped word at the switch, or a
  microphone that stops because the LiveKit track was muted are the failure modes; slice
  7a starts by proving the track handling.
- **NAT traversal without TURN** leaves internet calls on the relay often (symmetric
  NATs, strict firewalls). That's safe by design, but "direct" will be mostly LAN and
  tailnet until slice 10, and partly after.
- **macOS's Local Network prompt** may scare people or be denied, which silently ends
  LAN direct for them.
- **10 ms frames on the SFU path** need a third vendored crate (the SDK), which we
  postpone until direct calls show the win.

## Saving when nobody's listening (proposed, founder 2026-12-21)

The founder: leave a call when nobody else is in it, to save bandwidth, as Discord does,
and other savings like it. Every item here is measured before and after (bytes up and down
a minute, CPU, from Call details and the rig), and none is claimed without the numbers.

**Already built:**
- Silence costs next to nothing: the microphone track is published with Opus DTX
  (`crates/media-livekit/src/call.rs`).
- Others' screen shares are downloaded only while you watch them (M2b decision 1,
  `share/watch.rs`); nothing is subscribed automatically (`auto_subscribe = false`).

**Proposed, in order of what it saves:**

1. **A share nobody watches isn't sent.** Today the sharer captures, encodes and uploads
   their screen even with no watchers. That's the biggest cost by far (megabits a second,
   and the sharer's CPU and battery). The media server already knows who's subscribed;
   with no watchers the sharer stops encoding and sending (LiveKit's dynacast, or our own
   signal), and the first watcher gets a keyframe at once. The "You're sharing" bar says
   "Nobody's watching" so it isn't a surprise.
2. **Alone in a call.** When you're the only one in a voice channel:
   - after 1 minute, your microphone stops sending (nobody hears it) and the media
     connection idles; it comes back the instant someone joins, and the join sound plays
     as now;
   - after 10 minutes alone, a calm prompt: "You've been alone here for 10 minutes.
     Leaving in 60 s." with **Stay**; then you leave. A setting in Settings › Voice:
     after 5, 10 or 30 minutes, or never.
   - A DM call: check that it ends when the other person leaves, and that a call nobody
     answers stops ringing after a timeout; fix either if it doesn't.
   - Never while you're sharing your screen (someone may be about to join and watch).
3. **Muted means silent on the wire.** Check that a muted microphone sends no audio
   packets at all (not just silence frames), and that deafened stops receiving audio.
4. **A hidden window does less.** When YAPP is minimised or hidden and you're not in a
   call: no drawing, animated GIFs and stickers pause (also when scrolled off screen),
   and typing indicators and presence updates are batched. In a call: tiles aren't drawn,
   only the audio runs.
5. **Video only at the size it's shown.** When cameras arrive: subscribe to the layer
   that fits the tile, not full resolution; pause video for tiles that are off screen.
6. **Downloads on demand.** Avatars and images load when they come into view, at the size
   shown, cached on disk; nothing is fetched for channels you don't open.

**Not doing:** lowering voice quality to save bandwidth on a good network (voice is a
few dozen kilobits a second; quality matters more), or leaving a call without telling the
person.

**Open:** whether the 10-minute default suits game nights (people step away and come
back). The setting covers it; the default can change after the soft launch.

## The start of a word after an unmute (proposed 2026-12-23)

A word of 200 ms said right on unmuting is heard for 116 ms (98 to 179, 120 unmutes, loopback,
noise suppression off): about 80 ms of it are lost. It was so before the microphone's gate and is
after it (docs/benchmarks/voice.md, "Muting and unmuting"). Push-to-talk pays it at every press, and
"no" is over in 200 ms.

**Where they go isn't known.** What to look at, none of it checked:

- The listener's jitter buffer, which has had nothing for a while and may catch up by dropping what
  it takes for late. Its counters (dropped and concealed samples) around each unmute would say so.
- LiveKit, which passes nothing on until it has heard of the unmute, and starts the stream anew for
  each listener then. Making that message late should then make the loss larger.
- The sender: libwebrtc fades in, which is under 3 ms, so not this alone.

**Beside it:** Strong starts afresh if the device stopped capturing while you were muted, and lets
the first 200 ms of a held vowel out about 15 dB softer (offline). And what the device takes to
start again isn't measured. The likely way out of both is to keep capturing while you're on
push-to-talk, now that the gate is what keeps you silent. It costs the system's microphone light
staying on, so that's a question for the founder.

## The founder's answers (2026-12-21)

1. **Noise suppression: Strong stays the default.** The founder: Strong is noticeably
   better for people on PC and laptop mics. The rig (#330) measured its cost at about
   42 ms (92 ms mouth to ear against 50 ms with Off or Standard, loopback). So the work
   is making Strong cheaper, not switching it off:
   - slice 4's same-frame hand-over (-10 ms);
   - research: whether DFN3's look-ahead (2 frames) can shrink without hurting quality;
   - proposed, for the founder to try before it becomes the default: **Auto**, which
     picks Strong for built-in and desk mics and Standard for headset mics.
   - Bug found by the rig: once in 14 runs Strong silently fell back to RNNoise for the
     whole call (probably the "too slow" fallback on a busy machine). Fix before any
     tuning claims (new slice 4b: the fallback is visible, and retried).
2. Direct calls: not the founder's own answer. The lead decided **friends and people I
   already talk to** as the default on 2026-12-21, on the founder's delegation ("decide
   for me and I can approve or disagree"); it stays open to the founder's veto. "Friends
   only" and "never" are the other choices. Slice 6 is built on it.

## Decided while building 2a

Chosen, why, the self-critique, and when to look again.

1. **What a report carries: `{rtt_ms}` only.** The tile's formula needs nothing else of
   theirs (path and buffer are this device's own), and every extra figure is more about
   someone's connection told to the room. *Critique:* "their connection or yours" in Call
   details would like their loss too. *Revisit* in 2b if Call details needs it.
2. **Feature `voice.ping.v1`** (the draft row said `voice.ping`; every feature has a
   version). Frame `voice.pings`, route `PUT /v1/voice/ping`, as the plan says.
3. **Batching: per room, armed by the first report.** The first report in a room since its
   last frame starts a 2 s timer (`Config::voice_ping_batch`); whatever else arrives
   meanwhile goes in the same frame. No global ticker. Every seat holder gets the same
   list (their own figure included, harmless and one encode per room), and a frame
   replaces what the app held, so someone who left is simply missing. *Critique:* up to
   2 s staler than per-report fan-out; at a 5 s cadence that doesn't show. *Revisit* if a
   room of 30 shows frames bunching.
4. **Recipients: the seat-holding device only**, and only its connections that named the
   feature. Not the person's other devices, not other readers of the channel. Stricter
   than voice states (which every reader sees): a round trip says more about someone than
   being in a room does.
5. **Where it lives: on the hub's seat, in memory.** It ends with the seat, and a seat
   taken again (rejoin, move, other device) starts without one. No migration.
6. **Limit: its own kind, `RateLimitKind::VoicePings`, 6 in 20 s per person**, counted
   before the seat check (a stranger hammering the route is counted too). Apps report every
   5 s, so a rejoin or two fits. *Critique:* a new limit kind is a protocol addition
   (older apps read it as `unknown`) and needs a desktop string; sharing `Voice` would
   have mixed two unrelated budgets.
7. **Clamped twice**: the server keeps 0–5000 ms; the app clamps again on receipt and only
   ever shows numbers. A non-integer, negative or missing value is `400`.
8. **The app's cadence rides the call's 1 s sampler**: the first report as soon as a round
   trip is measured, then every 5 s, only while the call is `Connected` (not while
   reconnecting, when the figure is stale), one at a time, rounded to the nearest
   millisecond. `Retry-After` is honoured; a server without the route stops reports for
   that call. The reporter is owned by the call, so hanging up drops it and any report on
   its way.
9. **Each person's delay needs all three parts** (their round trip, yours, your buffer for
   them); until then `delay` is `None` and the parts are shown separately. The buffer is
   the last reading while they were heard: someone muted keeps theirs rather than losing
   their number. Who is listed comes from voice states, so someone who leaves drops out
   at once. The direct formula (pair round trip / 2 + buffer) is in already for slice 7.
10. **Path**: `CallPath::{Relay, Direct { same_network }}` in client-core; the LiveKit engine
    always says `Relay` (a LiveKit room has no other path).
11. **Jitter buffer per person in the real engine**: `media-livekit`'s stats now read
    `jitterBufferDelay` / `jitterBufferEmittedCount` per stream, as the rig (#330) does,
    over the time since the last sample; `None` when nothing played (muted).
12. **API for 2b**: `ClientHandle::voice_delays() -> Option<VoiceDelays>`,
    `ClientEvent::VoiceDelaysChanged`, `ClientHandle::server_has_voice_pings()`. No UI.
13. **Threat model: T81** (T80 is taken by the friends PRs).
14. **Not done here**: the OS's device delay (`media-playout`'s `totalPlayoutDelay`) for
    Call details; whether our build emits it is still to verify (slice 2b or 3).
15. **After review** (#345): a figure older than 15 s stops going out
    (`Config::voice_ping_stale`; a dead network shouldn't keep a number on someone's tile);
    the route answers `unknown_endpoint` to an app that doesn't name `voice.ping.v1`, as
    DM safety's routes do; the app keeps others' figures only while its call is up, drops
    what it held of someone who leaves (a rejoiner starts fresh), and works the delays out
    again only when something they read changes. A dropped device's figure stays through
    the grace period until it is stale; blocks don't filter pings in a shared room, as
    they don't filter voice states there.

## Decided while building 2b

Chosen, why, the self-critique, and when to look again.

1. **Where the figure sits: a line of its own under the tile's status**, with a 6 px dot in
   its colour and the number muted. In your call every tile keeps the line even before
   its figure comes, so a figure that arrives doesn't move the tiles. Not in a corner (at
   small faces it runs into the speaking ring) and not after the status ("Speaking" comes
   and goes, so the number would slide about). *Critique:* tiles are about 24 px taller in
   a call. *Revisit* if busy rooms feel crowded. A row of tiles taller than a short stage
   starts at the top and scrolls (after review: centring it had pushed its top out of
   reach).
2. **Rounded on tiles, exact in Call details.** To the millisecond under 20 ms, to 5 ms up
   to a second, to a tenth of a second past that ("<1 ms" under half a millisecond, a call
   on one machine): the buffer moves every second, and a number that ticks every second
   shouts. Call details shows whole milliseconds, and its
   total is the sum of the parts as shown, so they add up. *Critique:* a tile and its row
   can differ by a few milliseconds (70 against 72).
3. **Colours: `CallQuality`'s round-trip lines (150/400 ms)** through a new
   `CallQuality::of_delay`, for your round trip and for others' delay alike; G.114's lines
   are about one-way delay, so they fit the second even better. Read from the exact figure,
   not the rounded one (152 ms shows "150 ms" and is fair). Only the dot is coloured; the
   words say "good", "fair" or "poor".
4. **Nothing on tiles without `voice.ping.v1`**, not even your own round trip: a number on
   your tile alone invites "why not theirs?". Your round trip stays in Call details, from
   the call report, as before. *Revisit* if people on older servers ask for it.
5. **Only on your call's stage on this device**: not on a stage you're previewing, not on
   the folded strip of small faces, not for people who aren't in the call yet.
6. **Call details**: a **Path** row (Relay, Direct, Direct · same network) read from the
   call report, which gains the line, and each person's round trip, buffer and delay on
   their numbered line; then **Delay to you**, a row per person by name, read from the
   client (the report numbers people, the panel names them). A figure not measured yet
   says what it waits for: their round trip (an older app never sends one), hearing them,
   or yours. A note under it: network and buffer only, devices add more.
7. **Not done here**: the frame size row (20 ms on the SFU path, and no engine reports
   it; slice 9 makes it vary), the OS's device delay (still to verify, 2a decision 14), and
   the Direct badge on tiles (slice 8; the LiveKit engine always says Relay). The hover and
   the Path row already say Direct when the path is.
8. **Redraws** (reworked after review): what the shell draws from the call's numbers is
   one snapshot made once per draw (the connection bars' quality, the stage's figures,
   Call details' rows while open; compared without strings), read by the stage and Call
   details. A sample (`CallStatsChanged`, then `VoiceDelaysChanged`, every second)
   redraws the shell only if it changes that snapshot, so a call on a steady network no
   longer redraws the shell every second; Call details, while open, shows raw numbers and
   still redraws with each sample. The tiles aren't views of their own: GPUI 0.3 draws a
   window from its root unless views are cached. *Critique:* anything new drawn from the
   call's stats must go into the snapshot, or it goes stale. *Revisit* with a stage view
   and cached views if profiling shows the stage costs.
9. **Test hooks** behind client-core's `testing` feature: `pretend_call_sample`, `pretend_voice_pings` and `pretend_server_has_voice_pings`. The delays are worked out
   by the real code from what's pretended, so the view tests cover the path from a
   `voice.pings` frame to a tile.
10. **Accessibility**: a tile's name ends with "delay good" (yours: "round trip good"), the
    number being in Call details; Delay to you is a list, a row's name its person,
    figure and parts with units ("Mira, 72 ms: half their round trip 50 ms, half your
    round trip 6 ms, buffer 16 ms"; the parts are halves, so they say so). A figure still
    waiting says what for, plainly: "no round trip from their app", "not heard just now".
11. **As it went in, on the stage of 24 December**, whose tiles shrink so that all fit
    (this replaces the taller and scrolling tiles of 1):
    - The line is there only with room to spare. It never makes a tile smaller, and small
      tiles and a call of ten or more go without. A screen reader hears the figure anyway.
    - On a camera's tile the figure stands after the name, and goes whole when the name
      needs the room.
    - A poor figure says beside its red dot what most of it is: "470 ms · their side",
      "your side" or "buffering". A fair one says it on hover. Only when that part alone is
      at least half of a delay that isn't good, and two of their reports in a row said so:
      yours is a second old and theirs up to seven, so a hiccup of the media server looked
      like their fault. Until then the number and its colour stand alone. The server repeats
      a report when others send theirs, so the same number again doesn't count as a second
      one. *Critique:* a round trip that is the same to the millisecond each time never gets
      a reason. In a direct call no side is named: there's one way between the two.
    - Your own says "12 ms round trip" and names no side: it may be the media server.
    - A number stays while the delay only wavers around it (less than 3 ms under 20 ms,
      5 ms up to a second); its colour and reason are always as they are now. *Critique:* a
      delay that wavers right at a colour line changes the dot's colour each time.
    - Someone's buffer counts for 10 seconds after it was last measured, so who is silent
      or muted has no figure. None shows while the call reconnects.
    - A new sample redraws only for figures that are on screen; with a screen reader, for
      all.
    - Call details is never higher than the window: its rows scroll, by the wheel, or with
      ↑, ↓, Page Up and Page Down, and Copy report stays in view. Opened by the keyboard it
      has the keys and Tab stays in it; Escape gives them back to the connection bars, and a
      call that ends gives them where you were. Opened with the mouse, whatever had the keys
      keeps them.
