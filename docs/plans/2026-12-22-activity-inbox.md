# Activity: one place for what needs you

One row, **Activity**, with everything waiting for you in every workspace. You go through
it, answer from there, and it empties. It follows UX idea 5, "One Activity row instead of
four", which the founder said yes to on 2026-12-22. A design only: claims about today's
code were read at b0124956, not run.

## What a person does and sees

```text
Search         ⌘K │ Activity        [ Needs you 3 ]  [ Later 5 ]     Earlier
Activity       3  │ NEW
                  │ ● Mira mentioned you · # design, Acme · 14:02
Channels          │   Can you pick the cover before six?
  # general       │   [Reply R]  [Done E]  [Later L]  [Open ↵]
  # design        │ ● Jonas · 2 new messages
Direct messages   │ ● Ola wants to message you                       [Open]
  Jonas        2  │ ● Reminder due · Tom: send the invoice           [Done]
                  │ ● 2 open reports · Board game club               [Open]
                  │ SEEN, NOT DONE
                  │   Ida replied to you · # build, Acme · yesterday
                  │ ALSO NEW (never counted)
                  │   Release plan · 4 new replies in a thread you follow
                  │   Bob, Eve and 2 more reacted to "It's out!"  🎉 👍
```

1. The number on **Activity** counts what's new and meant for you. Click it: the page takes
   the main area, as Requests does today.
2. ↑ and ↓ move. **R** opens a reply box under the item that names where it goes ("Reply to
   Mira in # design, Acme"). Sending it finishes the item.
3. **E** finishes it without a reply, with Undo. **L** opens today's Remind me times; the
   item leaves and comes back when due. **Enter** opens the message where it was written.
4. Reading a mention in its channel takes it out of the number and moves it to **Seen, not
   done**. "Done with all seen" clears that group.
5. When nothing is left: "Nothing needs you."

**Later** holds saved messages and reminders still waiting. **Earlier** holds what you
finished, with Put back.

## Goals, limits, failure

**Goals:** two rows at the top of the sidebar instead of five; nothing meant for you is
missed after a week away; done here is done on every device.

**Left out:** a new look, push or email, filters, AI sorting, other servers, and the
one-at-a-time Catch up (idea 19), which can build on this.

**It failed if** people clear the same thing twice, ordinary channel talk gets in, or friends
still open channels one by one to be sure.

## Today, and what happens to each place

| Place | How it works now | After |
|---|---|---|
| **Your mentions** | Text search for `@you` in this device's cache (`cache/mod.rs` `mentions_in`), newest 50, no done | **Replaced** |
| **Reminders** | On the server, with due and Done (`reminders/store.rs`) | Row **goes**: due ones in Needs you, waiting ones in Later |
| **Saved messages** | On the server (`saved.rs`) | Row **goes**: in Later. Saving works as before |
| **Threads** | Follows and read marks on the server (`thread_follows.rs`) | Row **goes**: new replies show here; "All threads you follow" opens today's list |
| **Requests** row | Friend and message requests (`dm_requests.rs`) | Row **goes**, the page **stays**: you read a request there before accepting |
| **Friends** | People, and who's online | **Stays**: it's about people, not tasks |
| **Reports** | The Reports page (Run … in the workspace's menu), with a count per workspace (`client.open_reports`) | **Stays** as the place to act; Activity has one row per workspace that opens it |
| **Notifications** | Direct messages, mentions, calls, due reminders (`notifications/rules.rs`) | **Stay, unchanged**: they tap your shoulder; Activity is what's left afterwards |
| **Read marks, unread counts** | One mark per channel and thread | **Stay**: they decide what counts as seen |

**A gap this closes:** after a long absence a device fetches only a channel's newest page
(ADR-0004). An older mention is then in neither the badge nor Your mentions until you scroll
back to it. Replies to you and reactions are listed nowhere today.

## Ways to build it

| | For | Against |
|---|---|---|
| A. Work it out on the device, as Your mentions does | No server work | Misses what the device never fetched; done stays on one device |
| B. Work it out on the server when asked | Nothing stored but done | Searches all your channels' text on every open, and gets slower as history grows |
| **C. Store a pointer when it happens, only for what has no home yet** | Quick to read, same on every device, small | One more write for some messages |

**Pick: C.** The server stores mentions, replies and reactions. Requests, due reminders,
threads, unread conversations and reports already have a home, so the app adds them from
there and nothing is kept twice.

## How it works

**Data.** `inbox_items (user_id, message_id, kind, since, done_at)`, primary key
`(user_id, message_id)`, plus an index on `message_id`. `kind` is `mention`, `reply` or
`reaction`. No text is copied.

**Written** in the same transaction as the message (`messaging.rs` `post_within`), so
scheduled and released messages are covered too:

- **Mention:** each person named (at most 50, `MAX_MENTIONED`) who can read the channel.
- **Reply:** the author of the quoted message. A reply that also names you is one item.
- **Reaction** (`reactions.rs` `set`): one row per message of yours, however many react. A
  row still open isn't written again.
- **Not stored:** anything for bots, your own messages, forwarded copies (they mention
  nobody today), and mentions or replies in one-to-one conversations. There, one row per
  unread conversation says it, unless you muted it.
- An edit that adds your name adds the item; one that removes it takes an open item back.

**Done** is on the server, so it holds everywhere. Done by E, by a reply that quotes the
message, or by writing in its thread. Requests, reminders and conversations finish as they
do now: answered, cleared, read. **Seen** needs no storage: the message is at or before your
read mark. The one thing kept per device is hiding a reports row until a new report comes,
since a moderator may see a report they aren't allowed to close.

**Protocol**, feature `inbox.v1`:

- `GET /v1/inbox?before=…`: open mentions and replies, newest first, 100 a page; the newest
  20 reaction rows apart, so they can't push a mention out; the ids finished lately.
  `?done=true` is Earlier.
- `PUT /v1/inbox/done` with up to 100 message ids and `done: true` or `false`.
- `inbox.changed`, to your own devices, with no content. The app reads the list again, at
  most once a second.

Older apps notice nothing, a newer app on an older server keeps today's rows, and apps skip
kinds they don't know.

**Client-core:** `inbox/` keeps the list in the cache, so it opens at once and offline, and
one pure function merges the sources into the groups above. Done takes the red @ off the
channel's row too, so nothing is cleared twice; the channel stays unread.

**App:** `activity/` holds the page and rows; the reply box is a third `ComposeTarget`.

**Who may do what:** you see and change only your own items. Every write and every read asks
`readable_predicate!` in `authz.rs`, the rule that roles and permissions will change in one
place. Replies go through `can_post` and the peace-keeping gate like any message.

## When things change

| | What happens |
|---|---|
| Message deleted | The item goes at once and doesn't come back |
| You lose access | Hidden; back if you return before it's tidied away |
| You block someone | Their items and reactions are hidden; unblocking shows them again |
| They blocked you | Nothing changes here: a gap would give the block away |
| Sent silently | Listed, never counted |
| Thousands of old mentions | Not brought in: Activity starts from the day it arrives. Earlier links to "Older mentions on this device", today's list |
| Hundreds while you were away | More than five from one channel fold into "34 mentions in # general", with one Done. The number stops at 99+ |

## Privacy, limits and cost

- **Privacy:** nobody learns that you saw or finished something. Message requests show the
  name only; a stranger's words wait on the Requests page. Items are in your data export and
  deleted with your account. AI tools don't get this list. The threat model gains a row.
- **Abuse:** strangers can't put a mention here, since you must both be in the channel. The
  existing limits on posting and reacting bound the writes. More than three requests fold
  into one row.
- **Limits:** 500 open items a person. A daily sweep moves the oldest beyond that, and any
  past the age in question 3, to Earlier. Finished ones are deleted after 30 days.
- **Cost (estimate):** about 200 bytes an item with its indexes. 200 active people with 20 a
  day, kept 60 days, is about 50 MB. A message that names and quotes nobody costs no extra
  write. Measure on the beta server's size (2 vCPU, 4 GB) before release.
- **Offline:** the last list shows; Done and replies wait and are sent later.
- **Accessibility:** all by keyboard; letter keys work only when the list has focus. Each
  row reads as one sentence, "new" included, never by colour alone. After Done, focus moves
  to the next item.
- **Calm:** the number uses the accent colour, not red. Reactions, silent messages and
  threads others started never count.

## Slices

| | What | Test it by |
|---|---|---|
| 1 | Server: the table, writing mentions and replies, `GET`, export and account deletion | Tests for access lost, blocks, deletes, edits, one-to-one |
| 2 | Server: done, Put back, answering finishes it, `inbox.changed`, the sweep | Two devices agree; the sweep keeps to its limits |
| 3 | Client-core: cache, offline Done, the merge, how far you had read in a queued reply, and `yapp inbox` in the CLI | The CLI lists real items from every source |
| 4 | App: the page and row with Open, Done and Undo; Your mentions goes | Walk it on screen |
| 5 | Reply and Later from the page | Reply offline, then reconnect |
| 6 | The Later tab; the Saved, Threads, Reminders and Requests rows go | Everything they did still has a way in |
| 7 | Reactions, folding by channel, Earlier | 1,000 mentions from a test script |

No row leaves the sidebar before what replaces it works.

**As built, slices 1 and 2 (2026-12-22), where it differs from or adds to the above:**

- `GET /v1/inbox` pages with an opaque cursor, and each item says whether you had **seen**
  it: the app has no read mark for a thread you unfollowed, so a reply there would stay new.
  Questions 1 and 2 stay the app's to answer; nothing on the server depends on them.
- A message that names you **and** quotes you is a reply, so taking the name out leaves it.
  An edit is news only to people it newly names.
- An item you put back is left for 7 more days, however old it is; otherwise the next
  sweep would take it again. Question 3 is `OPEN_DAYS` in `apps/server/src/inbox/mod.rs`.
- **Only what you send answers.** A scheduled message, or a held one a moderator released,
  finishes at most the message it quotes, and marks nothing in its thread read: you may
  not have seen what came since you wrote it.
- **A reply queued offline** can say how far you had read its thread
  (`thread_read_seq` in `POST /v1/channels/{id}/messages`, part of `inbox.v1`): what came
  after stays unread and unfinished. The app sends it from slice 3: the thread's last reply
  it held when the message was queued, kept with it, and left out for a server without
  `inbox.v1`. A reply from an app that doesn't say finishes the whole thread's items.
- **The 500** count only what you can see now, so nobody you blocked takes your room; what
  you can't see has 500 of its own. When a list is full, one author's items beyond their
  latest 100 go first (`MAX_OPEN_BY_ONE`), so one busy person pushes out nobody else's.
- Reactions have a place in the table (`kind`) and are neither written nor sent yet.
- **Cost**, measured on the dev Mac (debug build, shared with other builds; 1,000 members,
  10,000 accounts, 100,000 messages): the write for a message naming 50 people, the most
  one can, takes 1.5 ms in the database, and sending one takes about 2 ms more than the
  same words without the names. A row is 170 bytes with its indexes. Answering with 500
  open isn't measurably slower than with none; the first page of 500 takes 15 ms. The
  beta server's size is still to be measured.
- **A pile**, measured the same way with 100,000 open for one person and a million rows in
  all: each statement stays small, whatever the list holds. Answering in a thread with
  50,000 of them finishes the latest 500 and takes 60 ms at worst (before the index on
  threads: 1.3 s, and 80 to 125 ms with nothing to finish). Quoting one is 2 to 3 ms over
  plain talk.
  The sweep takes 3 s to bring that person back to 500, 0.3 s with nothing to do, and 7 s
  for 450,000 old rows; a message sent meanwhile took 10 ms on average, 160 ms at worst.
  It reads the whole table each time, which doesn't earn an index of its own.

**As built, slice 3 (2026-12-22), the app's core and `yapp-cli inbox`; nothing on screen:**

- `ClientHandle::inbox()` is the whole list in its groups, cheap enough to ask for on every
  render; `ClientEvent::InboxChanged` says to ask again. `finish_inbox_row` finishes any
  row in the way its kind is finished, `set_inbox_done` finishes or puts back mentions and
  replies. The app now names `inbox.v1`. To a server without it nothing is sent and the
  list stays empty.
- **One row per message.** A due reminder on a mention is one row, which finishes both. A
  mention with a reminder still waiting is away until that comes due: that's what **L**
  will do. A thread's row leaves out replies with a row of their own, finished ones too,
  and in a one-to-one conversation those also sent there.
- **What you change offline** is kept in the cache, your last word on each message, and
  sent after the list was read again, up to 100 together and at most every 2 seconds.
- **Whose words.** No row shows anything written by someone you blocked, also not as the
  message a thread is under, nor quoted; and nothing in a channel you lost or on a message
  that's deleted. Who you blocked is kept in the account's cache, so that holds after a
  restart without a connection.
- **For the page:** `inbox_if_ready()` is `None` until the list was read from the cache, so
  a render never does that (`InboxChanged` says when, also for an empty list);
  `ClientEvent::InboxChangeRefused` names what came back because the server refused;
  `InboxRow::done_needs_connection()` is true for a reminder.
- **Question 1** is one constant, `READING_FINISHES` in `crates/client-core/src/inbox/merge.rs`,
  set to the pick, (a).

Forks taken, each to look at again when friends use it:

| Chosen | Why | Weak spot |
|---|---|---|
| When two devices say the opposite, the last to **reach the server** holds, on both | The server keeps no time of a Put back, and devices' clocks differ | A Done pressed offline this morning takes away what you put back on another device at noon |
| An answer finishes its item as soon as it's queued; if it's taken back or refused, the item is as before it, what you had put back included | The page shouldn't ask for what you just did | The other devices see it only once it's sent |
| What the server refuses goes back to how it has it | It can hardly happen: an unknown id isn't refused | Only an event says why, until the page shows it |
| The number counts rows, but each of the requests folded in one row | One more request shouldn't make the number smaller | "4 requests" weighs as much as four mentions |
| A hidden reports row comes back when the count rises, or is another one after reconnecting (none counts too: the server now says so on connecting, and the app concludes it from an older one's silence) | The app only knows the count | One closed and one new while you were away look the same: it stays hidden |
| A thread you finish offline is told to the server with the next list of followed threads | That list says how far the server thinks you read | Only the 200 threads it lists, and only those you follow |
| Every change reads the server's whole list again | What left it can be anywhere in it | Up to 5 requests with 500 open, at most once a second |

- **Not there after a restart without a connection:** reminders, message requests and
  reports, which the cache doesn't hold. They come with the connection. Clearing a
  reminder needs one too, as today.
- **Cost**, with 500 open items, 50 workspaces of 20 channels, 200 one-to-one conversations
  and 100 followed threads, in a debug build on the M5 Pro: 66 ms to put the list together
  the first time; after that 4 ms to finish an item, 10 ms when a new one comes, 3 ms for a
  message in a conversation, 11 ms for a reply in a thread, and 11 ms to store the server's
  list. All off the screen's thread but the first and what you finish yourself. A change
  reads one item again, and never goes through the messages held (both have a test).

**As built, slice 4 (2026-12-22), the Activity page
(`apps/desktop-gpui/src/activity.rs` and `activity/`):**

- **The row** "Activity", with its number, stands where "Your mentions" was, on a server
  with `inbox.v1`; without it nothing changed. ⌘K has "Show Activity" and keeps "Show your
  mentions", since mentions from before Activity are only there. The rows for saved
  messages, threads, reminders and requests stay until slices 5 and 6.
- **By keyboard:** ↑ ↓ Home End move, Enter opens, E is done, ⌘Z undoes while the toast
  shows. Finishing leaves you on the next row; Undo on the one that came back. The list
  keeps the focus and names the row you're on to a screen reader. Enter and E act only on a
  row drawn as chosen, and E held down finishes one.
- **It holds still.** While the window is in front (or the pointer is on the list), what's
  new waits behind "2 new" in the header, and a row that no longer needs you keeps its place
  as "No longer needs you". One you read meanwhile stays under New, no longer bold. The
  button brings things up to date (without new rows it's "Tidy up"), as does ↑ from the top
  row while new ones wait, and any change while the window isn't in front. Once nothing
  listed needs you, what waited comes in by itself, with no row chosen until you move: E
  can't finish one you haven't seen.
- **Back.** What you open from Activity keeps the page aside: "[‹] For you /" in the
  header, the back key (⌘[, ⌘Ø on a Norwegian Mac, Alt+← on Windows and Linux) or a mouse's
  back button returns to the same row and place. A page in Docs has that in its own row, "[‹] For
  you / Raids / Bosses". Gone from there to the list of Docs, that one says "[‹] For you / Docs",
  and a page opened in it leads back to the list first. A message request opened there goes back
  there, with its list one press away. Choosing a channel yourself puts it away;
  the channel underneath going doesn't.
- **Opening one mention reads only what's on the screen** (`catching_up.rs`): others further
  on keep their red @. In a channel you never read, opening one marks nothing before it.
- **"Done with all seen"** leaves a row you marked unread, takes the places of those that no
  longer need you along, and isn't there with nothing to finish.
- **What finishes, and Undo:** a mention or reply is done; a conversation or thread is
  marked read; a due reminder is cleared; a reports row is hidden until a new report comes.
  Requests are answered on their page, which a row opens at that request.
  `finish_inbox_row` returns how to undo it, for `undo_inbox_done`.
- **The red @ on a channel** follows Activity: what you finished isn't counted, and comes
  back with Undo. It's also counted again as messages come and are read, which it wasn't.
- **Question 2** is one constant, `MENTIONS_ON_TILES` in `apps/desktop-gpui/src/unread.rs`,
  set to the pick, (b): a tile has its dot, also for a mention in a muted channel.

| Chosen | Why | Weak spot |
|---|---|---|
| New rows wait for a key or a click | Nothing moves under what you're about to press | With the page left open in front, you see "2 new" and not the rows |
| Reminders and threads have no Undo | A cleared reminder's time has passed, and a thread can't be marked unread | One pressed by mistake is only found by hand |
| A conversation's Undo needs a connection, and isn't offered without | Marking unread does too, as today | Offline, the toast has no Undo |
| Undo takes back the last one only | As every toast does | Three quick E's: only the third can be undone, until Earlier (slice 7) |
| "Done with all seen" is reached with Tab, without a key of its own | It's pressed once in a while | More steps by keyboard |

Known limits:

- The server names the 200 you finished last. A mention finished before those may get its
  red @ back, if its channel is still unread from before it; reading the channel clears it.
- A mention you opened stays under New while something before it in its channel is unread,
  as a channel has one mark for how far you've read. E finishes it all the same.
- Opening a reply reads its thread to the newest, as opening a thread always does, so other
  mentions in that thread move to "Seen, not done".

## Decided here

- **One-to-one conversations are listed**, one row each, as in that idea's picture. Group
  conversations only for mentions and replies: friends chatting all day would fill it.
- **A thread you started counts; one you only follow doesn't.** One row per thread. *Weak
  spot:* a busy one keeps coming back until you unfollow it.
- **Reacting doesn't finish an item.** 👀 often means "later". *Look again* if people press
  E right after every 👍.
- **Muting a channel** hides its reactions here but not mentions and replies, as mentions
  get through a mute today. Reactions leave by themselves after 7 days.
- **Encrypted conversations, later:** the server can't read names there, so that milestone
  must find another way.

## Questions only the founder can answer

1. **When you've read a mention in its channel, is it finished?**
   (a) No: it leaves the number but stays under "Seen, not done" until you answer or press E.
   (b) Yes: reading is enough.
   *My pick: (a).* YAPP marks a whole channel read when you reach its newest message, so (b)
   could drop a mention you scrolled past. *Cost:* one more key press for things you only
   needed to see.
2. **Do the red @ numbers stay when Activity has its own number?**
   (a) As today, on both channels and workspace tiles.
   (b) On channels only; a workspace tile shows its plain unread dot.
   (c) Nowhere red.
   *My pick: (b).* *Cost:* a tile no longer says which workspace mentioned you; Activity does.
3. **May old, unfinished things leave by themselves?**
   (a) After 30 days they move to Earlier, and 30 days later off the list. The messages stay
   where they are.
   (b) After 90 days, the same way.
   (c) Never, up to the limit of 500.
   *My pick: (a).* *Cost:* after more than a month away, the oldest are in Earlier, not in
   front of you.
