# Shared notes, and a whiteboard

Something a channel writes together and keeps: a packing list, meeting notes, the rules of
the club. A design only. Our code was read on main at b81efc00, nothing was run. **To
verify** marks what wasn't tried, **estimate** what wasn't measured.

## The short version

- **Notes are worth it.** Chat scrolls away, and pins hold single messages. About eight days.
- **A whiteboard isn't, yet.** It needs a whole drawing program for something people do now
  and then, and good free ones exist. What a call needs most is pointing and drawing **on
  what's being shared**, already planned as [Share, together](../roadmap.md), stages 1 and 2.
- **No CRDT library.** Our server is always in the middle and can put edits in order itself.

## What a person does and sees

```text
# trip                     Chat   Notes 3                       ⋯
─────────────────────────────────────────────────────────────────
 Packing list            │ Packing list                 ● Mira ● you
 Rules of the house      │ ## Food
 Call, 22 December       │ - pasta, 2 kg
 + New note              │ - coffee|Mira
                         │ - oat milk for Jonas_
                         │ Saved · Jonas changed this 14:02   History
```

1. A channel's header gets **Notes** beside its chat. Everyone who can read the channel sees
   the list, last changed first.
2. Click a note and type. There's no Edit button and no Save. It takes the same Markdown as
   messages, plus headings, lists and tick boxes.
3. Someone else in it shows as a named cursor, and their letters appear as they type.
4. ⌘Z undoes **your** last change, never Mira's.
5. **History** lists versions with who and when. Restore makes an old one the newest, so
   restoring can be undone too.
6. **In a call**, Take notes opens a note named after the day, in the channel the call is in.
   It's still there afterwards. Nothing is recorded or written for you.
7. ⋯ has Copy link, Copy as Markdown, Save as file, Lock and Delete.

## Goals, limits, failure

**Goals:** two people type in one paragraph and neither loses a letter; a note opens at once,
offline too; anything can be taken back.

**Left out:** folders and pages in pages, tables, pictures in the text (paste a link to the
message), comments, notes shared by link outside the channel, a workspace-wide wiki, and AI
that writes notes.

**A failure if** someone's words vanish without a trace, or people still paste a link to
another notes app because ours feels like a big message box.

## Ways to build two people editing at once

| | New packages | What the server must understand | For | Against |
|---|---|---|---|---|
| A. Save the whole note; if someone saved first, you choose | None | Text and a version number | Two days | Two people in one list collide all the time |
| **B. The server puts small edits in order** | None | "Put these letters here, on version 41" | Letter by letter; the server always holds plain text, so search, reports, history and export just work | We write and test the merging ourselves |
| C. A CRDT: [Loro](https://docs.rs/loro/latest/loro/), [Yrs](https://docs.rs/yrs/latest/yrs/) or [Automerge](https://crates.io/crates/automerge) | One, plus what it brings | The library's own format, or it can't search or show a reported note | Merges without any server, and after weeks offline; undo and cursors come with it | A second kind of truth beside our database; history is kept inside the document; size in our app to verify |

All three libraries are MIT, so the licence is no obstacle, and all are alive: Loro 1.21.2,
Yrs 0.28.2 and Automerge 0.13.0 all had a release in the last five weeks
([crates.io](https://crates.io/crates/loro)). None has an editor for our kind of app: Yjs
lists [bindings for web editors](https://docs.yjs.dev/ecosystem/editor-bindings).

**Pick: B.** It's how CodeMirror describes
[editing together](https://codemirror.net/examples/collab/): one authority holds the history,
each writer says which version they built on, and unsent edits are moved past the ones that
came first. ADR-0004 orders messages the same way. A CRDT earns its cost when there's no
server in between, or it may not read the text. **Revisit C if** notes come to encrypted
conversations, or to Nearby without a server.

**The dear part is the editor, not the merging.** `text_input.rs` is a message box: it grows
to a few rows, and we found no undo in it. A page needs undo, scrolling and drawing only
what's in view. That work is the same for A, B and C, and undo helps every message too.

## How it works

**Data.** `notes (id, channel_id, title, body, version, created_by, changed_by, changed_at,
locked, deleted_at)`; `note_edits (note_id, version, user_id, edit)`, kept 7 days so others
can catch up; `note_versions (note_id, version, body, user_id, at)`, a whole copy when writing
pauses for five minutes, and at least every half hour of writing.

**An edit** is one or more "replace these characters with this text", the version it builds
on, and an id so a retry isn't applied twice. In one transaction the server locks the note,
checks who's asking, and applies it if the version is the newest. Otherwise it answers with the
edits in between; the app moves its own past them and sends again. The rule for moving is one
pure function in `crates/domain`, tested with thousands of random pairs: both sides must
always end with the same text.

**Protocol**, feature `notes.v1`:

- `GET` and `POST /v1/channels/{id}/notes`; `GET`, `PATCH` (title, lock) and `DELETE /v1/notes/{id}`.
- `POST /v1/notes/{id}/edits`, `GET …/edits?after=41`, `GET …/versions`.
- `note.edited` and `note.cursor` go only to devices with that note open; `note.changed`
  (no text) to the channel's other readers. Cursors are never stored.

Older apps see no Notes. A newer app on an older server doesn't show the button.

**Client-core:** `notes/` keeps opened notes in the cache, with edits not yet sent, as the
outbox does for messages. **App:** `notes/` for the list and page, and `ui/page_editor/`.

**Who may do what** follows the channel: `authz::can_read` to read, and to write the same three
checks a vote or an edited message goes through: `can_post`, `peace::ensure_may_act`
(time-outs) and `blocks::blocks_direct` (blocks in a conversation). Lock and Delete are for
who made the note and those with "Manage channels". [Roles](2026-12-22-roles-and-permissions.md)
then need no switch of their own.

## Privacy, abuse, limits

- **Someone wipes a note:** History brings it back, and names who did it. Deleting keeps it for
  30 days, for those who may delete it.
- **Reports** copy the version being looked at, and who wrote last. The word filter doesn't read
  notes in this version: it holds a finished message, and a note is never finished.
- **Blocked people:** you don't see their cursor. Their words stay, as a shared text with holes
  makes no sense. Their name in History is as in any channel.
- **Offline:** you read and write what this device has opened. Back online your edits are moved
  into place. After more than 7 days, or if the note is gone, your text is kept beside it as
  "Your copy", never merged by guessing.
- **Limits:** 50,000 characters a note, 100 notes a channel, 100 versions a note (the oldest
  thinned to one a day). Worst case about 5 MB a note in plain letters, usually a few kB.
- **Temporary rooms:** notes end with the room, and the question before it ends says so.
- **Search** finds notes by title and text, in their own group. **Account export** has the
  notes you made. AI tokens can't read notes in this version.
- **Accessibility:** a real text field to a screen reader. It says who came and went, not every
  letter they type. Cursors have names, not only colours.

## The whiteboard, when it's time

GPUI can draw lines and shapes (`PathBuilder`, `paint_path`), so it's possible without a new
package. The work is tools, selecting, moving, zooming, text on the board, undo and export:
**two to three weeks, estimate**, against eight days for notes.

It would need no CRDT either. Figma keeps the
[latest value of each property of each object](https://www.figma.com/blog/how-figmas-multiplayer-technology-works/),
with the server deciding what came last. A board is a list of objects, saved like that, with
the channel's rules. PNG and SVG out.

**Look again when** drawing on a share is in use and people ask to keep what they drew. "Keep
this drawing" as a picture in the chat may be all that's missing.

## Slices, a day each

| | What | Useful alone |
|---|---|---|
| 1 | Undo and redo in every text field | Yes: messages too |
| 2 | Notes on the server: tables, rules, limits, one writer's edits, `yapp` commands | From the command line |
| 3 | List and page in the app, read and write, cache | Notes for one writer at a time; a clash keeps both texts |
| 4 | The page editor: headings, lists, tick boxes, long notes | Yes |
| 5 | Two at once: moving edits, the random tests, sending while typing | The point of it all |
| 6 | Cursors, undo of your own edits only, offline and "Your copy" | Yes |
| 7 | History, restore, lock, delete, reports | Yes |
| 8 | Take notes in a call, search, Markdown out, account export | Yes |

Stop after slice 4 if nobody uses notes: that's half the cost, and the half that shows it.

## Decided here

Markdown and not a rich format, so export is the text itself. Notes belong to a channel, never
to a person. Changing a note tells nobody and makes nothing unread; to tell people, post its
link. After Activity and Roles, before the whiteboard.

## Questions only the founder can answer

1. **Is the whiteboard parked?**
   a) Notes now, drawing on a shared screen when Share, together comes, a board only if people
   still ask (**my pick**: eight days). b) Notes, then the board: two to three weeks more.
   c) Neither: pins and a link to another app go on doing it.
2. **Who may change a note?**
   a) Everyone who may write in the channel, with History as the safety net and Lock for the
   few that matter (**my pick**). b) Only who made it, until they let others in: safer in big
   communities, but the shared list nobody can add to is the usual result.
