# Temporary voice rooms

Decided by the founder on 2026-12-22: any member makes a voice room with one press, one at
a time; it goes away by itself once everyone has left; admins can turn it off or limit it.
It's part of the app, not a bot.

## What it is

A room is an ordinary voice channel with a row in a new table, `temporary_rooms`, that says
who made it. Reading, joining, speaking, messages, time-outs and lockdowns are a channel's,
and `authz.rs` stays the only rule for who reads it. New code: `rooms/` in the server, the
`rooms.v1` feature, `rooms.rs` in the client core and in the app.

| | |
|---|---|
| **Making one** | *Start a voice room* under the workspace's channels, or in ⌘J. It's made and you're in it. If you have one already, the same press takes you back to it; asking for the other kind joins nothing, and offers to go to the one you have or to end it |
| **Name** | `adas-room`, from your display name. Channel names have no apostrophes or capitals, and rooms follow them so links, search and older apps need nothing new. Its maker, and those who manage channels, can rename it, **to a name in use too**: a refusal would tell any member what private channels and rooms are called. Where something is found by its name (a command's channel, the CLI), a channel comes before a room, and only what the person can read counts |
| **Where, and who sees it** | Last among the channels, for everyone in the workspace. Nobody is notified |
| **Limiting who joins** | *Start a private voice room* instead: only people added see it, as in any private channel. Anyone in it adds people, and its maker can also take them out. Open or private is chosen when it's made and never changes, so nothing written in private becomes public |

## When it ends

A room ends when **nobody has been in voice in it for 3 minutes**. One rule for every case:

- *Everyone left*: 3 minutes from the last one leaving. A dropped connection holds its seat
  for 30 s first, as in any call.
- *Nobody ever joined*: 3 minutes from when it was made.
- *The server restarted*: every room gets a fresh 3 minutes, since seats live in memory, once
  those who were in a call had their moment to come back to it (ADR-0013).
- *Its maker or a moderator ends it*: at once, for everyone in it, after a question.
- *Its maker leaves, is removed or banned, or deletes their account*: they leave the call as
  they do today. The room carries on for the others; moderators can still end it. When a
  deleted account is emptied, a room still open loses its maker and their name.
- *Its maker is timed out*: they may listen, but not speak, rename, add people or end it.
- *Rooms are turned off*: no new ones; open ones end when they empty.

One task looks every 15 s at the open rooms and the seats. No timers are kept per room, and
nothing is added to joining or leaving. A room is ended in one transaction that gives up if
someone just joined; someone who joins in the last instant is told the room is gone, and so
is whatever else arrives late. Everything that changes something in a channel locks its
workspace, then the channel, then the rest (`db::lock_channel`), so it and an ending room
can't wait for each other. Once the end is committed, the rest of it (seats, lists, files)
happens even if whoever asked hangs up (`db::commit_then`). The files to delete are written
down in the same transaction, so a restart or a full disk only delays them.

## What goes with it

**Its messages and files are deleted for everyone when it ends**, with their threads, pins,
reactions, saves, reminders and what waited to be sent to apps. The room says so under its
name and in the message box, and the question before ending it says so again. To keep a
message, forward it; to keep a file, download it.

- Unread counts and mentions go, and what needed someone leaves their Activity. Search
  finds its messages only while it's open. A link to it afterwards says it isn't there, as
  for any channel you can't see.
- Reports keep their own copy of the message. Once the room is gone, only admins and the
  owner see them, as for a channel no moderator can read.
- Sending later into a room is refused: the message could be lost without a word.
- Devices drop their copies when they next hear from the server.
- **If you're looking at it**, the page says that it ended, and that your call did if you
  were in it. You stay in the workspace, with no message box to go on typing into by
  mistake, and what you hadn't sent is there to copy: messages still waiting or refused,
  and drafts, with the names of their files. If you're elsewhere, or a page or
  dialog covers it, a notice says how it began. Any channel that goes while you're in it
  does the same, in words that fit. Someone taken out of a private room isn't told more
  than that it ended or they were taken out: their app can't know which.

## Limits

- One open room per person and workspace, held by a unique index. At most **10** open at
  once in a workspace (admins choose 1 to 50); they count towards its 500 channels.
- 10 rooms made or renamed per person in 10 minutes, since each one redraws everyone's list.
- Admins choose who may make one: **everyone** (the start), **moderators and admins**, or
  **nobody**.
- Adding someone to a room or taking them out: 4 times in 10 minutes for the same two
  people, since being taken out makes a person's apps connect again.
- Making or renaming one goes through `peace::Gate`: not while timed out, not in a lockdown for those who
  joined in the hour before, not before agreeing to the rules. The word filter reads names.
- **Blocked people**: an open room is like any voice channel, both may be in it. Nobody can
  add someone to a private room when there's a block, either way, between them and the one
  adding or the room's maker. The answer is the one for a person who isn't there.
- **Audit log**: changing the setting, and ending someone else's room (its maker, and its
  name unless it's private: admins who weren't in it read the log; the same goes for
  messages in it that were held, released or deleted). Making one isn't recorded: it isn't
  moderation, as with leaving.

## The wire (`rooms.v1`)

- `POST /v1/workspaces/{id}/rooms` `{private}` answers the channel, new or yours already.
- `PUT /v1/rooms/{channel}/name`, `DELETE /v1/rooms/{channel}`.
- `GET`/`PUT /v1/workspaces/{id}/room-settings` `{who, max_open}`.
- `room` on `ChannelDto` (`{made_by}`) and `may_start_rooms` on `WorkspaceDto`, with
  `everyone_starts_rooms` beside it for showing the workspace as another role sees it.

**Older apps** ignore those fields and show an ordinary voice channel they can join. When it
ends their list is fetched again: by `directory.changed`, or, before that existed, by the
connection closing to resync. Neither keeps a dead room. They lack the warning about
messages; the room's topic, which every app shows, carries it for them.

## For later

*Who's in?* will need a room made by a bot, under a permission of its own. `rooms::open_room`
takes the maker and the workspace and asks nothing about roles; the check for members sits in
front of it. When custom roles come, *who may make one* becomes their `CreateRooms` switch.

**Losing access to one channel without connecting again.** Being taken out of a private
channel closes all of a person's connections, so that nothing they had open keeps
listening. An ending room does it more lightly (`Hub::channel_gone`), and that would do
here too: under the hub's lock, take the person's seat and their subscriptions to that one
channel, tell apps that speak `directory.v1` to fetch the list again, and close only older
ones. The loss must still be recorded as it is now, so that a connection being made at that
moment, from a list read before, can't bring the channel back. The limit on moving someone
in and out of rooms could then go.

**Ordinary private channels in the audit log.** Entries about a message that was held,
released or deleted say "a private room" for a private room, but still name an ordinary
private channel. Only those who may read the channel, or manage channels, see the entry; if
the name should be kept from the latter too, `moderation::name_in_log` is the one place.

## Order

1. Server and protocol. 2. Client core. 3. The app, the threat model and docs.
