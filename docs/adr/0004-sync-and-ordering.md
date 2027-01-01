# ADR-0004: Message ordering, idempotency and sync

- Status: proposed
- Date: 2026-12-13

## Context

M0 must show that two clients exchange persisted messages, that cached history scrolls,
and that reconnecting never duplicates or loses a message. The brief requires: an ack only
after commit, idempotency keys, per-channel ordered sequence plus a resumable cursor, gap
detection, a snapshot when the cursor expires, and deduplication.

The obvious "global event log with a `bigserial` cursor" has a known flaw. Sequence values
are allocated at insert time but become visible at commit time. A reader can see event 11
before event 10 commits, advance its cursor past 10, and lose it forever.

## Decision

### Ordering

- Each channel has `channels.last_seq bigint`. Posting a message runs **one transaction**:
  1. Check that the author may post in the channel (membership join, same transaction).
  2. `SELECT ... FROM channels WHERE id = $1 FOR UPDATE`. Holding this row lock
     serializes writers per channel.
  3. Look for an existing `(author_id, client_message_id)`. If one exists, return it
     unchanged (the idempotent replay path). It can't be in flight concurrently, because
     the channel lock is held.
  4. `seq = last_seq + 1`; insert the message; update `last_seq`.
  5. Commit, and only then respond `201` (new) or `200` (replay) with the full message,
     including `seq`.
- Because the seq is assigned under the row lock and published only after commit, **seq
  order equals commit order within a channel, and seqs have no gaps.** A unique index on
  `(channel_id, seq)` and another on `(author_id, client_message_id)` back this up.
- Different channels do not contend. A hot channel limits only itself.
- There is no ordering promise across channels.

### Live delivery

- After commit, the request handler publishes `message.created` to the in-process hub.
  The hub maps `ChannelId → set of connection senders`. Each gateway connection has a
  **bounded queue of 256 frames**. If `try_send` fails because the queue is full, the
  connection is closed with `resync_required`. The client reconnects and resumes, so a
  slow consumer never blocks a writer or other readers.
- `resync_required` is the server asking for a new connection, not an outage. The client
  makes it at once, without the jitter that spreads clients after a restart, and stays
  online meanwhile: calls, unsent messages and who is typing are kept. Only if the new
  connection fails is it an outage like any other. After three in a row, each within 10 s
  of the last, it waits as after failures, so a server that keeps asking gets no tight
  loop.
- Two commits in one channel can publish out of order (seq 6 can arrive before seq 5), so
  clients order by seq, not by arrival.

### Client cursor and gaps

- For each channel, the client stores messages keyed by `(channel_id, seq)` and tracks
  **`contiguous_seq`**: the highest seq `n` such that every seq up to `n` within the
  loaded window is present. Messages above a hole are stored and displayed, but do not
  advance the cursor.
- Since seqs have no gaps, **a hole is self-describing**: a missing integer. A hole that
  remains 2 s after it appears (allowing for out-of-order publishing) triggers a backfill
  via `GET /v1/channels/{id}/messages?after_seq=…`.
- Inserts are idempotent (`INSERT OR IGNORE` on `(channel_id, seq)`), so replays,
  duplicates and HTTP-plus-gateway double delivery are harmless.

### Resume

- The gateway `hello` frame carries `resume: { channel_id: contiguous_seq, … }` for every
  channel the client knows, with cursor 0 for channels it has nothing cached for.
- The server first registers the connection with the hub, then for each channel the user
  can **currently** read: if `latest_seq - cursor ≤ 500`, it replays `seq > cursor` in
  order; otherwise it sends `channel.reset { channel_id, latest_seq }`. A cursor of 0 on a
  channel with more than one page (100 messages) also gets `channel.reset`: a fresh
  client only needs the newest page, which is cheaper over HTTP than a frame-by-frame
  replay. Channels in
  `resume` that the user can no longer read are answered with `channel.unavailable`
  (identical for "never existed" and "forbidden"). Live events may interleave with the
  replay, which is safe because clients dedupe by seq.
- On `channel.reset`, the client fetches the newest page over HTTP. Older cached messages
  stay, with a hole between them that is backfilled lazily when scrolled into. Holes are
  derivable from seqs, so no extra bookkeeping is needed.

### Outbox and retries (client)

- The outbox row and the optimistic message (state `pending`, no seq) are written in **one
  SQLite transaction** with a fresh `ClientMessageId`.
- Sends are FIFO per channel, so a user's messages keep their order. Retry policy:
  - network error, timeout, 5xx: exponential backoff starting at 500 ms, full jitter,
    capped at 30 s, retried indefinitely while the session is valid;
  - `429`: honor `Retry-After`;
  - `400`/`404`/`413`: permanent; mark `failed` and show a retry/discard action;
  - `401`: pause the outbox and surface re-authentication.
- On success (from the HTTP response or the gateway echo, whichever comes first), the
  client finds the row by `client_message_id`, assigns the server `MessageId` and `seq`,
  and marks it `sent`. Both paths are idempotent.

### Pagination and retention

- `GET /v1/channels/{id}/messages?before_seq=N&limit=L` and `?after_seq=N&limit=L`, with
  `L ≤ 100` (default 50). Results are ascending by seq, with `has_more`.
- M0 has no edits, deletes or retention limits. Read cursors and unread counts arrive in
  M1 as `last_read_seq` per (user, channel). Edits and deletes: see the amendment below.

### Amendment (M1 slice 5, 2026-12-13): edits and deletes use a revision, not seqs

The original plan made edits and deletes channel-sequenced events. That would put events
in history pages and make "unread = latest_seq − last_read_seq" count edits, so instead:

- A message keeps its seq forever. Each edit or delete takes the channel's next
  **revision** (`channels.last_rev + 1`, under the same channel row lock as posting) and
  stores it on the message (`messages.rev`). Only the latest state is kept; a deleted
  message stays as a tombstone (empty body, `deleted: true`), so seqs never gain holes.
- Live: `message.updated { message }` carries the new state. Clients apply it only if its
  `rev` is newer than what they hold (updates can arrive out of order).
- Resume: `hello.revisions` names, per cached channel, the revision the client is caught
  up to. The server reads `last_rev`, sends every message with `rev` in
  `(cursor, last_rev]` in revision order, then `channel.revised { channel_id, rev:
  last_rev }`. A client with nothing cached gets only the marker (it fetches current
  state anyway).
- At most 500 changed messages per channel are replayed to one connection. With more to
  come, `channel.revised` carries the revision of the last one sent, and once every
  channel had its turn the server sends `resync.required` and closes (4003): the client
  reconnects and goes on from there. `channel.reset` wouldn't do, since the client keeps
  its older messages and would never learn of their edits and deletions.
- The client stores the revision cursor **only from `channel.revised`**, never from live
  updates: since a message keeps only its latest revision, revisions have no
  self-describing holes, so a live update can't prove that the ones before it arrived.
  Updates already applied may be resent after a reconnect; applying is idempotent.
- History pages and replays always carry current state, so a message first fetched after
  an edit needs no separate update.

### Permission revocation (target behaviour; implemented in M1)

When a membership is removed, the hub drops that connection's subscriptions for the
affected channels and sends `channel.unavailable`. The client then purges that channel
from its cache (quarantine: deleted locally, with a notice). We acknowledge that content
already copied or exported cannot be recalled.

## Alternatives considered

- **Global `bigserial` event cursor:** flawed under concurrent commits, as described above.
  Fixable with commit-ordered logical decoding or "safe horizon" tracking, which is more
  complexity than M0 needs. We will revisit when we need an account-level cursor
  (cross-channel notifications, DMs at scale). The likely design is a per-user inbox
  sequence assigned the same way as channel seq.
- **Timestamp ordering:** clock skew and ties make it unsafe.
- **CRDT or operational-transform chat:** unnecessary, because the server is
  authoritative for chat.

## Consequences

- Resume cost grows with the number of cached channels (the `resume` map). That is fine
  for communities of M0/M1 size. Revisit past about 1,000 channels per user.
- Every write to a channel serializes on its row lock. Hot-channel throughput is bounded
  by single-row lock turnover. The M0 server benchmark measures this explicitly.

## Amendment: read state (M1 slice 6, 2026-12-13)

- The server keeps one read mark per person per channel (`read_states`). `PUT /v1/channels/{id}/read {seq}` only moves it forward and never past the channel's newest message, so writes stay bounded by posts and need no rate limit. A move is sent as `read.updated {channel_id, seq}` to that person's own connections only.
- Marks reach clients in the channel lists (`last_read_seq` on channels and conversations), fetched on every connect, plus `read.updated` live. The cache keeps the larger of its own mark and the server's.
- A client applies a mark to its cache at once and sends it in batches (about 750 ms). If sending fails, nothing is retried in place: the next connect's channel-list refresh finds the cache ahead of the server and sends the mark again.
- Your read position is the further of the mark and your own newest message in the channel, so replying reads what came before. Every device derives this from its cache, so sending a message costs no extra request.
- Unread counts are other people's messages after the read position that aren't deleted. The cache counts at most 100 of them; history the cache never held is added by seq arithmetic. The sidebar shows "99+".

## Amendment: small changes wait too (#1249, 2027-01-02)

- A reaction is kept in the client's `waiting_changes` in one step before anything is sent,
  online or not, and goes from there. It's sent, tried again and paused by the same rules
  as the outbox.
- In a channel they go one at a time, in the order they were made. Changed again, the
  newest takes the place of the one before, at the end. Messages and reactions don't wait
  for each other: only a message the server has can be reacted to.
- Refused (`4xx`), it's forgotten, so what the server last said shows again. A channel that
  goes takes what waits in it along.
- Only what can be asked twice and happen once may wait there, since a lost answer has it
  asked again.
