# Networked games: how a game talks

**Status: approved by the founder** (2026-12-25), with all five picks in section 15. Slice 1 is on `main` (#679, and `score` with #696), and the first half
of slice 2, the table without a program, is built (#697), and so is the server's end of the program (#698). The rest is for 0.0.11 ([#764](https://github.com/EliasHanken/yapp/issues/764)), but the block world comes later ([#760](https://github.com/EliasHanken/yapp/issues/760)).
Code read at cda3d8aed. *Not checked* marks what nobody has tried, *read* what we know only from documents or source.
Sizes (S, M, L) are guesses. The trial is on `spike/net-games`, kept on one Mac and never merged. So is the one with Unity
and Godot (section 8), whose limits were decided the same day.

**The goal:** "to code a Minecraft-like game and play it in our app", in its own window or full screen, with the people on
the server.

**Decided by the founder:**
- **A game has no internet.** It says something to YAPP, YAPP adds who plays after that person said yes, and the maker's own
  bot gets it and keeps it wherever they like.
- **YAPP never runs makers' programs on its servers.** "We just create the architecture and systems needed for people to
  setup and host themselves." We looked at hosting them, and it's turned down.

**In short.** A page gets one small thing, `yapp`, to say and hear messages. They go through the app to **a table** on our
server. The table passes them to the others there, and to **the game's own program**, which its host runs and which calls
out to us as bots do.
The trial built all of it small: a clicker whose progress came back, and a block world with ten people. It works, and the
road is cheap. **The hard parts are people's names, the pointer, and what happens when the program's computer is off.**

**Two words.** The **maker** writes a game, the **host** runs its program: on a PC, a Raspberry Pi, a rented server. Mostly
one person. They may be two: Bo's block world can run at Tove's, for Tove's community, as people do with game servers.

## 1. The parts

| Part | What it is | Three uses or more |
|---|---|---|
| **The channel** | `yapp` in the page: say, hear, who's here | Any game below, and [scores side by side](2026-12-25-play-together.md) |
| **The table** | One game in one channel, on our server, in memory. It passes messages on and keeps none | Turn games, Pong, a shared world |
| **The program** | On the host's computer, with a database there. It holds what must still be there tomorrow | A clicker, a daily quest, a world |
| **The player** | A number, a name and a picture that one game gets after a yes | Everything with a program |

```
page ─▶ yapp-game ─▶ the app ─▶ OUR SERVER: the table ─▶ the others' apps ─▶ their pages
        (4 walls)     (a pipe)            │
                                          └──▶ the program, on the host's computer (it called us) ─▶ its database
```

**Who decides what's true** is the game's choice, not ours:

| | Who decides | For |
|---|---|---|
| **Nobody's program** | One player's page leads. If that one leaves, the next in line does | Pong or cards between friends |
| **The program** | It does. What it says is as true as its host is honest | A clicker, a leaderboard, a world |

Our server never decides what happens in a game. It passes on, checks sizes and rights, counts, and says who plays.

**A message goes to the players or to the program, as the page says.** How people walk goes straight to the others, since a
detour over the host's home costs time. A placed block goes to the program.

## 2. The three games it must serve

| | Clicker | Turns, daily quests | A block world |
|---|---|---|---|
| Up | "I made a lamp" | "I play this card" | Where I stand, 15 a second. "I put a block here" |
| The program | Counts by itself, keeps it | Checks the move, keeps the game | Checks the place, keeps the world |
| Down | What you had, the ten best | The table as **you** may see it | Pieces of world, others' blocks |
| On another computer | Same person, same number, so the same progress | The same | The same |
| When the program is off | You see it, and nothing counts | No move counts | Closed |

The clicker's page never says "I have a million". It says "one more", and the program looks at how fast. For games with
little to keep, a bot's own storage with us (1 MB, there today) is enough, so a maker needs no database at first.

## 3. The road

**A WebSocket of its own for each open table, app to server, and one for each program.** The same for every kind of game.

| Road | Verdict |
|---|---|
| **Our own WebSocket** (ADR-0019, point 6) | **Yes.** Works wherever YAPP works, names nobody's address, and we decide every limit |
| **The chat's own connection** | No. When its queue of 256 is full the person is cut off, and a game must never do that to a chat |
| **LiveKit's data channels** | Not now. Lost packets hurt less there (below), but a player would need a place in a media room, and roles, limits and the program would still need our table. **The page can't tell which road is used**, so positions can move there later without changing a game |
| **Straight from player to player** | No. Each would learn the others' home address |
| **We call the program** | No, as before. Our server would open addresses that others choose |

**What still stands in ADR-0019:** nothing of a game goes over LiveKit, a WebSocket for each table, no server of a maker's
that we call. **What changed:** the relay was turned down because it could be aimed at inside networks. A program that calls
**us** aims at nothing. That is how bots work today.

**Two ways to say something**, which is most of what makes it feel good:

| | For | When someone's line is slow |
|---|---|---|
| `say` | A move, a block, a card. Arrives, in order | Waits, up to 512 KB. Then that person drops out and comes back fresh. Nobody else waits |
| `now` | Where I stand. Only the newest counts | The older one is replaced, never queued |

```js
yapp.say({ card: 7 }, "program");      // or "all", "lead", or one seat
yapp.now({ at: [4, 12, 9], turn: 1.2 });
yapp.hear((message, from) => …);       // what came before the first `hear` waits, and comes first
yapp.me; yapp.people; yapp.lead;       // {seat, name} or null, who's here, the seat of whoever leads
yapp.program;                          // whether the program is there
yapp.score("4 of 6 tries");            // for the row, as the game says it
```

**As built** (#697): `"all"` is the *others*, `"lead"` is whoever leads, also when that's you. An ear hears
`{here: {me, lead, people}}` from `"yapp"` each time that changes, and `{missed: true}` after a line that dropped: the table
keeps nothing, so a page then asks whoever leads how things are. At no table, `yapp.me` is `null` and what's said goes
nowhere. **Leading** is whoever has been connected the longest. Who comes back after a dropped line keeps the seat and goes to
the end of that line, so the lead never jumps back.

**How it goes** (#696): `yapp.score("4 of 6 tries")` stands on the player's line in the channel, as the game's own word:
`Lantern says “4 of 6 tries”`. An empty text takes it back. It's 1 to 40 characters in one line, without hidden ones;
anything else changes nothing. It belongs to the seat and not to the table, so a game for one has it too, and nobody at
the table hears it. The app sends the first at once and then only the newest, every 2 seconds at most; the server takes 40
a minute from one person and holds it to the community's word filter. It's gone with the seat, when another device takes
over, and when the player changes tables. What a page says is for where it's seen then: the app doesn't say it again in the
next channel or at the next table, nor what it said while nobody saw it, and the server takes it only for the table it names.
In the row, quotes and the dots between people are taken out of it. The feature is `games.score.v1`, the route `PUT /v1/games/seat/score`.

**With a program** (#698): `yapp.program` says whether it's connected, and `{here: …}` comes again when that changes. What's
said to `"program"` while it isn't goes nowhere. The program hears who sits where and what's said to it, and **not what pages
say to each other**, with `"all"`, `"lead"` or `now`: a page tells its program what it should know. It answers to all or to
one seat, or says with `now` how things stand. Who leads doesn't change when a program is there.
At no table `yapp.program` is `false`, but for one case: the app gave the seat up as nobody was at the computer for 10 minutes.
Then the line is fine, and any input there sits the player down again.

**What a program connects to:** `GET /v1/bot/games`, a WebSocket, with its app's token in the header. One line of JSON a
message, both ways:

```json
{"here":{"table":"…","game":"Blocks","people":[{"seat":3,"player":"…"},{"seat":4,"player":null}]}}
{"tables":["…"]}
{"say":{"table":"…","from":3,"m":{"card":7}}}
{"gone":{"table":"…"}}
{"forget":{"player":"…"}}
```

`here` comes each time somebody comes or goes. **Each time the program connects** it's told all of it anew: a `here` for every
table, also where nobody moved, then `tables` once with all it's at, and only then what pages say. A table where somebody
plays alone can come later, when the server has no room for one more of those; it keeps its name. A ping comes every 5 s,
also without a table, so after 12 s of nothing at all a program knows that its line is dead and connects again. It says
`{"say":{"table":"…","to":"all","m":…}}` or `"to":{"seat":3}`, `{"now":{"table":"…","m":…}}`, and `{"forgot":{"player":"…"}}`
once it has. A game is linked to its app by whoever runs the server, in the game's note
([self-hosting](../self-hosting.md)). The words are in `crates/protocol/src/game_program.rs`.

**A table is part of the seat** of [Play together](2026-12-25-play-together.md), so whatever ends the seat ends it, and no
right is asked twice. There can be **several tables of one game in a channel** (two pairs at chess): without a wish you sit at
the oldest with room. The connection opens only once a page listens or says something, so 2048 costs nothing.

YAPP puts this in the page itself, so nobody can ship an old or changed copy. **On the pipe** everything a page says goes
out as `talk` and one line. The window checks length, rate and control characters first, so a page can't write one of the
window's own words.

**Messages wait for the first `hear`.** An engine listens long after its page is there, and who's at the table comes first of
all. In the trial Unity missed that, and its land stayed empty (section 8). So YAPP's part of the page keeps what comes, up
to 1 MB: every `say` in order, of `now` only the newest from each. If more comes, the page is told at its first `hear` that
something is missing, and it comes in afresh. It's never dropped in silence.

## 4. What we measured

25 December, M5 Pro on macOS 27, busy with others' builds, in the window's own program with all its walls. The server was a
small stand-in on the same Mac and the delay was made up. **So: nothing from a real line, a real server or Windows.**

**The way itself**

| What | Result |
|---|---|
| Page to app and back, 100 bytes to 16 KB / 60 KB | 1 / 3 ms, slowest 4 |
| The most a page takes | 43 MB a second. It piled up 31 MB doing so, so the window has to hold back |
| A page that writes other words, 70 KB, or 20,000 messages at once | None got through as a word of ours; what was over the limit was dropped, and the page went on |
| The attack run with the channel on: ways out, leaving, asking, ending | **0 wrong, 0 not known** (section 13) |

**Together.** Others walk at an even 4.3 m a second; the page shows them two updates late, so that it can fill in between.

| There and back | You see others as they were | Your own block | Others see it |
|---|---|---|---|
| 0 ms | 133 ms ago | at once | after 11 ms |
| 50 ms | 180 ms ago | at once | after 62 ms |
| 150 ms | 273 ms ago | at once | after 163 ms |

That's at 15 updates a second and the same for 1, 4 and 9 others, with nobody ever standing still. With 20 a second it's
33 ms less, with 10 it's 66 more (at 50 ms). **For building and walking that's good. For a shooter it isn't, and we shouldn't
promise one.**

**Lost packets are what hurts.** On a road that keeps order, one lost packet holds back all behind it:

| | 0.5 % lost | 1 % | 2 to 3 % |
|---|---|---|---|
| Measured with the stand-in, 50 ms: someone stands still | 1.9 % of the time | – | 7.3 % |
| Worked out, 50 ms: our road / one that skips | – | 2.8 / 0.4 % | 8.2 / 1.3 % |
| Worked out, 150 ms | – | 8.6 / 0.4 % | 24 / 1.3 % |

So a game should go on guessing for 200 ms when it hears nothing. The trial doesn't, it stands still; the example of slice 7
will. If friends still feel it, `now` moves to LiveKit. **That is the test for reopening it.**

**Traffic,** ten people walking, 20 updates a second:

| | Received | Sent | Messages sent |
|---|---|---|---|
| Each passed on at once | 12 KB/s | 103 KB/s | 1,790 a second |
| **Gathered for 33 ms** | 12 KB/s | 88 KB/s | 253 a second |

With what each message costs on top (about 80 bytes for TLS and TCP, *worked out*) that's 243 and 108 KB/s sent. So we
gather: it cost 8 ms. In an evening of three hours our server sends 1.1 GB, and its plan has 20 TB a month (*read*). The
stand-in took 2 to 4 % of one core.

**What the real server takes** (*measured 2026-12-27 with #697*). **On a Mac with an M5 Pro, not on the small server,** and
over plain connections, so without what TLS costs. A release build on its own, a minute each, with
`apps/server/examples/table_load.rs`; other work kept the Mac busy meanwhile. Two people chatted, a line every 0.6 s:

| | Processor, of one core | Memory | Sent, without what TCP adds | A chat line is there: half / 95 % / the slowest |
|---|---|---|---|---|
| Nobody plays | 0.2 % | 29 MB | – | 14 / 27 / 42 ms |
| One table, ten walk | 1.0 % | 25 MB | 162 KB/s | 14 / 29 / 45 ms |
| 20 tables, ten walk at each | 10.0 % | 92 MB | 3.2 MB/s | 15 / 26 / 39 ms |
| Three full tables that say all they can, and one where ten walk | 1.6 % | 45 MB | 4.0 MB/s | 13 / 27 / 37 ms |
| **The worst:** 20 full tables, everybody says 1 KB nearly 30 times a second | 31.8 % | 107 MB | 4.0 MB/s, of the 140 they want | 10 / 17 / 28 ms |
| The same where all may send 256 KB a second | 13.3 % | 105 MB | 256 KB/s | 14 / 26 / 35 ms |

Nobody was cut off, and beside the three full tables the ten who walk were heard in full. It's the number of messages that
costs, not their size. **The worst took 95 % of a core at first:** each message looked at everybody who waited. Now it looks
at its own table and at whoever is first. The line said here was longer than the stand-in's above, so ten who walk send 162 KB/s and not 88. A shared core
of a small server is slower than one of this Mac's, by how much we don't know. **So it's still to be measured there before
many play.**

**With a program** (*measured 2026-12-27 with #698*), in a container with what our small server has: two cores and 4 GB, with
the server and its database in it. Those who play, the program and the two who chat came from beside it. **It's still this
Mac:** the server was built for Intel and ran translated, and its cores are faster than a shared one. Over plain
connections. Each of ten tells the program where they walk, 20 times a second, and it tells everybody 15 times a second:

| | Processor, of one core | Memory | Sent to players | A chat line is there: half / 95 % / the slowest |
|---|---|---|---|---|
| Nobody plays, before and after | 0.5 and 0.6 % | 34 and 58 MB | – | 9 / 15 / 40 and 10 / 15 / 19 ms |
| One table, ten walk, no program | 3.0 % | 35 MB | 161 KB/s | 10 / 18 / 31 ms |
| **One table, ten walk, with a program** | 2.7 % | 40 MB | 97 KB/s | 8 / 12 / 14 ms |
| The same, beside three full tables that say all they can | 4.1 % | 70 MB | 4.0 MB/s | 9 / 14 / 16 ms |
| 20 tables, ten walk at each, one program for all | 15.5 % | 100 MB | 1.0 MB/s | 9 / 16 / 27 ms |
| **An hour:** one table, ten walk, with a program | 5.2 % | 76 MB | 97 KB/s | 14 / 49 / 266 ms |

A minute each, but for the hour, in which nobody was cut off and 6,001 chat lines came. **Half of the lines and 95 % came no
later than without a game.** The hour and what follows ran while others' builds kept the Mac busy, which slows everything in
the container, so we took turns, four minutes each, twice. Nobody plays: 48 / 115 / 200 and 50 / 114 / 183 ms. Ten and their
program: 43 / 117 / 521 and 34 / 91 / 460 ms. **The single slowest line of 401 took longer with a game, both times.** We don't
know why, and on a quiet Mac it didn't. **So we measured again** the same day, with the limits as they are now and the Mac
less busy: eight turns of four minutes, 401 chat lines in each.

| Turn | A chat line is there: half / 95 % / 99 % / the slowest |
|---|---|
| Nobody plays | 7 / 13 / 19 / 43, 7 / 13 / 20 / 138, 8 / 22 / 57 / 154 and 7 / 14 / 62 / 285 ms |
| **Ten and their program** | 8 / 14 / 20 / 45, 8 / 15 / 21 / 78, 7 / 11 / 15 / 17 and 6 / 9 / 11 / 13 ms |

**A game made no line later, the slowest ones neither.** Whatever slowed single lines before was the Mac. With a game the
server took 2.1 to 3.2 % of a core and up to 48 MB. **Twenty who play alone, each with the program,** a minute: 4.1 % and
50 MB, chat 6 / 17 / 23 / 51 ms. Twenty tables of ten once more: 17.9 % and 103 MB, chat 12 / 25 / 53 / 56 ms. It's still
to be measured on the small server itself.

At 20 tables the program came to its own limit of 1 MB a second, so
players heard it 8 times a second and not 15: at this pace one program has room for ten tables of ten. A program has to go
on listening while it waits to be heard. The first one we wrote didn't, and was cut off at 20 tables because too much waited
for it. The guide has to say so.

**The world.** A piece is 16 × 16 × 48 blocks, 12 KB. Packed it's 0.4 KB as nature, 0.9 KB when people have built all over
it. What you see at the start, 121 pieces, was there after 90 to 480 ms (once 980), and 441 pieces after 440. A block was
saved in about 1 ms, 4 at the slowest, and after a restart the program read all 121 back.

**3D in the web view,** 1,800 × 1,400 pixels:

| | A whole picture, nothing holding it back | Memory, of the 1 GB allowed then |
|---|---|---|
| The usual view, 40,000 triangles | 1 to 2 ms | 330 to 390 MB |
| Far view of a built-up world, 545,000 | 3 to 5 ms, slowest 9 | 590 to 720 MB |

- 60 a second leaves 16.7 ms, so there's room. **In Low Power Mode we saw 30 a second.** With it off, later that day, it
  was 60.
- First picture 0.3 to 0.6 s after Play. three.js is 2.2 MB of the package.
- **Memory is the wall a maker meets first,** not speed. The guide says so with numbers.
- **An ordinary Windows laptop: a guess,** 5 to 10 times slower at drawing, so the usual view at 60 and the far one not.
  Nobody has tried.
- **Sound:** the web view can compute it. Hearing it is *not tried* in this trial.

## 5. Who is who

**Without a program,** a game's page gets a seat number and a name for each at the table. Everyone there sees them in the row
anyway, and the page can't tell anyone else. **Not the picture yet** (#697): a page has no internet, so we would have to hand
it the picture itself, up to 16 of them, and no game asks for it so far.

**With a program, the pages know no more than the program does.** Mira's page is by the same maker, so a name it knows is a
name the program can learn. So Ada sits at the table only after the question, and whoever comes as a guest is "Guest 3" on
*everybody's* page. Only YAPP's own row and bar say that it's Ada.

- **The player's number is made at random for each person, app and community,** and kept by us. So two games can't put their
  lists together by it, and neither can two communities.
- **Said honestly:** a name and a face are easy to recognise. The number stops lists from being joined by machine, not by
  eye. And a bot that may also read messages can tell who "Ada" is; the admin's page says so (section 9.6).
- **A bot names players by that number** in its panel or message, and our server fills in the name. When someone has taken
  it back, it reads "Someone". So a leaderboard needs no list of who is who at the maker's.
- **As a guest:** "Guest 3", a number for this one time. Whoever comes back is somebody new to the game.
- **Taking it back** throws the number away. The program is told to forget it. **We can't make it:** what it has, it has,
  and we say that. Playing again asks again, and starts anew.
- **Kept by us:** person, app, community, number, since when. It's in the account's export and goes with the account. What
  is played is never kept or logged.
- **Not given, ever:** the account's id, address, e-mail or status. Nor which channel it is, unless the bot reads it.

**As built** (#698), stricter than the above in four places:
- **The program gets a seat and, after a yes, a number. Never a name.** Who has one is for the server to fill in, in panels
  (#699, below). In a game with a program every page is told "Guest 3" for everybody, also after a yes, since a page would pass a
  name on. A yes brings no names to the pages either (section 9.1).
- **In panels, as built** (#699): the program writes the number where a person's id goes, in a row, among people or for who a
  button is pressed for. The server keeps the page as it's written and puts the person there each time somebody reads it, so
  the program never gets a name back. It does that for the numbers of that app in that community, and only for somebody who
  can read that channel, and who said yes in an app whose question says that a panel may name them (`games.names.v1`). Anybody
  else, and whoever took it back, reads as "Someone else" in a row, and as somebody not in the channel among people. As
  somebody takes it back, whoever has such a page open is told to read it anew. Not in messages yet. **A press on a panel tells the program who
  pressed,** as on every panel: beside their own row, that's the number and the name together. The question says so.
- **But for a page that comes with the server** (chess): there page, program and server are one party, so the page shows
  who sits there, as in a game without a program. The program still hears seats and numbers alone. The app says
  which package the open window plays, and the server compares it with the page in its own program each time it would
  give names. Once the bot is taken from everybody, or switched off in the community,
  no page there hears one any more, whatever an app still believes.
- **It isn't told which channel a table is in, and a table in a channel its bot can't see isn't there for it.** Otherwise
  someone who's kept out of a channel could follow it through a program of theirs. So a private channel's people let the
  bot in first, as for anything a bot does. A page that says something to `"program"` there is heard by nobody.
- **The number belongs to the app where it was added.** Removing the app from a community throws the numbers away, as it
  does what the bot stored. Added again, everybody is somebody new.
- **Taking it back** makes that person get up from the game first, or the seat would tie the old number to the new one. The
  program is told to forget at once, or when it next connects, and again each time until it says it has, for **30 days** at
  most. After that we let go of the number too: a host who hasn't answered for a month won't, and the number is the last
  thing here that says there was somebody.
- **A yes counts from when they next sit down.** Said at the table, it would tell the program who the guest there was.
- **With the account** the person is gone from the tables at once, and each app is told to forget at a moment of its own
  within **7 days.** Told in the same second, two hosts could see that they knew the same person.
- **What the page stores** could name a person as well as our number does. So a game with a program has one store for each
  community, only for whoever said yes there, and a new one after they took it back. A guest has none: it goes with the
  window, and the window starts afresh for another channel or after getting up. A game that gets a program starts with an
  empty store. Games without a program keep things as before. An app that doesn't know this (`games.program.v1`) isn't
  offered such a game.

**What remains.** While a window stays open its page remembers, so a guest who loses the line for a minute, or comes back to
the computer after a while, is somebody the *page* knows, though we give them a new seat. If a yes was said or taken back
meanwhile, on any device, the page starts afresh before it's at the table again. What a page learned before its game got a
program, and passed to others in that sitting, isn't taken back. And a page can tell one computer from another by how it
draws, how fast it computes and what fonts there are: no store has to do with that.

## 6. Trust

| Who | What they can try | What holds | What's left |
|---|---|---|---|
| **A game's page** | Send out what it learned | Only its table and its own program hear it. Same four walls | Whatever you type **in** a game goes to its host. The bar says who that is |
| | Flood | Limits in the window, again in the app, again on the server | |
| | Show something ugly it got from another player | Approved games; leave; report the game | Our word filter doesn't reach into a game |
| **A player** | Change the page and lie: walk through walls, "I won" | A program may check. Without one, nothing does | **A game without a program can be cheated by anyone who wants to** |
| | Speak for others | The server writes who said it, never the page | |
| | Bother someone who blocked them | As in a voice room: both can be at a table. YAPP's own row and menus hide them for you. **The game doesn't** (*changed with #697*): every page gets the same names, or a page could tell the table who blocked whom | In a game you may read their name |
| **The program and its host** | Collect who plays, and when | A number of its own for each person, one question, guests | The host knows when you play |
| | Reach the players' computers | It can only send messages to a page that's behind the walls | |
| | Lie about scores | Nothing | They're the host's scores, and we call them that |
| | Send too much | Its own limits: what's over them waits, and nothing more is read from it (*changed with #698*, so nobody has to pause it) | |
| **Our server** | Read, change, drop everything at a table | Nothing. As with messages | |

**We never say "can't be cheated".** We say who counted: "Scores by Bo".

**Limits** (first guesses from the numbers above, each one constant):

| | |
|---|---|
| One message | 16 KB with `say`, 1 KB with `now`; 64 KB from a program |
| A seat | 30 messages and 32 KB a second up, both kinds together. The window drops what's over; the server drops nothing, it reads that one connection more slowly |
| A program to one seat / to all it serves | 256 KB a second, and no more at once / 1 MB a second, and 600 messages a second, whatever is in them (*added with #698*) |
| A program and somebody whose line is slow (*added with #698*) | It fills at most 256 KB of the 512 KB that may wait for them. What's more waits at that table, and the other tables go on. After 10 s they're cut off and come in afresh, or one person could hold up all tables of a program |
| Programs' connections (*added with #698*) | Other people's: 50 on the server, 10 for all communities of one owner. YAPP's own bots have places of their own, as each has a connection for every community that added it: 200, and 20 for one owner. So nobody shuts out the games of others by themselves; several accounts together still can. 3 of one app in one community, while they take turns. Each is looked at every second while there's a table for it, and every 10 to 15 seconds while there's none, which costs the database three small queries. Whatever is changed through the server counts at once. A change from the command line is noticed with the next look |
| A program, beside that (*added with #698*) | What it says and hears counts in what the table and all tables send, and waits for its turn as one more player. 1 MB may wait for it, then its connection ends. 256 KB of what it said may wait for a turn, then nothing more is read from it. One connection for an app in a community: a later one takes its place |
| A table | 16 people, watchers included |
| Somebody alone with a program (*added with #698*) | 20 tables, counted apart: people who play alone never keep friends from playing. A table more than that has no program until there's room, and the page sees that it isn't there. When friends leave, whoever stays keeps the program |
| The server | 20 tables with more than one person; then the row says "Too many games are going on. YAPP tries again soon", and the app asks about once a minute |
| Sent by one table (*added with #697*) | 2 MB a second. Sixteen who walk take a fifth of it; sixteen who say all they may would make it 8. Then a `say` waits and of `now` the newest does |
| Sent by all tables together (*added with #697*) | 4 MB a second, or what whoever runs the server sets. 20 tables of ten who walk take 1.8 to 3, by how much a game says of each step. It's 34 Mbit/s of a line that carries calls too. What it costs the processor is under Measured |
| Whose turn it is (*added with #697*) | Where a table or the server has sent all it may, it's shared by bytes: each table gets as much as any other, each player as much as any other at their table. Whoever needs less, as people who walk do, hardly waits |
| No sign of life (*added with #697*) | 15 s, asked for every 5 s while others are at the table, and after every 32 KB sent, so a slow line that takes what comes isn't cut off |
| Connecting to a table (*added with #697*) | 20 times a minute and 3 at once for each account |
| Sent for all games of a community / of the whole server | 50 GB / 500 GB a month, until an admin / whoever runs the server sets another number |
| Waiting for one slow person | 512 KB |
| Waiting for a page's first `hear` | 1 MB |
| Memory, the window and all of the web view | 2 GB; less on a computer with little memory (section 8) |
| A page that doesn't answer | After 5 s we ask, after 3 minutes it's closed (section 8) |

**Not built with the table (#697):** the 50 and 500 GB a month, which need a count that outlives a restart and a place where
an admin sees it (9.6). Until then only the limits a second hold: 4 MB for all tables, which without a pause would be 10 TB a month. **They have to
come before anything that people leave running for days.**

**Two yeses:** whoever runs the server approves the **page**, as today. Whoever runs a community adds the game's **app**, as
any bot, with one more right: `games`.

**What it costs whoever runs the YAPP server.** Nothing runs there for a game, but everything passes through. *Worked out*
from what we measured, with what TLS and TCP add, for a world where everybody walks all
the time (15 updates a second, 20 for the ten):

| At the table | **Sent, for each player and hour** | Received, for each | Sent to the whole table, an hour |
|---|---|---|---|
| 2 | 8 MB | 8 MB | 16 MB |
| 5 | 30 MB (not gathered) | 8 MB | 150 MB |
| 10 | **38 MB** (85 if not gathered) | 10 MB | 380 MB |

**Limits count what our server sends,** and so does every number people read. It grows with the square of the people, since
each hears of all others. Coming in adds 0.1 to 0.5 MB of world. A clicker or cards need under 1 MB an hour (*a guess*).
**An admin sets one number,** the GB a month our server may send for all games of the community, and reads beside it: "50 GB
is about 130 hours of ten people in a world". At 80 % the admin and the hosts hear of it. At the end no new table opens
until the next month, and those going on may finish the evening.

### The program's home: one helper for panels and games

**Yes, one, and it has to be one.** A clicker has a game *and* a panel with the ten best, out of one database. A bot has one
token and one connection, and a second one throws the first out. Two helpers would do that to each other all day.

| The same as for a panel | Different for a game |
|---|---|
| A folder with a program and a note | The note has a part `[game]`, beside or instead of `[panel]` |
| One line from YAPP, with a code that works once | – |
| The helper has the token, the program never sees it | It asks for the right `games` as well |
| Starts with the computer, on Windows, Mac and Linux | – |
| Errors, *Copy for your AI*, waiting longer after each failure | – |
| Lines of JSON in and out, in any language | **The program stays.** A panel's is started for each press; a world can't be. The helper refuses `stays` today and has to learn it |
| One connection for events | A second one, for the tables |

- **The name is wrong then.** `yapp-panel` and `panel.toml` are out with 0.0.7. The new one is called for both (*YAPP helper*,
  `yapp-helper`, `yapp.toml`), and the old line and the old note go on working.
- **"Always on" is the panels' work, not ours:** starting with the computer, and the small download for another machine.
  This plan uses it as it comes. For a Raspberry Pi the download has to exist for Linux on ARM.
- **When the program stops,** the helper starts it again and tells our server, which knows within a second. **Players see
  nothing for 5 s,** as most restarts are over by then (9.2). When the whole computer goes, nobody tells us: the helper
  gives a sign every 5 s, and we notice when two are missing. What wasn't saved is gone: save first, then answer.
- **Bo's program on Tove's computer can do what Tove can,** like any download. We say so before the first start.

**As built** (#701, the first part): a panel's `panel.toml` may have a part for the game, and one helper keeps both with one
link.

```toml
run = ["python3", "panel.py"]
every = "1m"

[game]
run = ["python3", "game.py"]
```

- **The program reads and writes the words of section 3,** a line of JSON each, on its input and output. One more is there:
  `{"away":true}`, when the line to the tables is gone and nobody hears it. What's for its maker goes to its errors.
- **Its line lives as long as it does,** so the server knows at once when it stops, and the helper keeps nothing of the game.
  Started again, after 1 s and up to a minute if it goes on stopping, it hears every table anew.
- **When all stops,** its input closes, and on Mac and Linux it gets the system's sign too. It has 3 seconds to save.
- **The right `games` for an app made in YAPP:** once a game names the app, its card on the page Apps has a box, "**Run
  Lantern, and hear what people do in it**", for whoever may approve apps (`POST /v1/installations/{id}/games`). It names
  every game, and the app sends which it named: if others name the app by then, the server refuses and they look again. The
  yes is to the app, so it holds for games that name it later too, and the card says so. Without a game that names it there's
  no box, and the server refuses. To take it back the app is uninstalled, as with its other box.
- **Started with Start in YAPP** both begin and stop together. The question before shows the two programs, and comes again
  when one of them is another.
- **Not yet:** a game without a panel, and the new name.

## 7. Full screen, its own window, and the pointer

**Full screen: the window, not the page.** A page's own full screen stays off (`locks/mac.rs`): there it could pass for
YAPP or for the system's sign-in. Our button makes the *window* full screen, and in it our bar comes down for 5 seconds at
the start, whenever the window gets the keys again, and whenever the pointer touches the top edge: "Small Blocks, a game by
Bo · Esc".

**The pointer** (*read* in WebKit's source, and tried as far as goes without being in front):

| Question | Answer |
|---|---|
| Can the Mac's web view hold it? | Yes. It asks the program through two methods Apple doesn't document, and without them it's refused |
| Do our walls allow it? | **Not today.** Our policy lacks the word `allow-pointer-lock`, and the page got exactly that error. With it added the page got one step further, to "requires the window to have focus" |
| Can a page take it by itself? | No. It needs a real click, a page that's in front, and our yes |
| Who lets it go? | WebKit does when the window, the page or the keys go elsewhere. Esc too, but **in the page's own process**, so a page that hangs would keep it |
| So how do people always get out? | **Our window hears Esc first,** never the page. It takes the keys from the page, and then WebKit must let go without asking it. *Built in the trial, not yet pressed by anyone* |
| Can a page grab it again at once? | No. After that it takes a new click |

- **Esc is never the game's.** Games open their menu with another key (the guide says Tab), or when they notice that the
  pointer is free, which every web game does anyway.
- **Beside the chat the pointer is never held.** There the page's window is out of sight and has no keys by the system's
  rules. A game that wants the pointer says so in its note, and its place offers "Open in its own window". Turning with the
  arrow keys, or with the button held, works everywhere, and **every game must be playable that way**: it's the keyboard rule.
- **Windows:** the pointer isn't known yet. The full screen is as decided above: F11 is the window's, Escape leaves it,
  and our bar says so for four seconds. A page's own stays off.

**Push-to-talk.** It works only while YAPP's own window has the keys (`push_to_talk.rs`), so **in a game's own window you
can't talk with it today.** The app has to tell the game's window that one key; the window passes on "down" and "up" and
never gives it to the page. It's let go when the window loses the keys, closes or breaks. Mute works the same way.

## 8. Engines: three.js, Godot, Unity

People may know an engine already. **Unity and Godot both start in our locked window as it is today, on a Mac.** One is a
small block world we made in Unity, the other Godot's own demo game *Truck Town*, its files untouched.

**One land, two engines.** A player in Unity and one in three.js stood at the same table, with the same messages and the
same program behind it. Both got the same 12 blocks in the same order, and each saw the other. The program can't tell which
engine is talking. **So the channel needs nothing special for an engine.**

| | Works | What it takes |
|---|---|---|
| **three.js, Babylon, Phaser, plain pages** | **Today** | Nothing. Tried with three.js 0.188 |
| **Godot 4, exported without threads** | **Starts today.** A large game needs the new limits below | That's its default since 4.3 (*read*). The engine is about 40 MB unpacked, of 64, so the game itself gets 24. *Not tried:* Godot talking through `yapp`. C# projects can't be exported (*read*) |
| **Unity, compression "Disabled"** | **Today** | A page that fills the window: Unity's own is 960 × 600 and was cut off. Data cache off, or it may keep a second copy in the game's 64 MB (*a guess*) |
| **Unity as it exports by default** (gzip) | **Yes, since [#700](https://github.com/EliasHanken/yapp/issues/700)** | Nothing: `games add` unpacks its `.gz` files. An app from before that can't open them |
| **Godot with threads or extensions, Unity with native threads** | **No** | They need `SharedArrayBuffer`. It's missing in our web view, even with the two headers that engines ask for |
| **Either engine's own networking** | **No** | The page has no internet. They talk through `yapp` instead: Unity by a small `.jslib` file and `SendMessage`, Godot by `JavaScriptBridge` |

**Measured** on 25 December on the M5 Pro, macOS 27, Low Power Mode off, a window of 1,800 × 1,400 pixels behind others, with
Unity 6000.7.1 (its built-in pipeline). Other builds ran at the same time. The other players were made up, and all of it
ran on this one Mac.

| | Unity, 9 others | three.js, 9 others | Godot's demo, alone |
|---|---|---|---|
| Package | 14.9 MB | 2.1 MB | 49.1 MB |
| From start to picture | The whole land in about 2.3 s, 0.85 s of it after the page began | The land 0.5 s after the page began | First picture in 1.0 to 1.2 s |
| The very first time | Land 1.2 s after the page began, longest silence 0.2 s | – | Picture in about 6 s. **After choosing a truck, silent for 21 s** |
| Memory | 480 MB, 610 at the start | 400 MB | 0.7 to 0.8 GB in the menu, **1.1 to 1.2 GB** driving |
| Pictures a second | 60 | 60 | 60 |

The content policy refused nothing. In Godot, keys and mouse work (pressed by a script), and the sound's worklets load. **No
person had played either when this was written:** holding the pointer in Unity and hearing the sound wait for one.

**Unity's four ways to pack,** the same world each time:

| Compression | Files | The window today | With the trial's two changes |
|---|---|---|---|
| Disabled | 14.9 MB | Runs. With Unity's own page the land stays empty: the first messages came too early | Not tried again |
| Gzip, the default | 5.0 MB | Doesn't start, `.gz` left out | Runs, with Unity's own page: the whole land is there |
| Brotli | 3.6 MB | Doesn't start, `.br` left out | Runs |
| Brotli with "Decompression Fallback" | 3.7 MB | Doesn't start, `.unityweb` left out | Runs; Unity's loader unpacks it itself |

The two changes were the waiting messages (section 3) and taking those names. For gzip and Brotli the trial's script
unpacked the files before packing the game. The attack run with both changes: leaving, keeping and ending, **0 wrong**. The
ways out showed nothing wrong either, but that run was cut short right after them, and asking and the right button were left
out. **Slices 1 and 4 run all of it again.**

### What changes in the window and on the server

**Decided on 25 December, after the trial.** Lengths and sizes marked *proposed* are ours to set and easy to change.

1. **A silent game is asked about, not closed.** Today 5 seconds without an answer end it. Godot's demo was silent for 21 s
   the first time, preparing its graphics, and over 38 s on a busy Mac. We ended it as "stuck", probably before that work
   was saved, so each new try could start over. Now our bar asks after 5 s: **"The game is busy. Wait or close."** It goes
   away by itself when the game answers. *Close* ends it at once. After **3 minutes without one answer** (*proposed*) it's
   ended for good, also when somebody pressed *Wait*: that's about five times the longest we saw on a busy fast Mac. The
   memory limit and Esc hold all the while.
2. **2 GB of memory, less on a small computer.** *Proposed:* a sixth of the computer's memory, never over 2 GB and never
   under 1. So 2 GB from 12 GB on, and 1.3 GB on a computer with 8, which is just enough for Godot's demo.
3. **Messages wait for the first `hear`** (section 3).
4. **`admin games add` takes what engines make, or says no.** *Built* ([#700](https://github.com/EliasHanken/yapp/issues/700)).
   Until then it wrote "left out: …" and added a game that couldn't start.
   - **`.gz` is unpacked** as the game is added and keeps its name, since that's the name the page asks for. Our 64 MB and
     2,000 files count what comes out, and unpacking stops there. The digest is made afterwards.
   - **`.unityweb` is taken as it is.**
   - **`.br` waits for a decision on a library** (below). Until then it's refused, with the way out: "These files are packed
     with Brotli. In Unity, set Compression Format to Gzip or Disabled (Player, Publishing Settings), and build again."
   - **Any other file we'd leave out stops the adding too,** with its name. Whoever runs the server can say to go on
     without it (`--leave-out`). Hidden files and links stay out as before.
   - **Also refused:** a file packed twice, a broken or cut-off one, two whose names differ only in `.gz` or in capitals,
     and a Godot game exported with threads.
5. **Packages travel packed with gzip.** *Built.* The server keeps a packed copy beside each package
   and sends that to an app that asks for gzip; older apps, and games without a copy, get the package as it is. Unity's 14.9 MB become 5.1, the demo's 49 become 20 (*worked out* from the files).
   The app stops unpacking at 64 MB and checks the digest on what came out, as it does now.

**The library for `.br`:** `brotli-decompressor` 6.4.2, by Dropbox, in Rust, only unpacks. Licence "BSD-3-Clause/MIT",
both on our list. The download is 0.3 MB and brings two tiny ones along (`alloc-no-stdlib`, `alloc-stdlib`, BSD-3-Clause).
It would be in the server only, never in the app; what it adds there is *not measured*. **Our advice: not yet.** Gzip is
Unity's default, Brotli has to be chosen, and the refusal says what to do. Gzip needs nothing new: `flate2` is in our build.

**The package limit stays 64 MB unpacked** for now. Godot's demo is 49 of them. Allowing 200 would open the door when
somebody brings a real game.

### For makers

**What we ship** (slice 8), the same for Unity and Godot: say and hear in the engine's own language, a page that fills the
window, the export settings that work, a pretend table to try it without YAPP, and one small example. For Unity the talking
was about 60 lines. It should use the newer pipeline (URP): the built-in one is smaller and needs no packages, but Unity is
phasing it out. The world took about 900 lines and half an hour of an AI's writing; a build takes 20 to 100 seconds.

**When the leader goes.** Without a program one page leads, and it can be gone at any moment. The guide says:

- **Look at `yapp.lead` each time you hear `{here: …}`.** If it's you now, go on from what you know. So let every page keep
  the whole state of the game, not only the leader's.
- **What you said to the leader may be lost.** If the computer fell asleep it takes up to about 20 seconds until YAPP says
  that somebody else leads. Say it again to the new one, with a number, so that it doesn't count twice.
- **Whoever comes back doesn't lead.** They hear `{missed: true}` and ask the leader how things are. A leader answers with
  the whole state, to that seat alone.
- **Don't stop for somebody who's silent.** Go on without them after a while the players can see.

**Two traps in Unity,** met in our very bare project; a usual one may not have them:

- **.NET's `DeflateStream` stopped the game** in the web build ("Unreachable code should not be executed"). We unpack with
  80 lines of our own C#. Or let the page do it: the web view can unpack gzip.
- **Unity's code stripping took out something the engine itself calls** ("Unable to find method ProcessResults"), and the
  game stopped as it started. This `Assets/link.xml` keeps it:

  ```xml
  <linker>
    <assembly fullname="UnityEngine.ContentLoadModule" preserve="all"/>
  </linker>
  ```

Sources for what's *read*: [Godot, exporting for the web][godot], [Godot 4.3's web export][godot43], [Godot and
JavaScript][godotjs], [Unity, technical limits][unity], [Unity, compression and headers][unitydep], [Unity,
threads][unitythr], [Unity, memory][unitymem], [Unity and JavaScript][unityjs].

## 9. The experience

**For the drawings.** It goes on from the approved page (row, dialog, place beside the chat, the bar above a game) and
changes none of it. **New** marks what isn't there. Names: Ada plays, Bo made *Small Blocks*, Mira is a friend, Tove runs
the community *Northside*.

**Three kinds of game, three buttons.** A game's note says which it is; the row and the dialog follow.

| Kind | Example | On the row | Button |
|---|---|---|---|
| **A board each** | 2048, a clicker | "Ada is playing Lamp Factory" | **Play too** |
| **A match** | Pong, cards | "Ada wants to play Pong" · *One place free* | **Join**, or **Watch** when it's full |
| **A place** (**new**) | A block world | "Ada, Bo and Mira are in Small Blocks" · *3 of 10* | **Come in** |

### 9.1 Finding a game, and the one question

| Moment | What Ada sees | Mouse | Keyboard |
|---|---|---|---|
| **Finding** | *Play a game*: each game with picture, name, its kind in words ("A place for up to 10"), "by Bo", and small signs: *Works by keyboard*, *Holds the pointer*, *Closed* | Press a game, then a button in the foot | ⌘K "Play a game", ↑↓, Enter |
| **Starting** | The place opens at once with our words: "Getting Small Blocks… 3 of 8 MB" | Stop | Esc stops |
| **The question** (**new**), once for each game. The page starts only after it | A card over the game's own start picture, a file in the package (**new**). Never the world: the program hears nothing before the yes | One of three buttons | **Enter answers nothing.** Tab to a button |
| **Playing** | The game. Under our bar for 5 s: "Your keys go to the game. Esc gives them back" | Click in the game | Enter on the game |

The question, word for word, as built (#699). It asks for less than was planned: a program never gets a name.

> **May Small Blocks know you again next time?**
> Small Blocks is made by Bo. Tove added its program here, and YAPP doesn't run it. It can keep what it's told, and whoever
> runs it could work out who you are if they see you play, or read your name on its panel. If you say yes, it gets a number
> that stands for you in this community. What it keeps for you is there again on your other computers, and its panel may show
> your name, such as in a list of the best: YAPP puts it there. From the game the program gets what you do in
> it, and never your name, picture or address. If you press a button on that panel, the program is told who you are.
> **[ Yes, know me ]  [ Play as a guest ]**  Not now
> *As a guest you're somebody new each time.*

- **For a game that comes with YAPP:** "Chess comes with YAPP and its program runs on this server. If you say yes, it gets a
  number that stands for you in this community, what it keeps for you is there again on your other computers, and its panel may
  show your name, such as in a list of the best. From the game its program never gets your name, picture or address. If
  you press a button on that panel, the program is told who you are."
- **Where its bot may read messages,** one more line: "Its bot can also read messages in the channels it's in."
- **It comes as you press Play in a channel,** once for a program in a community, and nothing runs before the answer. *Just
  me* asks nothing, and in a conversation everybody is a guest.
- **A guest is one until YAPP quits;** that's written down nowhere. In the game's list "Let Small Blocks know me…" is for
  whoever changes their mind. It counts from the next time they open the game.
- **When it can't be asked** whether you said yes already, you aren't asked and play as a guest.
- **Not asked** when a game has no program: then nothing leaves the table. The row already shows that you play.
- **Asked again** when it gets another host or wants more than before: "Small Blocks now also wants to …" (0.0.11).
- **In front of others:** in the game you're "Guest 3" to everyone, but in one that comes with YAPP. YAPP's own row and bar still say it's you: friends see
  who plays, the game doesn't.

**Taking it back:** Settings › Privacy › **Games that know you**, with a row for each game and community, also those you've
left, and since when; and in the game's list while you play. **Forget me here** asks first:

> **Should Small Blocks forget you in Kitchen?**
> You get up from its table, and a game that's going on may count as lost. Small Blocks is asked to delete what it has about
> you here. YAPP can't check that it does. Its panel doesn't show your name any more. If you play again, you start as somebody new.

For YAPP's own games the third sentence isn't there. The game's window closes, and what it kept on this computer goes.

| Goes wrong | Reads |
|---|---|
| No games on this server | "No games here yet. Whoever runs this server can add some." |
| The program is off, for a game that needs it | In the list: "Closed. It runs on Bo's computer, off since 20:41." The button is **Tell me when it's open** |
| Windows, Linux | "Games run on Macs for now." The row still shows who plays |
| The picture doesn't come | "Small Blocks didn't start." **Try again** · **Close** |

### 9.2 A world with friends

**Who's in it now** stands in three places that agree: the row over the chat, the game's bar (faces, then "+4"; press for
the list), and the small sign at the channel on the left. The list (**new**) shows name, face, *guest*, *away*, and who
leads if there's no program.

| Moment | What people see | Press |
|---|---|---|
| **Coming in while others play** | Our words: "Coming in…", then the game. Those inside: the face joins the bar, no sound, no message | **Come in** |
| **Full** | "10 of 10 are in." | **Tell me when there's room** · **Watch**, if the game can |
| **The line drops** | The game stays and stands still under a thin strip: "Trying to reach YAPP…". After 5 s the picture dims. Others see *away* at your face. Call and chat do what they do today without a line | Nothing. **Leave** is there |
| **It's back** | Under 30 s: the strip goes, and you're in your old seat. Later: "You were away too long. **Come in again**" | Enter |
| **Your line is slow** | A small sign by your own face, with "Your connection is slow" on it. Never in the middle | – |
| **Bo's computer goes away while people play** | If only the program stopped, our server knows within a second, and people see nothing for 5 s. If the whole computer went, it takes up to 10 s to notice. Then the strip: "Bo's computer isn't answering. **What you do now isn't kept.**" The game decides whether one can go on | **Leave** · **Tell me when it's back** |
| **Still away after a minute** | A world closes: our words over the dimmed picture, "Small Blocks is closed. It runs on Bo's computer, and that's off. **What's saved there comes back with it.**" A clicker stays: "You can look, but nothing counts" | **Tell me when it's open** · **Close** |
| **You make a move while it's off** (cards, a quest) | "Your move didn't arrive. Cards runs on Bo's computer, and that's off. **Make it again when it's open.**" The table keeps nothing, so nothing waits. The page takes the move back | **Tell me when it's open** |
| **Bo closes it on purpose** | "Bo closes Small Blocks **in 5 minutes**." Then as above, with "Bo closed it for today" | – |
| **It's back** | "Small Blocks is open again." The game starts from what was kept. Those who asked hear of it once | **Come in** |
| **Our server restarts** | As when the line drops. Everyone comes back by themselves within a few seconds. The world is with the program, so nothing is lost | – |
| **The game was updated meanwhile** | Those inside go on in the old one. Ada comes and reads: "A new version is out. Bo and Mira still play the old one." | **Ask them to switch**. On theirs: "Ada would like the new version. **Switch now**". Once all have pressed it or gone, the new one opens for everyone. Bo, as host, can close the old one |
| **It doesn't answer for 5 s** | On our bar: "The game is busy." It may only be preparing. The strip goes when the game answers; after 3 minutes YAPP ends it (section 8) | **Wait** · **Close** |
| **It took too much memory, hung or broke** | Our words over an empty place: "Small Blocks stopped: it used too much memory." The call and the chat go on | **Play again** · **Tell the maker** (9.5) |
| **Someone is taken out of the channel** | Theirs closes: "You can't play here any more." The others see the face go | – |

**Nobody comes in to an old version.** The server offers one approved package for each game, by its digest, and deletes the
one before; apps drop it too. Letting Ada in would mean keeping and handing out what was replaced, perhaps for a fault.

**No program** (Pong between friends): when the leader goes, the next in line leads and the game says so itself.

### 9.3 Beside the chat, its own window, full screen, and back

```
 beside the chat  ⇄  its own window  ⇄  full screen
   the start          Pop out           ⌃⌘F, or the button
```

| | Beside the chat | Its own window | Full screen |
|---|---|---|---|
| **Our bar** | Always: name, faces, **Pop out**, **Only the picture**, **Leave** | Always, in the title bar: name, faces, microphone, **Back to YAPP**, **Full screen** | Comes down from the top edge, 5 s at first |
| **The chat** | Beside it | In YAPP's window | No. New mentions show as a small number on the bar, never over the game |
| **Holds the pointer** | Never | If the game asks and you click | The same |
| **The call** | Faces in the strip | Faces and rings in the bar (**new**) | In the bar when it's down; who speaks shows for 2 s in the corner, if you want (**new**, off at first) |
| **Mute, push-to-talk** | Yours as always | Yours, passed on by the window (**new**) | The same |

The page keeps running through all of it. YAPP remembers for each game which one you liked.

**How one gets out, always in this order,** and the bar shows the next step:

| You are | Esc does | The bar says |
|---|---|---|
| Holding the pointer | Frees it. The game sees that and shows its menu. **Our bar shows for 3 s,** with what comes next | "Click to go on. Esc again leaves full screen", or in a window "… gives your keys back" |
| In full screen, the bar away | The bar comes down, with the keys on it | "Esc again leaves full screen" |
| In full screen, the bar there | Leaves full screen | "Your keys go to the game. Esc gives them back" |
| In its own window or beside the chat | Keys go to our bar, or back to YAPP | "Click or Enter to go on" |

⌘Tab, ⌘W and closing the lid also free the pointer. ⌘ keys are never the game's. **A game that hangs can't keep you:** Esc
is ours, and after 5 seconds our bar offers **Close** (9.2).

| Goes wrong | Reads |
|---|---|
| You click into a game beside the chat that wants the pointer | On the bar: "This game holds the pointer. **Open in its own window** ⏎" |
| A call comes in while you hold the pointer | The ring sounds, and the bar comes down with **Answer** · **Decline**, and "Esc gives the pointer back" |
| A dialog of YAPP's needs you | YAPP's icon says so. Nothing ever covers or frees a game by itself, or a page could make you wait for it |

### 9.4 What the rest of YAPP shows

**That's "interconnected": the parts we have, used as they are.**

| Where | What | Which part |
|---|---|---|
| **The row** over the chat | Who plays. One second line: how many, then the program's own words after a dot, 40 letters: *"3 of 10 · Building the bridge"* | Seats, and one text field (**new**) |
| **A person** in a voice room, among friends | The sign, "In Small Blocks", **Come in** if you may | Seats, ["Playing"](2026-12-24-activity.md) |
| **A tab** in the channel | The ten best, today's quest, who built what: rows with your own marked, bars, a chart | The bot's [panel](2026-12-23-app-panels.md) |
| **A map** | *Not yet.* Panels have no picture, only planned ones. Until then: "Where people are" as rows | – |
| **A message** | "🌉 Bo finished the bridge." By the bot, with its name | `messages:write`, which the admin ticks. The guide says: only what people would tell each other, at most a few a day |
| **Activity, and a sound** | Only what **you** asked for: *Tell me when it's my turn / it's open / there's room*, on the game's ⋯, each off at first. "Your turn in Cards · #games" | **New and small.** A game can't ping anyone who didn't ask. 5 a day for each game |
| **Roles** | The program hears for each player whether they may manage this channel, yes or no, so Tove can reset the world and Ada can't | Roles, as one word |
| **The call** | Nothing. The game doesn't hear it and can't tell that there is one | – |

### 9.5 The maker

Bo has an idea and an AI, and has never written code. **It goes like panels, with the same words and the same helper.**

| Step | What Bo sees and presses | Goes wrong |
|---|---|---|
| **1. The idea** | Settings › Apps › Make your own › **A game** (**new**, beside *A panel*). Two questions: its kind (the table above), and "Should something still be there tomorrow?" (yes means a program) | – |
| **2. Copy for your AI** | One text: the rules, `yapp` in full, the limits with numbers, one whole example of that kind | – |
| **3. Alone, no server** | The folder has the page and, if any, the program. One line runs it: **a page in Bo's own browser with a stand-in for the table,** two tabs are two players. *Slow line* (0, 50, 150 ms) and *lose some* are buttons there | Each problem in one sentence with what to change, and **Copy for your AI** |
| **4. In YAPP, only Bo** | "Try it in YAPP", **on a Mac for now**; steps 1 to 3 work on any computer. The real window with the real walls, on Bo's computer, from the folder. The program linked with a code, as a panel's | "It loads a font from the internet. Games have none. Put the file in the folder." |
| **5. Two friends** | **Ask friends to try**: up to 5 people by name, for 14 days, where whoever runs the server allows it for this maker. They get "Bo asks you to try Small Blocks. **Nobody has looked at this game yet.**" · **Try it** · **No** | Not allowed for Bo: "Whoever runs this server has to look at a game first. **Ask them**" |
| **6. For all** | **Ask for a look** sends it to whoever runs the server, with what it wants written by us (9.6). Status: *waiting, look at this, approved* | A no carries one line back |
| **7. An update** | The same button. The page needs a new look; the program changes whenever Bo wants. "3 people play the old version" | A program that doesn't fit the page: Bo's program is told the page's version and should say so |
| **8. Errors** | The game's page: running or not, who plays now (a number, not names), the last errors of the page and the program for a day, each with **Copy for your AI** | **Tell the maker** from a player sends the page's last error, never what was typed |

**As built** (#702, step 3): `yapp-panel play` in the game's folder says an address on this computer. Its page opens
players, shows who is at the table and how it goes for them, and has the buttons: a line that's 50 or 150 ms late, one in
five of `now` lost, and *Drop the line*, which plays what happens when somebody's Wi-Fi goes for a moment. The game gets
the same `yapp`, limits and rules for what it may load as in YAPP, and its program runs beside it if the folder's note has
one. The folder is read anew each time a player is opened or loaded again, so a change is there at once. What's wrong is
said on that page and in the terminal. What's wrong with the program stays there until it has run well for ten seconds,
also when the page is opened anew. What the game or its program wrote stands there in quotes, short and on one line, since
Bo gives it to an AI.

It isn't a wall: the page runs in Bo's own browser, as any page does. The game has an address of its own, apart from the
page with the buttons, and its rules name only that one. Calls, and leaving the page for another, are stopped by a header
that only Chromium knows (tried in Chromium 159): **in Firefox and Safari a game can still do both.** All players share
what the page saves, as they're in one browser, and the page with the buttons says so.

**As built** (#702, steps 1 and 2): *A game* stands beside *A panel* and *A bot that answers* where the server has games. It
asks for a name alone. The two questions aren't there: the AI asks what the game is, and a game that needs a program of its
own can't be made here yet, which the text says. The server hears nothing of it: step 5 and 6 are later, and until then
whoever runs the server adds the folder. The example in the text is [Last Match](../../examples/last-match).

**Keeping it on.** Bo's game has a program, so its page in YAPP asks one thing more: **Where should it run?** Three cards,
each with the signs of its systems (in the drawings from our own set, not these).
*The same page as a panel's*, once "always on" is there.

| Card | Says | Good for |
|---|---|---|
| **This computer** 🪟 🍎 🐧 | "Open while this computer is on and awake." | Trying, an evening with friends |
| **A small computer at home** 🐧 | "A Raspberry Pi or an old laptop that's never switched off. No need to open anything in your router." | A world for friends |
| **A server you rent** 🐧 | "Always on. A few euros a month, paid to them, not to YAPP." | A community |

| Step | What Bo sees | Goes wrong |
|---|---|---|
| **1** | "Get the helper", for the chosen system. On this computer it's already there | "This download is for another kind of computer" |
| **2** | "Put the game's folder there", with a picture of what's in it | – |
| **3** | "Paste this line", with **Copy**. YAPP waits, with a moving dot, and then: "**BO-PI is here.** 🐧" | "The code ran out. **New code**" · "Nobody has used it yet. Is that computer online?" |
| **4** | One switch: **Start with the computer** | "This system didn't let us. Here's what to do" |
| **5** | "Now switch it off and on once. We'll tell you when it's back" | – |

Afterwards the game's page always shows: *"Running on **BO-PI** 🐧 · since Tuesday · starts with the computer · 3 playing"*.

| Bo wants to | Presses | Then |
|---|---|---|
| Know when it's off | On from the start: "Tell me when it's off for 10 minutes" | "Small Blocks is off since 20:41. BO-PI isn't answering", in Activity |
| Close it for tonight | **Close…** | Players get 5 minutes, and "Bo closed it for today" |
| Move it to another computer | **Run it somewhere else** | "1. Close it here. 2. Take the whole folder along, **your world is in it**. 3. Paste this line there." The old one stops by itself |
| Not lose the world | The guide: "Your world is one file in the folder. Copy it while the game is closed" | – |
| Let Tove host it | **Give it to a host** makes a folder without Bo's data, token or names | Tove: *Host a game*, a sentence on what running somebody's program means, then the same five steps |

**On a laptop** the page says it before, not after: "Friends can only play while it's open."

**The program, in any language.** Three doors to one thing: our Rust SDK; the wire itself, one JSON object at a time, for
those who have a WebSocket already, like a bot in JavaScript; or the helper, which holds the token and the connection and
gives a program lines to read and write, as for panels (section 6).

```json
{"table": 4, "from": 2, "player": "p_7Qm…", "name": "Ada", "said": {"made": 1}}
{"table": 4, "to": 2, "say": {"saved": 41}}
```

**First examples:** the clicker, cards by turns, the block world.

### 9.6 The admin

**Whoever runs the server** looks at the page: the files, licence, pictures and sounds, as today with a command; later here.

**Tove, who runs the community,** adds the app. What it wants, in our words and never the maker's:

> **Small Blocks** · a game by Bo · looked at by whoever runs this server
> - People here can play it together, up to 10.
> - **Its program** gets the name and picture of whoever says yes, and what they do in the game. It runs on a computer of
>   **Bo's**, not on this server.
> - This server sends about **38 MB an hour for each player** when ten play. For all games here it may send **50 GB** a
>   month. Change
> - It may keep a page in a channel, and **write messages there**. ☐
> - It can't read your messages. *(or: **It can also read messages in channels it's in, so it can tell who's who.**)*
>
> **[ Add to Northside ]**  Cancel

**Afterwards,** Details › Apps › Small Blocks:

| Shows | Presses |
|---|---|
| *Running at Bo's, on BO-PI* or *Off since 20:41* | **Write to Bo** |
| Who may play: the channel's own *Who can use this channel* | Change |
| How much it uses: hours, the most at once, GB sent this month as a bar of what all games may. Sums, never who | **Change the limit** |
| Its last trouble: "Sent too much, held back twice today" | **Tell Bo** |
| | **Pause** · **Remove** |

- **Pause** at once: tables end with "Tove has paused Small Blocks". Panels stay and say so. **Go on** undoes it.
  *(Built first, for #708: Pause is the app's "Disable" under another name, so nothing new is stored. Everybody gets up at
  once and reads that it's paused, and so does whoever presses Play. What Pause does is said over the
  button. Still to come: who paused it, which the log has. Uninstalling the app undoes the pause, for a game whose program isn't official: so a
  community keeps such a game out only while its app stays there, paused. "Not this game here" can come the day somebody
  asks for it.)*
- **Remove** asks first: "Small Blocks and its page in #games go. What it wrote in the chat stays. People's progress is on
  Bo's computer, and removing doesn't delete it."
- **It paused itself:** "Small Blocks sent far too much three times in an hour, so YAPP paused it." **Go on** · **Remove**.
- Whoever runs the server sees the same for all games, and **Stop all games**.

**YAPP never shows** maker, host or admin who played how long.

### Rules for every drawing

- Our words are never where a game can draw, except over an empty or dimmed place, and there with our frame.
- Everything by keyboard; Enter never says yes to the question or to Remove.
- At 560 × 400 the game is *Only the picture*, the strip is one line, and faces become a number.
- A screen reader hears the bar, the strip and the question. In the game it hears nothing, and the list says so.
- Dark and light; no movement in the strip with *less motion*.

## 10. Changes to other plans

- **[Play together](2026-12-25-play-together.md)** stays whole and comes first. Its seat gets what it foresaw (`places`,
  `part`, `away`, `table`), and the answer to sitting down names the table. Its step 3, scores side by side, needs a page
  that can say something: **that's our slice 1, so build it once.** `yapp.score` is the line.
- **[Web games](2026-12-24-web-games.md):** its slice 3 ("messages between them") is this plan. Its slice 4, live sites, is
  needed less now.
- **[Panels](2026-12-23-app-panels.md):** a row's `person` may also be a player's number. "Make your own" gets a second
  kind. The helper becomes one for both, and "always on" is built there.

## 11. One road, not two: the Play box

**Frankly: two ways to make a game are one too many now.** Both need windows, walls on three systems, a guide, examples and
someone who looks after them. The goal now, and what friends already make, are web games. The two games planned for the box,
Pong and a drawing game, can be web pages too.

| | Web games with a table | The Play box |
|---|---|---|
| Who can make one | Anyone with an AI, an engine, or a web page from last year | Someone who writes Rust, for a drawing list we invented |
| 3D | Yes | No |
| Works on | Mac; Windows perhaps from January; Linux not | Mac today; two walls to build. Linux would be possible |
| The walls | The system's web view: large, and we can't mend it | Two small walls of ours |
| Who counts | The program, on the host's word | Our server |

**What the founder's decision means for it.** The box had two halves. One ran on the player's computer. The other, `rules`,
was a maker's code **on our server**, in a sandbox beside it. That is hosting, only a small one, with a service to
watch and Wasmtime's fixes within days. "Only games we approved, run by whoever runs that server" is the same thing under
another name. **My pick: not at all.**

Whoever wants a score they can trust runs the program themselves, on any machine of their own.

- **Slice 1 stays for now** in development builds, where it costs nothing. **Slices 2 to 5 stop.** When Pong works as a page
  (slice 5 below), we take the box out, as code nobody uses still has to be looked after.
- **One place where it could return:** in the *helper*. If people host each other's programs, a sandbox on *their* computer
  would protect them. When that happens, and not before.
- **What it costs, said plainly:** Pong between two friends has one page leading, so a clever one can cheat. Linux has no
  games until its web view is tried. And the box's better walls are gone, so **looking at each game before it's offered
  matters more, not less.** Watch that no release has the box.

## 12. Slices: one pull request each

After Play together's 1c. Slice 1 can go beside its 2c. The clicker comes before anything shared.

| # | What | Size | Done when |
|---|---|---|---|
| **1. The channel** | `yapp` in the page, `talk` on the pipe, limits in window and app, `score` on the row. In the window and beside the chat. Messages wait for the first `hear`; "The game is busy. Wait or close"; 2 GB of memory | M, 2 PRs | A game that listens after 5 s misses nothing. One silent for 20 s goes on, one silent for good ends after 3 minutes, and *Close* works meanwhile. A game's "4 of 6 tries" stands on a friend's row. The rude page (other words, too long, too many) gets nothing through. The whole attack run holds with all of it |
| **2. The table, and the program** | Server only: the WebSockets, `say` and `now`, gathering, limits, the right `games`, players' numbers, forgetting | L, 2 PRs | A test program and ten made-up players on a server as small as ours for an hour: **chat is no slower**, the numbers of section 4 again, one player with a dead line holds up nobody. A wrong token, another community's table and a seat that isn't yours get nothing. **First half built (#697):** the table, with the app's end of it, so that two pages can talk, and the dead line. **Second half built (#698):** the program, `games`, the numbers, forgetting, and the hour in a container as small as our server (section 4). On the small server itself nobody has run it |
| **3. The clicker** | The app's end: the question, guest, forgetting (0.0.10); program off and back, names by number in panels (0.0.11) | M | The friend's clicker or ours: progress comes back on another Mac, the panel shows the best ten, *Forget me here* makes that name "Someone" |
| **4. Make your own, and host it** | The helper learns `stays` and the tables, under its new name; the stand-in table in the browser, the guide, the checker, *Try it in YAPP*; *Where should it run?* on what panels built for "always on". **`games add` unpacks `.gz`, takes `.unityweb` or says no; packages travel packed** (its own PR, waits for nothing) | L, 4 PRs | **Unity's default build starts,** and one that can't is refused with the setting to change. Someone who can't code gets a small game going with their AI in an evening. **It's still there after the computer was off and on,** on Windows, Mac and Linux. One helper keeps the clicker and its panel. **If two people can't, stop and mend this first** |
| **5. Together** | Say to all, the leader, places, watching, coming late, away. Pong for two as a page | M | Pong with a friend in another town. The leader pulls the plug and the game goes on |
| **6. Pointer, full screen, talking** | Section 7 on the Mac, and the bar in its own window | M | The walk in section 13, all of it. Push-to-talk held while the window goes away: the microphone is off |
| **7. The block world** | The example with its program and a guide of its own. Guessing on, pieces of world, memory kept under 600 MB | M | Four friends build for an evening. **The world is there the next day,** and nobody asked for a way out |
| **8. Unity and Godot** | A small package for each (section 8, "For makers") with one small example each, and a page of the guide | M, 2 PRs | A new project in each engine talks at a table within ten minutes, by the guide alone. **A player in Unity, one in Godot and one in three.js in the same small game.** Nothing of others in the examples |
| **9. Friends try it, admins see it** | Asking friends, asking for a look, use and pause, errors for the maker | L, 2 PRs | A game goes from Bo's folder to the list without the command line |
| **10. Windows** | Channel, pointer and window there, once its walls had their second clean run | M | The attack run there, and 60 pictures a second on an ordinary laptop, or the plan says otherwise. Unity's and Godot's examples start there too |

**Later, when asked for:** packages over 64 MB (section 8), a wall round somebody else's program in the helper (section 11),
`now` over LiveKit (section 4), Linux, a picture or map in panels.

**Stop and ask why** if after slice 4 nobody but us has made one, or after 7 friends play one evening and never again.

## 13. Threats, the walk, and what isn't known

**Threat rows,** for slice 1, 2 and 6. T130 is the last one used on any branch today.

| # | What could go wrong | Guard |
|---|---|---|
| **T131** the channel and the table | A page speaking the window's own words; flooding the window, app, server or a friend; speaking for another; a table, or that there is one, reaching someone outside the channel; one slow person holding up the rest or the chat; what waits for the first `hear` growing without end; a page that looks busy to stay; what's played in a log | One line, checked, under its own word; limits three times; the server writes who; readers and rights as for seats, asked again when they change; own connection, own queues; 1 MB may wait; *Close* is ours and works at once, 3 minutes at most, memory and Esc watched meanwhile; nothing kept, only counts |
| **T132** the game's program, its host and the player | A program learning who someone is before the yes, from another player's page, or across games; names after it was taken back; a question that promises more than the app's rights allow; another's token at a table; a page or program that got approved and then changed; someone taking *Friends try it* for approved | The number is made by the yes; pages get what the program gets; names filled in by the server when read; the question's sentence made from the rights as they are then; a right of its own, the community's own token; the page by its digest, and the program's word is never ours; the sentence on it, 5 people, 14 days |
| **T133** full screen and pointer | A page passing for YAPP or the system; a pointer that doesn't come back; push-to-talk stuck, or its key told to a page | Only the window goes full; our bar at start, at each return and at the edge; Esc heard by the window alone; "up" sent at every loss; the page never gets that key |

**T116 (web games) changes** with slices 1 and 4: its 5 seconds and 1 GB, and a small packed file that unpacks into a huge
one, on the server as a game is added and in the app as it arrives. Both stop at 64 MB, and the digest is checked on what
came out. The *Limits* in the [web games plan](2026-12-24-web-games.md) change with them.

**The attack run with the channel on** (`trial/run.py ways leaving asks ends`, macOS 27): 0 wrong, 0 not known. *Not run:* its
other parts, and anything with `allow-pointer-lock` in the policy, which slice 6 has to attack.

**The walk** (nobody has done it: it needs a person, and the window in front). In the trial's folder, `./walk.sh 50 4`:

1. Click into the world. Does the pointer go, and turning with the mouse feel right?
2. Esc once: pointer back, and `trial esc` and `trial pointer free` in the terminal. Click: it's held again.
3. Hold it, then ⌘Tab, a click from Spotlight, another space, sleep and wake. Free every time?
4. Type `full`. Again 1 and 2. Then `full` once more. Is the picture right on a second display?
5. Low Power Mode off, in System Settings: are there 60 pictures a second in front, as there were behind?
6. `./walk.sh 0 9`, `./walk.sh 150 9`: do the others walk smoothly? Does E, a lamp, feel immediate?

**What we don't know**

| Question | Cheapest way to find out |
|---|---|
| Everything on Windows: pointer, speed, `yapp` in WebView2, Unity and Godot | Its attack run in January, then a friend's laptop |
| Everything on Linux, engines too | Its web view has to be tried first |
| How it feels on a real line with lost packets | Slice 5 with a friend, and LiveKit only if it's bad |
| Our server's cost, on two shared cores that also carry calls | Slice 2's hour, with its second half |
| Whether Esc always frees the pointer, and whether Apple keeps those two methods | The walk; then a test in the attack run on each new macOS |
| Sound in a 3D game, on speakers in a call | The walk of slice 7 |
| Unity and Godot with real people: the pointer, the sound, how it feels | The founder plays both, then slice 8 |
| Whether 3 minutes and a sixth of the memory are right on slow computers | Godot's demo on a friend's older laptop, the very first start |
| Godot talking through `yapp` | Slice 8's example |
| A usual Unity project, with URP and packages: size, memory, the two traps | Somebody's real project |
| Whether people keep a program running at all. **The plan stands on it** | Ask after slice 4 and two weeks. If not, more games that need no program, never hosting |
| Whether one Raspberry Pi carries a world for ten | Slice 7's example on one. Our stand-in used 24 MB of memory on a Mac |
| The traffic, away from this Mac | Slice 2's hour |

## 14. The decision records, proposed

Not accepted, and not in the records yet. They change with slice 1 and 2, once the founder has said yes.

**ADR-0021, point 5, new:**

> 5. **The window knows nothing of the person by itself.** It gets no token and no folder but the game's own, and a clean
>    environment. All it needs comes over a pipe from the app. **The page may say and hear messages through that pipe**, one
>    line at a time, under a word of their own, limited in length and number by the window and again by the app. It never
>    learns an address or an account's id. Of people at its table it may know a seat, a name and a picture, and where the
>    game has a program, never more than that program was given.

**ADR-0021, point 7, new:**

> 7. **A page's score is never believed.** It's shown as what the game says. A game's program may count for itself, and then
>    it's the word of whoever hosts it, and named so. YAPP vouches for no score.

**ADR-0021, new points:**

> 8. **A game talks only over our server's table:** to the people at it, and to its own program, which its host runs on a
>    computer of theirs and which connects to us as a bot does, with the right `games`. We never call a program, and never
>    run one. The game still has no internet.
> 9. **A program learns who plays only after that person's yes,** by a number that is different for each app and community.
>    The person can take it back.
> 10. **The page's own full screen stays off.** The window may go full screen, under a bar of ours. A page may hold the
>     pointer after a click, in a window of its own only. Esc belongs to the window and always frees it, without the page's
>     help.

**ADR-0021, "ADR-0019 stands for the Play box…", new:** "ADR-0019's box isn't being taken further as a second way to make
games (its own note says what stays)."

**ADR-0019, a note at its top:**

> **Changed 2026-12-25 (proposed):** the box isn't taken further. Slice 1 stays in development builds until web games can do
> what it does. The founder decided that YAPP never runs makers' programs on its servers, and `rules` beside the server
> (points 3 and 6) was one. **What holds, for every game, is point 6's second half:** a WebSocket for each table, apart from
> the chat's and from LiveKit. The server passes on and checks; it doesn't decide a game. Points 7 and 9 live on in ADR-0021.

**ADR-0019, under "Alternatives", the relay, new:**

> - **A relay to the maker's own server.** Turned down where *we* would call it: that can be aimed at inside networks.
>   Since 2026-12-25 a game's program may call *us* (ADR-0021, point 8), which has no such aim.
> - **Running makers' programs ourselves,** in a sandbox or not. Turned down by the founder: people host their own.

LiveKit's data channels stay turned down there, with their sentence: "Only if a lost packet is felt."

## 15. What the founder decided (2026-12-25: every pick)

1. **One way to make games?** Web games for everything, and the Play box ends after its first slice, its rules on our server
   too, since that would be hosting. *Pick: yes.* Costs: Pong for two is on the players' honour, and Linux waits.
2. **May somebody else host a maker's game?** Bo makes it, Tove runs it for Tove's community, as with game servers. Players
   see "runs here at Tove's". *Pick: yes.* Tove has to trust Bo's program on their own computer, and we say so.
3. **One question before a game's program learns who you are,** with "Play as a guest" beside it, and *Forget me here*
   later. *Pick: yes.* It's one more press the first time.
4. **May friends try a game nobody has looked at?** Up to 5 people by name, for 14 days, where whoever runs the server allows
   it for this maker. *Pick: yes, in slice 9.* The walls are the same, but it bends "only approved games".
5. **Mouse-look only in the game's own window or full screen,** and Esc is always YAPP's. *Pick: yes.* Beside the chat you
   turn with the arrow keys or by dragging.

[godot]: https://docs.godotengine.org/en/stable/tutorials/export/exporting_for_web.html
[godot43]: https://godotengine.org/article/progress-report-web-export-in-4-3/
[godotjs]: https://docs.godotengine.org/en/stable/tutorials/platform/web/javascript_bridge.html
[unity]: https://docs.unity.com/en-us/engine/6000.3/manual/platform-specific/webgl/intro/technical-overview
[unitydep]: https://docs.unity.com/en-us/engine/6000.6/manual/platform-specific/webgl/building-distribution/deploying
[unitythr]: https://docs.unity.com/en-us/engine/6000.6/manual/platform-specific/webgl/develop/web-multithreading/intro
[unitymem]: https://docs.unity3d.com/6000.5/Documentation/Manual/webgl-memory.html
[unityjs]: https://docs.unity3d.com/Manual/web-interacting-browser-js-to-unity.html
