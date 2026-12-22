# ADR-0015: Threads

- Status: accepted (founder, 2026-12-15: the threads plan and its open questions)
- Date: 2026-12-15
- Deciders: founder, founding engineer

## Context

Any message in a channel or conversation should be able to start a thread, where people
answer under it without filling the channel (issue #64, AGENT.md §5–6). Everything a
channel message can do should work in a thread, it should work offline from the cache and
outbox, and older apps must keep working. The full design and its slices are in
[docs/plans/2026-12-15-threads.md](../plans/2026-12-15-threads.md); this records the
decisions that are hard to change later.

What it builds on: one `messages` table with a gap-free per-channel `seq` (ADR-0004), whose
holes clients backfill; edits, deletes and reactions taking the channel's next `last_rev`
and replayed on reconnect; feature negotiation in `hello`/`ready` with per-connection
filtering in the hub, and clients that ignore unknown frame types (ADR-0007). HTTP had no
feature negotiation.

## Decision

### Data model

1. **A thread reply is a row in `messages`** (`thread_root`, `thread_seq`), so reactions,
   attachments, edits, deletes, pins, saves, search and quotes work on it unchanged. No
   nesting: a root is never itself a thread reply, and a call's record can't be a root.
2. **A thread has its own gap-free sequence** (`thread_seq`, from 1 per root, unique per
   root). A reply only in the thread has **no channel seq**: `seq` is nullable, with
   `CHECK (seq IS NOT NULL OR thread_root IS NOT NULL)` and `thread_seq` present exactly
   when `thread_root` is. The channel's seqs stay gap-free, hole detection is unchanged,
   and every `seq > $n` filter skips thread replies. Queries that order by `seq` without
   such a filter must say `seq IS NOT NULL` (Postgres puts NULLs first in `DESC`). The
   unique index on `(thread_root, thread_seq)` is partial (`WHERE thread_root IS NOT
   NULL`), on the server and in the cache: channel messages, nearly every row, stay out of
   it, and it still serves thread pages and the cascade when a root goes.
3. **A `threads` table holds each root's summary** (`last_seq`, `reply_count` of replies
   not deleted, `last_reply_at`, the last three distinct repliers newest first, `rev`), so
   a reply doesn't rewrite its root's row and every index on `messages`. Deleting a reply
   lowers `reply_count` in the same transaction and keeps `last_seq`, the thread's cursor;
   `repliers` stays as it was. A post reads the new summary inside its transaction, so a
   reply that committed is never reported as failed.
4. **Writes keep ADR-0004's lock.** A reply locks the channel row as every post does, takes
   its thread's `last_seq + 1`, and its summary takes the channel's next `last_rev`.
   Idempotency stays `(author, client_message_id)`; a key replayed into another channel,
   another thread, or between a thread and the channel is refused. A reply **also sent to
   the channel** (slice 5) is one row that takes the channel's next seq as well as its
   thread seq, so it shows in both; replaying its key without the flag is refused too.
5. **Permissions are the channel's**: replying needs `can_post`, reading needs `can_read`,
   blocks apply as for posts, a thread you can't read is `not_found`.
6. **Quotes stay in their timeline.** A reply in a thread quotes its root or a reply in that
   thread. A channel message can quote only a channel message, since a quote of a
   thread-only reply would reach older apps without a seq. A reply also sent to the
   channel is in the channel, so it follows the channel's rule.
7. **A deleted root keeps its thread**, open to replies.

### Wire (ADR-0007): a feature, `threads.v1`, no protocol bump

8. **Thread-only replies travel only in new frames, and only to `threads.v1` peers**:
   `thread.reply { message }`, `thread.reply_updated { message }` (an edit, delete or the
   reconnect replay of one), and `thread.updated { thread }` (a summary). The hub filters
   by connection (`Audience::Threads`), and an older app would ignore those frame types
   anyway. A reaction on a thread-only reply goes only to `threads.v1` connections too.
9. **`MessageDto.seq` becomes optional**, and `MessageDto` gains `thread_root`,
   `thread_seq` and, on roots in history and thread pages, `thread: ThreadDto`. `ReplyRef`
   gains `thread_seq`, and its `seq` is optional. A message with a seq encodes exactly as
   before, so older apps read every message they're sent.
10. **HTTP learns the feature from a header.** Clients send `Yapp-Features: threads.v1` on
    every request. Search, pins and saved include thread-only replies only for such
    requests. New endpoints (only new apps call them):
    `POST /v1/channels/{id}/messages` with `thread_root` and `also_in_channel` (an older
    server refuses the fields with `invalid_request`, so apps offer "Also send" only when
    `ready.features` has `threads.also.v1`, and send the field only when it's true; an
    also-sent reply goes out as `message.created`, so older apps see it, followed by
    `thread.updated`) and
    `GET /v1/channels/{id}/threads/{root}/messages?before_seq|after_seq&limit`, which
    answers `ThreadPageResponse { root, messages, has_more }`, ascending by `thread_seq`.
    The plan also listed a separate `thread` field there; it is left out because `root`
    carries the summary already.
11. **A new app on an older server** shows no "Reply in thread" unless `ready.features` has
    `threads.v1`.

### Client

12. **One timeline type.** `TimelineView` over `Timeline::{Channel, Thread}` keys sent rows
    by `seq` or `thread_seq`, with local (unsent) rows after them.
13. **"Local" means `state <> 'sent'`, not `seq IS NULL`**, in the cache's views, its partial
    index and its purge; otherwise every sent thread reply would look pending in its
    channel and survive a purge. The outbox is FIFO per timeline (channel, thread), so a
    stuck thread reply never holds up the channel.
14. **The cache holds threads from v18** (after v17's live-rows index): `thread_root` and
    `thread_seq` on messages, a `threads` table of summaries (newest `rev` wins), and
    `thread_root` on the outbox. Until the slices that show them in place (6 and 7), local
    search and Your mentions leave thread replies out, and the desktop skips server
    search, pin and saved hits without a seq rather than open them wrongly.

### Desktop

15. **A composer is a `ComposerState`** (its input, the message it quotes, its `@name` and
    `:shortcode` suggestions), named by `ComposeTarget::{Channel, Thread}`; the code that
    drives suggestions, quotes and Escape takes the target. Files, the draft GIF, edits
    and drafts stay the channel composer's until the thread composer gets them (slice 4),
    so this slice moves only what both composers use. From slice 4 the thread's composer
    is the channel's component (`render_composer(target)`, its tool row included), with
    its own files and GIF (keyed by timeline) and a draft parked when the thread closes;
    stickers, Send later and silently, and apps' commands stay the channel's.
16. **"Also send to #channel"** sits under the thread's composer, unchecked each time the
    thread opens and after each send, and isn't offered while the reply quotes one only
    in the thread. Such a reply shows "Replied in a thread" in the channel, which opens
    the thread at it. The cache (v24) marks a pending one `also_in_channel`, so it shows
    in both timelines before it's sent, and the outbox sends it only when it's first in
    both its channel's queue and its thread's, so neither timeline's order changes.
17. **Threads by keyboard** (pulled forward from slice 8): ⌘J offers "Reply in thread to
    the last message" (also ⇧⌘T, Ctrl+Shift+T elsewhere) and "Open the latest thread"
    (the one replied to last here); `t` starts one on the message whose bar shows; and
    the summary line is a button ("3 replies, last from Carol 2 minutes ago, open
    thread", in words for a screen reader) that Tab reaches and Enter or Space opens.
    Slice 8: the panel is a region named for its root ("Thread: Bob, lunch?"), "Also
    send" is a checkbox reporting its state (`ui::check_box::check_row`), and closing a
    thread returns focus to the summary under its root (scrolled into view), or to the
    channel's composer when the channel doesn't hold that row. Acting on any message by
    keyboard (not only the last) is keyboard row navigation, #238.
18. **Rows render from either list**: `render_row(pane, ix)`. In the thread, rows offer
    quoting only for now; the channel's rows gain "Reply in thread" and the summary line.
    Since 2026-12-22 there is one Reply, and the bar over the composer says where it
    goes, "Here" or "In a thread", and flips it (⇧⌘T too) with the text kept. A message
    that has a thread starts on "In a thread". The reply sent there opens the thread
    beside, and the caret stays in the channel. `t` opens a message's thread as before
    (`apps/desktop-gpui/src/reply_place.rs`).
19. **The thread panel takes the details panel's place** while open and closes when you
    switch channels or press Escape with nothing else open.

## Alternatives considered

- **Thread replies with channel seqs, hidden by a flag.** Every channel query, unread
  count and hole check would need the flag, and an older app would see the replies (or
  holes). Lost to a nullable seq, which most queries skip for free.
- **A separate table for thread replies.** Reactions, files, edits, pins, saves and search
  would each need a second path. Lost to one table.
- **The summary on the root's row.** Each reply would rewrite the root and its index
  entries, the full-text one included. Lost to a `threads` table.
- **A plain-text stand-in in the channel for older apps.** It would fill the channel,
  which threads exist to avoid (founder, 2026-12-15).

## Consequences

- Older apps don't see thread-only replies and show roots without a count, by design.
- Any new server query that orders or pages by `seq` must leave thread replies out
  explicitly; any client code must not read "no seq" as "not sent".
- Every reply takes a second row lock (its summary) on top of the channel's. Measure with
  the server load tool if busy threads show up.
- On resume the server replays the summaries changed since the channel's revision cursor,
  after the message changes and before `channel.revised`, to `threads.v1` connections
  only (slice 3). More than `replay_reset_threshold` of them reset the channel instead,
  as a long message gap does, and a reset channel gets none: its newest page carries the
  summaries in it, and older roots get theirs when their thread is opened.
- A summary counting more replies than the cache holds is a hole at the thread's end
  (`threads.contiguous_seq`, cache v19). It is filled when the thread is opened, and soon
  after for the thread shown and the threads you're in (you wrote the root or a reply;
  following comes with slice 6). Those are queued when their summary arrives and when a
  connection starts, not scanned for; the hole filler takes a few per tick, the shown
  one first, and backs off from failures. Others stay behind until opened.
- Following (slice 6) is one row per person and thread on the server (`thread_follows`:
  `following`, `read_seq`, `unfollowed`). Replying or being mentioned by someone who can
  read the channel follows you, and so does a reply under your own message unless you
  unfollowed (an Unfollow sticks until you reply or are mentioned again). Threads from
  before this were backfilled (migration 0040): their root's author and repliers follow
  them, read up to where they stood. Read marks move forward only and never
  past `last_seq`; reading doesn't follow. Changes go as `thread.state` to your own
  connections that negotiated `threads.follow.v1`, and `GET /v1/account/threads` lists the threads you follow
  in channels you can read (the newest 200 by activity), each root with its summary and
  your read mark. A server with all this says `threads.follow.v1` in `ready.features`;
  apps call the new endpoints only then. Apps keep a copy (cache v25 `thread_follows`),
  kept by `thread.state` and the list fetched on connecting, and count a followed
  thread's unread from the replies they hold: others' replies after the mark. A thread
  reply never changes its channel's unread. Opening a thread reads it on every device;
  unfollowed threads never badge or sound, and a followed thread's reply sounds by its
  channel's rules.
- A deleted root with replies stays in the channel view (slice 7): the cache shows a
  deleted row only while its thread has replies, as "Message deleted" with its summary
  line, and an edit or delete of a root answers and goes out with its summary. Local
  and server search find thread-only replies, marked "in a thread", and open them in
  their thread; a moderator's delete of a reply is audited as "#channel, in a thread".
