# LiveKit spike (M2a slice 0)

- Status: done 2026-12-14, on the reference Mac (Apple M5 Pro, 15 cores, 24 GB, macOS,
  Rust 1.100.0). Issue #11.
- Related: [ADR-0009](../adr/0009-media-sfu.md), [M2a plan](../plans/2026-12-14-m2a.md),
  [our own SFU](own-sfu.md) (a separate track, not covered here).
- Code: [`spikes/livekit/`](../../spikes/livekit/). It is its own Cargo workspace, so the
  main build, `scripts/check.sh` and CI never compile libwebrtc.

## Verdict

**LiveKit works for M2a. Recommend accepting ADR-0009, with one required server change.**
The passes our server mints, unchanged, get two Rust SDK participants into a real LiveKit
room. Audio flows: a 440 Hz tone arrives as 440 Hz. Our removal call drops someone within
a few milliseconds. A fresh process hears audio about 170 ms after it starts.

The gap is in revocation. **Today a removed person can come straight back.** Our pass
stays valid for its minute, and LiveKit also hands every connected client its own token
valid for 10 minutes. The fix is LiveKit's `token_revocation` setting plus one field in
our removal call. Both were tried here and work (see 3).

## 1. LiveKit server in Docker, on 127.0.0.1 only

- Image `livekit/livekit-server:v1.14.0`, linux/arm64, 145 MB, digest
  `sha256:b0d5e14b41154c43a4b0128f58f82be2aa2ed1eaddbc4bb9aec2913b4fc23df2`.
- Dev mode (`--dev`: LiveKit's documented placeholder key `devkey` and secret `secret`).
  Ports are published on loopback only: `127.0.0.1:17880` → 7880 (signalling and the
  server API), `127.0.0.1:17881/tcp` and `127.0.0.1:17882/udp` (media). Inside the
  container it binds 0.0.0.0, because Docker can only forward to that. It tells clients
  to send media to `--node-ip 127.0.0.1`.
- The media ports are published under the same numbers on both sides, because LiveKit
  advertises `node_ip:port` to clients. Config: [`spikes/livekit/livekit.yaml`](../../spikes/livekit/livekit.yaml).
- ICE picked `udp4 host 127.0.0.1:17882` (from the server log). Docker Desktop's UDP
  forwarding was enough, with no TURN and no host networking.

## 2. Two SDK participants, passes from our server code

[`voice/src/main.rs`](../../spikes/livekit/voice/src/main.rs) depends on `yapp-server` and
gets every pass from `yapp_server::media::grant` with the LiveKit adapter as it is on
`main`. A talker publishes a 440 Hz sine wave (48 kHz mono, 10 ms frames, peak 8000, RMS
5657) as a microphone track. Listeners read the frames with `NativeAudioStream`.

Results from 6 runs (all passed):

| Check | Result |
|---|---|
| Join with our pass | accepted (engine `LiveKit`, room = channel id, identity = user id) |
| Audio at the listener after 3 s | 302–304 frames of 10 ms, RMS 5610, measured tone 439.9–440.2 Hz |
| Cold listener process, 1 s of audio | 102 frames, RMS 5511, tone 439.1–440.6 Hz |
| Publish a non-microphone track (screen-share audio) | refused: `NOT_ALLOWED`, so `canPublishSources: ["microphone"]` is enforced |
| Join with an expired pass | refused: `401 token is expired` |
| Join with a pass signed by the wrong secret | refused: `401 signature is invalid` |
| `occupants()` (ListRooms + ListParticipants) | correct, 4–6 ms for one room |

## 3. Removal against the real server

`evict()` (Twirp `RemoveParticipant` with a room-admin token) works:

| Check | Result (6 runs) |
|---|---|
| `evict()` call | 1.1–2.0 ms |
| Removed client's SDK | `Disconnected(ParticipantRemoved)` 2.3–4.8 ms after the call began. It stays disconnected and doesn't try to reconnect |
| Other listener | sees the participant leave 1.2–2.0 ms after the call began |
| Audio | about 22 frames (220 ms, already buffered) arrive after removal, then none |
| `occupants()` after | the removed person is gone |
| Removing someone not there, or from a room that doesn't exist | LiveKit answers 404 `not_found`; our adapter maps that to `Ok(())` as designed |

**The gap: removal doesn't keep anyone out.**

- Rejoining with the removed person's own unexpired pass: **accepted**.
- **LiveKit sends every participant a fresh token 167 ms after joining, valid for 600 s**,
  with the same grant. It sends another every 5 minutes (`tokenRefreshInterval` in
  `pkg/service/roommanager.go`). The SDK exposes it as `RoomEvent::TokenRefreshed`. After
  removal, and after our 60 s pass had expired, rejoining with that token was
  **accepted**. Each join earns a new 10-minute token (the server refreshes on every
  join; read from the source, not run in a loop). So a removed client that keeps its
  token can rejoin again and again. Our 15 s check (`media::reconcile`) removes it each
  time, but it hears up to 15 s of audio per round. Short passes alone don't close this.

**The fix, tested.** LiveKit 1.14 has `token_revocation: { enabled: true }`. With it,
`RemoveParticipant` takes `revoke_token_ts` (JSON `revokeTokenTs`, Unix seconds). The
server then rejects that identity's tokens in that room with `nbf` before that second.
The revocation is kept for 11m10s, longer than LiveKit's own 10-minute tokens.

| After removal… | revocation off | on, our `evict()` as it is | on, with `revokeTokenTs: now` |
|---|---|---|---|
| Rejoin with our unexpired pass | accepted | accepted | **refused** (`401 invalid token: revoked`) |
| Rejoin with LiveKit's 10-minute token | accepted | accepted | **refused** |
| A new pass minted right after (same second) | accepted | accepted | accepted |
| A new pass minted a second later | accepted | accepted | accepted |

Without `revokeTokenTs`, LiveKit revokes only tokens more than a minute older than the
removal (leeway for clock drift). That spares our 60 s pass and any LiveKit token
refreshed in the last minute, which is why the middle column shows no change.

Removing someone who isn't there, with `revokeTokenTs`, answers **200 when revocation is
on and 404 when it is off**. Our server can use this at startup to check that LiveKit is
configured to revoke.

## 4. Costs

| What | Measured |
|---|---|
| libwebrtc prebuilt download (mac-arm64) | 271.8 MB zip, 1.1 GB unpacked (`libwebrtc.a` 687 MB, headers 419 MB). It is unpacked into each `target/` directory, so it downloads again after `cargo clean` or in a new target dir |
| Other prebuilt zips (same tag) | win-x64 114.4 MB, linux-x64 156.1 MB, linux-arm64 172.3 MB, mac-x64 229.0 MB |
| LiveKit server image | 145 MB |
| New crates | about 60 not in our lockfile (livekit-\*, libwebrtc, webrtc-sys, webrtc-sys-build, cxx, prost, pbjson, zip, quinn and others) |
| Clean release build, SDK only (`probe` with `livekit`, the repo's release profile: thin LTO, 1 codegen unit) | **80 s** wall (272 s CPU), including the 272 MB download; peak 1.2 GB RAM. Without the SDK: 4.4 s |
| Clean debug build, the same | 45 s, including the download |
| Relink after editing the binary | release 13.5 s, debug 0.8 s |
| `target/` size | 3.1 GB release, 3.3 GB debug (31 MB without the SDK) |
| **Release binary** | 0.64 MB → **26.5 MB (+25.9 MB)** with the repo's profile; 20.4 MB fully stripped. For scale, `yapp-gpui` is 14.1 MB today |
| **Cold connect** (fresh process → first audio frame, someone already talking) | **162–183 ms** (joined at 149–161 ms), 6 runs |
| First connect in a process (starts libwebrtc) | 143–204 ms |
| Warm join → first audio frame | 31–51 ms, 7 runs |
| Process with two participants for 6.7 s | 54 MB peak RSS, 0.46 s CPU |

All timings are on loopback with no network delay. Over a real network, add a few round
trips (WebSocket, ICE, DTLS).

macOS needed no extra linker flags for audio. LiveKit's own `.cargo/config.toml` adds
`-ObjC` on Apple targets, because some Objective-C static initializers (H.264 video) abort
without it. M2b will probably need it.

## 5. Licences

- `cargo deny check licenses bans sources advisories`, with our `deny.toml`, on the spike
  workspace: **licenses ok, sources ok, advisories ok**. The only warnings are duplicate
  crate versions, which our config only warns about. Every new crate is Apache-2.0, MIT or
  ISC (all LiveKit crates are Apache-2.0). **Nothing in `deny.toml` would reject them.**
- cargo-deny can't see inside `libwebrtc.a`. Its `LICENSE.md` lists 25 components: WebRTC
  (BSD-3-Clause); abseil, BoringSSL, fiat, perfetto (Apache-2.0); libc++; dav1d, libaom,
  libvpx, libyuv, libsrtp, opus, openh264, protobuf, rnnoise, zlib, libjpeg-turbo, pffft,
  ooura and other FFT code (BSD/MIT-style); SpanDSP's G.711/G.722 (public domain); and
  **ffmpeg**, whose section holds the GPL and LGPL texts. Chromium builds ffmpeg as
  LGPL-2.1+. I didn't verify that configuration from the binary. Either licence is
  compatible with our AGPL-3.0 app.
- **Codec patents (not a licence problem, but must be decided):** the prebuilt is built
  with `rtc_use_h264 = true` and `rtc_use_h265 = true`. H.264 (the openh264 encoder,
  ffmpeg's decoder) is linked into the binary: the probe has `avcodec_`/`Wels`/`ff_h264`
  symbols. Distributing H.264/H.265 implementations can carry patent-pool royalties.
  Cisco's openh264 patent cover applies only to Cisco's own binaries. Opus audio has no
  such issue. The prebuilt can't be trimmed. The alternative is building libwebrtc
  ourselves (`LK_CUSTOM_WEBRTC`) with those codecs off. **Decide before M2b or the first
  public release; it needs a legal look.**
- Shipping the app means shipping `LICENSE.md`'s notices with it (a packaging task).

## 6. Windows and Linux (from docs and crate sources; not built here)

- **Prebuilt libwebrtc exists** for `win-x64` and `linux-x64` (and arm64 for both) in the
  same release, `webrtc-a6e4448`. `webrtc-sys-build` 0.3.22 pins that tag.
- **Windows x64**: needs `-C target-feature=+crt-static` (LiveKit's
  `.cargo/config.toml`), because libwebrtc uses the static C runtime. That flag applies to
  the whole desktop binary, so it must be checked with GPUI. It needs MSVC with C++20
  (Visual Studio 2022, expected on GitHub's Windows images). It links only system
  libraries that come with Windows (`d3d11`, `dxgi`, `winmm`, `ws2_32` and others).
- **Linux x64**: needs **clang 21 or newer** (`clang++`). libwebrtc is built against
  Chromium's own libc++, and GCC silently breaks its calling convention. Ubuntu 24.04
  ships clang 18; LiveKit's CI downloads LLVM 21.1.8. It also needs `libglib2.0-dev` and
  the X11/DRM/GBM dev headers (`libx11-dev libxext-dev libxfixes-dev libxdamage-dev
  libxrandr-dev libxcomposite-dev libdrm-dev libgbm-dev`). LiveKit's CI also installs
  `libasound2-dev` for its audio example. `libva-dev` is optional (hardware H.264).
- **What our CI would need**: the packages and clang above on the Linux job, `+crt-static`
  on Windows, and a cache keyed on the webrtc tag. Otherwise each job downloads 114–156 MB
  and unpacks about 1 GB per target dir. Nothing is changed in `.github/workflows/` here.
  Not done: a Windows or Linux build. The first CI run will show whether these are enough.
- **Supply chain**: `webrtc-sys-build` downloads the zip over HTTPS **without checking a
  hash**. GitHub publishes a SHA-256 for each asset, and release assets can be replaced.
  Recommend pinning: download once, check the published SHA-256, and point
  `LK_CUSTOM_WEBRTC` at it in CI and release builds. Building libwebrtc ourselves
  (Chromium toolchain, hours) would be reproducible but costly. It isn't needed unless the
  codec question above requires it.

## 7. Echo cancellation, noise suppression, gain, devices

- The SDK 0.13 has **`PlatformAudio`**: libwebrtc's own device module (CoreAudio on macOS,
  WASAPI on Windows, PulseAudio/ALSA on Linux) with **WebRTC's software audio processing
  (AEC3 echo cancellation, noise suppression, automatic gain control), all on by default**
  on desktop. Each can be switched with `set_echo_cancellation`, `set_noise_suppression`
  and `set_auto_gain_control`. Desktops use no hardware processing (no macOS voice
  processing unit); the SDK says hardware is iOS/Android only.
- **On this Mac** (`devices` command): the module started in 124 ms. It listed 4 inputs
  and 6 outputs, including Continuity, virtual (Teams) and monitor devices. Hardware
  AEC/AGC/NS: unavailable. Active: **Software** for all three. Listing devices returned
  at once. It doesn't start capture, so it shouldn't need microphone permission.
- Device choice: `set_recording_device`, `set_playout_device` and `switch_*` (while
  running), by id or index.
- Speaking indicators: `Participant::is_speaking()`, `audio_level()` and active-speaker
  events. Stats: `Room::get_stats()` (for slice 5).
- **Not tested here**: actual capture (it would trigger the macOS microphone prompt), how
  well echo cancellation works with speakers, and following a device that is unplugged or
  a changed system default.
- **Gotchas for slice 3:**
  - Audio pushed through `NativeAudioSource` (what the spike does) **skips** the
    processing. The processing runs only on audio the device module captures. If we
    capture ourselves, we must run the standalone `AudioProcessingModule`
    (`process_stream` / `process_reverse_stream` / `set_stream_delay_ms`) and feed it
    what we play.
  - **The SDK has no per-person volume** (but libwebrtc does; section 10). `PlatformAudio`
    plays all remote tracks through its own mixer. The building blocks for doing it ourselves exist (`NativeAudioStream`
    per track, `AudioMixer`, `AudioResampler`, the standalone processing module). But
    then we own playout and the echo canceller's reference signal.

## 8. Devices: choosing them and following changes (slice 3b)

Read from libwebrtc's source at the commit our prebuilt is built from
([webrtc-sdk/webrtc `a6e4448`](https://github.com/webrtc-sdk/webrtc/tree/a6e44487fb2a1bf9d6e741fe25cb21d21d478215),
`modules/audio_device/`, `media/engine/webrtc_voice_engine.cc`) and the SDK's
`webrtc-sys` 0.4.0 (`adm_proxy.cpp`, `audio_device_controller.cpp`).

- **Listing doesn't open the microphone.** The first `PlatformAudio` creates the device
  module and calls `Init()`; on macOS that allocates buffers and registers CoreAudio
  listeners for device and default changes, nothing else. `AdmProxy` starts capture only
  when the voice engine asks (a call sending from the device track), and turning
  `PlatformAudio`'s recording "enabled" on does nothing until then. So listing shouldn't
  bring up the microphone permission prompt. Listed here on the reference Mac by hand (the
  ignored `listing_cost` test in `crates/media-livekit/src/devices.rs`); whether a prompt
  appeared wasn't watched, as this ran without the screen.
- **Cost:** opening the device module the first time in a process took 123 ms (as in
  section 7); after that a listing took **5.8 ms** (median of 50, 5.6–19.7 ms; 2
  microphones, 5 outputs). It grows with the square of the number of devices: libwebrtc
  enumerates all of them for each name it returns.
- **Change notification:** libwebrtc has one (`AudioDeviceObserver::OnDevicesUpdated`, on
  macOS and Windows), but the SDK doesn't expose it. So a call lists the devices again
  **every 2 s** and reports a change (0.3% of one core; only while a call is up).
- **macOS** lists the system default first as a stand-in (id `default`, name
  `default (<device>)`), then every device under its CoreAudio number. With the stand-in
  selected, libwebrtc follows the system default by itself (it restarts capture or
  playout when the default moves). When a selected device is unplugged, libwebrtc falls
  back to the stand-in by itself. CoreAudio's numbers can change when a device comes back
  or the Mac restarts, so client-core remembers a pick by id and name and finds it again
  by name.
- **Linux (PulseAudio)** lists a stand-in first too (`default: <name>`), and numbers the
  rest by position (`index:N`), which shifts as devices come and go.
- **Windows** lists no stand-in; ids are the endpoints' own and stable. Until a device is
  picked, libwebrtc uses the default communications device (since #881 our patch names it
  from the list, or Windows turns every other program down); once one is picked, the SDK
  has no call that goes back to "the default" (libwebrtc's `kDefaultCommunicationDevice`
  isn't exposed), so "System default" after a pick only takes effect at the next start of
  the app. The adapter says so instead of pretending: the switch fails with
  `CallError::RestartNeeded`, and `DeviceChoice::switch_failed` carries it to the app.
  Which device is the default isn't listed either. Not built or tried here.
- **Ids are reused.** PulseAudio's `index:N` follow position, and CoreAudio's numbers can
  be handed to another device. So a pick is found by its id and name together, then by
  its name, and by its id alone only when it was kept without a name
  (`yapp_client_core::call::find_device`), the one rule both client-core and the adapter
  use.
- **Late switches.** The SDK's switch stops, re-selects and restarts capture. If it
  finishes after client-core stopped waiting (2 s), after a mute it would leave the
  microphone capturing: the adapter stops capture again if muted by then. After a
  hang-up, the switch holds the last handle on the device module, and dropping it stops
  capture and playout. Read from source; not tried with real devices.

## 9. Microphone indicator: mute or unpublish (slice 3b)

The question: muting keeps the microphone track published, so does the OS's "microphone
in use" indicator stay on while muted, and should muting unpublish the track instead?

**What libwebrtc does already.** LiveKit's mute disables the track; libwebrtc then mutes
its send stream, and `WebRtcVoiceEngine::OnChannelMuteStateChange` **stops capture**
(`StopRecording` on the device module) once every stream it sends is muted, because the
device module's `IsStopOnMuteModeEnabled()` is true (the interface's default; the SDK's
`AdmProxy` doesn't override it). Unmuting starts capture again. So muting already turns
the indicator off, with two exceptions read from the macOS code: a headset that is
microphone and speakers in one device keeps one CoreAudio callback running for playout,
so the indicator may stay on; and joining muted starts capture for a moment before the
mute stops it. **None of this has been seen on a real Mac yet** (tests never open a
microphone): look at the indicator while muted, once, before 3b is called done.

**What unmuting costs, measured** (`crates/media-livekit/tests/mute_cost.rs`, LiveKit
1.14 in Docker on 127.0.0.1, two SDK participants, a 440 Hz tone through
`NativeAudioSource`, so no device restart; time from unmute until the listener hears the
tone; 20 rounds of each way, alternated, two runs):

| Unmuting by | Median | Range |
|---|---|---|
| unmuting the muted track (today) | 115 ms, 117 ms | 67–127 ms |
| publishing a new track (after unpublishing on mute) | 45 ms, 47 ms | 26–105 ms |

On loopback a new track is heard sooner. Why unmuting a muted track takes ~115 ms wasn't
investigated (a guess: the listener's jitter buffer recovering from silence). The loopback
hides what publishing costs over a network: an add-track request, an SDP offer and answer
with the media server, and the server's renegotiation with each listener, about 2–3 round
trips more than unmuting, which needs none. At 50 ms round trip that alone is 100–150 ms.

Not measurable without a microphone: restarting capture. Both ways pay it on unmute
(unpublishing also stops capture, when the last sending stream goes). Expected, not
measured: tens of milliseconds for a built-in microphone; for a Bluetooth headset much
more, as it switches to its call profile when its microphone opens (lower playback
quality while open).

**Decision: keep mute as it is (mute the published track).** Unpublishing wouldn't turn
the indicator off any sooner than libwebrtc's stop-on-mute does, would add round trips to
every unmute and every push-to-talk press over a real network, and would show others a
track leaving and coming back. Risk to watch on screen: since every push-to-talk press
restarts capture, the first syllable may be clipped, and a Bluetooth headset would switch
profile on each press. If that proves bad, the fix is keeping capture running while the
seat is on push-to-talk, which needs the SDK to expose `IsStopOnMuteModeEnabled` (a small
upstream change), not unpublishing.

**Since 23 December the microphone goes silent on this device first**
(`crates/media-livekit/src/gate.rs`). Muting the track lets the 10 ms after it out nearly whole,
and LiveKit drops them only if it knows of the mute by then: with that message 0.3 s late, others
heard 9 ms of what was said after the mute (8 to 9), in 31 of 60 mutes. With the gate shut first, in
none of 60 (`call/mute_tests.rs`, a made-up microphone). Unmuting costs what it did
(docs/benchmarks/voice.md, "Muting and unmuting").

## 10. Per-person volume (slice 3b)

**libwebrtc has it, the SDK doesn't expose it, and it keeps echo cancellation intact.**

- Each remote audio track's source is a `RemoteAudioSource`; `SetVolume(0..10)` on it goes
  `AudioRtpReceiver::OnSetVolume` → `WebRtcVoiceReceiveChannel::SetOutputVolume(ssrc)` →
  `AudioReceiveStream::SetGain` → `ChannelReceive::output_gain_`, applied to that person's
  decoded audio in `GetAudioFrameWithInfo`, **before** the mixer.
- The echo canceller's reference is taken after the mixer: `AudioTransportImpl::NeedMorePlayData`
  mixes everyone, hands the mix to `ProcessReverseStream`, then to the speakers. So the
  reference is exactly what is played, per-person gain included: **AEC stays intact.**
- Not exposed: `libwebrtc` 0.5 / `webrtc-sys` 0.4 have no binding for a remote track's
  source or its volume (only device-wide `SetSpeakerVolume` on the device module).
- **Doing it ourselves instead breaks echo cancellation.** `NativeAudioStream` per track
  gives each person's audio, but the device module still plays (and references) the
  unscaled mix. Playing it ourselves means turning platform playout off, and then the
  built-in processing's reference no longer matches what is played; the SDK can't feed
  that processing a reference from Rust. Owning playout safely means owning capture too
  (`NativeAudioSource` plus the standalone `AudioProcessingModule`), i.e. replacing
  `PlatformAudio`: not small.

**Recommendation:** a small upstream change to `livekit/rust-sdks`: a cxx binding in
`webrtc-sys` (`audio_track.cpp`: the track's `GetSource()->SetVolume(v)`; `webrtc-sys`
compiles its C++ against the prebuilt's headers, so no libwebrtc rebuild), wrapped as
`RtcAudioTrack::set_volume` in `libwebrtc` and `RemoteAudioTrack::set_volume` in
`livekit`. Until it's released, a `[patch.crates-io]` with those three crates vendored
would work but is heavy to carry. **Not implemented in 3b.** The seam when it lands: a
`Call::set_volume(identity, gain)` on client-core's port (the LiveKit adapter finds the
person's audio track among `room.remote_participants()`, and applies it to tracks
subscribed later as deafen does), and `ClientHandle::set_person_volume(user, gain)`
stored per device in the preferences beside the device picks.

**Update, 2026-12-22:** our glue now has a hook at the same point, for making everyone
equally loud (`PlayoutProcessor`, third_party/README.md): a function per remote track,
before the mixer. A volume per person should go there, after the evening out
(`crates/media-livekit/src/even/`), not through `SetVolume`: that one applies first, and
the evening out would undo it. Built that way the same day
(docs/plans/2026-12-22-person-volume.md).

## 11. Several people, bad networks, mouth-to-ear delay (slice 6)

Issue #14. Tests in `crates/media-livekit/tests/`; every participant is a headless client
(client-core with our LiveKit engine, a tone in place of a microphone), signed in to our
server, which mints the passes, as in the two-person test. Measured on the reference Mac
(Apple M5 Pro, macOS 27.0.1, Rust 1.100.0, debug build), LiveKit 1.14.0 (linux/arm64) in
Docker Desktop 29.9.3 (Linux kernel 7.0.14-linuxkit) on 127.0.0.1, and, for the first
two tests, in Linux CI (below). Mouth-to-ear ran on the Mac only. The founder's own
Windows and Linux runs are #25 and #26 and stay theirs.

**Five people** (`multi_user.rs`, runs in Linux CI): five people with tones 110 Hz apart
join one voice channel. Checked: all five connect; everyone sees all five in the channel;
each of the 20 (listener, speaker) pairs hears the speaker's own tone (more than half of
what is heard is at that pitch, by Goertzel's algorithm in 100 ms blocks:
`tests/support/tone.rs`); everyone sees every other one speaking; one muting
goes quiet and stops "speaking" for the four others, who still hear each other; one
leaving drops out of the channel for everyone, and nobody hears them any more. Two runs:
all five connected 0.28–0.32 s after the first joined, all 20 pairs heard 0.91–0.92 s
after joining, the whole test 2.5 s (3.3 s with the server). Breaking the check (each
listener expecting the next person's pitch) fails all 20 pairs, so the tones are told
apart.

**Bad networks** (`impaired.rs`, runs in Linux CI). Linux's `tc netem` runs in a helper
container in LiveKit's network namespace (`alpine:3.22` with `iproute2-tc` 6.15,
`--cap-add NET_ADMIN`), so it changes only what LiveKit sends (audio, signalling, and
answers to round-trip checks) to every participant; what they send it, and the machine's
own network, stay as they were. No sudo needed, the same on Docker Desktop as on CI's
runner. Each scenario is removed by a guard when it ends, also when the test fails
(checked: a forced failure left no netem behind). Two people; alice's `CallStats` over
6 one-second samples after 3 s settling. Four runs (the 300 ms row three):

| netem on LiveKit's side | Loss (mean) | Round trip (median) | Jitter (median) | Worst quality | Bob's tone | Not connected |
|---|---|---|---|---|---|---|
| none (loopback) | 0.0% | 0–1 ms | 1 ms | Good | 1.00 | 0 of 6 |
| `loss 5%` | 3.0–6.7% | 1 ms | 1 ms | Poor (4 of 4) | 1.00 | 0 |
| `delay 150ms 30ms` | 0.0–0.7% | 141–161 ms | 15–17 ms | Fair (3), Good (1) | 1.00 | 0 |
| `delay 300ms 30ms` | 0.0–0.3% | 279–320 ms | 14–16 ms | Fair (3 of 3) | 1.00 | 0 |
| `loss 20%` | 16.2–19.0% | 1 ms | 1 ms | Poor (4 of 4) | 1.00 | 0 |

**Linux CI** (GitHub's `ubuntu-24.04` runner, x86-64, LiveKit 1.14.0 linux/amd64 in
Docker, `sch_netem` loaded with `modprobe`; two runs, PR #43):

| netem on LiveKit's side | Loss (mean) | Round trip (median) | Jitter (median) | Worst quality | Bob's tone | Not connected |
|---|---|---|---|---|---|---|
| none (loopback) | 0.0% | 0 ms | 0 ms | Good | 1.00 | 0 of 6 |
| `loss 5%` | 3.3–6.3% | 0 ms | 0 ms | Poor (2 of 2) | 1.00 | 0 |
| `delay 150ms 30ms` | 0.0–0.6% | 154–159 ms | 16–18 ms | Fair (2 of 2) | 1.00 | 0 |
| `delay 300ms 30ms` | 0.3–0.7% | 302–314 ms | 16 ms | Fair (2 of 2) | 1.00 | 0 |
| `loss 20%` | 20.3–20.4% | 0 ms | 0 ms | Poor (2 of 2) | 1.00 | 0 |

The five-person test took 5.2 s there, the bad-network one 50–52 s.

The test asserts, per scenario: both still hear each other's tone, the call is
Connected, loss at least 1% (5%) or 10% (20%), round trip at least 120 ms (150 ms) or
250 ms (300 ms), jitter at least 5 ms (delays), quality at worst Fair (5%, 300 ms) or Poor
(20%); and after each, the call is back to Good with both heard. What it showed:

- **The call never dropped**, and a steady tone was always heard whole (share 1.00), even
  at 20% loss. A pure tone is the easiest thing to conceal; this says nothing about how
  speech sounds at that loss.
- **One-way 150 ms lands on the quality line.** Delay on one direction adds once to the
  round trip, so it reads 141–161 ms against `CallQuality`'s 150 ms line: Good in one run
  of four. So the test prints its quality instead of checking it, and checks 300 ms for
  Fair. A path delayed both ways would read about 300 ms.
- **At a steady 5% loss the dot reads Poor**, not Fair: loss is per second (about 50
  packets), so single seconds go over 5%. The UI may want to smooth it (slice 5's UI half).
- **Jitter adds a little "loss"**: ±30 ms reorders packets, and RTP counts a late one as
  lost until it comes; our per-second loss doesn't take that back (0–0.7% in the delay
  rows).
- Loss measured on the Mac is below what netem drops at 20% (16–19%; CI: 20.3–20.4%). Not
  investigated; LiveKit resending lost packets when asked (NACK) is a possible reason.

**Mouth-to-ear delay, measured once** (`mouth_to_ear.rs`, ignored; run by hand). Bare SDK
participants with passes from our server code: a talker hands libwebrtc a 10 ms frame
every 10 ms, straight through (no queue, as a microphone would), with a 100 ms 1 kHz burst
out of silence every second; the listener notes the first loud frame of each. 20 bursts
after 3 warm-up ones, one clock:

| Path | Median | Range | Runs |
|---|---|---|---|
| loopback | 48, 49, 49 ms | 46–50 ms | 3 |
| `delay 150ms 30ms` on LiveKit's side (set by hand) | 223 ms | 222–225 ms | 1 |

It **includes** libwebrtc taking the frame, Opus encoding and 20 ms packets, the network
to LiveKit and back (loopback plus Docker's port forwarding), LiveKit forwarding, the
listener's jitter buffer and decoding, and playout pulling 10 ms frames. It **leaves
out** real devices: the microphone and speaker buffers, and echo cancellation and noise
suppression on the way in, which add tens of milliseconds more (not measured). Readings
are as fine as a 10 ms frame. With 150 ± 30 ms the delay rose by 175 ms: the 150 ms plus
about 25 ms more jitter buffer to absorb the ±30 ms.

Since Fast voice slice 1 (2026-12-21) the same test is a rig: to the sample, per noise
preset, with the jitter buffer beside each number and a join timeline, run in Linux CI.
Its numbers are in [docs/benchmarks/voice.md](../benchmarks/voice.md).

Not done: impairment on what participants send, ICE over TCP or TURN, a real network,
more than five people, CPU and bandwidth per person.

## 12. A connection that takes nothing new any more (2026-12-23)

Twice a test on a busy machine never heard a microphone again after it was put right or
after a reconnect. The SDK (0.13) can get there by itself. When the server takes part in
"fast publish", as ours does, the SDK queues its offers, and there are two short moments,
just as an answer comes in, when one asked for is noted down for a task that has already
ended. No other task is ever started, so nothing new is offered in that connection again:
what's sent already goes on, and a new microphone, camera or share never gets out, though
the SDK counts it as published.

- **Measured:** with one thread held up for 3 ms in that moment, in a copy of the SDK, it
  got stuck 5 times in 104. Publishing again didn't help, a full reconnect did. Left
  alone it didn't happen in 1,000: it takes a machine that stops the thread just then.
- **Not known:** whether that is what those two tests met. It fits all that they logged.
- **What the app does** (`crates/media-livekit/src/call/fresh_start.rs`): a microphone
  without a line to the server is published once more, and if that has none either, the app
  reconnects in full. Not while it's muted, and at most three times in a row, after 0, 10
  and 30 s. A camera or a share stuck with it comes back too; one stuck by itself, with a
  microphone that works, isn't noticed yet.

## Recommendation for slice 3 (audio)

1. **Use `PlatformAudio`** for microphone and speakers. Processing, device lists and
   switching come with it. Publish its source as a `TrackSource::Microphone` track.
   Mute = mute the track publication. Deafen = stop playout. Keep it behind the desktop's
   one small audio interface (the plan's carried risk).
2. **Per-person volume** is the open item. First check whether libwebrtc's per-receiver
   output volume (`AudioSourceInterface::SetVolume` on a remote track, not exposed by the SDK)
   can be reached with a small upstream patch. If not, do our own playout through the
   SDK's mixer and processing module. This shouldn't block the first audio.
3. Pin `livekit = "=0.13.0"` and the server image by version. The SDK is pre-1.0 and its
   API moves: `RoomOptions` is non-exhaustive, and `NativeAudioStream::new` differs from
   older examples.
4. Measure echo cancellation by hand (speakers, two Macs) before calling slice 3 done.

## What must change in `apps/server/src/media/`

1. **`livekit.rs` `evict()`**: send `revokeTokenTs: <now, Unix seconds>` in the
   `RemoveParticipant` body. It needs LiveKit's clock within ±60 s of ours; otherwise
   LiveKit refuses the call, and our check retries it every 15 s and logs a warning.
   Keep mapping 404 to `Ok(())`.
2. **LiveKit config**: `token_revocation: { enabled: true }` in the self-hosting guide and
   any dev compose file. LiveKit **silently ignores** `revokeTokenTs` when it is off.
   Check it at startup with the probe above (200 = on, 404 = off), and refuse to run voice
   (or warn loudly) when it's off.
3. **Docs in `mod.rs`**: `GRANT_TTL`'s comment says a short pass means "a pass left unused
   when the seat ends can't get anyone back in for long". That isn't true once someone has
   connected, because LiveKit refreshes them to 10 minutes. Revocation is what keeps
   people out; the short pass still limits a pass that was never used. Also drop "Not yet
   tried against a real LiveKit server" from `livekit.rs`.
4. Nothing else needed changing. The token claims (`sub`, `nbf`, `exp`, `video` grant),
   the admin tokens (`roomAdmin` per room, `roomList`), the Twirp paths and the 404
   handling all worked as written.

Not tested: the same user joining from two devices at once (LiveKit replaces the older
session for a duplicate identity; slice 2's seat handover relies on that); `canPublishData:
false`; TLS (`wss://`), TURN, and anything over a real network (slice 6).

## Rerunning it

From `spikes/livekit/`, with Docker:

```sh
docker run -d --name yapp-livekit-spike \
  -p 127.0.0.1:17880:7880 -p 127.0.0.1:17881:17881 -p 127.0.0.1:17882:17882/udp \
  -v "$PWD/livekit.yaml:/livekit.yaml:ro" \
  livekit/livekit-server:v1.14.0 --dev --bind 0.0.0.0 --node-ip 127.0.0.1 --config /livekit.yaml
export LIVEKIT_URL=ws://127.0.0.1:17880 LIVEKIT_API_URL=http://127.0.0.1:17880
export LIVEKIT_API_KEY=devkey LIVEKIT_API_SECRET=secret   # LiveKit's dev placeholders
cargo run --release -p livekit-spike-voice -- voice     # audio, removal, pass checks
cargo run --release -p livekit-spike-voice -- refresh   # LiveKit's own tokens (about 65 s)
cargo run --release -p livekit-spike-voice -- revoke    # the revocation table above
cargo run --release -p livekit-spike-voice -- devices   # device lists and processing
cargo build --release -p livekit-size-probe [--features livekit]   # binary size
docker rm -f yapp-livekit-spike
```

`livekit.yaml` has revocation on. For the "off" column, run without its
`token_revocation` block.
