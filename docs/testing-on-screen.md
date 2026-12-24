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
scripts/sandbox.sh down          # stop the sandbox's apps and server
scripts/sandbox.sh reset         # stop, and delete its database and data
```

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
   unzip it into `target/windows-build` in your clone. Or with [gh](https://cli.github.com):
   `gh run download <run id> -n yapp-windows-<commit> -D target/windows-build`.
3. Check out the same branch, start the database as in [development.md](development.md), and
   in Git Bash:

```sh
export YAPP_SANDBOX_BIN=target/windows-build
scripts/sandbox.sh up
```

The programs run with your rights and aren't signed, so read the change first, as you would
before building it yourself. GitHub deletes the download after three days; run it again if
you need it later. **Settings → About** says which commit you're looking at.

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
