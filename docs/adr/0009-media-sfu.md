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
  server names the next second, and dates a pass it makes in what's left of this one from
  then (LiveKit takes one dated a few seconds ahead). A removal can meet someone in the
  moment they leave by themselves: LiveKit then finds nobody to tell, and tells whoever is
  there under that name one to three seconds later, who may be the same person back
  again. So the server hangs up after 300 ms, which stops that, and asks anew; a pass asked
  for meanwhile waits for it. An app whose pass is refused all the same asks for another at
  once, the first time. So whoever stays connected
  is left alone, and once they're gone or connect anew their older tokens are voided.
- Data messages in a room are for shared terminals only (`terminal.v1`, T91). No token
  allows them. The app server lets one person send them while they share, by the same
  `UpdateParticipant`, always with the full set: LiveKit switches off what is left out.
  It counts as shared only once LiveKit has said yes. The sharer addresses each message to
  those the app server lists, and LiveKit hands it to nobody else.
- Reactions thrown at a tile (`voice.react.v1`, #739) go through the app server, not as data
  messages: `POST /v1/voice/reaction`, passed on as `voice.reaction` to the devices in the
  call. So five a second each, blocks, time-outs and mutes by staff hold whatever app is used,
  nobody needs the right to send data for it, and it works the same in a direct call. The price
  is a request for each. *Look again* if something is to follow a pointer as it moves: that is
  too much for a request each time.
- Side talk (`voice.aside.v1`, T99) is a second microphone track, closed by LiveKit's track
  permissions to all but a few. Only the speaker's app sets that list, and LiveKit's API
  doesn't show it, so the app server can't check it. The server says who may be on it and
  tells everyone in the call who is, and whoever publishes such a track without the server
  being told is taken out. A listener's app plays one only if the server names its person. A changed app can also keep its usual microphone
  to a few, now as before, and nothing here notices.
  The rights are LiveKit's for microphones: taken away, both tracks go.
- The app opens signalling's connection itself and hands it to the SDK
  (`livekit_net::set_ws_client`, `media-livekit/src/signalling.rs`): it checks certificates
  as the rest of the app does (ADR-0006), and it can be opened on the click, while the seat
  is being asked for. The SDK's own reads the system's certificates anew for each
  connection (docs/benchmarks/voice.md, T115). It stays in use where a proxy is named in
  the environment. The web request by which the SDK asks why a call was refused is ours too
  (`set_http_client`). An SDK update must be checked against the list at the top of that file.
- Transport encryption (DTLS-SRTP) is not E2EE, and we will not describe it as such.
- No recording by default.
- **str0m** (MIT OR Apache-2.0, sans-IO) is a research track for a custom Rust SFU,
  benchmarked separately. It is never a launch dependency. What it could achieve, the
  phases and how it would be compared: [docs/research/own-sfu.md](../research/own-sfu.md).
- Screen share (M2b) reuses this stack, with native capture per the brief §15.1.

## Why not decide now

M0 has no media. Deciding without a device-handling spike on all three platforms would
violate "no claims without evidence".
