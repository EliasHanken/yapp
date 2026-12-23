# ADR-0013: Calls in direct messages and groups

- Status: proposed
- Date: 2026-12-15
- Deciders: founder (pending), founding engineer

## Context

M2a slice 8 (docs/plans/2026-12-14-m2a.md): a call button in a direct or group
conversation starts a call there; everyone else in it is rung on every device for 30 s;
accepting joins (moving you out of a voice channel); declining stops the ring on all your
devices; anyone in the conversation can join while it goes on; it ends when the last
person leaves; the conversation records it ("Call, 12 min" or "Missed call"); blocked
people can't ring you; rings are rate-limited.

Voice channels already have what a call needs (slices 1–3b): one seat per account, held
through a dropped connection, moved between devices, lost with access; short-lived media
passes for one room; removal from the media room when a seat ends, plus a 15 s sweep; and
the client's call engine, which follows the seat on this device. A conversation is a
channel (`kind = 'direct'`) whose people are fixed (another set of people is another
conversation).

## Decision

**A conversation's call is its voice room.** `PUT /v1/channels/{id}/voice` on a
conversation joins its call, or starts it when nobody is in it. Seats, passes, removal,
the sweep, revocation and the client call engine apply unchanged; the media room is named
by the conversation's id. `voice.joined`/`voice.left`/`voice.snapshot` go to the
conversation's people as for any channel they can read, so "who's in the call" is the
voice state of that channel. The call itself (who started it, when, whether anyone
answered, whom it rings) lives in the gateway hub beside the seats, decided under the
same lock, and is not stored while it goes on.

**Ringing (`calls.v1`).** New gateway frames, sent only to connections that negotiate the
`calls.v1` feature, and only to the person rung (every connection of theirs):

- `call.rings { rings: [RingDto] }`: once after the voice seat, the calls ringing you now;
- `call.ringing RingDto`: a call started ringing you; `RingDto { channel_id, from, since }`;
- `call.ring_ended { channel_id, reason }`: it stopped. `reason` is `answered_here` (you
  joined from this device), `answered_elsewhere` (another of yours), `declined`,
  `timed_out` (30 s), `caller_left`, `ended` (the call ended otherwise, or you can no longer
  be in it), and unknown values read as `unknown`.
- `call.declined { channel_id, user_id }`: someone the call rang declined it. Sent to the
  people in the call (every `calls.v1` connection of theirs), not to the one who
  declined, nor to others still rung. Added to `calls.v1` after it shipped, as
  `voice.seat` was to `voice.v1`: apps ignore frame types they don't know (ADR-0007), so
  older ones simply don't show it; no new capability is needed.

Starting a call rings the conversation's other people, less anyone with a block between
them and the caller (either way) and anyone already in the room. Only starting rings;
joining a call that's going on doesn't ring again. A join is "start or answer", decided
under the hub's lock: answering a call that ended a moment ago starts a new one (that's
what pressing the button means). The ring UI should show who is already in the call
(`voice_in` of the conversation), so an incoming card for a group says who's talking.

In a group, a block only stops ringing: someone you blocked isn't rung by your call and
doesn't ring you, but can still join a group call you're in, and be heard, just as their
messages still reach a group you share (M1 slice 9: blocks act on one-to-one
conversations; groups are moderated by their people leaving). The app mutes
them and hides their camera for you alone
([plan](../plans/2026-12-22-person-volume.md)). A ring stops when you join the call
(on any device), decline, it times out, the caller leaves the call (even if others stay),
the call ends, you block the caller or they you, or you lose the conversation.

`POST /v1/channels/{id}/call/decline` stops the ring on all your devices and tells the
people in the call (`call.declined`); declining a call that doesn't ring you is a no-op
(204) and tells nobody; a conversation you aren't in is 404, like any channel you can't
read.

**The record.** When the last seat in a conversation's room ends, the server appends one
message to the conversation: authored by whoever started the call, with a new `call`
field (`CallRecordDto { started_at, ended_at, missed }`; `missed` when nobody else joined)
and a `body` that summarises it in plain words ("Missed call", "Call, 45 s",
"Call, 12 min", "Call, 1 h 5 min"). It takes the next seq and goes out as
`message.created` like any message, so unread counts, resume and history need nothing new.

- Apps that don't know `call` show the body as an ordinary message, which reads sensibly.
- Only the server sets `call`: the post request has no such field (and refuses unknown
  ones), and `messages.call` is written only by the recorder.
- A record can't be edited or deleted (400), by its author or anyone.
- Search skips it on the server (`m.call IS NULL`) and in the client's cache; its body is
  fixed text without `@`, so it never mentions anyone.
- The call's duration is from its start until the last person left, ringing included.

**Limits and access.**

- Only the conversation's people can start, join, decline or be rung (the readable-channel
  rule; anyone else gets 404). A one-to-one conversation with a block either way can't
  have a call (403, as messages are refused); in a group the blocked are just not rung.
- Starting calls is limited per user: 5 in 5 minutes (`RateLimitKind::Calls`), counted
  only when a join really starts a call (decided under the hub's lock, so two people
  pressing "call" together spend one start between them). A few retries of someone who doesn't pick up stay
  free; ringing someone over and over is held to one a minute after that. Joining a call
  that's going on isn't limited.
- Losing the conversation (an access recheck) takes you out of its call, as for voice
  channels, and stops its ring. Blocking someone stops rings between you and ends a call
  in your one-to-one conversation (both are taken out); a one-to-one conversation with a
  block gets no record, as it takes no messages.
- Blocks are checked before the hub takes a join and again after, and a start's rings
  are sent only once that second check passes (until then nobody hears of them, nor of
  their end). A block landing in between (when the blocking side's cleanup ran before
  the hub had the join) refuses a one-to-one join (403, the seat is given back) and drops
  rings for anyone now blocked before they sound. The blocking side commits the block,
  then looks at the hub; the join updates the hub, then looks at the blocks; so one of
  the two always sees the other. If the blocking side's cleanup fails after the block is
  saved, a call the two share ends anyway (failing closed).
- A decline is told only when it stopped a ring. Someone with a block between them and
  the caller was never rung, so their decline tells nobody, and a ring stopped by a
  block ends as `ended`, never as a decline: either way it looks like not answering, and
  the caller can't tell a block from silence. In a group, everyone in the call hears a
  decline, someone the decliner blocked included, as group messages reach them.
- Ring frames carry only the conversation's id, the caller's id and a time, and
  `call.declined` only the conversation's and the decliner's ids; they go only
  to people in the conversation. Passes stay out of logs and `Debug` as before.

## Alternatives considered

- **A separate "call" resource with its own endpoints** (`POST /calls`, `/accept`):
  duplicates seats, passes and removal for no gain; two ways into one media room.
- **Writing the record when the call starts and updating it at the end** (so it sits where
  the call began): needs edits by the server, and a restart mid-call leaves a record that
  says the call is still going forever. One message at the end is simpler and always true.
- **An empty body with only the `call` field:** older apps would show a blank message.
- **Ringing everyone again when someone joins:** noisy; the conversation's voice state
  already shows a call is going on, and anyone can join it.

## Consequences

- Clients learn of rings only with `calls.v1`; older ones still see the call as voice
  state and the record as a message.
- client-core keeps rings through a dropped connection, so a ring doesn't flicker on a
  reconnect; `call.rings` settles them (rings it lacks end as `unknown`, a different call
  in the same conversation is announced). A ring can outlive its end while the device is
  offline, until it reconnects. Declining stops the ring on this device only once the
  server has it, so all your devices agree.
- A call in progress doesn't survive a server restart (as voice seats don't). A graceful
  shutdown ends each call going on and writes its record before the server stops, as if
  everyone had left then ("Missed call" if nobody answered). That happens once the
  server has drained its requests (so none can still start or answer a call), when the
  connections are already closed: rings end without a frame, and apps learn it on
  reconnecting. It waits up to 5 s for the records, so shutdown can't hang on the
  database. A crash still loses the calls going on
  and their records; nothing half-written is left behind.
- Those in a call learn who declined as it happens; it isn't repeated on reconnecting,
  nor to someone who joins later. client-core keeps it per call (`declined_in`,
  `ClientEvent::DeclinesChanged`) while you're in it: it goes when you leave, when the
  call ends, and when the connection drops. Like typing, it leaves out people you
  blocked. The stage says "Bob declined", "Bob and Carol declined".
- The ring sound and OS notifications are the app's (later). The 30 s ring timeout and
  the rate limit are `Config` fields (`ring_timeout`, `calls_per_user`).
