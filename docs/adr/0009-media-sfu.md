# ADR-0009: Voice and media stack

- Status: accepted (founder, 2026-12-14, after the media stack spike:
  [docs/research/livekit-spike.md](../research/livekit-spike.md)). LiveKit for M2a and
  M2b; our own SFU on str0m stays a research track
  ([docs/research/own-sfu.md](../research/own-sfu.md)). Carried open: echo cancellation
  quality on a real microphone. Per-person volume isn't in the SDK; built since in our own
  playout hook ([plan](../plans/2026-12-22-person-volume.md)).
- Date: 2026-12-13

## Direction

- Use a mature WebRTC SFU. **LiveKit** (server Apache-2.0; `livekit` Rust SDK 0.13,
  Apache-2.0, wraps libwebrtc) is the lead candidate. Before M2a, validate: native device
  handling and AEC/NS/AGC on all three OSes, binary size impact, build reproducibility
  of libwebrtc, packaging, and licensing of bundled codecs.
- The media service is a separate process from `yapp-server`. The app server mints
  short-lived, room-scoped tokens only after authorization. Revoking a membership
  disconnects the affected participants.
- What someone may send while connected follows what they may do (T66). A token says it
  only as they connect, so the app server tells the media service of each change
  (LiveKit's `UpdateParticipant`) and compares both now and then. Less takes effect in
  place, and they hear on; being allowed to speak again takes a new connection, except
  for apps that publish their microphone again when told they may (`voice.host.v1`). A
  token keeps the rights it was made with, and LiveKit voids tokens only by removing
  whoever holds them (`RemoveParticipant` with `revokeTokenTs`, measured on 1.14: it works
  for someone who isn't in the room too, and covers the tokens LiveKit renewed). It counts
  in whole seconds and renews a token within moments of its holder connecting, so the
  server names the next second: whoever is let back in the same one is refused until it
  has passed, and the call gets in by itself on its next try. So whoever stays connected
  is left alone, and once they're gone or connect anew their older tokens are voided.
- Data messages in a room are for shared terminals only (`terminal.v1`, T91). No token
  allows them. The app server lets one person send them while they share, by the same
  `UpdateParticipant`, always with the full set: LiveKit switches off what is left out.
  It counts as shared only once LiveKit has said yes. The sharer addresses each message to
  those the app server lists, and LiveKit hands it to nobody else.
- Transport encryption (DTLS-SRTP) is not E2EE, and we will not describe it as such.
- No recording by default.
- **str0m** (MIT OR Apache-2.0, sans-IO) is a research track for a custom Rust SFU,
  benchmarked separately. It is never a launch dependency. What it could achieve, the
  phases and how it would be compared: [docs/research/own-sfu.md](../research/own-sfu.md).
- Screen share (M2b) reuses this stack, with native capture per the brief §15.1.

## Why not decide now

M0 has no media. Deciding without a device-handling spike on all three platforms would
violate "no claims without evidence".
