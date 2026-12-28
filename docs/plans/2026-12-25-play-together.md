# Play together, in the channel: the build spec

**Status: the look is approved by the founder** (2026-12-25, "play together i approve", all four picks); this spec is new.
Code read at 57c6883e. *Not checked* marks what nobody has tried. Sizes (S, M, L) are guesses.

**Decided:** the game sits beside the chat, as a large shared screen; the channel sees that you play, with "Just me" next to
it; the row over the chat first, then the game inside, then scores side by side, then Pong for two.

It replaces the row in slice 2 of [web games](2026-12-24-web-games.md) (Mute and the suggested result line wait for step 3)
and "above the messages" in section 6 of [the Play box](2026-12-24-play-box.md).

## 1. The one part: a seat at a game

**A person sits at one game, in one channel.** That's all the server knows, and it's how voice works: a list of people, not
of rooms. A game "going on" is what the app makes of it: everyone in a channel with the same game is one line, until games
have tables (below).

- **One seat for each account.** Sitting down elsewhere moves you. More games may be open; the others are just yours.
- **A page for one person** needs nothing more: everyone has a board of their own.
- **Pong for two** adds to this and changes nothing: how many places the game has, whether someone plays or watches, whether
  they're away. Moves, scores and "whose turn" go over the box's own connection and never through here.

| Then (Pong) | Where | What today's app does with it |
|---|---|---|
| `places` | on `SeatGameDto` | Passes over it, as over any new field |
| `part` (play, watch), `away` | on `GameSeatDto` | Watchers are sent only to apps that name `games.places.v1`, so nobody looks as if they play |
| `table`, an id: two pairs at Pong in one channel (**built**, #697, with `table` in the request: `new`, or one's id) | on `GameSeatDto` | Still one line with all four, which is true |
| `kind = "box"` | `GameKind::Unknown` today | Shows the row, with "Update YAPP to play it" |
| The way to the table (**built**, #697) | No field: `GET /v1/games/table`, with the `table` of the seat | Never asked for |

### The wire: `games.together.v1`

In `crates/protocol/src/game_seats.rs`, a golden file for each.

```rust
pub struct GameSeatDto {
    pub user_id: UserId,
    pub channel_id: ChannelId,
    pub game: SeatGameDto,
    pub since: OffsetDateTime,      // rfc3339; the order names stand in
}
pub struct SeatGameDto { pub id: GameId, pub name: GameLabel, pub kind: GameKind }
pub struct TakeGameSeatRequest { pub channel_id: ChannelId, pub game_id: GameId }  // unknown fields refused
pub struct GameSeatResponse { pub seat: GameSeatDto }
pub struct SetGamesRequest { pub enabled: bool }
```

| Route | Answers |
|---|---|
| `PUT /v1/games/seat` | `200`; the same seat again changes nothing and tells nobody. `not_found`: no such channel for you, or no such game. `forbidden`: you may not write there, or games are off (the message says which). `invalid_request`: a forum, or no gateway connection. `conflict`: 100 people sit in that channel |
| `DELETE /v1/games/seat` | `204`, also without a seat, and when another device of yours holds it: that one stays |
| `PUT /v1/workspaces/{id}/games` | The community's switch, as `link-cards` |

| Frame | When |
|---|---|
| `game.snapshot { seats }` | On connecting, after `voice.snapshot`, and when you gain a channel, also when nobody plays there: every seat in the channels you read. It replaces everything held |
| `game.joined(GameSeatDto)` | Someone sat down, or took another game there. It replaces their seat. From another channel: that one hears `game.left` first |
| `game.left { user_id, channel_id }` | They're gone from that channel |

- **The name comes from the server's own list,** never from the app that sits down. It's in the frame because Windows and
  Linux need it, and because the list may have changed meanwhile.
- **Also in the wire:** `WorkspaceDto::games_off` (left out while on), `RateLimitKind::Games`,
  `AuditAction::{GamesEnabled, GamesDisabled}`.
- **Older app:** doesn't name the feature, so it's sent nothing, and the routes are unknown to it. **Older server:** the app
  shows today's dialog, without "Play in #games".

### Kept where

**In memory only,** in the hub beside the voice seats (`hub/game_seats.rs`): one map from person to seat, with the session
that holds it. No table, no log line with who or what, nothing in the export. So "who plays what isn't stored" (migration
of `games`) stays true. The database gets one column, `workspaces.games`, and two audit words.

## 2. Who is told

- **Readers of the channel, as the hub has them** (`by_channel`), as for `voice.joined`. The snapshot takes the channels the
  connection was registered with, and none is sent to one already cut off. A private channel's name, game and people reach
  nobody else, and there's no count or hint either.
- **"Just me" sends nothing at all.** Neither does a game that hasn't opened: the app sits down when the game's window is
  there (`GameNow::Open`), not when Play is pressed.
- **The sign beside someone in a voice room** is put together in the reader's own app, from seats it was told of. If Bo
  plays in a channel you can't read, you see no sign.
- **Invisible:** sitting down shows you, as joining a voice room does. The dialog says who will see it.
  From a seat others can guess that someone is only invisible, and a dropped connection shows 30 s longer (T123).
- **Bots, webhooks, panels and AI tools** hear nothing and can't sit: only people have sessions.

**Blocks.** In a voice room two people with a block between them see each other: the server tells everyone the same
(`Outbox::tell`), and only presence, sounds, side talk and terminals look at blocks. **Seats do as voice does.** One thing
more, as with typing (`typing_in`): *your* app leaves people **you** blocked out of the row and its count. They aren't told.
In a one-to-one conversation nobody sits while there's a block, and a new block ends both seats, as it ends the call.

**How a seat ends**

| What | Then |
|---|---|
| Leave, or the game's window closes or breaks | At once |
| The app's last connection drops (sleep, quitting, no internet) | After 30 s, unless that device is back: the numbered timer of `voice_device_gone` |
| Signed out, or the session runs out | At once |
| You may no longer read or write there, a time-out, a lockdown, games off | At once. The callers of `voice::recheck` call one function that does voice, then all seats in one go. If it can't be read, the seat ends |
| A change nobody told the server of, or the game taken off its list | Within 15 s, with voice's clock. If it can't be read, nothing changes until the next time |
| 10 minutes without input **anywhere on the computer** (`idle.rs`, on a Mac), so who thinks over Lantern while chatting, or works in another program, stays | The app gives it up, and takes it again when you're back. Else a forgotten 2048 is "playing" all night |
| The server restarts | All seats are gone. Each app with a shown game sits down again at a random moment within 3 s. No taking back as in voice: nothing is lost with a seat |

**As `voice::join` does:** read the rights, sit, read them again. Whoever lost them in between is taken out.

**In the order they were asked,** not in the order they finish: a `PUT` can outlive its request. Each `PUT` and `DELETE` takes
a number before the sign-in is read. A `PUT` is refused (`invalid_request`) if its device got up since, or a later one got
that person a seat. A `DELETE` on the phone never refuses the laptop's `PUT`.

## 3. Who may

- **To sit down:** `ChannelUse::Post`, and `peace::ensure_may_act`. Slow mode doesn't count. "Play too" takes the same,
  as it shows you too. Seeing the row takes reading.
- **The community's switch:** on by default, for new and existing ones, since a server has only games its owner approved.
  `Power::ManageSettings`, audited, told with `directory.changed`. Off ends the seats there at once and removes
  "Play in …". **It can't stop anyone playing alone,** and the setting says so: "People can still play by themselves."
- **One channel:** a new use, `ChannelUse::Games` ("start games", needs `Post`). It appears in *Who can use this channel*
  with the others, for nobody or for some roles, audited as they are. No second kind of setting. **Watch out:** an older app
  sends back a limit it doesn't know as `unknown`, and `strict::known_all` refuses the whole page. So an app that doesn't
  name `games.together.v1` isn't shown this limit there, and what it saves leaves the limit as it is.
- **Against flooding:** 20 a minute for each person (`RateLimitKind::Games`); leaving is free. 100 seats a channel. What
  one change costs is one short frame for each reader, as someone joining voice.

## 4. Conversations: in step 1

**In.** A direct or group conversation is a channel here, and two friends in a call are the likeliest to play. It costs one
check (`blocks_direct`) and one end (a new block). Nobody else can learn of it. Message requests that wait aren't readers, so
they get nothing. Forums are out: they have no chat for the row to stand over.

## 5. The app

**Client core** (`games/seats.rs`) keeps the seats, and one pure function says what to ask of the server, from: the game's
state, "shown where", idle, connected. Without a connection others' seats are forgotten. After every snapshot the app says
again what it shows, `PUT` or `DELETE`: no frame says which device holds your seat, and it doesn't need one. Who has no seat,
wants none and waits for no answer asks nothing. It doesn't take yours back if you have one by then (another device).
Without an answer it asks again after half a second, then less often, up to a minute; getting up never waits for that. A
request that's overtaken five times in a row counts as refused, and why is said. **A `game.left` the app didn't ask for is final:** the game stays open,
just yours, and nothing asks again.

### The dialog

Today each game has its own Play. Now one game is chosen with ↑↓, and the foot acts on it:

| The chosen game | Foot |
|---|---|
| Closed | **Just me** · **Play in #games** (Enter). In a conversation: **Play here** |
| Closed, and it needs a table, as Chess does | **Play in #games** (Enter) alone. By yourself its program has no table to sit at |
| Open | **Stop** · **Show**, and if it's shown in a channel **Keep it to myself**, which only gives up the seat |
| Stopped by itself | As closed, with why, and **Delete saves** where that helps |

Under the list: "People in #games see that you play." In a conversation "Seen in your conversation with Ada.": nobody's name
comes first, as people choose theirs. Where you may not write, in a forum, or with games off, only **Just
me** is there, with why. A game that needs a table says there that you wait for somebody, as long as nobody else plays it.
Where it can't be shown it has no button, with why. From a call's More it's the call's room, else the open channel.

### The row

It's **the top line of the chat, wherever the chat is**: over the messages, under the header, tabs, banner and call stage.
Beside a large share it stands on the chat there. On a panel's tab, and in "only the picture", it's away with the chat, and
the sidebar's sign remains. The bar for *your own* share stays above the header, and both can be there.

| State | Words | Buttons |
|---|---|---|
| One, two | "Ada is playing Lantern", "Ada and Bo are playing Lantern" | Play too |
| More | "Ada, Bo, Mira and 4 others are playing Lantern" (`room_row::all_of`) | Play too |
| You too | "You and Bo are playing Lantern" · *In its own window* | Show · Leave |
| Several games | "3 games here" · *Lantern, 2048 and Pong* | Show: a list, one line each. If one is yours: your line, and **2 more** |
| On its way | "Getting Lantern…" | Stop |
| Yours stopped | "Lantern stopped by itself" (only you see it) | Play again · Close |
| Windows, Linux / macOS 14 | as others · *Games run on Macs for now* / *Games need macOS 15 or newer* | none |
| A kind it doesn't know / you may not write | as others · *Update YAPP to play it* / nothing more | none |

- **Leave** closes the game, as Pong will need it. Pressing **Play too** on a second game keeps the first one open, unshown.
- **While you're invisible** Play too, Play here and Play again open the dialog on that game first, as it says who sees you.
  Going invisible while you're seen playing says so once.
- **Names** are cut at 24 characters, so "is playing" is always seen.
- **Failed to sit** while the game opened: it stays open, and a notice says "Nobody sees that you play: only some
  roles may write in #games."
- **Narrow** (under 400 points, so at 560 × 400 and beside a share): no faces and no second line, game first: "Lantern: Ada
  and Bo". One button; the rest is in the list. The text is cut before the button is.
- **Sidebar:** the `Game` icon, muted, at the channel's row or the person in the voice room. Never bold, never unread, no
  sound. Your own bar: "Playing Lantern", which goes to the channel.
- **Keyboard:** ⌘K "Play a game"; the row's buttons come after the header by Tab; Enter opens the list, Esc closes it.
- **Screen reader:** the row is a status. It speaks when a game *starts* in the open channel ("Ada is playing Lantern. Play
  too, button"), not for each person. The sidebar says "games, playing Lantern", and "Bo, muted, playing Lantern".

**Dropped from the page,** as the code has something simpler:

| On the page | Now | Why |
|---|---|---|
| The call's strip under a game in a text channel | Only in the call's own room | Elsewhere `live_call.rs` already has the faces over the voice bar |
| At 560 × 400: a bar, the game, the last message | "Only the picture", which is there, with its way back | Beside the sidebar 268 points are left, and a new layout would serve games alone |
| "Bo is coming back" | Waits for Pong | With a board each, nobody waits for Bo |
| A switch for each channel | A use in *Who can use this channel* | It's there, with roles |

## 6. Step 2: the game inside YAPP

- **The place** is `watch_and_talk`'s: a game is one more thing that `watching_large()` can be, with the chat beside it, its
  last message, or only the picture. One large thing at a time: opening a share puts the game away.
- **Put away, not closed,** when you open another channel, a panel, a page or a share. It stands still, silent. The row's
  **Show** brings it back. A box game goes on meanwhile, since others play.
- **Above it** is always a bar of ours, where no game can draw: name, faces, **Pop out**, **Only the picture**, **Leave**.
- **Pop out and back** keeps the page running: the same program shows its own window, or gives us its picture. YAPP
  remembers which you like, for this computer.
- **Keys.** They come to YAPP, which hands the game what isn't ours. A blue frame, "Your keys go to the game. Esc gives them
  back." In order: Esc, mute and push-to-talk, everything with ⌘ (Ctrl elsewhere), then the game. Enter or a click gives the
  keys. Focus never moves to a game by itself while you write. A dialog, menu or call over it takes them, and when that is
  gone they're back where they were; the game hears "released" for every key it held.
- **It stopped:** our words over an empty place, with Play again. The call and chat are in another program.
- **The way back:** on a system without the picture, or when it doesn't come within 2 s, the game opens in its own window and
  the row says so. That's step 1, complete. A switch in Settings › Developer turns the inside off, in case of trouble.

**After the approved pictures** (2026-12-27; where they differ from the above, they win):

- **No blue frame.** The line under the game says who has the keys. The usual focus ring is there only while Tab or Esc
  has put you on the game's place without giving it your keys.
- **One surface.** The channel's header goes over the game and the chat, with one hairline between them.
- **A panel or a thread** shares the chat's place, as it does beside a large share, and the game stays.
- **One game at a time inside.** Beginning another gives the first a window of its own, once the other is open. One that's
  refused or comes to nothing moves nothing.
- **It closed by itself** while it was large: its place says so, with Play again, as when it stopped. Put away, it's gone.
- **Not known to YAPP yet,** though they're in the pictures' bar: what kind of game it is ("10 min, for fun") and how many
  watch. They come with chess itself.

**As built in 2c** (2026-12-27; where it differs from the above, it wins):

- **The switch turns it on, not off.** Settings › Developer has **Play games inside YAPP** in a development build, on a Mac
  that can. A release has neither the switch nor the place, until it was tried on macOS 15 and 26.
- **GPUI keeps the keys.** Our view only shows the picture and never has the keys itself, so push-to-talk hears its press and
  its release as everywhere in YAPP, and the game is handed what's left.
- **⌘ ends what the game holds.** macOS doesn't say that a key came up while ⌘ is down.
- **The right button** is the game's once it has your keys. Before that it opens our menu.
- **The click that brings YAPP to the front** gives the game your keys and does nothing else in it.
- **It fell out:** a game that opens without a picture has its own window, and the row says so. That window comes to the front
  only if you pressed Play and did nothing since. One that was open already and is asked in has 2 s for its picture.
- **It doesn't answer:** the line under the game asks, with Wait and Close. Nothing of ours is in the game's place.
- **In a call, put away,** its tile shows the game's sign: the picture is in one place at a time, and as large as that.

**On for people** (2026-12-28; where it differs from the above, it wins):

- **On macOS 27 games open inside YAPP by themselves,** in releases too. On macOS 15 and 26 they keep their own window until
  somebody has looked there: then that version is added to `SEEN_ON`, and nothing else changes.
- **The switch turns it off,** as first planned: Settings › Developer › **Play games inside YAPP**, only where they can be.
- **More** in the bar opens the game's menu, which also has **Let it know me…** and **Forget me here** for a game with a
  program. The row that has them otherwise isn't there while the game is large.
- **After a dialog, a card or a menu** the keys are on the game's place, and a click or Enter gives them to the game again. One
  that closes by itself while you type would otherwise send the rest to the game.
- **What comes up after a wait over a game** isn't answered by what was meant for the game: in "Forget me here" Enter says no,
  and "May Chess know you again next time?" hears nothing for its first half second.
- **The board has room with its settings open.** The page's rule for low places was one that WebKit drops, so the other
  player's name and clock were pushed out at the top, also in any low window on a Mac.

**Measured in the app** (2026-12-27, macOS 27, a development build on a busy Mac): from a key to its change in the picture
18.6 ms, 95 % under 33 ms, with the time it takes to look at the screen. A game that stands still costs under 1 % of a core,
and so does any game put away. 200 moving squares cost as much for each frame as in a window of their own, but inside they
drew 96 frames a second against 59. YAPP itself costs the same with a game as without. A game is there 0.5 to 1.2 s after it
begins; once, right after a build, its picture didn't come in time and it had its own window.

**The trial on a Mac** (2026-12-25, macOS 27, one sharp display): yes, build it, **for games only**. The page stays in
`yapp-game`, behind the same walls (the attack run passed). macOS draws that program's picture in our place: it hands us a
number, over the pipe alone.

- **What held:** sharp; our menus and dialogs lie over it; cut cleanly by scrolling, never larger than its place; laid out
  anew 22 ms after a resize; a key is with the page in under 1 ms; empty by itself when the program ends. Put away it makes
  no pictures (0.5–0.7 % of a core, as much as a game standing still), and 1 ms to the next one when shown.
- **The app says when it's hidden:** another channel, or a window that's covered or minimised. The page can't notice.
- **Its own window from the start, unless all three hold:** the calls exist (Apple doesn't document them, and can change
  them); a number and "drawn" come within 2 s; somebody has looked at this main version of macOS. The app can't tell an empty
  place from a game, so the bar always has **Pop out** as well.
- **Push-to-talk:** our view tells the shell of the press **and** the release itself. Passed back the ordinary way, the
  release is lost and the microphone stays open. It's let go too when the game loses the keys or the window the front.
- **Windows and Linux keep today's window.** Windows needs a trial of its own; for Linux no documented way was found.

| Still open | Until then |
|---|---|
| Looked at on macOS 15 and 26 | Its own window there |
| Accents by dead keys, Japanese and Chinese typing; finished letters (å, é) do arrive | **Pop out** for games where you write |
| Two displays, sharp and ordinary | Not offered as sharp until somebody has seen it |
| A screen reader finds nothing in the game | **Pop out**, and the place says so when it's read out |
| The pointer's shape, scrolling, sound, 3D games, a real push-to-talk key, a notarised build | Walked before 2c is done |

**ADR-0021, first point, proposed:**

> 1. **A web page runs only in the game's own program,** `yapp-game`, with the system's web view through `wry`. YAPP's own
>    process never loads, parses or runs a page, and never links `wry`. **It may show the picture that program makes**, in
>    a place YAPP chooses and frames, and hand it the keys and the pointer meant for that place. Of the page, only its
>    picture comes back: no text, no address and no command. For games only, never for anything private, such as a page with
>    a sign-in. Where that isn't tried and safe, the game has a window of its own.

"The web view inside YAPP's window" stays turned down: that was about sharing our process. AGENT.md's sentence still holds.
The ADR changes with 2a, not before.

## 7. Threats

| # | What could go wrong | Guard |
|---|---|---|
| **T123** | A private channel, its game or its people reaching someone outside; what's played kept, logged or exported; someone shown who chose "Just me", or whose game never opened; playing "seen" after they left, were timed out, or lost the channel; a blocked person met in a conversation; someone sitting for another, or under a made-up name; a row used to flood a channel; an older app undoing a limit | Readers as the hub has them, rights read twice, a seat tied to its session; memory only; the server's own name for the game; the limits of section 3; the server keeps a limit an older app can't see |
| **T124** (step 2) | A page passing for YAPP, now that it's inside our window; a page getting keys while you write, or Esc never coming back; a picture of any size filling memory; any program of the same person that learns the number showing the picture (without control), or a game that broke out showing another program's in its own place | Our bar and frame; keys come to us first; sizes from our side only; the number travels only on the pipe and is never written down; clicks and keys go to the game alone; nothing of ours asks for a password there |

T124 comes with 2a, with the trial's sentence.

## 8. Slices: one pull request each

**1a** first and small. Then **1b** and **1c** beside each other: they share one line, in `version.rs`.

| # | What | Size | Tests that are written first |
|---|---|---|---|
| **1a. The wire** | `game_seats.rs`, golden files, `games_off`, the limit's and the audit's names with their words in the app, `GAMES_TOGETHER` not in any list yet, a frame the engine passes over | S | A golden file for each; an older app passes over the three frames; a seat with fields from section 1's table still reads; an unknown field in a request is refused |
| **1b. Server** | `games/seats.rs`, `hub/game_seats.rs`, routes, the switch with its migration, the one recheck, T123. The feature goes in `FEATURES` and `SERVER_ONLY_FEATURES` | M | Section 2 line by line, from two people's connections and an outsider's: someone outside hears nothing in the frame, the snapshot or an error; removed while sitting down; one who's back finds the snapshot right; two devices, the wrong one leaves; 30 s and back; signed out; time-out, lockdown, off; block in a conversation, and in a channel; a bot; the limit; `roles_matrix`; no name in the log |
| **1c. App** | `games/seats.rs` in client core, the dialog, row, list, signs, own bar, the switch's setting. Takes the feature out of `SERVER_ONLY_FEATURES` once 1b is in | L | The pure function, each state: no seat before Open, none after Closed, taken again after a snapshot, not taken again after a `game.left`, idle; the row's words, each line of the table; blocked people left out; 560 × 400; all of it by keyboard; what is spoken |
| **1d. One channel** | `ChannelUse::Games`, its migration, its line in the page | S | Needs `Post`; an older app can still save the page, and the limit stays; taken away while sitting |
| **2a. The picture** | `yapp-game` gives its picture, the ADR, T124, the attack run with it | L | Every wall as before; a program that ends, hangs or sends a wrong size |
| **2b. The place** | Game in `watch_and_talk`, bar, put away, pop out, with a stand-in picture. Beside 2a | M | Every way of putting away and back; one large thing at a time; narrow; by keyboard |
| **2c. Together** | Real picture in the real place, keys and pointer, the way back to its own window, the switch | M | Who gets each key, in order; "released" is sent; a dialog over a game; no picture in 2 s; push-to-talk let go in a game closes the microphone |

**On screen at the end:** 1b with 1c in two apps: the friend sees the row within a second and plays too; one is cut off, and
the row says so after 30 s; a third, outside the private channel, sees nothing. 2c: 2048 in a call, a dialog over it, only the
picture, popped out, its program killed.

**Then:** scores side by side (step 3), with Mute and the suggested line. Pong for two after the box's slices 2 and 3.
**Stop and ask why** if no friend used **Play too** two weeks after 1c, before more goes into scores or Pong. YAPP doesn't
count.

## 9. Left out

Starting from a link, inviting by name (a mention does it), a notification that someone plays, history, watching a page
without a call, and friends' lists: that's ["Playing"](2026-12-24-activity.md), with its own switch.
