# Decisions: what we agreed, and where

"Did we say Friday or Saturday?" Mark the message, or the poll, that settled it, and find all
of them in one list. A design only; our code was read on main at b81efc00, nothing was run.

## What a person does and sees

```text
┌ Mark as decision ────────────────────────┐
│ "Friday it is, Jonas brings the grill"   │
│ Why (optional)  Saturday it rains_       │
│ Replaces        [ None ▾ ]               │
│                    [Cancel] [Mark ↵]     │
└──────────────────────────────────────────┘

Decisions · Acme              [ All channels ▾ ]  [ Current | All ]
  Friday it is, Jonas brings the grill           # trip
    Why: Saturday it rains · marked by Mira · 22 Dec          [Open]
  Poll: Which engine?  →  Godot, 5 of 7 votes    # game
    marked by Ola · 20 Dec · replaces "Let's use Unity"       [Open]
  Let's use Unity                                # game
    marked by Ola · 2 Dec · REPLACED 20 Dec                   [Open]
```

1. A message's ⋯ menu has **Mark as decision**. Enter is enough; the why is one line.
2. The message gets a small mark with the word **Decision**. Nobody is notified, and no new
   message is posted.
3. On a poll it's there once the poll has closed. The list shows what won. After a tie it says
   "tied" and asks for the why.
4. **Replaces** offers that channel's current decisions. The old one stays, marked replaced,
   and its message links to the new one.
5. The list opens from the channel's pins ("Pinned | Decisions") and, for every channel you can
   read, from the workspace's menu and ⌘K. No new row in the sidebar.

## What we have already, and what it misses

| | What it's for | Why it isn't this |
|---|---|---|
| **Pins** (`pins.rs`) | A channel's 50 messages worth keeping in view | One channel at a time, owners and admins only in a workspace, no why, no date of the pin, and nothing says one is out of date |
| **Saved** (`saved.rs`) | Your own list | Nobody else sees it |
| **Activity** (`inbox/`) | What needs you now | It empties; this must not |
| **Search** | Any message with the words | You must remember the words, and it finds the three proposals as well as the answer |

**Honestly:** for a group of friends pins are nearly enough. This is for groups that work on
something over months. It's worth it only because it's small.

## Goals, limits, failure

**Goals:** marking takes two clicks; "what's the current answer?" takes one look.

**Left out:** approvals and sign-off, votes on the decision itself, due dates and tasks, tags,
AI that finds decisions for you, a required why, and decisions without a message.

**A failure if** after a month the list holds a few old entries nobody trusts, or people mark
everything and it turns into a second pin list.

## Ways to build it

| | For | Against |
|---|---|---|
| A. Give pins a note and a workspace list | Smallest: about a day | Mixes "keep in view" with "we agreed"; shares the limit of 50; nothing can be replaced |
| B. A #decisions channel, by habit or with a bot | No code, or little | The decision is cut off from its talk, and one from a private channel may be seen by more people |
| **C. Its own small table, pointing at the message** | Has why, when and replaced; the channel's own rules apply | One more thing in the message menu |

**Pick: C.** About three days.

## How it works

**Data.** `decisions (message_id primary key, channel_id, marked_by, marked_at, why,
replaced_by)`. **The message's text isn't copied**, as for pins and Activity: the list reads it
each time. `replaced_by` points at a newer decision in the same channel. It can only be set
when the newer one is made, so there are no circles. Unmark the newer one, and the older is
current again.

**Edited afterwards:** the list says "edited after it was decided", so nobody can quietly change
what was agreed. **Deleted:** the decision goes with it (question 2). **A poll** takes no votes
once closed (`PollDto::closed`), so its result can be read live. Only counts are shown, never
who voted.

**Protocol**, feature `decisions.v1`:

- `PUT` and `DELETE /v1/channels/{id}/messages/{message_id}/decision`, with `why` (at most 280
  characters) and `replaces`. Marking again changes the why.
- `GET /v1/channels/{id}/decisions` and `GET /v1/workspaces/{id}/decisions`, 50 a page.
- `decision.changed` to the channel's readers, so the mark appears at once.

A message carries `decision` only for apps that name the feature. Older apps see an ordinary
message; on an older server the menu item isn't there.

**Server:** `decisions.rs`, shaped like `pins.rs`, with the same channel lock for the limit.
**Client-core:** the mark is kept with the cached message. The list needs a connection at first;
the last one loaded is kept for offline. **App:** one more kind in `message_panel.rs` and one
list for the workspace.

**Who may do what**, through `authz`: every list uses `readable_predicate!`, so a private
channel's decisions show only to its readers. Marking asks what a
vote asks (question 1): `can_post`, `peace::ensure_may_act`, `blocks::blocks_direct`. Unmarking is
for who marked it, who wrote the message, and those who may delete others' messages. Bots and AI
agents may not mark: people decide.

## Privacy, abuse, limits

- **Putting words in someone's mouth:** the list always says who *marked* it, apart from who
  wrote it, and the writer can take the mark off their own message.
- **Blocked people:** their message stays folded in the list, with Show, as in the channel.
- **The why** can be reported with its message, and is refused if the
  workspace's word filter would hold it.
- **Limits:** 500 a channel, marking counts against the usual limit for messages. Under 1 kB
  each, so storage doesn't matter.
- **Conversations** have it too, for anyone in them unless there's a block. When direct messages
  are encrypted, the why must be encrypted with them.
- **Temporary rooms:** decisions go with the room, and the dialog says so.
- **Accessibility:** the mark is a word as well as a sign; "replaced" is written, not only faded.
- **Out:** Copy list as Markdown, for a note or a README.

## Slices, a day each

| | What | Useful alone |
|---|---|---|
| 1 | Table, rules, routes, `yapp decisions` | From the command line |
| 2 | Mark, why, the sign on the message, the channel's list | Yes |
| 3 | Replaces, polls, the workspace's list, Copy as Markdown | Yes |

## Decided here

A replacement stays in one channel: across channels, someone could see that a decision exists
where they can't read. No notification, as the talk itself has already told people. Polls must
close first, since a result that can still change isn't one. Built after Roles and Activity,
which change the same files.

## Questions only the founder can answer

1. **Who may mark a decision in a workspace?**
   a) Everyone who may write in the channel (**my pick**: whoever remembers does it, and the
   list says who). b) Those who may pin today, owners and admins: tidier, but it dies when they
   forget. Costs the same, and Roles can give it a switch later.
2. **When the message is deleted, does the decision go?**
   a) Yes, and the delete question says so (**my pick**: deleting your words means deleting
   them). b) Keep a copy of the text: a better record for a team, but then "delete" isn't true
   any more, and account deletion must clean here too.
