# third_party

Copies of other people's crates that we build with changes. Each is the crates.io
release, committed verbatim first, then patched in a separate commit, so
`git log -p -- third_party/<crate>` shows exactly what we changed. They are outside the
Cargo workspace (`exclude` in the root `Cargo.toml`): not ours to lint or format.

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
  swapping and clearing are safe while audio runs; a replaced processor is dropped on
  the caller's thread, never the capture thread. A panic in the processor is caught and
  the audio then passes unprocessed (a panic must not unwind into C++).
- `peer_connection_factory.{h,cpp,rs}`: the factory registers a slot as its audio
  processing's capture post-processor, and returns it (`capture_processor()`).
- `apm.{h,cpp,rs}`: the standalone `AudioProcessingModule` gets a slot too, so the hook
  can be tested without opening a microphone (`crates/media-livekit/tests/capture_hook.rs`).
- `audio_track.{h,cpp,rs}`: `AudioTrack::set_audio_processing_options`, calling
  libwebrtc's `SetAudioProcessingOptions` with the existing `AudioSourceOptions`.
- `build.rs`, `lib.rs`: the new files.

libwebrtc (safe Rust API):
- `native::capture_processing`: `CaptureProcessor` (the trait) and
  `CapturePostProcessor` (a slot: `set`, `clear`).
- `PeerConnectionFactoryExt::capture_post_processor()` and
  `AudioProcessingModule::capture_post_processor()`.
- `RtcAudioTrack::set_audio_processing_options(AudioSourceOptions)`.

Nothing changes for code that doesn't use these: an empty slot leaves audio as it is.

A fix to upstream code, to offer to LiveKit as its own PR:
- `src/vaapi/h264_encoder_impl.cpp` and `src/nvidia/h264_encoder_impl.cpp` read the
  remote SDP's `profile-level-id` with `parameters.at(...)`, which throws (and, uncaught,
  crashes the app) when a peer's SDP leaves it out. Both now use
  `webrtc::ParseSdpForH264ProfileLevelId`, which applies RFC 6184's default (as
  `src/jetson/h264_encoder_impl.cpp` already does with `find`). Linux only (VA-API,
  CUDA): not compiled on macOS, so not built here; CI's Linux job compiles the VA-API
  one when libva is installed. No other encoder or decoder in the crate uses `.at()` on
  SDP parameters.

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
   `AudioTrackInterface::SetAudioProcessingOptions` still exist in the new libwebrtc's
   headers (`.libwebrtc/<tag>/include/`), then run
   `cargo test -p yapp-media-livekit --test capture_hook` and the noise tests.

### Platforms

The C++ is portable (standard library and libwebrtc headers only). Built and tested on
macOS arm64. Windows and Linux build it the same way (webrtc-sys's own `build.rs`) but
were not built for this change; CI's Windows and Linux jobs are the first check there.
