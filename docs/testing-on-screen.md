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
scripts/sandbox.sh panels        # made-up panels and their bot, in three channels of their own
scripts/sandbox.sh panel-goes    # take one out while the app shows it
scripts/sandbox.sh offline       # stop the server under the open app (online: start it)
scripts/sandbox.sh down          # stop the sandbox's apps and server
scripts/sandbox.sh reset         # stop, and delete its database and data
```

- `panels`: Scores, Thursday and Machines are what a page may look like; Ladder is fifty rows with
  long names that change places (Mix them, Up one, and Play for a minute by itself).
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

## The test lab

The sandbox is small and tidy: three people and a few messages. The **lab** is a throwaway
YAPP that looks lived in, with a machine to watch over that you can break on purpose. Use
it for what only shows with many people and much history, and for bots.

```sh
scripts/lab.sh up                # build and start all of it; the first time, seed
scripts/lab.sh app               # open the app as mira, the owner (or: app tamsin)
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
  takes up to ten seconds. Mira is named while it's broken, so it shows in her Activity.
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
