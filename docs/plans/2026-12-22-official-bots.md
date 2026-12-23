# Official bots, and "Who's in?" as the first

Decided by the founder (2026-12-22): YAPP runs its official bots itself, an admin adds one
with one click, and a feature is a bot if it only posts and reacts to buttons. **Status:
slices 1 to 6 are built** ([ADR-0016](../adr/0016-extensions.md#amendment-2026-12-22-bot-storage-and-official-apps)
says how, and [As built](#as-built-slices-4-and-6) where the bot differs from this plan).
The room (slice 7) isn't: people meet in any voice channel. Claims about our code were read in it; claims about others are linked.

## What a person does and sees

1. **An admin adds it.** Settings › This workspace › Apps starts with **From YAPP**. Each
   bot's row says what it may do, in full, beside its button, so that one click is the
   approval. No token appears.

   ```
   From YAPP
   Who's in?  [Official]   Gather people for a game or a call.            [ Add ]
     May: post messages · add /whosin · open temporary voice rooms
   ```
2. **Someone asks**: `/whosin Valorant 21:00 5` (what, when, how many). Only *what* is
   required: without a time it means now, without a number it means two. In a private
   channel someone adds the bot first, as any bot.
3. **The card fills up** as people press. Each reader sees the time in their own zone.

   ```
   Who's in?  [Official]
   Who's in for Valorant? Asked by Ada
     Today 21:00, in 2 hours          3 of 5  ▓▓▓▓▓▓░░░░
     In     (A) Ada  (B) Bo  (C) Cy
     Maybe  (D) Di
     [ In ]  [ Maybe ]  [ Can't ]  [ Cancel it ]
   ```
   Pressing another button changes your answer. Only the asker can cancel; anyone else
   who presses it is told so, privately. Five is what's needed, not a limit.
4. **Enough are in:** one message mentions them: "It's on: Valorant at 21:00."
5. **Ten minutes before**, a second message mentions them, with a way to the room it just
   opened. If it only fills in the last half hour, those two messages are one.
6. **Not enough by then:** the card says "3 of 5 said yes", and Ada gets
   **Open the room anyway** in place of Cancel. Two hours later the card closes.

## Goals, and what it leaves out

- An admin needs no manifest, token or terminal, on our server or their own.
- The bot uses only what any developer's bot may use. What it lacks becomes a general
  feature, never a private door.
- It never reads messages.

**Left out:** repeating games, calendar entries (M4's events), direct messages (bots can't
be in them), a waiting list.

**A failure if:** a restart forgets a game, people mute it because it pings too much, a
fake is taken for it, or it slows the server.

## Three ways to run them

| | For | Against |
|---|---|---|
| Inside the server process | Least to run | A bug in a bot stops chat, and it proves nothing about our platform |
| All on our machines, for every server | One place to update | Self-hosters' chats would reach us, and servers without a public address couldn't use them |
| **A small process beside each server (picked)** | Isolated, works without the internet, same for everyone | One more service for an operator to start |

## How it works

### The process

`yapp-server bots`: a second command of **the same program**, so the two can't differ in
version, and there is nothing more to download. The bots are a library,
`crates/official-bots`, written on `yapp-bot`.

- **Running:** its own systemd unit, `yapp-bots.service`, with its own user. `PartOf` the
  server's unit, so a deploy or rollback restarts both; `Restart=on-failure`.
- **What it may reach:** the server on 127.0.0.1, nothing else. systemd's
  [`IPAddressDeny=any` with `IPAddressAllow=localhost`][sd] blocks the internet, and
  without `AF_UNIX` it can't open Postgres's socket. It gets no database address, media
  key or uploads. What else listens on loopback needs secrets it doesn't have.
- **Memory:** a hard limit of 128 MB (`MemoryMax`) and a fifth of one processor. The goal
  is under 30 MB. On a Mac (release build, 2026-12-22) it used at most 10.4 MB of resident
  memory and a footprint of 7.3 MB:

  | | Resident | Footprint |
  |---|---|---|
  | No workspace has a bot | 6.6 MB | 3.3 MB |
  | 10 workspaces, no games | 7.3 MB | 6.1 MB |
  | 200 games open, 20 a workspace | 7.3 MB | 6.9 MB |
  | Right after 1,400 presses in 102 seconds | 10.4 MB | 7.3 MB |
  | Restarted with the 200 games | 9.5 MB | 6.9 MB |

  All of that took it under a second of processor time. **Linux isn't measured yet.** The
  box's 4 GB also holds Postgres and LiveKit, so the limit is what counts.
- **Its key:** at each start the server writes a new random key to a file in `/run` that
  only the two users can read, so there's nothing to set up or back up. The process trades
  it for each installation's bot token (`GET /v1/app/installations`, which waits for
  changes, and `POST …/{id}/token`). The token never reaches the admin.
- **Growth:** today's gateway takes one connection per installation, and each one asks the
  database about twice a second and again whenever any bot's event is queued
  (`apps/gateway.rs`). Fine for tens of workspaces. **Before 50 installations**, build one
  connection for a whole app; envelopes already name their installation.

**A self-hosted server** gets all this from its release: the guide gains a second unit
file, and `--no-official-bots` turns it off. Until the process has connected, From YAPP says
"This server isn't running YAPP's bots" with a link to the guide, not a dead button.

### Knowing an official bot from a fake

- The program carries the official manifests and writes them at start: `apps.official`,
  with no developer. **No route sets it**, for anyone. Ids starting `yapp.` are refused to
  all others, instance admins included.
- `official` goes on the app list every member may read (`GET …/apps/summary`). The app
  draws an **Official** badge, with a shape as well as a colour, for the authors that list
  names. If it can't tell, it shows plain **Bot**.
- The badge is never text from a name. A copycat "Who's in?" shows as **Bot**, and its
  profile says who added it. Non-admins already can't use "official" or "yapp" in an app's
  name; official bots' names join that list, webhooks' names included.
- **What it promises:** "Comes with YAPP and runs on this server." Whoever runs a server
  can change its program, so the badge is worth as much as the server is. The badge's
  explanation names the server.

### What the platform lacks, fixed for every bot

1. **A card in a message.** Messages take text, buttons, a select and one note
   (`ComponentDto`); progress and lists exist only in the Details panel (`WidgetNode`). Add
   a `card` component holding the same nodes, and three nodes for both places: **`time`**
   (drawn in the reader's zone), **`people`** (ids drawn as pictures and names, without a
   ping) and **`channel`** (a way in, for those who can see it; today no message can link
   to a channel). The text always shows above the card, so search, notifications and
   reports never differ from what people see.
2. **A place to keep things.** Bots have no storage. Add
   `GET/PUT/DELETE /v1/bot/storage/{key}`: 500 keys, 16 KB each, 1 MB an installation, in
   the server's database and its backups, deleted on uninstall. The process then keeps
   nothing on disk, and a restart reads its open games back.
3. **Presses that don't use up the bot's limit.** Updating a card takes two of the 30
   writes a minute (`Interaction::update`). A bare "got it" stops counting; people's own
   limit on presses holds it. The bot updates a busy card at most every 3 seconds.
4. **The word filter reads what's typed into a command**, as it reads a message.

### The permission: `rooms:open`

Shown to admins as "Open temporary voice rooms". `POST /v1/bot/rooms
{from_channel, name, people, hold_until}` and `DELETE /v1/bot/rooms/{id}` for its own.

- **A room is never seen by more people than the channel it came from.** From a public
  channel it's an open room; from a private one, a private room with only the `people`
  named, each of whom must be able to read that channel. The server decides, not the bot.
- The bot must be able to post in `from_channel`. It can't join, listen, move anyone, or
  rename or end other rooms, and nobody is pulled in: people press Join.
- Two open per installation and 20 a day, inside the workspace's own maximum. If rooms are
  set to *nobody*, bots can't either; at *moderators and admins* they can, since an admin
  approved the bot.
- **Changes to temporary rooms** (`feat/temporary-rooms`): one room per maker is a unique
  index, which must leave bots out; `open_room` names a room after its maker and must take
  a name; and a room nobody has joined ends after 3 minutes, so `hold_until` keeps it up to
  15 minutes.

### Versions

`message_cards.v1`, `official_apps.v1`, and `rooms.v1` for the room. An older app skips the
card (`Unknown`), shows the question and working buttons, and the private answer says
"You're in, 3 of 5". Without rooms, the last message says "Meet in a voice channel". A new
version of a bot that asks for more waits for an admin, as today.

## Privacy, abuse, limits

- **It knows** who pressed what, and what was typed into `/whosin`. A game is deleted when
  its card closes. The cards stay, as messages do.
- **Blocked people:** the list shows everyone, as a voice channel does; knowing that
  someone you blocked is coming is useful.
- **Pinging:** at most two messages a game, mentioning only those In, 50 names each and
  100 in all. An `@` in the game's name never pings. Channel mutes hold.
- **Limits:** 3 open games a person, 20 a workspace, 14 days ahead. Timed-out people and
  lockdowns are handled where buttons are today (`peace::ensure_may_act`).
- **Deleting the card** ends the game: the bot updates its card before any ping or room,
  and stops if it's gone.
- **Offline:** the last card shows; buttons say you're offline. If the bots' process is
  down, the app says the bot didn't answer, as today.
- **Accessibility:** a card is a labelled group, read as "In: Ada, Bo and Cy. 3 of 5";
  its buttons work by keyboard, as today.
- **Stopping it:** the workspace's Disable, the operator's kill per app, or the flag.
- **Threat model:** new rows for the key, the badge, storage and `rooms:open`; ADR-0016
  gains an amendment, since a key that reaches every installation was turned down there.
  It's for official bots only, new at each start, and never leaves the machine.

## Slices

| | What | Useful alone |
|---|---|---|
| 1 | Cards: protocol, server checks, SDK | Any bot can send one |
| 2 | Cards drawn in the app; the demo bot uses one | Every bot looks better |
| 3 | `yapp-server bots`, its key, official apps, both unit files, memory measured | Official bots can run |
| 4 | From YAPP and the Official badge | One-click adding |
| 5 | Storage, free acknowledgements, the word filter on commands | Bots survive a restart |
| 6 | Who's in?: ask, answer, remind | The bot, meeting in any voice channel |
| 7 | `rooms:open`, and the room (after `rooms.v1`) | The whole promise |

## As built: slices 4 and 6

`crates/official-bots/src/whos_in`: `game` holds the rules, `words` what it says, `desk`
a workspace's open games. What the plan left open, or the code decided:

- **Kept before it counts.** An answer is stored before the button stops spinning, and a
  message is noted before it's sent, under an id the server takes once. A restart at any
  moment forgets nobody and says nothing twice; back too late for a reminder (15 minutes
  after the start), it stays quiet.
- **Who is still there** is asked of the server (`readers`, ADR-0016 section 9) every two
  minutes and right before each message: someone who left the workspace or the channel is
  taken off the card, and is never mentioned.
- **The last place.** A number is what's needed, not a limit, so five of five still takes a
  sixth. There is one limit, what a card can hold: 50 in and 49 maybe. Of two people
  pressing for the last of those, one gets it and the other is told to press Maybe.
- **A press is answered by the card**, not by a private "You're in, 3 of 5": that would be
  a message a press, of the 30 a minute the bot may send. An older app sees it in the text.
- **Checked right before it's said**: the bot changes the card, which tells whether it was
  deleted, waits the second the server wants between two writes, and looks at the game
  again. Cancelled by then, or one short, it says nothing.
- **Cancelled after "It's on"**: those who were in are told, in place of the reminder. So
  it's still two messages at most.
- **A number after the name is people**: `/whosin Valorant 5` needs five, and the card
  says "1 of 5" before anyone is mentioned. "Battlefield 6 4" is four for Battlefield 6;
  "Battlefield 6" alone is six for Battlefield, which its asker sees and can cancel.
- **Nobody uses up what the bot may send.** One person changes answers 6 times at once and
  then every 10 seconds, asks 5 times and then every 10 minutes, and is told something
  privately every 10 seconds at most. Cards and private answers stop well short of the
  bot's 30 a minute and 5,000 a day, and answers short of its 60 changes of storage:
  the rest is for the messages. In a rush a card is late and a private answer may not come.
- **Times in text are UTC**, since text is the same for everyone and the bot can't tell
  zones; messages say "in 3 hours", and the card has each reader's own time.
- **A game is forgotten when its card closes**, two hours after the start, rather than a
  day later: nothing needs it any more.
- **No links or formatting in a game's name**: it stands under the Official badge.
- **Known gap:** if the process dies between posting a card and storing its game, that
  card's buttons say it's over. The question has to be asked again.
- **Members hear of an app at once** when it's added, removed or switched on or off: the
  server sends everyone online in the workspace the existing `directory.changed`, 25
  people every half second. All at once would be a rush: each app then fetches who is in
  the open channel, about 210 kB with 2,000 members. The server spreads it rather than
  each app waiting, because an app can't tell this from a new channel, which mustn't
  wait, and because it helps apps already out there.
- **A bot stays Official on what it wrote**, removed or switched off: the server keeps
  which bots its official apps had (migration 0074) and names them with a workspace's apps.
  An app that shows a bot it doesn't know asks again, once for each, so a badge is right
  also where nothing told it of the change.
- **Known gap:** a person who joins by invite is only told themselves; other members' apps
  show them after the next change to a channel, or when another channel is opened. Joins
  can come many a minute, so telling everyone each time costs too much. The idea: one
  round of telling at a time for each workspace, and joins during a round share the next
  one, started a few seconds after the last ended.
- **Known gap:** the same goes for an app's upgrade, its developer pausing it and the
  instance's kill switch: members see those when they next look.

### Walking through it

With `yapp-server serve … --bots-key-file <folder>/key` and `yapp-server bots
--bots-key-file <folder>/key` running (the folder yours alone, `0700`), a workspace of
yours and two more accounts in it:

1. Settings › This workspace › Apps: **From YAPP** is on top, with what Who's in? can and
   can't do. Add it with the mouse; remove it and read what that ends; add it again with
   Tab and Enter. A plain member sees no Add.
2. Stop the bots' process: the section says this server isn't running them. Start it.
3. In a channel, `/whosin Rocket League 21:00 3`. The author has the **Official** badge;
   press the name for what it means.
4. As the second account press In, then Maybe, then In. The card follows within three
   seconds. Press Cancel it: you're told it isn't yours, and only you see that.
5. The third presses In: "It's on", once, mentioning those in. Kill both processes and start them
   again: nothing is said twice, and the buttons work.
6. `/whosin Valorant 5`: the card says "1 of 5". `/whosin Chess in 12 minutes`: with two in, "It's on" says when it starts, and there's no
   second message. Cancel one: those in are told.
7. Remove the second account from the workspace: within two minutes the card counts one
   fewer. Delete a card: its game never speaks again.
8. With VoiceOver, move through a card and its buttons; narrow the window.

## Decided here

The same program rather than a second download; storage on the server rather than a file of
the bot's; text always above a card; a number means "needed", not "at most"; rooms open ten
minutes before, not when full, or they'd be empty and end.

## Questions only the founder can answer

1. **What should the badge say?** (a) *Official*, (b) *YAPP*. My pick: **Official**, since it
   survives a new name. Costs nothing now; changing it later means teaching people twice.
2. **Should new workspaces come with Who's in?** (a) Only when an admin adds it, (b) a box,
   already ticked, when making a Friends or Gaming workspace, (c) always there. My pick:
   **(b)**: people find it, and still say yes. Costs about half a day more, and one more
   line on that sheet.

[sd]: https://www.freedesktop.org/software/systemd/man/latest/systemd.resource-control.html
