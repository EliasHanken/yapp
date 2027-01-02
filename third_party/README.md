# third_party

Copies of other people's crates that we build with changes. Each section below says
where a copy comes from and exactly what we changed; changed lines in source files are
marked `YAPP`. They are outside the Cargo workspace (`exclude` in the root
`Cargo.toml`): not ours to lint or format.

## webrtc-sys 0.4.0 and libwebrtc 0.5.0 (LiveKit's Rust SDK)

- **Upstream**: [livekit/rust-sdks](https://github.com/livekit/rust-sdks), commit
  `505e01afc625ccc18dd49ed6542d7afb8e74c772` (each crate's `.cargo_vcs_info.json`), the
  versions `livekit = "=0.13.0"` pins. Apache-2.0.
- **Used through** `[patch.crates-io]` in the root `Cargo.toml`. The prebuilt libwebrtc
  (`scripts/libwebrtc.sh`, SHA-256 checked) is unchanged: webrtc-sys compiles its C++
  glue on our machine, and only that glue is patched.
- **Why**: ML noise suppression (DeepFilterNet3, `crates/media-livekit/src/noise/`) has
  to run on the microphone's audio after echo cancellation and before encoding. With
  `PlatformAudio`, capture, echo cancellation and encoding all happen inside libwebrtc,
  and the SDK has no hook there. libwebrtc has one (`CustomProcessing`, a capture
  post-processor of the audio processing module), and LiveKit's build of it can change a
  sending track's processing live (`AudioTrackInterface::SetAudioProcessingOptions`);
  the SDK exposes neither. Research: `docs/research/noise-suppression.md`.

### What the patch adds

webrtc-sys (C++ glue and its cxx bridges):
- `capture_processing.{h,cpp,rs}` (new): a `CaptureProcessorSlot` that holds at most one
  Rust `CaptureProcessor`, and the `CustomProcessing` that forwards to it. Setting,
  swapping and clearing are safe while audio runs. The capture thread takes the slot's
  lock for each frame; others hold it only to swap: a new processor is set up for the
  current format before it goes in (again if the format changed meanwhile), and a
  replaced one is dropped after, both on the caller's thread. A panic in the processor
  is caught and the audio then passes unprocessed (a panic must not unwind into C++).
- `peer_connection_factory.{h,cpp,rs}`: the factory registers a slot as its audio
  processing's capture post-processor, and returns it (`capture_processor()`).
- `apm.{h,cpp,rs}`: the standalone `AudioProcessingModule` gets a slot too, so the hook
  can be tested without opening a microphone (`crates/media-livekit/tests/capture_hook.rs`).
- `playout_processing.{h,cpp,rs}` (new): a `PlayoutProcessor` in Rust for one remote
  track, run on each 10 ms frame after the jitter buffer and before the mixer (so the
  echo canceller's reference, taken from the mix, has it too). `PlayoutMixer` wraps
  libwebrtc's own mixer (`AudioMixerImpl`, through the factory's `audio_mixer`) and
  hands each source's frame to its track's processor; the comment there says how a
  source is matched to its track. Where two channels are played, a processor may then make
  two of a voice's one (`spread`); unless it says so, the frame stays as it was. A panic is caught, as in the capture hook. For making
  everyone equally loud (`crates/media-livekit/src/even/`). While `OnlyProcessed` is held,
  a source whose track has no processor is silent. A track plays from its first packet,
  before the app hears of it, and one that takes an ended one's place in the connection
  isn't even announced; and libwebrtc makes a source for each SSRC that arrives
  unannounced (up to four a connection) and plays it, which none of its public settings
  turns off. Two counters of the process, changed and read atomically: nothing to set up
  or free, whatever call or factory comes and goes, also as the app quits. Our calls hold
  it from the first one on (`crates/media-livekit/src/arriving.rs`).
- `webrtc.cpp`: libwebrtc's log comes from `LS_INFO` up, not `LS_VERBOSE`. With that it
  writes every packet of a data channel out as text, what's in it too, whether or not
  anybody reads the log: a data channel was about seven times slower for it.
- `capture_processing.{h,cpp}`: `cancel_echo_of_two_sides`, for the factory and the
  standalone module. libwebrtc's echo canceller takes what's played for one channel until
  the two sides have differed for two seconds on end, and then begins anew: until it has
  learned the room again, the echo comes through, at about -30 dBFS for a tenth of a second and
  quieter for a second or so (#1320). Now it takes them for two from the start
  (`detect_stereo_content` off). Test: `crates/media-livekit/tests/echo_of_two_sides.rs`.
- `capture_frames_processed` (`capture_processing`) and `playout_frames_mixed`
  (`playout_processing`): how many 10 ms frames were captured and mixed so far in the
  process. On Windows the threads that do so can end while the device module says they
  run; then these stand still, and a call starts the device again
  (`crates/media-livekit/src/lost.rs`).
- `playout_source.{h,cpp,rs}` (new): a `PlayoutSourceSlot` on the factory for one sound of
  the app's own (a `PlayoutSource` in Rust, mono at 48 kHz), one more source in
  `PlayoutMixer`. So it plays on the call's device and is in the echo canceller's
  reference, and never in what the microphone captured. While nothing is set there is no
  source, and the mix is what it was. libwebrtc plays only while a track is received:
  without one, setting is refused, and we don't start its playout ourselves; the last
  track to end takes the sound with it. A panic gives silence. `PlayoutMix` is the mixer by
  itself, for tests, with voices and their processors in it if wanted. For the soundboard (`docs/plans/2026-12-22-soundboard.md`).
- `synthetic_audio_device.{h,cpp}`, `adm_proxy.{h,cpp}`,
  `audio_device_controller.{h,cpp,rs}`: `set_adm_recording_silent`. While it's on, what
  would record gets 10 ms of silence at a time from the made-up device, on the task it
  has for playing, and the microphone's own is neither opened nor asked. Our calls keep
  it on unless a microphone track is open for what you say
  (`crates/media-livekit/src/call/microphone.rs`): muted, the engine may still record
  for something else it sends, a share's sound or side talk's track on trial, and then
  from no microphone and without the system's recording light. Off unless set, in a
  new factory too. `adm_recording_silent` says whether it's on.
- `audio_device_controller.{h,cpp,rs}`: `set_playout_device_to_default` and
  `set_recording_device_to_default`. Windows' device module has no entry for the default
  in its list, and once it failed to open a device it holds none and refuses to start
  until one is set again. For a device that went away under a call
  (`crates/media-livekit/src/lost.rs`). They say no on other systems.
- `adm_proxy.{h,cpp}`, `audio_device_controller.{h,cpp,rs}`: `adm_playout_asked` and
  `adm_recording_asked`, whether libwebrtc asked to play or record and didn't stop since.
  It asks once: where the device can't be opened then, nothing else tells that from one
  that isn't in use. For the same `lost.rs`.
- `adm_proxy.{h,cpp}`: on Windows, the default device for calls is named by its place in the
  list and never asked for as what it is, for the speakers and the microphone. A stream opened
  on it by its role counts as a call to Windows, which then turns every other program down, or
  off, and from then on counts all that the process plays (measured on Windows 11,
  `crates/media-livekit/tests/windows_call.rs`). It's looked up again each time playing or
  recording is set up, as libwebrtc does by role. The other systems are as they were.
- `device_by_id.h`, `device_by_id_test.cpp` (new), `adm_proxy.{h,cpp}`,
  `audio_device_controller.cpp`: on Windows, a device is opened by its id, the default's or
  the picked one's. libwebrtc keeps only its place in the list and reads the list anew as it
  opens, so a headset that came or went could make that another device, also a microphone
  nobody chose. Afterwards the id at that place is checked: if it's another, it's closed and
  tried once more, and then left closed. A picked device that's away isn't replaced.
- `webrtc.cpp`: `get_or_create_media_stream_track` lets go of the tracks it looked at only
  after its lock. Upstream does so under it, and if it's then the last to hold one, it
  waits for the signaling thread, which may be waiting for that lock: the call stood still
  for good (`letting_go_of_tracks_while_others_are_looked_up_stops_nothing`).
- `audio_track.{h,cpp}`: `AudioTrack::set_playout_sink`, which that matching needs.
- `audio_track.{h,cpp,rs}`: `AudioTrack::set_audio_processing_options`, calling
  libwebrtc's `SetAudioProcessingOptions` with the existing `AudioSourceOptions`.
- `opus_codec.{h,cpp,rs}` (new): libopus as it is inside `libwebrtc.a`, for recordings
  outside a call (voice messages): an encoder and a decoder, mono, 48 kHz. It uses only
  libopus's public functions, and no libwebrtc code. Sizes are checked before and after
  each call, failures are thrown, and the state is owned by a `unique_ptr`.
- `build.rs`, `lib.rs`: the new files. `build.rs` also stops when there's no libwebrtc,
  where upstream downloads one without checking it.
- The audio jitter buffer's tuning (Fast voice slice 4), **off unless
  `YAPP_VOICE_NETEQ_TUNING=1`** is set when the process makes its first factory (read
  once, there): `peer_connection_factory.cpp`'s `YappAudioFieldTrials` then answers
  `WebRTC-Audio-NetEqDelayManagerConfig` with
  `forget_factor:0.98,resample_interval_ms:200` in the factory's environment, the one
  place YAPP sets a field trial. NetEq buffers received audio only: video, screen share
  and sending are untouched, and every other trial answers as before. The why, and what
  it may cost, is in the code's comment; it stays off until the rig's netem profiles
  show it helps (`crates/media-livekit/src/neteq.rs`). The factory also says what its
  trials give a key (`field_trial`), so a test checks it both ways
  (`crates/media-livekit/src/call.rs`).
- `peer_connection.{rs,cpp}`: `RtcConfiguration::audio_jitter_buffer_fast_accelerate`,
  passed to libwebrtc's RTCConfiguration field of that name (NetEq time-stretches
  harder when far over its target). Off unless set; our calls set it while the tuning
  above is on. And `RtcConfiguration::max_bundle` (`bundle_policy`, max-bundle): each
  address is found and listed once, not once for each of a call's eight sections, of which
  LiveKit (1.14) refuses an offer with too many. Off unless set; our calls set it.

libwebrtc (safe Rust API):
- `native::capture_processing`: `CaptureProcessor` (the trait) and
  `CapturePostProcessor` (a slot: `set`, `clear`).
- `PeerConnectionFactoryExt::capture_post_processor()` and
  `AudioProcessingModule::capture_post_processor()`.
- `RtcAudioTrack::set_audio_processing_options(AudioSourceOptions)`.
- `PeerConnectionFactoryExt::set_adm_recording_silent(bool)` and `adm_recording_silent()`.
- `PeerConnectionFactoryExt::set_playout_device_to_default()` and
  `set_recording_device_to_default()`.
- `PeerConnectionFactoryExt::adm_playout_asked()` and `adm_recording_asked()`.
- `native::playout_processing::PlayoutProcessor` and `OnlyProcessed`, with
  `RtcAudioTrack::set_playout_processor` and `clear_playout_processor`.
- `native::capture_processing::frames_captured()` and
  `native::playout_processing::frames_mixed()`.
- `native::playout_source`: `PlayoutSource` (the trait), `PlayoutSourceSlot` (`set`,
  `clear`; from `PeerConnectionFactoryExt::playout_source()`) and `PlayoutMix`.
- `native::opus`: `OpusEncoder` and `OpusDecoder`, safe to use with anyone's bytes.
- `RtcConfiguration::audio_jitter_buffer_fast_accelerate` and `max_bundle` (default
  false, as upstream), and `PeerConnectionFactoryExt::field_trial(key)`.
- `RtcAudioTrack::send_in_stereo` and `native::stereo`: while its guard lives, the server's
  answer is read as asking for Opus in stereo in that track's section, and in no other. The
  SDK (0.13) can't announce a track as stereo (`AddTrackRequest.stereo`), so the server asks
  for one channel; it passes on what comes as it is, and the SDK's own offers already say
  they take two. For the sound of a share (`crates/media-livekit/src/share/own_sound.rs`).
  Drop it once `TrackPublishOptions` has stereo.

Nothing changes for code that doesn't use these: an empty slot, or a track without a
playout processor, leaves audio as it is unless `OnlyProcessed` is held.
The jitter buffer trial is the exception when switched on: it applies to every factory,
so to all received audio.

- `own_h264.{h,cpp,rs}` (new, Windows only): an H.264 encoder of the app's own in Rust
  (`H264Encoder`), which libwebrtc's `VideoEncoderSoftwareFallbackWrapper` has before OpenH264.
  It's asked for shared screens alone. Whenever it can't be opened, and from the very picture on
  at which it's lost, OpenH264 does the work; a camera goes to OpenH264 as before. In
  `src/video_encoder_factory.cpp`, `Create` puts it in, and `GetImplementations` names H.264
  first without a backend: libwebrtc would ask for the software one by name else, and never for
  ours. The software one has ours before it too, should it be asked for all the same. The encoder
  itself is ours, in `crates/media-livekit/src/share/chip/`.

Left out for the app's size:
- AV1 and VP9, in `src/video_encoder_factory.cpp` and `src/video_decoder_factory.cpp`.
  The app sends H.264, and the SDK falls back to VP8. On Windows and Linux nothing else
  names libaom, dav1d and libvpx's VP9 half, so the linker drops them, and nobody in a
  call can hand those decoders anything. On macOS libwebrtc's Objective-C classes name
  them and they stay. To send AV1 one day, take both changes back first, in a version
  everyone has before anyone sends it.

Fixes to upstream code, to offer to LiveKit each as its own PR:
- libwebrtc's `src/stats.rs` (`parse_report`, new) and the `get_stats` of
  `src/native/{peer_connection,rtp_sender,rtp_receiver}.rs`: a stats report that can't be
  read is an `RtcError`. Upstream unwraps it in a callback from C++, where a panic aborts
  the whole app (#41). Tested in `crates/media-livekit/tests/stats_report.rs`. Offered as
  [livekit/rust-sdks#1828](https://github.com/livekit/rust-sdks/pull/1828): drop ours once
  a release has it.
- libwebrtc's `src/stats.rs`: how long a picture froze and paused is read by the names
  libwebrtc gives them (`totalFreezesDuration`, `totalPausesDuration`). Upstream looks for
  other names and always says 0. Tested in the same file. Not offered yet.
- `src/vaapi/h264_encoder_impl.cpp` and `src/nvidia/h264_encoder_impl.cpp` read the
  remote SDP's `profile-level-id` with `parameters.at(...)`, which throws (and, uncaught,
  crashes the app) when a peer's SDP leaves it out. Both now use
  `webrtc::ParseSdpForH264ProfileLevelId`, which applies RFC 6184's default (as
  `src/jetson/h264_encoder_impl.cpp` already does with `find`). Linux only (VA-API,
  CUDA): not compiled on macOS, so not built here; CI's Linux job compiles the VA-API
  one when libva is installed. No other encoder or decoder in the crate uses `.at()` on
  SDP parameters.
- `src/objc_video_frame_buffer.mm`: an autorelease pool around handing over a frame's
  `CVPixelBuffer`. Without it each frame a thread of ours looked at stayed held until
  that thread ended, and after 16,384 of them a watched share froze on macOS.
- `src/audio_track.cpp`: a queued `NativeAudioSource` (a call without devices sends from
  one; the app's microphone doesn't) freed its buffer before it stopped the thread that
  empties it every 10 ms. Let go at the wrong moment, that thread wrote into freed
  memory. `~InternalSource` now stops the queue first
  (`crates/media-livekit/tests/audio_source.rs`). Reported upstream, open on 2026-12-22:
  [livekit/rust-sdks#1862](https://github.com/livekit/rust-sdks/issues/1862).
- `rtp_sender` (both crates): `RtpSender::set_active` stops one sender and starts it again by
  its encodings. A stopped one isn't handed any sound, and what waited for its encoder is
  dropped by when it returns: a mute is looked at only as the encoder gets to it. It waits for
  that encoder, and holds up libwebrtc's worker thread meanwhile, so never call it on the app's
  thread. `RtpSender::hold_encoder` lets a test have the encoder be late.
  `crates/media-livekit/src/call/handing.rs`, and its tests in `call/aside_tests/held_up.rs`.
- `src/adm_proxy.cpp`, `src/capture_processing.{cpp,rs}`: `nothing_in_hand` says whether a
  recorded piece is on its way from the device to those that send it. The transport that the
  device gets counts each one as it comes and once it's handed on.

### Offering it upstream

The change is generic ("process captured audio before encoding", "change a track's
processing live") and written in the SDK's own style, so it can go to livekit/rust-sdks
as one PR. Once a release has it, drop the copies and the `[patch.crates-io]` lines.

### Rebasing on a LiveKit bump

1. Note our changes: `git diff <vendor commit> -- third_party/webrtc-sys third_party/libwebrtc`
   (the vendor commit is the one titled "vendor webrtc-sys 0.4.0 and libwebrtc 0.5.0").
2. Replace both folders with the new releases from `~/.cargo/registry/src/*/` (after a
   `cargo fetch` of the new `livekit`), delete `.cargo-ok`, and commit them verbatim.
3. Apply the diff from step 1 (`git apply --3way`), fix what moved, and commit.
4. Check that `BuiltinAudioProcessingBuilder::SetCapturePostProcessing` and
   `AudioTrackInterface::SetAudioProcessingOptions` still exist (and
   `PeerConnectionFactoryDependencies::audio_mixer`) in the new libwebrtc's
   headers (`.libwebrtc/<tag>/include/`), and `third_party/opus/src/include/opus.h`,
   then run `cargo test -p yapp-media-livekit --test capture_hook --test playout_hook
   --test playout_source --test opus_codec --test stats_report` and the noise tests.
   `crates/media-livekit/build.rs` fails the build if the library lost a libopus function
   we call.

### Platforms

The C++ is portable (standard library and libwebrtc headers only). Built and tested on
macOS arm64. Windows and Linux build it the same way (webrtc-sys's own `build.rs`) but
were not built for this change; CI's Windows and Linux jobs are the first check there.

libopus on Windows and Linux: the prebuilt libraries there were not opened, but nothing
in how they are made (`webrtc-sys/libwebrtc/build_linux.sh`, `build_windows.cmd`) takes
it out or hides it. All systems build the same target, which holds libopus's own files;
libwebrtc calls the same functions from another file, so they can't be private to one;
Linux renames only BoringSSL's and FFmpeg's functions, and Windows none. The proof is
CI: the check in `crates/media-livekit/build.rs` and `tests/opus_codec.rs` there.

## livekit 0.13.0 (LiveKit's Rust SDK, the crate itself)

- **Upstream**: as webrtc-sys and libwebrtc above: the same repository and commit
  (`livekit/`), Apache-2.0. The licence's text is the repository's; the crate has none.
- **Used through** `[patch.crates-io]` in the root `Cargo.toml`.
- **Why a copy**: fixes that nothing outside the crate can make.
- **What we changed** in `src/rtc_engine/rtc_session.rs`: a negotiation that ends says "at
  rest" and "not running" in one step (`NegotiationQueue::rest`), and one that's asked for
  is always marked under the same lock. Upstream does each in two steps. A negotiation asked
  for in between was marked for a retry that nobody made, and every later one was taken to
  be covered by it: whoever came after that wasn't heard or seen, and what you began to send
  didn't get out, until a new connection. `crates/media-livekit/tests/negotiation.rs`. Not
  offered yet.
- **And** in `src/room/publication/remote.rs`: `RemoteTrackPublication::set_enabled` takes the
  track once and switches it to what was asked. Upstream asks whether it's there and then
  unwraps it, so it panics if the track went in between. We catch that
  (`crates/media-livekit/src/receiving.rs`, kept), but the panic hook had stored a crash
  report by then. Upstream also reads the switch twice and flips it, so asking for "on" could
  turn it off. `src/room/enabled_tests.rs`, which needs no server but isn't in CI: `cargo test
  --lib enabled_tests` with this `Cargo.toml` as `--manifest-path`, `LK_CUSTOM_WEBRTC` as an
  absolute path, and our `webrtc-sys` and `libwebrtc` as `--config patch.crates-io.….path`
  (it changes `Cargo.lock`: put that back). Not offered yet.
- **And** in `src/rtc_engine/mod.rs` (`add_track`, `create_sender`) and
  `src/room/participant/local_participant.rs`: a track is sent over the connection it was
  announced over, or announced again. Upstream announces and sends it in two steps, and a
  full reconnect in between had it sent where the server never heard of it. LiveKit then
  gives it the place of the next sound that's announced, such as a share's: it says that it
  receives your microphone, and nobody hears you. `crates/media-livekit/src/call/`:
  `announced_just_before_…` in `microphone_tests.rs`, `after_two_reconnects_and_a_share_…`
  in `aside_tests.rs`. Not offered yet.
- **And** in `src/room/mod.rs` (`republishing`): the room says `Reconnected` once every track
  is back, also those a reconnect before that one was still publishing. Upstream says it when
  the last reconnect's own are, so we took your camera or share for lost and ended it. The
  same after a resume (`handle_resumed`).
  `…_on_its_way_back_through_a_second_reconnect_…` in
  `crates/media-livekit/src/call/reconnect_tests.rs`. Not offered yet.
- **And** in `src/room/mod.rs` and `src/room/e2ee/manager.rs` (`on_local_track_published`): a
  track that another thread unpublishes just as it's published is left alone. Upstream
  unwraps the track and its transceiver, which are gone by then, and the panic ends whatever
  published it. `crates/media-livekit/tests/taken_out_meanwhile.rs`. Not offered yet.
- **And** in `src/rtc_engine/mod.rs`, `src/rtc_engine/rtc_session.rs` and `src/room/mod.rs`:
  what goes to the log never holds an access token. Upstream writes the text of a server's
  refusal, which can quote it, and the whole of an event or a signal that takes long, of which
  one brings a new token. Ours writes the status and the event's or signal's name. `crates/yapp-bot-voice/tests/redaction.rs`. Not offered yet.
- **And** in `src/room/track/local_audio_track.rs` and `mod.rs`: `LocalAudioTrack::rtc_sender`
  and `rtc_sender_number` say what sends a track now, and whether that's another than before.
- **And** in `src/room/track/local_video_track.rs`: `publishing_layers` doesn't read the
  sender's parameters while the server's word on what to send is being set. libwebrtc takes only
  what came of the latest read, so a look in between had it refused (`transaction_id doesn't
  match`), and the server says it once: a share that was opened never came, or one that everyone
  closed was still sent. We look all the time (`crates/media-livekit/src/share/resting.rs`).
  `asking_whether_a_share_is_sent_…` in `crates/media-livekit/src/call/two_shares_tests.rs`.
  Not offered yet.
- **And** there: `LocalVideoTrack::limit_to` changes the most bits and pictures a second a track
  has while it's sent; upstream sets them only as it's published. Our shares change their size on
  the way (`crates/media-livekit/src/share/sizing.rs`). Not offered yet.
- `Cargo.toml`: upstream's own warnings allowed.
- **Updating**: with the two above, step by step. Drop the copy once a release has the fixes.

## deep_filter (libDF, DeepFilterNet's Rust library)

- **Upstream**: [Rikorose/DeepFilterNet](https://github.com/Rikorose/DeepFilterNet),
  `libDF/` at commit `7b14b895fe7fc42cab72b4a4c1e49c982bd6404b` (main, 2026-11-06;
  version 0.5.7-pre). MIT OR Apache-2.0, code and model weights alike (its README's
  "License"); both texts are here.
- **Used through** `[patch.crates-io]` in the root `Cargo.toml` (`crates/media-livekit`
  asks for `deep_filter = "=0.5.7-pre"`, which only this copy is), so workspace tools
  such as `cargo fmt --all` leave it alone. DeepFilterNet3 runs on it in
  `crates/media-livekit/src/noise/dfn3.rs`; the model is `crates/media-livekit/models/`.
- **Why a copy**: the crates.io release (0.5.6) pins tract 0.19, which has
  RUSTSEC-2026-0217 (fixed in tract 0.21.16, 0.22.2 and 0.23.1), and upstream main asks
  for tract 0.21, whose 0.21.16 and later pin `half` and `libm` older than this
  workspace locks. tract 0.22 has neither problem and needs one rename.
- **What we changed**:
  - `Cargo.toml`: trimmed to the `tract` feature (no dataset, training, binaries, WASM
    or C API, nor their dependencies); tract `^0.22.2` and ndarray `^0.16` (which tract
    0.22 uses) instead of `^0.21.4` and `^0.15`; upstream's own warnings allowed.
  - `src/tract.rs`: three lines, `m.symbol_table.sym("S")` to `m.symbols.sym("S")`
    (tract renamed the field).
  - `src/lib.rs`, `src/transforms.rs`, `src/logging.rs`: as upstream has them.
- **Checked**: DeepFilterNet3 gives the same results as with libDF 0.5.6 and tract 0.19
  on the test fixture (`crates/media-livekit/src/noise/tests.rs`: 37.1 dB of keyboard
  removed, SI-SDR 18.0 dB, both builds).
- **Updating**: copy `libDF/src/{lib,tract,transforms,logging}.rs` and the licences from
  a newer upstream commit, keep this `Cargo.toml` (compare its dependencies with
  upstream's), re-apply the `YAPP` lines if still needed, and run
  `cargo test -p yapp-media-livekit --lib noise`. Drop the copy once a crates.io
  release builds here without RUSTSEC findings.

## tract-linalg 0.22.6 (the arithmetic under tract)

- **Upstream**: [sonos/tract](https://github.com/sonos/tract), `linalg/`, as published on
  crates.io. MIT OR Apache-2.0; both texts are here.
- **Used through** `[patch.crates-io]` in the root `Cargo.toml`, by everything that runs on
  tract: DeepFilterNet3 (`crates/media-livekit/src/noise/dfn3.rs`) and the camera's effects.
- **Why a copy**: on a Mac it uses Apple's AMX unit unless the Mac is virtual. An M6 has none:
  the first AMX instruction ends the program (SIGILL), as soon as Strong noise suppression runs,
  which is the default. tract 0.23.0 asks the same question, and there's no setting
  to turn it off.
- **What we changed**:
  - `src/arm64.rs`: `has_amx` says yes only to the chips in `chip_has_amx`, M1 to M5. Every other
    one uses the NEON routines, which each Apple chip has. `apple_get_syscall` gives an empty
    name if the system doesn't say, where upstream ends the thread; and both are `pub`, for our
    tests (`crates/media-livekit/src/noise/tests.rs`).
  - `Cargo.toml`: upstream's own warnings allowed, and no benches. They, `Cargo.lock` and
    `Cargo.toml.orig` aren't copied.
- **Checked** on an M6 (macOS 27.3.1): the tests in `crates/media-livekit/src/noise/` and
  `camera/effects/` pass, and DeepFilterNet3 takes 0.6 ms for each 10 ms of sound (median;
  0.9 ms at the 99th percentile).
- **Updating**: copy the release `tract-onnx` asks for, and re-apply the `YAPP` lines. Drop the
  copy once upstream asks the Mac what it has.
