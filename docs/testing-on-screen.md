# Testing on screen, by hand or with Claude

Automated tests prove the logic; someone still has to use the app to see that it looks
right and feels right. We do that on a **sandbox**: a throwaway copy of YAPP with its own
server, database and accounts, so nothing you click touches your everyday setup. You can
click through it yourself, or let [Claude Code](https://claude.com/claude-code) do it: it
opens the app on a spare screen, clicks through a feature, takes screenshots of the app
window and fixes what it finds. The founder uses this for most manual testing.

## The sandbox

Set up as [development.md](development.md) says, with the database running. Then:

```sh
scripts/sandbox.sh up            # build, start a server on :7292, seed, open the app as alice
scripts/sandbox.sh app bob       # a second window, signed in as bob (alice, bob or carol)
scripts/sandbox.sh app           # after a code change: rebuild and reopen alice's app
scripts/sandbox.sh serve         # all of `up` but the app: nothing opens on screen
scripts/sandbox.sh look a.txt b  # do the steps in a.txt without a window, pictures in b/
scripts/sandbox.sh say bob general "hi"   # bob writes a message (as alice, bob or carol)
scripts/sandbox.sh panels        # made-up panels and their bot, in six channels of their own
scripts/sandbox.sh panel-goes    # take one out while the app shows it
scripts/sandbox.sh offline       # stop the server under the open app (online: start it)
scripts/sandbox.sh down          # stop the sandbox's apps and server
scripts/sandbox.sh reset         # stop, and delete its database and data
```

- `panels`: Scores, Thursday and Machines are what a page may look like; Ladder is fifty rows with
  long names that change places (Mix them, Up one, and Play for a minute by itself).
  `panels-with-lines` has a change with its files and what broke, and a log.
  `panels-live` has a log that comes as it's written, while someone watches it.
  In `panels-that-move` something goes on: Printers counts down by itself from one page, and
  Greenhouse has charts (a line near its limit, a climb into it, a gap, bars, three at once,
  long numbers).
  `panels-to-add` is private and no bot is in it yet: add a panel there, or to any other
  channel, from its Details. Game night's bot fills one within a few seconds.
- It's isolated: database `yapp_sandbox`, port 7292, data in `target/sandbox/`, sessions in
  a file instead of the keychain. Your server on 7171 and your own account aren't touched.
- The demo accounts are alice (instance admin), bob and carol, in the Dev Collective
  workspace. Passwords are `password-<name>-dev`.
- `YAPP_DISPLAY=2 scripts/sandbox.sh up` opens the window on your second display (counting
  from 1). GIF search works when your own Klipy key is in `~/.config/yapp/klipy.key`.
- On macOS the app runs from `target/debug/YAPP Dev.app` (`scripts/dev-app.sh`), so it's a
  real app to macOS: Claude's tools can find it, and you can grant it permissions.

### On Windows, without building

GitHub can build a branch for you, so the PC only downloads and runs it. Starting a build
takes write access to the repository.

1. On GitHub: **Actions → windows-test-build → Run workflow**, and pick the branch. It has
   to have `.github/workflows/windows-test-build.yml`; if it's older, merge `main` into it
   first.
2. When the run is done, download `yapp-windows-<commit>` from the bottom of its page, and
   unzip it into `target/debug` in your clone, over what's there. Or, once the old ones are
   deleted, with [gh](https://cli.github.com):
   `gh run download <run id> -n yapp-windows-<commit> -D target/debug`.
3. Check out the same branch, start the database as in [development.md](development.md), and
   in Git Bash:

```sh
export YAPP_BUILT=1              # run what's in target/debug as it is
scripts/sandbox.sh up
```

It has the app, the server and the CLI. What needs another program, such as sharing a
terminal, a web game or `sandbox.sh panels`, still takes a build.

The programs run with your rights and aren't signed, so read the change first, as you would
before building it yourself. GitHub deletes the download after three days; run it again if
you need it later. **Settings → About** says which commit you're looking at.

### On Windows, without a PC

GitHub's own Windows can open the app for you: a sandbox with its made-up people, the real app
in a real window, and the steps in a file done with a real mouse and keys. You get pictures to
look at. It's free, as the repository is public, and starting one takes write access.

```sh
gh workflow run windows-look.yml --ref <branch>                      # the tour
gh workflow run windows-look.yml --ref <branch> -F steps=@steps.txt  # steps of your own
gh run list -w windows-look -b <branch>                              # which run it is
gh run download <run id> -n windows-look -D look                     # once it's done
```

In the browser it's **Actions → windows-look → Run workflow**, with the name of a file of steps
in the branch. An older branch merges `main` first. The tour is
[`scripts/windows-look/tour.txt`](../scripts/windows-look/tour.txt). Beside it, `walk.txt` goes through the
everyday screens in the smallest window, where things get cut first, `pages.txt` does so with the dialogs,
Settings and the pages for running a community, and `start-a-bot.txt` starts a bot
from its page and looks what's left running after Stop, quitting, signing out and an end by force.

It takes seven or eight minutes, and three with other steps for the same code: the programs of the
last three days are used again. One that fails says which line it was, and `stopped.png` is the
whole screen then. The logs of the app and the server are beside the pictures.

The steps are written as for [`look`](#without-a-window), and these are the same there: `size`,
`light` and `dark` (here Windows' own colors), `open`, `click`, `double-click`, `right-click`,
`move`, `hold`, `let-go`, `scroll`, `key`, `type`, `press`, `wait`, `until`, `names`, `picture`. The
app is alice's. A place is an `x y`, not a `@selector`, and is the same number in a picture's inside,
which starts under the title bar. `press` is a click on what a screen reader calls that,
so it has to be in view. These are only here:

| Step | What it does |
|---|---|
| `screen all.png` | A picture of the whole screen, with the taskbar and what's over the window |
| `minimize`, `maximize`, `close` | A click on that button of the title bar. `maximize` again goes back |
| `clock`, `clock menu` | A click, or a right-click, on YAPP's icon by the clock. `press` then chooses in the menu |
| `say bob general hello` | Bob writes that in #general |
| `app bob` | Opens the app as bob too, and goes on in that one |
| `setup` | Makes the installer from this branch's programs, and starts it. A terminal opens beside the YAPP it installs, as beside every debug build |
| `window Setup` | From now on the steps go to the window with that in its title; `window` alone: to YAPP's again |
| `windows` | Prints the windows that are on the screen |
| `part Signing out` | The steps from here to the next `part` belong together. If one can't be done, the look goes on with the next part, and fails at its end |
| `fresh alice` | Ends the app and opens it as somebody who was never here before, but for what the server knows |
| `kill` | Ends the app by force |
| `quit clock`, `quit window` | Quits by the menu of its icon by the clock, or by the window's X where that quits. If YAPP crashes on the way, the look fails at its end |
| `like-a-release` | Ends the app, and takes its console away, which only a debug build has: without one, a program that YAPP starts can flash up a black window. Open it again with `fresh` |
| `in-a-job` | What's opened from now on is in a job object, as from some editors and terminals |
| `python none`, `python store`, `python back` | What the app that's opened next finds of Python: nothing, only the `python3` that opens the Store, or the machine's own |
| `python installed` | After `python none`: Windows has it again, while the app that's open has the PATH from before |
| `bot ~\my bots\a bot` | Makes that folder, with the bot from `scripts/windows-look/bot`. `~` is the home folder |
| `folder ~\my bots\a bot` | Chooses that folder in Windows' own dialog, by its keys. It can't choose the same one twice |
| `programs` | Prints YAPP and the programs it started, each with what started it |
| `gone` | None of the programs that YAPP started is left after five seconds, or the look fails |
| `watch`, `seen` | From `watch` on, notes each window that comes, even for a moment. `seen` prints them, and the look fails if one was a console |

**It can't show** a real microphone, headset or camera, any sound, a real graphics card (Windows
draws in software here), how fast or smooth it feels, two displays, or a display at 150 %. It's
Windows Server 2025, which looks and behaves as Windows 11 does in most of this, but isn't it.
Windows that YAPP keeps out of captures aren't in the pictures: those of "Send part of your screen",
and what isn't to be seen in a share. There's no LiveKit, so nobody is in a call with you; the camera and the screen you'd share are drawn
([running.md](running.md): `YAPP_TEST_CAMERA`, `YAPP_TEST_SCREEN`). The programs are debug builds and
weren't downloaded, so Windows' warning about an unsigned installer doesn't come. So somebody with a
PC still looks at a release before people get it.

## The test lab

The sandbox is small and tidy: three people and a few messages. The **lab** is a throwaway
YAPP that looks lived in, with a machine to watch over that you can break on purpose. Use
it for what only shows with many people and much history, and for bots.

```sh
scripts/lab.sh up                # build and start all of it; the first time, seed
scripts/lab.sh app               # open the app as mira, the owner (or: app tamsin)
scripts/lab.sh look a.txt b      # as the sandbox's: "Without a window", below
scripts/lab.sh status            # what's running, and how the machine is
scripts/lab.sh break crash       # the game server dies (or: hang, disk)
scripts/lab.sh mend              # and is well again
scripts/lab.sh down              # stop; the next up goes on from there
scripts/lab.sh reset             # stop, and delete its database and files
```

- **The people.** The Tin Kettle Club has ten: mira (owner), tamsin (admin), ines
  (moderator), bram and lumi (with a role of their own, Event crew), kofi, pavel, rosa,
  silas and wren. Passwords are `password-<name>-dev`. All of them are made up.
- **The place.** Three sections with open and private channels, a voice room, a forum, and
  two weeks of messages with replies, threads, reactions, a poll and an event. Mira has a
  few unread messages. It's the same every time, counted back from today, and is written
  down in `crates/lab/story.toml`: add a line there when you need something to look at.
- **YAPP's own bots** are added and running.
- **The machine** is a small Linux container, `yapp-lab-machine`, that runs a pretend game
  server called Mossgate: players come and go, it uses memory, saves its world and writes a
  log. `break` does it for real: `crash` kills the program, `hang` freezes it, `disk` fills
  its 32 MB. It can use 256 MB of memory and one processor, has no rights, sees nothing of
  your computer but a copy of its own script, and is gone when it stops.
- **#control-room** has a bot, [Server watch](../examples/server-watch), that shows how the
  machine is in one message and keeps it true. Break the machine and look there; a change
  takes up to ten seconds. Mira is named while it's broken, so it shows under For you.
- Beside the game, a pretend greenhouse answers on `http://127.0.0.1:7296`: something to
  watch that isn't a game.
- It's isolated like the sandbox: port 7295, database `yapp_lab`, files in
  `target/yapp_lab/`. Both can run at once. It downloads nothing: the machine runs on the
  image your dev database has.

The seeder (`crates/lab`) does everything through the public API, as the people themselves,
so it also shows when a route breaks. Two things the API can't do: make the very first
account (`yapp-server admin create-user` does), and say that a message was written last
week (a few lines of SQL do, in `crates/lab/src/backdate.rs`). `scripts/check-lab.sh` runs
the whole lab under other names, breaks and mends it, and says PASS or FAIL.

A container isn't a whole machine: it has no systemd and can't really reboot. What needs
those is tested on a virtual machine; `scripts/lab/machine/mossgate` says which parts.

## Letting Claude test it (macOS)

**Once:**

1. In **System Settings → Privacy & Security**, give the terminal app that runs Claude Code
   (Terminal, iTerm, …) **Accessibility** and **Screen Recording**. Claude Code runs inside
   it, so the permissions are the terminal's. Restart Claude Code afterwards.
2. Turn on computer use in Claude Code. The first time Claude wants to use the app it asks
   you to allow **YAPP Dev**; allow only that.
3. Best: a spare display for the sandbox window. macOS stops drawing windows that are
   covered, so a hidden window gives stale screenshots.

**Then ask in plain words**, for example:

> Start the sandbox on my second screen and test editing a message with a GIF: add text,
> swap the GIF, remove it, save with Enter. Fix anything that's off.

> Click through Settings and a workspace's Run page and tell me what looks wrong.

**The rules Claude follows here** (say them again if you set up your own):

- Only the sandbox: never your everyday server (7171), your account or your data.
- Screenshots of the app window only, never the whole screen.
- Background control of the app only (it doesn't take over your mouse or screen), so you
  can keep working.
- It never answers a keychain or password prompt; the sandbox doesn't need one.
- It stops only what it started.

## What works, and what doesn't

Claude drives the app through macOS accessibility, which our controls expose (every button
has a label; see [conventions](conventions.md)). Some things to know, for Claude and for
anyone writing UI:

- **Hover-only controls** (a message's toolbar, a GIF's favorite star) can't be found by
  sight: a click from the tools doesn't hover first. They're still reachable by their
  accessibility label, which is one more reason every control needs one.
- **Typing into the app's text fields** from the tools isn't reliable yet (GPUI's input
  doesn't take accessibility text). Make messages with `yapp-cli` as another account
  instead, or type yourself:
  `target/debug/yapp-cli --server http://127.0.0.1:7292 --data-dir target/sandbox/bob send
  "Dev Collective/general" "hello"` (bob's folder exists once `sandbox.sh app bob` ran).
- **The system's file dialogs** aren't part of the app, so the tools don't reach them. Start
  the app with `YAPP_TEST_PICK=/path/a:/path/b` and it picks those files instead (all of them
  for a message, else the next one each time); with `YAPP_TEST_SAVE=/folder` it saves there.
  Debug builds only; see [running.md](running.md).
- **Keys go to the app only while it has focus**; in the background some keys are lost.
- **Two sandbox windows share the app's identity**, so tools may find only one. Test one
  account at a time, or capture a window by its process id (the pid files in
  `target/sandbox/`).

## The showcase

Five made-up places to walk through, with bots in them that really do something: to see what
YAPP can do, and to show it to somebody.

```sh
scripts/showcase.sh                    # up, then app
scripts/showcase.sh app tamsin         # a second person, to be in a call with
scripts/showcase.sh break crash        # as the lab's: the game server dies (mend: well again)
scripts/showcase.sh people off         # the made-up people stop talking (on: they go on)
scripts/showcase.sh status             # what's running
scripts/showcase.sh build              # only build; YAPP_BUILT=1 up then starts without cargo
scripts/showcase.sh down               # stop; the next up goes on from there
scripts/showcase.sh reset              # stop, and delete its database and files
```

- **Where to begin:** the **Start here** tab in the Tin Kettle Club's #general. It ticks itself or
  has a button.
- **The places.** The Tin Kettle Club is the lab's. Vane & Crane makes umbrellas: a private
  channel, a decision that's being discussed, and a front desk. Up We Go builds a rocket:
  mission control, a workshop and a build line. The Arcade is for playing: Scores on a tab in
  #games, with Game night, chess and Lantern. Northside is friends who run machines: a game
  server in #server-room and a rented box in #harbor, both private, and what else they do: printers,
  a football team, a band. mira owns all five.
- **A newer YAPP with a new place** adds it with the next `up`, as The Arcade for a showcase from
  before it, and so with new rooms in Northside, and with a new panel for a room that's there.
  What's there keeps its messages, pages, names and what's unread. A room of your own that has
  the name of a new one stays yours; a new panel for a room of that name goes on a tab there.
  A panel that couldn't be added is tried again by the next `up`.
- **The bots** are in `examples/`, to copy. Only Server watch looks at something that exists, the
  first little machine in Docker; the others pretend, and say so in their descriptions or on their panels.
- **Northside's machine** is a second small container, `yapp-showcase-northside-7305`: a pretend
  game server and the containers of a mug shop, for the two bots that do more than look
  ([`minecraft`](../examples/minecraft) and [`harbor`](../examples/harbor)). ada and mira may press
  their buttons, and bo, whose machine it is, may not. Its programs are real processes with real logs on a
  real, small disk; its numbers, and the day behind it, are made up, and it says so. Break it with
  `scripts/showcase.sh break northside memory` (or `crash`, `hang`, `disk`, `deploy`, `letters`), and
  `mend northside`, or bring it back on the page. `scripts/check-northside.sh` checks all of that in a
  minute or two, in a machine of its own.
- **Northside's logs come live**, in #server-room and #harbor. Everyone in the room can follow them, and
  whoever does sees who else is. Press **Watch** first, once on this computer. The showcase opens them
  to the room once, so one you close again stays closed.
- **Small panels** in Python in the other rooms, from [`examples/panels`](../examples/panels):
  Saturday in #football, Printers in #printers, Stock in #shop and so on. They were made as anyone makes one, so mira has them under
  her own bots, and `yapp-panel` runs them.
- **The people** are there while an app is open, about half of each place. They talk now and
  then, silently: every line once, so after about half an hour it's quiet. They use the panels too: the
  crew takes the other stations once you took one, and Hana prints something every 20 minutes.
  For pictures without a window: `YAPP_SHOWCASE_PEOPLE=always scripts/showcase.sh people on`.
- **Calls** go over a LiveKit of its own on this machine, with new keys each time. Use
  headphones: two windows on one computer hear each other.
- **Games.** Lantern is ours. Others aren't in this repository: put each in a folder with its
  `yapp-game.toml` ([self-hosting.md](self-hosting.md)) and name the folder around them:
  `YAPP_SHOWCASE_GAMES=~/games scripts/showcase.sh up`. They need macOS 15 or later.
- Port 7305 and the four after it, database `yapp_showcase`, files in `target/yapp_showcase/`.
  A second copy of the repository leaves the first one's alone: give it a `YAPP_SHOWCASE_PORT`
  and a `YAPP_SHOWCASE_DB` of its own.

## A server update under a call

`scripts/lab/update.sh` practises a server update before a release does it: made-up people, some
on the released app and some on this checkout's, talk in a room while the released server is backed
up, stopped and replaced by this checkout's; then once more from new to new; then it goes back. It
prints who lost the server, the call or a voice and for how long, and ends with an error if someone
lost what a release must keep. It takes about four minutes once both releases are built, uses no
microphone or speakers, and deletes its database afterwards.

## Bad internet

`scripts/lab/internet.sh` puts four made-up people in one call, two of them behind an internet that
loses packets, is slow, or goes away for 2, 10 and 40 seconds; then the server is behind it. It
prints what each person heard, what their app showed and what the others' tiles said of their
connection, and ends with an error if somebody muted was heard or a microphone opened by itself.
It takes twelve minutes and installs nothing: what makes the internet bad is `scripts/lab/relay.py`, which any app and server on this machine can be
put on the two sides of. It can't take the network interface away, as real Wi-Fi does.

## A real call, without people

Two copies of the real app sit in one call on one of GitHub's Linux machines, each with a
screen, a microphone and speakers of its own, all made up. They're worked with the mouse and
the keys, and what the other one hears and sees is measured: a made-up voice by how alike
its loudness is on both sides, a shared window by its colour, its place and its shape.

```sh
gh workflow run try-call.yml --ref my-branch                                # a call
gh workflow run try-call.yml --ref my-branch -F steps=in-view               # the picture in the corner
gh workflow run try-call.yml --ref my-branch -F steps=cost -F profile=dist  # what that costs
gh workflow run try-call.yml --ref my-branch -F steps=cameras               # whoever talks, in the corner
gh workflow run try-call.yml --ref my-branch -F steps=camera-cost -F profile=dist
gh run download <run> --dir /tmp/call                                       # pictures, logs, numbers
```

- **`call`**: both are heard, mute is mute, a share is seen only after Watch and then all of
  it, Switch, Stop, a whole screen, Leave in Settings, the server starting anew, and closing
  the window and coming back.
- **`in-view`**: the picture in the corner of the messages: where it is, scrolling, Switch,
  putting it away and getting it back.
- **`cost`**: the watcher's processor time on the call's page, in a channel with the corner
  and without. Only the difference between them says something: the machine has no graphics
  card, so the processor draws. That part is given by itself.
- **`cameras`**: three in a call, and one of them reads a channel and a Doc. The corner shows
  the camera of whoever talks and doesn't jump; the one it shows goes off; only one's own is
  on; a share comes and goes; X. The other two are a small program with drawn cameras
  (`crates/media-livekit/examples/on_camera.rs`), and one's own is `YAPP_TEST_CAMERA`. What
  the app asks the media server for is read on the way (`asked.py`): one camera, small, and
  none while it can't be seen.
- **`camera-cost`**: as `cost`, with a camera in the corner.

Run it before a release, and when a change touches the call, shares or what's drawn of them.
The branch needs the workflow's file: an older one merges main first. New steps go in
`scripts/try-call/`, a file each, with a line in `run.py`.

It doesn't show how a real microphone, camera, graphics card or Wayland behaves, nor
anything on Windows and macOS, nor a bad line (that's "Bad internet", above).

## Without a window

`look` runs the real app against the sandbox's server, with no window and nothing on
screen: it does what a file of steps says and leaves pictures. It works while the screen is
locked or someone is using the computer, and it can do what the tools can't from the
background: hover, right-click, type, and press keys with any modifiers.

```sh
scripts/sandbox.sh serve                                  # or lab.sh up, or showcase.sh up
scripts/sandbox.sh look /tmp/menu.txt /tmp/menu bob       # alice, unless you say who
```

```
# The menu of a message, in the smallest window.
size 560x400
dark
open #general
right-click 420 200
picture menu.png
key escape
```

| Step | What it does |
|---|---|
| `size 1200x800` | The inside of the window: without the system's title bar |
| `light`, `dark` | The app's appearance, for this look alone |
| `open #general` | Opens the channel, once the chat is there |
| `call 9` | A made-up call in the open voice room or conversation: you and eight made-up people, nothing sent or heard. `call 4 cameras` turns every other camera on, `call 4 share` adds a share of your own (`second` a window beside it, `second picking` one you still pick), of a whole screen with YAPP on it or not as Settings › Sharing says, and `call 4 sound` one with its sound, `call 4 terminal` has you share a terminal that two of them watch, `call 4 weak` gives some a connection that isn't good (and with five or more in it, one that's lost), `call 4 aside` has the last of them talk aside, and `call 4 out` shows the first one's tile as popped out, and `call 4 folded` folds the call to its row of faces, `call 4 chip` has you about to talk aside to the first two and `call 4 held` doing it, `call 4 agent` has an agent you can ask aloud, `call 4 asking` has you speak to it, `call 4 asked` shows what was understood before it goes, and `call 4 silent` has the call still not hear you after it, `call 1 alone` has the app leave it within half a minute, `call 4 plays` has the first one share only a sound, which the second hears, `call 4 bot-plays` has a bot play in it, and `call 4 yours-plays` has you share one that both hear (`unheard`: that the others may hear nothing of), and `call 4 seen` has a share on which others see YAPP, `call 4 stopping` one that only ends (with `YAPP_TEST_SCREEN=1` the list of programs to share has made-up ones), and `call 4 thrown` has them throw reactions at tiles, there for two seconds, `call 4 watching` has you watch the screen the first one shares (`smaller`: with the line that its picture is less sharp because of your connection), and `call 4 speaks` has the third of them speak, `last-speaks` the last and `you-speak` you, and `call 4 devices` has made-up microphones and speakers to choose between, and you speaking; the words work together. The cameras' and the share's pictures go when the window's size changes: say `call` again after `size` |
| `click`, `double-click`, `right-click` | At `x y`, or at `@selector` |
| `frames glide 8 click @tab` | The step, whichever it is, and a picture of each of the frames right after it: `glide-1.png` to `glide-8.png`, 16 milliseconds apart for the app, 120 at most |
| `move x y` | The pointer goes there and stays (or `move @selector`) |
| `hold x y`, `let-go` | The left button goes down there (or `hold @selector`) and stays down, so that each `move x y` drags; then it comes up |
| `scroll x y 300` | The wheel over that point, down; up for `-300` |
| `key cmd-k` | Keys as GPUI writes them, several with spaces between |
| `type some words` | Into what has the keys |
| `press Save` | Goes with Tab to what a screen reader calls "Save", then Enter. On a row of a list, as in `press Restart, shop`, it takes the arrows there |
| `playing Lantern: bob carol; 2048: you` | Pretends that these people play these games in the open channel, and nobody else; `playing` alone: nobody. `bob=4_of_6_tries`: his game says that of how it goes |
| `yours Lantern open` | And how it goes with your own there: `getting`, `open`, `stopped` or `closed` |
| `call-over` | You leave the made-up call, as after some minutes. The app asks how it was, once in a data folder: delete `call-question.json` there to be asked again |
| `cards waits bob; plays bob you; over; late` | How it stands with the messages in the open channel that ask people to a game, the first first, and who sits there. The messages have to be there: sent with `/play` |
| `no-games` | As on a system that can't play games |
| `games-inside` | From now on `yours … open` puts that game in YAPP's own window, with a stand-in for its picture. The real one needs a window on a screen, on a Mac with macOS 27; **Settings › Developer › Play games inside YAPP** turns it off |
| `wait 500` | That many milliseconds |
| `until some words` | Until a screen reader would find them, 20 seconds at most |
| `names` | Prints what a screen reader finds now, and which of it has the keys: what `press` and `until` go by |
| `picture menu.png` | A picture at twice the size, as on a Mac's own screen |
| `desktop tiles.png` | A made-up display, 1440x900, with the popped-out tiles where they stand on it, without the app's own window. With `YAPP_LOOK_NO_POP_OUT=1` nothing pops out, as on Windows |
| `pictures-come` | A picture of each share of others (`call 4 theirs`) that you watch by now, and of their cameras |

A point is counted from the top left and is half of what it is in the picture. A selector is
what the code calls something for its tests (`debug_selector`). After each step the app has
0.4 seconds; use `until` or `wait` for what takes longer, and `frames` for what's over by
then, as most movements are. A step that fails ends it with the line's number, and
`stopped.png` shows how it was then.

A place outside the window fails, and so does an `@selector` the mouse doesn't get to:
something lies over it, or it's scrolled out of its row. It says where in the code what's in
front is drawn. At `x y` you get what's there, as with a mouse.

The first look of an account is a first install, so What's new doesn't open. It's in
Settings › About, or opens by itself as after an update once `whats-new-seen` is gone from
the account's folder (`target/sandbox/look-alice`).

Time, the network and animations are real. The rest of the computer isn't there: no
microphone, speakers or screen capture, a drawn camera (`YAPP_TEST_CAMERA` says how it behaves), no keychain, and the clipboard,
notifications and file dialogs are GPUI's pretend ones. So copying and pasting works within
one look, and a link that's opened goes nowhere. `YAPP_TEST_PICK` answers a file dialog here
too. Updates, the icon by the clock, quick capture, web games, Play and sharing a terminal
aren't started, so what offers them is missing or says so. With `YAPP_LOOK_GAMES=/path/to/program`
games can be played: the program stands in for their window (what the two say to each other is in
`apps/game-window`).

It **adds** to a walk and doesn't replace the last look on a real screen. It can't show:

- the system's title bar and its buttons, the menu bar, the Dock and the icon by the clock;
- writing with an input method, and what VoiceOver really says;
- how fast it feels: the times aren't those of a screen;
- how the window behaves as one: covered, hidden, moved to another display, full screen;
- Windows: only a Mac and a Linux machine with a graphics card can draw this way
  ([On Windows, without a PC](#on-windows-without-a-pc) is for that).

It's a program of its own (`yapp-look`, `apps/desktop-gpui/src/look.rs`), in debug builds
alone and never in a release.

## A new macOS

Games open inside YAPP's window only on a macOS whose first number is in `SEEN_ON`
(`crates/web-game/src/link/inside.rs`), and the place can stay empty without any error. So **look at each new
27.x too**, though it's on that list already: a game inside, its keys, Pop out and back. If something is
wrong there, take 27 off the list until it's mended; then games have their own window.

## What it's for

A pass on screen catches what tests don't: layout, clipping, focus, a click that lands in
the wrong place, a state you can't get out of. It doesn't replace tests: a bug found on
screen gets a test that reproduces it before it's fixed (CONTRIBUTING.md). Put a
screenshot in the pull request for anything you can see.

## Screenshots in a pull request

In the browser, drag the image into the description. From the command line (as Claude
does), `gh` can't upload images, so they go on the `pr-assets` branch, one folder per
pull request, and the description links them:

```sh
git clone --no-checkout --filter=blob:none <repo> /tmp/assets && cd /tmp/assets
git switch pr-assets                       # or: git switch --orphan pr-assets
mkdir -p 42 && cp ~/shot.png 42/ && git add 42 && git commit -m "chore(repo): screenshots for #42"
git push origin pr-assets
```

`![what it shows](https://github.com/<owner>/<repo>/blob/pr-assets/42/shot.png?raw=true)`

`pr-assets` shares no history with `main` and is never merged; prune it when it grows.

### Who takes them

Only one session drives YAPP Dev at a time: two Claude sessions clicking the same bundle
collide. So when several agents work in parallel, the agent that builds a change does
not take screenshots. It writes the on-screen steps in the pull request (what to open,
what to click, which edge states to try) and leaves the Screenshots section saying so.
The lead session walks those steps in the sandbox before merging, adds the screenshots
to the pull request, and sends the founder the ones that show progress. A visible
change doesn't merge without its screenshots.
Only the app window and sandbox data: no real names, messages or keys.
