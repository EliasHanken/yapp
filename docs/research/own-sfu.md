# Research track: our own SFU on str0m

- Status: idea, written down 2026-12-14. Not scheduled.
- Owner: founder's call when it starts.
- Related: [ADR-0009](../adr/0009-media-sfu.md) (media stack), AGENT.md §7 ("a custom
  Rust SFU (e.g. str0m candidate) is a separately benchmarked research track, not a
  launch dependency").

## Decision so far

**LiveKit carries voice in M2a and screen sharing in M2b** (founder, 2026-12-14). In
parallel and later, we build our own SFU in Rust on [str0m](https://github.com/algesten/str0m).
It replaces LiveKit only if it proves better on evidence: the same tests and benchmarks,
run side by side. Until then it never blocks a milestone.

## What an SFU does, and what str0m gives us

An SFU (selective forwarding unit) receives each person's audio and video once and
forwards it to everyone else in the room. It doesn't decode or mix: it decides *what* to
forward, to *whom*, and at *which quality*.

str0m is a WebRTC library in Rust (MIT OR Apache-2.0). It is **sans-IO**: it owns no
sockets, threads or clocks. We feed it packets and the time, and it tells us what to
send. It implements the WebRTC protocols: ICE, DTLS, SRTP, RTP/RTCP, SDP, data channels.
Before relying on any specific feature (bandwidth estimation, simulcast, NACK/RTX, TWCC),
R0 below checks that it's there and good enough.

What str0m does **not** give us is everything on the device: capture, echo cancellation,
noise suppression, gain, codecs. The desktop keeps libwebrtc for that (see "The client
side" below). The brief says never to reinvent codecs or cryptography, and this track
doesn't: it builds the forwarding brain, not the codecs or the crypto.

## What we could achieve that a general-purpose SFU can't easily

**1. One binary for self-hosters.** The SFU can run inside `yapp-server` or next to it
from the same release, with all media on one UDP port and a TCP/TLS fallback on 443. A
small community then runs one program and one database, not a separate media service
with its own config. This is the biggest product win.

**2. Permissions in the same place as the media.** The server that decides who may read a
channel also forwards its audio. Losing access stops your media in the same step: no
token round-trip, no removal call to another service, no 15-second sweep. The rule stays
deny by default, but enforced where the packets are.

**3. Deterministic network tests.** Because str0m is sans-IO, a whole call (server and
simulated participants) can run in one test with a simulated clock and a simulated
network: loss, delay, jitter, reordering, a link that drops for 3 s. These tests are
reproducible, fast, and run in CI on every push. Few media stacks can be tested this way,
and it fits a performance-first product: we can prove behaviour under bad networks
instead of hoping for it.

**4. Forwarding tuned to how YAPP is used.**
- *Voice first:* audio always wins bandwidth over video when a link is tight.
- *Active speaker* from the audio level each client already sends in its packets (a
  standard RTP header extension). The server knows who's talking without decoding
  anything, which drives speaking rings and "last N speakers" in big rooms.
- *Screen share over cameras:* a shared screen of text needs sharpness more than frame
  rate. The SFU can favour the share's quality layer over cameras automatically.
- *Big voice channels:* forward only the few people actually speaking, so a 50-person
  hangout costs what a 5-person one does.

**5. Quality you can see.** The SFU sees every stream's loss, jitter and bitrate. That
feeds slice 5's diagnostics with the server's view as well as the client's ("your upload
is losing packets" versus "their connection is").

**6. Real end-to-end encryption, later.** WebRTC's encryption ends at the SFU. With
insertable streams and SFrame, the media is encrypted again on the device with a key the
server never sees, so the SFU forwards packets it can't read. Owning the SFU makes this
easier to design and to verify. Like everything else, we'd claim it only with evidence
and an outside review.

**7. Performance engineering.** This is where the fun is:
- batched UDP receive and send (`recvmmsg`/`sendmmsg`, UDP GSO on Linux), and io_uring
  later;
- one worker per core with `SO_REUSEPORT`, rooms pinned to a core, no locks on the
  packet path;
- few allocations per packet, and reusable buffers.

The cost that remains is per receiver: forwarded media is re-encrypted for each person
(SRTP), so we'd measure where the time actually goes before optimising.

**8. Linking servers, later.** Several SFUs can relay rooms to each other (cascading), so
people in different regions each connect to a nearby server. This is out of scope for
now (multi-region is "Later" in the roadmap), but the design shouldn't rule it out.

## The client side

Two ways to go, decided in R0:

- **A. Speak LiveKit's protocol.** LiveKit's signalling protocol is open (Apache-2.0
  protobufs). If our SFU speaks it, the desktop keeps the LiveKit SDK unchanged and the
  server can be swapped per deployment. Lowest risk, but we'd follow their protocol's
  changes and inherit its shape.
- **B. Our own small protocol over our existing gateway.** The desktop uses str0m too,
  plus libwebrtc's audio processing (or the `webrtc-audio-processing` crate), Opus, and
  native device capture. We control both ends, and we're desktop-only (no browsers), so
  the protocol can stay small. This is more work, but it gives a leaner client.

## Phases

| Phase | Goal | Done when |
|---|---|---|
| R0 | Read str0m, run its examples, check the features we need; choose A or B | Notes and a go/no-go for R1 |
| R1 | Audio-only SFU: one room, N people, Opus forwarded, audio levels, active speaker. Deterministic test harness with a simulated network | Four simulated participants hold a call through 10 % loss in a CI test |
| R2 | Robustness: retransmission (NACK/RTX), redundant audio (RED), bandwidth estimation, joining and leaving under load | Passes the same impaired-network tests as M2a slice 6 |
| R3 | Video for screen share: simulcast and/or SVC layer selection, keyframe requests, share-over-camera priority | A 1080p share stays readable while bandwidth halves |
| R4 | Hardening: fuzzing every parser on the packet path, limits per connection and room, TURN (bundled or coturn), multi-core | Fuzzing clean for a set time; security review done |
| R5 | Side-by-side with LiveKit on one machine and one network setup | Report with numbers; founder decides whether to switch |

## How we'd compare it with LiveKit

We'd use the same harness for both, which is why M2a's tests (slice 6: headless
participants, injected loss, delay and jitter) are written against the call behaviour,
not LiveKit's internals. We'd measure:
- the delay the server adds;
- CPU per forwarded stream and the most participants per core;
- memory per room;
- recovery after a link drop;
- audio quality under loss;
- what it takes to deploy.

No claims before those numbers exist.

## Keeping the door open now

What M2a should do so this stays possible:
- All media-server specifics stay behind `apps/server/src/media.rs` (passes, removals,
  the sweep). This is already the case.
- The desktop's audio client goes behind one small interface (join, leave, mute, devices,
  stats), so a second implementation can sit beside LiveKit's.
- Multi-user tests describe call behaviour, not LiveKit APIs.

## Risks

- This is months of work to reach production quality; WebRTC has a long tail of edge
  cases (NAT traversal, odd networks, codec quirks).
- Security: the SFU faces the internet and parses untrusted packets. Hence fuzzing and a
  review before any real use (R4).
- TURN relays are needed for people on strict networks; we'd bundle one or document
  coturn.
- If we choose client option B, device handling on three OSes becomes ours.
