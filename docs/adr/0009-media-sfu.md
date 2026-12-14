# ADR-0009: Voice and media stack

- Status: accepted (founder, 2026-12-14, after the media stack spike:
  [docs/research/livekit-spike.md](../research/livekit-spike.md)). LiveKit for M2a and
  M2b; our own SFU on str0m stays a research track
  ([docs/research/own-sfu.md](../research/own-sfu.md)). Carried open: echo cancellation
  quality on a real microphone, and per-person volume (not in the SDK).
- Date: 2026-12-13

## Direction

- Use a mature WebRTC SFU. **LiveKit** (server Apache-2.0; `livekit` Rust SDK 0.13,
  Apache-2.0, wraps libwebrtc) is the lead candidate. Before M2a, validate: native device
  handling and AEC/NS/AGC on all three OSes, binary size impact, build reproducibility
  of libwebrtc, packaging, and licensing of bundled codecs.
- The media service is a separate process from `yapp-server`. The app server mints
  short-lived, room-scoped tokens only after authorization. Revoking a membership
  disconnects the affected participants.
- Transport encryption (DTLS-SRTP) is not E2EE, and we will not describe it as such.
- No recording by default.
- **str0m** (MIT OR Apache-2.0, sans-IO) is a research track for a custom Rust SFU,
  benchmarked separately. It is never a launch dependency. What it could achieve, the
  phases and how it would be compared: [docs/research/own-sfu.md](../research/own-sfu.md).
- Screen share (M2b) reuses this stack, with native capture per the brief §15.1.

## Why not decide now

M0 has no media. Deciding without a device-handling spike on all three platforms would
violate "no claims without evidence".
