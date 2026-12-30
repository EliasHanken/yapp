# ADR-0021: Web games run in a program of their own

- Status: accepted (founder, 2026-12-24); point 1 changed 2026-12-25: the app may show the game's picture;
  since 2026-12-28 it does for everybody on macOS 27;
  points 8 and 9 added 2026-12-27, from the plan for networked games the founder approved on 2026-12-25;
  "When a system gets games" proposed 2026-12-26, accepted 2026-12-28 with games on Windows (founder);
  "A design in a page" added 2026-12-29 (founder, [#943](https://github.com/EliasHanken/yapp/issues/943))
- Date: 2026-12-24
- Deciders: founder, founding engineer
- Plan: [docs/plans/2026-12-24-web-games.md](../plans/2026-12-24-web-games.md)

## Context

The founder wants games to be web pages, as on Discord. AGENT.md said never to render untrusted
HTML, and [ADR-0019](0019-play-runtime.md) turned web pages down for the Play box for three reasons: that
rule, a browser's weight and attack surface in a lean app, and limits that are hard to test. A trial then
built a window and attacked it. On a Mac nothing got out while all its walls stood.

## Decision

1. **A web page runs only in the game's own program,** `yapp-game`, with the system's web view: through `wry` on
   a Mac, and called by us on Windows (docs/plans/2026-12-26-games-windows-view.md). YAPP's
   own process never loads, parses or runs a page, and never links `wry`. **It may show the picture that program
   makes**, in a place YAPP chooses and frames, and hand it the keys and the pointer meant for that place. Of the page,
   only its picture comes back: no text, no address and no command. Where that isn't tried and safe, the game has a
   window of its own. Since 2026-12-28 releases do it on macOS 27, where it was tried. On macOS 15 and 26 a game keeps its
   own window until somebody has looked there, and so it does on Windows and Linux.

   **For games and for [designs in a page](#a-design-in-a-page), never for anything private,** such as a page with a sign-in. The picture is handed over by a
   number macOS gives it, and any program the same person runs can show the picture if it learns that number. So the
   number goes over the pipe between the two programs and nowhere else.
2. **Only approved games, or those that come with the server.** Whoever runs the server approves each game, by looking
   at its folder and running a command. Nobody types an address. *(Changed 2026-12-27.)* **A game of one of YAPP's own bots
   needs no command: its page is built into the server's program**, beside the bot it plays with, and the server puts it in
   as it starts. Whoever installs or updates the server says yes to that page as they do to the rest of the program.
   - **What that costs:** whoever can change that page in YAPP's repository, or in what a release is built from, reaches
     every server that updates, without anybody there looking at it. That was so for the server's program already. Now
     it's so for a page on the computers of people in communities that have the game, too.
   - **What stays as it was:** the page runs behind the same four walls, has no more rights than any other game's, and
     the app checks its digest. Nothing is fetched from us, no route puts a game in, and no app or community can.
   - **Only for a bot of ours that this very program carries**, while such bots are on. It never takes the place of
     somebody else's game, whatever that is called.
   - **Whoever runs the server can take it away** (`admin games remove`), and it stays away after an update.
   - **People are offered it only in a community that added its bot.**
3. **Games are packages our server keeps**, one file with a digest. The window has no internet. A live site through
   our server comes later, with its own decision about hosts.
4. **Four walls stand together:** content policy, block list, engine switches, and a proxy that leads nowhere. If one
   can't be put up, the game doesn't open. Permissions, file pickers, downloads and new windows are always refused,
   and so are the system's own ways to hand a page's words on: its menu, Services, Look Up, dragging out.
   On Windows the block list is our own answer: whatever the page fetches that isn't the package's gets an empty no from
   us, and the browser doesn't ask for it. **For leaving the page two walls count there: the proxy, and that no name or
   address is found.** Refusing to leave keeps the page the game's own, but a request may have begun before we're asked.
   Our answer has that request, but a connection for it begins. So if both those walls failed at once, leaving could open
   a bare connection, and its address and port alone can carry something out. Calls and sockets aren't put to us at all. The trial puts
   up each of these walls alone: `docs/plans/2026-12-26-games-windows-view.md` says what each holds by itself.
   A system gets games once the window has attacked itself there (`apps/game-window/trial`, which CI runs on
   Windows, macOS 15 and macOS 26). So far that's the Mac, from macOS 15 on.
5. **The window knows nothing of the person by itself.** It gets no token, no name and no folder but the game's own,
   and a clean environment. All it needs comes over a pipe from the app, the package too: any program can read
   another's arguments. The same pipe says Show and Stop, and hands over the picture, the keys and the pointer of a
   game inside the app. **The page may say and hear messages through that pipe** (`yapp` in the page,
   [the plan](../plans/2026-12-25-networked-games.md)), one line at a time, under a word of their own, limited in
   length and number by the window and again by the app. It never learns an address or an account's id. Of people at
   its table it may know a seat, a name and a picture, and where the game has a program, never more than that program
   was given; but a page that comes with the server is told names, which it keeps from its program. The window ends with the pipe, once the game's last save is written.
6. **What a game keeps** is stored for each account, server and game, up to a limit, and goes when the game is
   removed. Another maker's game can't take its name and so its saves.
7. **A page's score is never believed.** Judged scores belong to the Play box.
8. **A game talks only over our server's table** (`games.table.v1`): to the people at it, and to its own program
   (`games.program.v1`). Whoever added the game's app runs that on a computer of theirs, and it connects to us as a bot
   does, with the right `games`. We never call a program, and never run one. The game still has no internet.
9. **A program learns who plays only after that person's yes,** by a random number that is different for each person, app
   and community, and never by a name or an account. The person can take it back; then the number is gone, and the program
   is told to forget it. **What the game's page stores would name them just as well.** So a game with a program keeps things
   on the player's computer apart for each community, only for somebody it knows there, and in a new place after a yes was
   taken back. A guest's page keeps nothing once its window closes, and starts afresh when it's played somewhere else. A
   game that gets a program later starts with an empty store. An app too old to do that isn't offered such a game. **What
   remains:** while one window stays open its page remembers, also when the seat was lost for a moment or given up while
   nobody was at the computer, unless a yes was said or taken back since: then another page starts. And a page can tell a computer by how it draws or computes, which no store has to do with.

ADR-0019 stands for the Play box. Both share one list of games and its approval, nothing else.

## A design in a page

*(Added 2026-12-29. The founder said yes to it "after a security look". Nothing is built, and that look comes before the code.)*

An agent may put a small web page into a page of Docs, so people can try what it made
([ADR-0022](0022-agents.md)). It runs in the same closed program, behind the same four walls. What's different from a game:

- **Nobody approved it**, so one wall more is a condition: **a sandbox of the system around `yapp-game`**, on each system before it gets designs. It has none today (see "Weak spots"). With games somebody looked at that's bearable. Here one hole
  in the system's web view would reach the person's account.
- **It gets less than a game does:**
  - one HTML file, 1 MB at most, with a version. The older ones stay, 20 MB for a page in all, then the oldest go;
  - the `yapp` bridge isn't there at all. Light or dark, and its size, it learns as any page does, from the web view;
  - it can't call tools, keeps nothing, and is told nothing about the person or the page around it.
- **Only an agent adds one,** where it may write, and only for its job. The server notes by account which agent made it and whose it is, and YAPP shows that in a frame it draws itself. A page can look like a sign-in. What's typed there
  goes nowhere, and people should still see that it isn't YAPP asking.
- **It never starts by itself.** Everybody sees a picture first. The agent sends it, so it may show something else than the page does, and it's marked "Picture from the agent". Our server never opens the page. A press starts, for that person, **exactly the version the picture belongs to**, by its digest.
- **One runs at a time** for each person. It ends when it's scrolled away, when the page of Docs is closed, and after 10 minutes without a touch.
- **Whoever may write in the page can remove it, with all its versions.** It can be reported like a message, and then a moderator can.
- **Never with anything private in it.** An agent is told so, and we can't check it. Why it matters is in point 1: another program of the same person that learns the picture's number can show it.
- **Where:** inside the page on macOS 27, in a window of its own on Windows and the older Macs, and only the picture on Linux.
- **When a system gets them** follows the rule below, with the same switch. The walls were tried against games that somebody had looked at. The attack runs get a page that nobody did.
- Point 2's approval, point 6 and points 8 and 9 are for games alone.

## When a system gets games (accepted 2026-12-28)

This replaces "a second clean run a month later". The wait was there because a web view changes without us. It gave
two runs, a month apart, and said nothing of the version after. Edge brings a new version every two weeks, so waiting
never catches up. Evidence can.

A web view's version (its first number, as 159) **has held** once all of this is true:

1. **Twenty full attack runs of it on GitHub, from two runs of the workflow or more, all clean:** nothing wrong and
   nothing unknown. They may be hours apart, and runs started by hand on `main` count like those by the clock (changed
   2026-12-30, below).
   For the first release on Windows that goes for what people have, what comes next, and the oldest we allow, on two
   Windows versions where GitHub has them. On 2026-12-28 it has what people have (159) on both, and the oldest (158) and
   the next (160) on one.
2. **A run that isn't clean starts the twenty anew, and then it takes two days at least.** Unless its cause is found, was
   in the trial and not in the window, and is mended: then it's written down with the run's number. "It passed the next time" is no cause.
3. **The walls are those that ship.** A change to them starts the twenty anew, for every version. A game inside the
   app on Windows is such a change. After an unclean run, a new number needs the cause found, not only a new number: our
   server starts a new number without the two days, and can't see why there is one.

And for as long as a system has games:

4. **Twice a day** the run repeats with the web views people have and with Edge's Beta, Dev and Canary. Beta is about two
   weeks ahead of people, Canary about six. Beta counts, so a version has usually held before people get it. Dev and
   Canary only warn. When `main` has other walls than the newest release, the release's are attacked as well.
5. **Our server says in which versions the walls have held.** Nobody raises a number for that: it follows the runs by
   itself (below). The app offers games on Windows only if its own web view is one of them, for the walls this app has, and
   only if it heard that within the last seven days. No word, a word it can't read, or a web view it can't ask: no games.
   The window asks once more, for the web view that really runs, before it shows a page. So a new version is off until it
   has held, and one that fails is off in the apps people already have.
   The word can only take away: which systems can have games at all, and the oldest web view, are built into the app.
   So it needs no signature, only the host's own certificate.
   The oldest is WebView2 158, the first one attacked. Below it no game opens, and YAPP says how to get a newer one.
   Windows Server 2022 on GitHub has 131, so the run tries the refusal there.
6. **Only approved games, or those that come with the server,** as everywhere. A run that isn't clean on a version people have takes games away there first,
   and is looked into after.

**How the word follows the runs.** Each job leaves an artifact whose name says how it went: the walls' number, the web
view's version, how many of its runs were clean, and where. Anybody can list those. Our server asks GitHub for them every hour,
counts, and publishes `games/word.json` beside the updates (`deployment/hetzner/box/games-word.py`). Apps ask for it as
they start and every three hours. GitHub knows nothing of our server and holds no secret of it.

| Where the result could lie | Who could forge it | |
|---|---|---|
| **The name of the run's own artifact** | Whoever gets code into `main`, takes over an action the run uses, or GitHub. Only runs of what `main` was as they were started count, by the clock or by hand. Whoever may push can start one, or start one again: that adds a result and takes none away. The job may write nothing in the repository | **Taken** |
| A file on a branch | The same, and everybody who may push to the repository, and every other workflow that may write. The job itself would need that right | |
| A file at a release | The same as a branch, and it can be exchanged without a trace | |

Whoever forged it could let games run in a web view that nobody attacked. The walls would still stand there, and nothing would be
on that the app hasn't built in.

**Every run is accounted for.** GitHub numbers the runs of a workflow one by one, and our server goes through them without a gap:
each number is another kind of run (a pull request's, or one started on a branch), or it has been read with a result for every web view that counts. Whatever isn't, because it's
gone, was broken off, ran out of time, can't be read or doesn't end within twelve hours, counts as not clean, for every version. While more
is waiting than can be read, no walls hold. A newest run that is gone shows with the next one; whoever also turns the
workflow off leaves no next one, and then the seven days above are the limit. If GitHub itself broke a run off, or the trial made a mistake, we leave that run
out by hand with its number, after reading its log: that leaves out its bad results too.

**Started by hand** (since 2026-12-30). Whoever may push can start a run on `main` at any time, with one to ten attacks for each web
view. From then on it counts, whatever comes of it: one that fails, is cancelled or is deleted isn't clean, and puts off
every web view it may have been about for two days. So nobody can start runs until one fits, and whoever only wants to try
something starts it on a branch, where it says nothing. One waits for the other: GitHub cancels a run that is still waiting
when a third is started, and that one counts as cancelled too. A run's branch is only a name in GitHub's list, and a tag
can be called `main` as well, with any workflow in it. So for each run by hand our server also asks which commit
the branch `main` had at that moment. Any other counts as not clean.

**Started again.** A run that was read already is watched again from then on: it has twelve hours to end, from when it was started
again. If it's deleted, breaks off or lacks a result, that is unclean at that time, also if the same run lacked something
before. One that is started again and deleted between two looks of our server, an hour apart, is still missed. So is one further back than the
newest 100 runs of the workflow, pull requests' included: our server looks no further for what it has read already.

If GitHub stops the clock or our server can't reach it, no walls hold after seven days without a run. The app adds seven days
of its own for the last word it heard, so in the worst case it takes two weeks.

**Off by hand wins.** One command on our server turns games off for a system, whatever the runs say
(`deployment/hetzner/README.md`, "Routine"). The list it writes belongs to root, and the program that counts can't change it. If
it can't be read, everything is off. A Mac's web view comes with the system and isn't counted, so there games are on until
a word says "off", and stay off until another word says otherwise. The app keeps the word in a file and reads it before it offers
a game. If that file is lost or can't be written, a Mac that starts again without reaching us has games until it does.

**A change to a wall** raises `WALLS` in `crates/web-game/src/held.rs`. A test knows the walls' files and fails when they
change without anybody having thought of it.

**Why two days are no longer asked of everything** (2026-12-30). Until then the twenty had to be spread over two days, and only runs
by the clock counted. New walls came out with 0.0.14, and everybody on Windows would have lost all games for days,
though nothing had gone wrong. What the two days gave, looked at again:

- *Seldom faults:* it's the number of tries that finds those, not the days between them. Twenty clean ones find a fault that
  comes once in ten tries with 88 %, and one that comes once in a hundred with 18 %, in an hour as in two days.
- *A web view that changes in between:* a new version has to hold by itself anyway. Small updates within one come
  whenever they like, and the runs twice a day see them, before the twenty and after.
- *A trial that is broken* says "clean" for as long as it's broken. Waiting doesn't mend it.
- *Trying until it fits:* this is what they did protect from. A fault that comes once in ten tries lets twenty through
  one time in eight, so with runs at will somebody would soon have twenty. That's why the two days stay after
  anything that wasn't clean, for that web view with those walls, or for all if nobody knows which. They count from the
  last unclean one to the newest clean one, so waiting alone isn't enough.
- *Something that depends on the day,* as a switch Microsoft turns on from afar, or GitHub's image of that week: two days gave
  four looks before games opened, and now it can be two. The runs twice a day find it after, and take games away.

Two runs are asked for because ten attacks on two Windows versions would make twenty in one, and that is one moment.

**Where this is weaker than waiting:**

- Walls that have just been built can open games to people within hours. What the attack only finds on the second day has
  reached them by then, until the next run by the clock, our server's next look and the app's next question: up to about
  seventeen hours, more if GitHub's clock is late, as it often is by some hours.
- GitHub's Windows is a server without a graphics card, and the same few images each time. Twenty runs there are twenty
  looks at one kind of computer, not at twenty. Four weeks there wouldn't have shown more.
- The runs try the ways out we know. In a month somebody might have published another. The daily run and the switch
  make up for it only once somebody has written that attack.
- Small updates within a version (159.0.1 to 159.0.2) reach people before we have run them, by a day or so. They mostly
  mend holes, so stopping games for each would keep people on older ones for nothing.
- An app that has just heard the word keeps games for up to a week if it can't reach us after. A game that is open when the word
  changes stays open.
- "Off" reaches an app that runs within three hours, not at once.
- Whoever holds our update host can say of any WebView2 from the oldest on that the walls held, and leave on what we had
  turned off. The walls stand there all the same, and no system gets games that the app hasn't built in.

## Alternatives considered

- **The web view inside YAPP's window.** Lost: a page would share the app's process, session and call.
- **The window laid over the app's,** without a frame. Lost: it trailed behind while the app's window moved, and no
  menu of ours could lie over it.
- **The person's own browser.** Lost: the game would have the internet, and our own domain's trust.
- **Our own copy of a browser engine.** Lost on size, over 200 MB, and on keeping it safe.
- **Live websites first.** Lost: the server would fetch what a page chooses.

## Consequences

- **Easier:** a good many open-source games work nearly as they are. YAPP costs nothing more while nobody plays.
- **Harder:** the walls differ by system and must be tried again on each new macOS. Some switches on the Mac are parts
  Apple doesn't document.
- **Weak spots:** we can't fix a hole in a system's web view. On Windows two walls are settings Microsoft offers no way
  to set, so we write them in the browser's own files: the file picker, and calls outside the proxy. The window's
  program isn't in a sandbox of its own yet.
- **The picture in the app** hangs on calls Apple doesn't document: for the picture itself, and for refusing the page
  every list, calendar and hint that would stand outside its place. One that's gone is noticed and the game gets its own
  window, but a macOS can also leave the place empty without an error, and neither program can see that. So a game is
  inside only on versions where somebody has looked (`SEEN_ON` in `crates/web-game/src/link/inside.rs`, which both
  programs ask; so far macOS 27). Not on Windows or Linux yet. A screen reader finds nothing in it: such a person needs the window. So does
  a game with a `<select>`, a date or a colour to pick, as those open nothing in the app.
- **Revisit when** a wall fails on a new system, Apple removes a switch, or live sites are built.
