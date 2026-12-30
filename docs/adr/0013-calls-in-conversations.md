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
- A call in progress outlives a restart of the server (changed 2026-12-22; it used to end
  there). See "Calls outlive a restart" below.
- Those in a call learn who declined as it happens; it isn't repeated on reconnecting,
  nor to someone who joins later. client-core keeps it per call (`declined_in`,
  `ClientEvent::DeclinesChanged`) while you're in it: it goes when you leave, when the
  call ends, and when the connection drops. Like typing, it leaves out people you
  blocked. The stage says "Bob declined", "Bob and Carol declined".
- The ring sound and OS notifications are the app's (later). The 30 s ring timeout and
  the rate limit are `Config` fields (`ring_timeout`, `calls_per_user`).

## Ringing one person again (2026-12-29, #60)

Someone who didn't answer could only be rung by hanging up and calling again, which ends the
call for whoever is alone in it and rings everybody. `calls.again.v1` rings one person of the
call that goes on: `POST /v1/channels/{id}/call/ring/{user_id}`.

- **Who may.** Anyone in the call, not only whoever started it: they're all waiting. The ring
  is from the one who asked, and it's a `call.ringing` like the first, with a time of its own,
  for 30 s on every device of the person rung. So older apps ring too, and what keeps a ring
  quiet for someone (Do Not Disturb, Focus) does so in their app as for any other. It ends as
  any ring does, and when the one who asked leaves.
- **What the others see.** `call.rung { channel_id, user_id, rest_s }` goes to the people in the
  call, as `call.declined` does: the tile says Ringing. Apps that don't know it show what they
  showed.
- **Peace in between.** Nobody is rung again until 10 s after the call's own ring if nobody
  answered it, 1 minute after the second ring in a row, and 5 minutes after each one from then on
  (founder, 2026-12-30): three rings without an answer are an answer too. It's 10 s after they
  left the call, which also starts the count anew, and 5 minutes after they declined. This is the
  call's, so several people can't take turns at it, and the server keeps it under the hub's lock;
  `429` with the limit `rings` says how long, and `rest_s` in `call.rung` how long it will be
  once that ring is over, so that apps needn't count. A decline answers the question, and "no
  answer" may be a phone in another room, hence the difference. Whoever declined can still join
  while the call goes on.
- **It counts as starting a call** toward the same 5 in 5 minutes of whoever asks, so there's
  no more ringing than before, only more to the point. A ring turned down costs nothing. When
  the person rung picks up, the call's start is taken back as before and the rings aren't.
- **Whoever may not be rung looks the same.** For someone with a block between them and the
  one who asks, or whom the conversation still waits on (a message request), nothing rings,
  and everything else happens: `204`, `call.rung`, the count and the peace after it. A ring a
  block ends doesn't change how long they're left in peace, which would tell of it. Blocks are
  read again before the ring sounds, as for a call's start.
- **Not covered.** Hanging up and calling again is a new call and rings everyone at once, also
  someone who declined, within the 5 in 5 minutes. *Look again* if people do that to get
  round the 5 minutes: the peace would then have to outlive the call.
- An older server isn't asked: the app offers it only with the feature.

**Where someone is who doesn't come.** Once it no longer rings them, their tile says Offline or
In another call instead of No answer or Not in the call. The app puts that together from what it
shows of them anyway (`ClientHandle::elsewhere`): their status as it's sent to you, and the seats
in rooms you can read. The server isn't asked and tells nothing new, so there's nothing to keep
in step: someone invisible, or with a block between you, is Offline as in every list; a call you
can't see isn't mentioned; which call it is, or with whom, isn't said even where you see it. While
the app has lost the server it says nothing, as everyone would seem to be offline. While it rings
them the tile says only that, whatever they show: the ring goes out all the same.

Considered: only the caller may ring again (the one still waiting is often not the one who
started); ringing everyone who isn't there (it's one person you miss); telling the one who
asks that it didn't ring (it would tell of a block); the server saying why nobody answered (it
would need its own rules for who may know what, next to presence's).

## Calls outlive a restart (2026-12-22)

The media server is its own process: when YAPP's server restarts, the call itself goes on.
Until now the new server knew of no seats and took everyone out at once.

- **The moment.** For 20 s after a start (`voice_reclaim`, `voice::restart::MOMENT`) the
  server takes nobody out for having no seat. An app that comes back with its call still up
  asks for its seat: `PUT /v1/channels/{id}/voice/reclaim` (`voice.reclaim.v1`). It knows of
  the restart from `run` in `ready`, a random name for each run of the server. 20 s is an
  app's slowest way back: in a call it waits at most 3 s between tries (ADR-0005), one try
  may hang for 10 s, and it signs in and asks. Then the usual check of rooms against seats
  begins, and takes out whoever hasn't asked. The 20 s are per start: a server that keeps
  crashing begins them again each time, and that check waits as long.
- **Who gets it.** Someone the media server has in that room now, who may join it now, and
  who sits nowhere else. Everything is read afresh, as on joining; if the second reading
  fails they're held to the first, so a database that stumbles ends no call. Whoever was
  disconnected or moved away isn't in the room any more: the server carries such changes
  out before it stops, for at most 5 s. Until someone has their seat back, moderators can't
  disconnect or move them; a time-out, a ban or removing them works within seconds. During
  the moment too, every 2 s, people in rooms without a seat are held to what they may do:
  out if they may not join, have sat down in another room since, send a track that isn't
  what it says, have no device signed in any more, or had one signed out since the start. The
  media server knows the person and not the device, so that last one ends the call of a
  device that stays signed in too, if it isn't back yet: rare, and one press to join again.
  Whoever stays is without microphone, camera or share if they may not use them, and without
  data, which is for terminals. That only ever takes away. Once they have their seat, their app is always told their rights
  and the media server holds them to exactly those, so a time-out or a mute that ended
  around the restart is over.
- **An answer that comes late.** An app that got no answer in time asks again, or its person
  leaves; the first request still runs to its end here. So each takes a turn as it comes in,
  and gives no seat if theirs was settled since: they sat down, had it back by a later one,
  left, or were taken out. The app doesn't rely on that: out of the call, a seat in the room
  it asked for opens nothing and is given up, however often one comes.
- **Not there yet.** The media server may have restarted too (both run on one machine), and
  a call finds its way back to it by itself. Someone who may take a seat but isn't in the
  room is answered `503`, and their app asks again, for as long as its call goes on and the
  moment lasts. A `404` or `403` is final. After anything else, `400` and `429` included,
  the app asks again. Someone who joined meanwhile may have the last place in a room with a
  limit, and then whoever comes back late is out. Asking is limited to 60 times a minute per
  person, several times what an app does.
- **What a restart keeps.** In the database: time-outs, mutes for everyone, lockdowns,
  bans, being kept out of a channel, roles, membership, private channels, blocks. Someone
  kept out meanwhile is out for good, and so is someone who lost the role that let them join.
  Whoever lost any other role has their seat back, held to what they may do without it. Lost: seats, whether someone is muted or
  deafened, that they share or have a camera on, rings, rate limits, and which passes still
  out say more than their holder may do. The app says the first ones again as it returns;
  a pass from before is treated as if it said everything, for whoever takes their seat back
  and for whoever joins afresh with their call from before still up.
- **The microphone.** The app asks with the mute and deafen it has, and the call isn't
  touched. What kept someone's sound out of the call (a mute for everyone) goes on doing so
  in the app until the server says what holds now, which it does with the seat. If the call
  stopped, or the answer is no, the app is out, says that the call
  ended because the server restarted, and joining again takes a press. A seat that comes
  after you left opens nothing, and the app gives it up.
- **A share** goes on too. The app says it with its claim, with the time it began as others
  last saw it, so whoever watches it still does. Until its sharer is back a share someone
  watches is received, silent and off screen; once they're back without it, it's over. Only the sharer's app knows whether it's
  the same share: one stopped and started again meanwhile gets a new time, and is opened
  anew. The server takes no time ahead of its own clock, and no share from someone who may
  not share.
- **A terminal** someone shares ends, and both sides are told. Who may see it is known only
  to the server, so the sharer's app stops as soon as it's gone, and viewers' screens are
  cleared: the rule for any lost connection (T91), which going on through a restart would
  have to break. The call goes on, the media server takes back the right to send, and
  sharing again is the person's to do.
- **A direct connection** between two people (`calls.direct.v1`) goes on while the server is
  away. It ends as either has their seat back, on the media server's copy, and is offered anew
  once both have: only the server can say that it still may be.
- **Side talk** ends (`voice.aside.v1`, T99): who may hear it was on the seat. The second
  microphone track may stay up through the moment, as an honest app had it when the server
  stopped. Once the app's part is built, no listener's app plays it until its speaker has
  chosen again. After the moment the usual checks take out whoever keeps one they haven't
  said.
- **Temporary rooms.** None ends while people may be on their way back; then an empty one
  has the whole wait again.
- **Trying out a role** refuses what you press, not this: the app asks for the seat all the
  same, and says that a camera or share of yours is still on, as after any lost connection.
- **Conversations.** A call someone had answered is kept over a graceful stop
  (`calls_kept`) and goes on as the same call, with one record from its real start; nobody
  is rung again. Past the moment it's no longer kept, so a crash later doesn't record it
  with the length it had at the restart. During the moment it goes on with nobody in it, so
  the first one back who hangs up ends it for nobody else. If nobody else asks for a seat,
  it ended then; if nobody asked at all, when the server stopped. One kept more than a day
  ago, from a restored backup say, is recorded at once and waited for by nobody.
  An unanswered one ends as "Missed call": its rings are gone.
- **Stopping.** The server now also stops gracefully on SIGTERM, which is what systemd and
  Docker send. Requests are drained first, for at most 10 s; then seat changes are carried
  out and calls dealt with, side by side, for at most 5 s. So stopping takes 15 s at most, and
  whatever stops the server must allow for that (Docker's own limit is 10 s).
- **Alone in a call** you leave it by yourself after a while. Whoever is back first isn't
  alone: that clock stands still while others may be on their way back.
- **Two devices:** the seat is the device's that sat down last. One that joins after the
  restart keeps it, and the other hangs up without a word about a lost call. **An older
  app** doesn't ask: it hears that it has no seat, hangs up, and is taken out when the
  moment is over. **An older server** names no `run`: the app is out as before.
- **What still ends calls:** a crash loses conversations' calls and their records (voice
  rooms can be returned to), and so does an outage longer than the media server keeps the
  call or the moment allows.

Considered: keeping the seats in the database. It would bring back people who left
meanwhile, and the app has to say anyway how it's muted now; the media server knows who is
really there.

## A join that comes through late (2026-12-24)

An app waits 10 s for the answer to a join and then says it couldn't join. The server may
have given the seat all the same: the answer was lost with the network, or is late.

- **Nothing opens by itself after "couldn't join".** Out of a call, only a seat in the room
  its person asked for, with that join on its way or answered, puts the app in one. This
  also covers a seat from before a crash, one moved elsewhere before the app heard of it,
  and a request that comes through after its person has been in another room.
- **It's given back,** again and again until the server has it, so that nobody goes on
  seeing them in the room: for 5 minutes after a join without an answer. A seat with no such
  reason is left alone; it may be the other copy's of the app on that computer. Leaving ends
  a person's seat on whichever device has it, so the app gives back only what this
  connection says is still its own, and waits a quarter of a second first: what the server
  said while the network was stuck comes all at once.
- **The other device's seat is always heard,** and can be muted from here, also in a room
  this one couldn't join, and once it has taken a call over from this one.
- **Pressing counts.** Joining again, there or elsewhere, ends that; the older join gives no
  seat any more (it took its turn earlier, as when a seat is asked back), and starts no call.
- **In time without the answer.** If the seat's word came before the app gave up, it's in,
  and doesn't say otherwise; the call fetches its own pass.
- **From another call** its person can't stay where they were, since the server has moved
  them: they're in the room they asked for, muted. Already on their way to a third room,
  they only pass through: the microphone stays closed until they're there, and is then as
  they had it. Not getting there, they're muted where they are.
- *Weak spot:* leaving isn't bound to a device, so a seat taken on another device in the
  very moment this one gives its own back ends too. *Look again* if leaving gets to name the
  device.
