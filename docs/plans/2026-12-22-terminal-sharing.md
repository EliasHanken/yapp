# Terminal sharing, 2026-12-22

Share a terminal in a call as live text instead of video: sharp at any size, a few
kilobytes a second, and viewers can copy from it. A viewer can **suggest** a command that
only the sharer's own Enter runs. Later, **live typing** lets one named person type in it.
Feature `terminal.v1`, then `terminal.typing.v1`. Builds on calls and shares
(docs/plans/2026-12-15-m2b.md); live typing shares its guard rails with "Share, together"
stage 3 (docs/roadmap.md).

Slice 0 is done: **go** ([results](../research/terminal-sharing.md)), and this plan has its
findings. Claims about our code were read on main at bdc21dc9. *(unverified)* marks what
nobody has checked; *(estimate)* marks numbers that aren't measured.

## Intent

Helping someone in a terminal today means a video share, blurry text, and spelling out
commands: "no, two dashes". The helper should be able to read the error, copy it, and put
the right command in front of their friend, who stays the one who runs it.

## Decided by the founder (2026-12-22)

The later answers are under Answered, near the end.

- The first version is watch, copy and **suggest**. The command appears at the sharer's
  prompt, and only the sharer's own Enter runs it.
- **Live typing** comes next: off by default, for one named person at a time, with a banner
  that can't be missed and one key to stop it.

## Goals

- Share the terminal people already use (Terminal, iTerm, Windows Terminal, a Linux one),
  with their shell, colours, SSH, tmux, vim and htop working as before.
- Viewers read it sharply at their own size, scroll back, select and copy.
- Someone who joins late sees the current screen at once.
- A suggestion **can't run by itself**, whatever program is at the prompt.
- The server decides who may share and who receives.
- The sharer can see who's watching, pause, hide lines and stop, each in one action.

## Non-goals

- A terminal emulator inside YAPP (fork 1). Viewers get a read-only screen.
- Recording, replay, or a terminal outside a call.
- Images in the terminal (sixel, kitty, iTerm). Viewers see an empty space.
- Several shared terminals per person. One; tmux covers the rest.
- Commands with several lines as suggestions. They go in the chat as a code block.

## Anti-goals (never)

- **Sharing from a link**, or a public address that shows a terminal.
- **Granting live typing from a link, from a request, or to someone the sharer hasn't
  talked to.** There is no "ask to type" button for a scammer to press.
- **Calling a command safe.** No green tick and no "looks fine": it would be wrong some day.
- **Promising that secrets are hidden.** We say what we look for and that it misses things.
- **Logging what's on the screen**, on our server or in crash reports.

## What exists today

| What | Where | What it means here |
|---|---|---|
| Who may send what in a room | `apps/server/src/authz.rs` `MediaRights`, `media_rights`; `apps/server/src/media/mod.rs` `SOURCES` | Rights decide what a pass may **publish**. Who receives a share isn't decided per person: `canSubscribe` is true for everyone in the room |
| Data in a call | `apps/server/src/media/livekit.rs` `admit`: `"canPublishData": false`, held by `apps/server/tests/media_livekit.rs` and promised in T22 | No app can send data in a call today. No code of ours uses LiveKit's data channel |
| What someone shares | `Seat.sharing` in `apps/server/src/hub/voice.rs`, `ShareDto` in `crates/protocol/src/share.rs`; `voice::start_share` | One share per seat, told by the app, ends with the seat. An unknown `ShareKind` reads as `Other`, so an old app would offer to watch a video that never comes |
| A message from one seat to another | `POST /v1/calls/{id}/signal` and `call.signal` (`apps/server/src/direct_calls/`, `hub/direct.rs`) | The pattern for suggestions: checked by the server at each send, delivered only to the device holding the other seat |
| "They already talk" | `direct_calls::eligible`: friends, or both have written in their one-to-one conversation, and no block | The test for live typing, for a pair instead of a call |
| Client to server | `ClientFrame` has only `Hello` (`crates/protocol/src/gateway.rs`) | Actions go over HTTP. A gateway frame is at most 64 KB; a connection's queue holds 256 (`app.rs` `GATEWAY_QUEUE`) |
| Direct connections | Server half only (#353). `crates/media-livekit` has no direct peer connection yet | Not available to carry this now |
| Local channel to the running app | `crates/single-instance`: a 0600 socket or a named pipe, same user checked at both ends | The way a terminal command reaches the app. Today it hands over links once; the channel modules are private |
| Packaging | `packaging/` ships only the app; `packaging/size-budget.env` says 64 MB and fails a release over it | `yapp-cli` isn't on people's computers. Its release build here is **12.7 MB** (19 December, arm64) |
| Unicode checks | `unicode-security` is a dependency of the server only | Not needed on the client (see Suggest) |

One gap found while reading: a time-out changes `media_rights`, but that is read on joining,
reconnecting and starting a share. `voice::recheck` looks only at `can_read`. So a share
already running seems to survive a time-out *(read, not run)*. Slice 1 makes a time-out end
a terminal share; doing the same for screens belongs in its own fix.

## How others do it

- **tmate** (a tmux fork) gives out read-only and read-write connection strings, so whoever
  has the string is in ([Fedora Magazine](https://fedoramagazine.org/enable-remote-collaboration-with-tmate-io-on-fedora)
  warns about the second kind). We don't use strings: being in the call is the way in.
- **sshx** shares through a browser link, end to end encrypted
  ([README](https://github.com/ekzhang/sshx)).
- **VS Code Live Share**: only the host starts a shared terminal, chooses read-only or
  read/write, and with the second "everyone can type"
  ([docs](https://learn.microsoft.com/en-us/visualstudio/liveshare/use/share-server-visual-studio-code)).
- **Warp**: viewers can copy, and can request edit access, which the sharer approves and
  revokes ([docs](https://docs.warp.dev/agent-platform/local-agents/session-sharing/)). We
  leave out the request button on purpose.
- **Zed** has no shared terminal; its docs suggest sharing your screen
  ([docs](https://zed.dev/docs/collaboration/private-calls)).
- **Mosh** sends the state of the screen, not the bytes, and skips states in between, so
  big output never builds a backlog ([mosh.org](https://mosh.org/)). We copy this idea.

None of those pages describes a "suggest, and the owner runs it" mode.

## Shape

```
 sharer's own terminal window
   │ keys ▲ output, byte for byte
   ▼      │
 yapp-term ── pty ── their shell, ssh, tmux, vim
   │  reads the output into a grid; hides, pauses, limits; no network, no token
   │  local socket, same user only
   ▼
 YAPP (sharer) ── screen updates ──▶ LiveKit data ──▶ YAPP (viewers): draws cells
   ▲                                                     │
   └────────── suggestion ◀── our server ◀───────────────┘
```

- **`yapp-term`** is a new small program shipped with the app. It starts the person's shell
  in a pty, passes everything both ways untouched, and keeps a second copy of the screen as
  a grid. It has no network code and holds no token.
- **The app** carries updates into the call and shows the controls.
- **Viewers never get terminal bytes.** They get rows of text with colours, so there is no
  escape sequence for them to misread.

## Using it

1. In a call: **Share a terminal**, beside **Share your screen** (or in ⌘J). On macOS a new
   window of your own terminal opens with `yapp-term` in it. On Linux and Windows a
   dialog has the line to run, with **Copy**.
2. Or in a terminal you have open: `yapp-term`. It keeps the folder and environment you're
   in. To share something already open in tmux: `yapp-term -- tmux attach -t work`.
3. YAPP asks: "Share this terminal with the 3 people in Game night?", with **Share** and
   Cancel. Nothing is sent before that yes.
4. `exit`, closing the window, **Stop sharing**, or leaving the call ends the share. After
   Stop sharing the shell stays open, now private; **Share again** in YAPP starts again.
   (`yapp-term share` and `pause` need a way to the helper from inside; slice 6 brings one.)

A shell that's already running can't be adopted; its pty belongs to the terminal app.
Starting inside it, or tmux, is the honest answer, and the dialog says so.

## The helper

- **Pass-through comes first.** Keys have a thread that does nothing else. Output is written
  to the window before anything else is done with it. A flood waits for the grid only while
  4 MB are unread, and no longer than a second in all until the grid has caught up: then the
  share ends, not the shell. If
  YAPP quits or our reading of the screen fails, the share ends and the shell carries on.
  The grid runs under `catch_unwind`. A key takes about 0.06 ms longer to
  show ([measured](../benchmarks/terminal.md)), with or without the hiding.
- **SSH, tmux, vim, htop, colours**: their output goes through unchanged, and the grid
  follows the alternate screen, 256 colours and truecolour. SSH needs nothing on the server.
- **Queries**: programs ask the terminal things (cursor position, colours) and it answers by
  typing. Only the sharer's real terminal answers; our grid's answers are thrown away.
- **Text-carrying sequences** (OSC, DCS and the like) are cut out before the grid, and the
  grid is handed only calls that write, move or clear. An OSC that never ends takes no
  memory, and a cell keeps four combining marks however many are printed.
- **Clearing counts for viewers too.** `clear` and `reset` empty their scrollback, and a
  cleared screen doesn't slip into it.
- **Unfinished drawings**: programs can ask for a screen to be shown only once it's drawn. The
  grid still gets every byte at once, so nothing waits in the parser past a yes; only the
  update waits, 150 ms at most.
- **Pause and Stop count from the key press.** What was printed but not yet sent stays here,
  also packets waiting for a slow app. The helper answers every Pause, Stop and Hide, and
  the app's end of the channel (`Terminal`) blanks viewers at once and drops whatever was
  sent before the answer.
- **Resize**: the helper follows its window (SIGWINCH, or the console's size) and sizes the
  pty the same. Viewers get a full screen at the new size, once it has been still for 100 ms.
  A larger window doesn't bring lines from before the yes back for them.
- **Windows**: ConPTY, which needs Windows 10 1809 or later *(from memory)*. It has
  [a chapter of its own](#slice-9-windows).
- **Nested shares** are refused (an environment variable marks a shared shell).
- **Leaving**: two processes. The outer one only remembers how the terminal was and waits;
  the inner one does the work. So the terminal is put back after a crash or a `kill -9` of
  the inner one too. If the outer one is killed, the shell it was started from puts the
  terminal back, as after any program *(from memory)*, and the inner one ends. Killing both
  at once leaves a raw terminal: `reset` fixes it.
- **No copies left behind**: a panic keeps its place in the source, never its message. On
  Linux the inner process can't be dumped or read by other programs. Nothing is logged.

## What is sent

State, not bytes (fork 2). Messages are JSON on the topic `yapp.terminal`, as the rest of
the protocol is; a binary form only if slice 3's measurements ask for one. Scrolling inside
vim re-sends every row and reached the 64 KB/s limit in slice 0, so slice 3 first tries
sending "these rows moved".

```json
{"t":"screen","epoch":3,"n":40,"part":[1,3],"size":[120,32],"cursor":[14,31],
 "lines":[[0,{"r":["$ ",["cargo test",2,null,0]]}]],"past":[ … ]}
{"t":"rows","epoch":3,"n":41,"part":[1,1],"cursor":[0,31],"shift":2,"scrolled":[ … ],"lines":[ … ]}
{"t":"paused"}   {"t":"ended"}
```

- A run is `"text"` or `["text", colour, background, attributes]`. One attribute says that
  its cells are two columns wide, so viewers never guess widths. (`crates/terminal`.)
- **`screen`** is everything; **`rows`** is what changed since `n - 1`, with the lines that
  scrolled off the top. `epoch` changes with a resize, a pause and a hide.
- **Pace**: at most 20 updates a second, and only when something changed. Under load we
  send the newest state, not each step, so `yes` or a huge `cat` costs the same as any busy
  screen. More than 200 scrolled lines at once becomes "1,240 lines skipped".
- **Joining late**: a `screen` plus the last 200 lines from this share. Lines from before a
  pause or a hide are never included. During a pause it's an empty screen and "paused": the
  helper can't know whether anyone got the last one.
- **Scrollback**: the helper keeps the 200 lines a late viewer gets; a viewer keeps 5,000
  from when they began watching. The sharer's own scrollback from before the share is never read.
- **Sizes**: the sharer's size rules. A viewer's text shrinks to fit down to 9 px, then the
  view scrolls sideways; **Actual size** is one click. Viewers never resize the sharer.
- **Loss**: LiveKit's reliable packets hold 15 KiB, aren't buffered for someone who is
  disconnected, and are retried only so often
  ([docs](https://docs.livekit.io/transport/data/packets/)); its server also drops data for
  a slow reader (`pkg/rtc/transportmanager.go`). So a viewer who sees a gap in `n` asks for
  a fresh `screen`, at most once every 2 s (less often if it keeps asking, as each takes
  from what everyone gets), and shows "Catching up…" meanwhile. It goes only
  to whoever asked: a whole screen replaces a viewer's scrollback.
- **Bandwidth** (slice 0): typing 0.8 KB/s, a build log 37 KB/s, an htop-like screen 5 KB/s,
  a cap of 64 KB/s per share with short bursts above it. A 1080p30 share of our test pattern
  measured about 105 KB/s (0.84 Mbit/s, docs/benchmarks/share.md) and may use up to 6 Mbit/s
  when much moves.

## Who may share, and who receives

- **The right**: `MediaRights` gains `share_terminal`, its own hook so the permission work
  can restrict it alone. It starts equal to `share_screen`: not while timed out.
- **Starting**: `PUT /v1/voice/terminal` from the device holding your seat, checked like
  `voice::start_share`. The seat gets `terminal: Option<TerminalShareDto { id, since }>`
  beside `sharing`, not a new `ShareKind`, so you can share both and an old app shows
  neither a broken tile nor a wrong word. `DELETE` ends it; it ends with the seat.
- **Permission to send data only while sharing.** `canPublishData` stays false in every
  pass. On start the server lifts it for that person with LiveKit's `UpdateParticipant`,
  sending the full permission set, and takes it back on stop. LiveKit's server checks the
  permission at each packet (`pkg/rtc/participant.go`, `onReceivedDataMessage`). `SOURCES`
  maps track sources, which data isn't, so `MediaBackend` gains one method,
  `allow_data(who, bool)`. It took effect within 10 ms in slice 0. A partial set switches off
  what it leaves out, so a test holds the full set.
- **Old tokens.** LiveKit gives each client a new 10-minute token after a change, and one from
  during a share brings the right back on a rejoin (seen in slice 0). So the 15-second check
  of rooms against seats (`reconcile`) also compares the data right and takes it back. In
  between, viewers ignore the data, as the next points say.
- **Receiving is decided per person.** `PUT /v1/voice/terminal/{user}/watch` (since
  `terminal.watching.v1` `PUT /v1/voice/terminal/watching`, with whose in the body) puts you on the
  sharer's list if you hold a seat in the same room, your app names `terminal.v1`, and no
  block stands between you. The sharer's device gets the list (`terminal.watchers`) at each
  change and addresses packets to those identities only. LiveKit filters on them in its
  server (`pkg/rtc/room.go`, `BroadcastDataPacketForRoom`), so a changed app in the room
  receives nothing by listening. This is stricter than screens, on purpose.
- **Leaving the list**: leaving the call, losing access, a block, a time-out or the sharer
  removing you takes you off at once. What you already saw stays seen.
- **As built (slice 1)**, where it says more than the above: a share exists only once
  LiveKit confirmed the right, and a failed confirmation ends one that went on. Both devices
  need a live connection that speaks `terminal.v1`: when the sharer's goes, the share ends
  at once instead of after the 30 s a seat is held, and a watcher's place goes with theirs.
  Whoever the sharer removed stays off for that share, and gets the same answer as someone
  blocked. Watching again asks for a fresh screen, since viewers can't send data. In place of
  `allow_data`, `MediaBackend::restrict` takes the tracks and data together
  (`MaySend`), so nothing can send half a set. Only the sharer is told who watches.
- **A viewer trusts an update only** from the identity whose seat says it shares a terminal.
  LiveKit's server writes the sender's identity on user packets (`participant.go`, 1.14.0).
- **Who can read it**: LiveKit and so our server could, as with voice and shares today. No
  end-to-end claim. When calls get E2EE, this must be covered too (the SDK's protocol has
  an `EncryptedPacket` for data).

## In the call

- **A tile on the stage** beside share tiles (`apps/desktop-gpui/src/stage.rs`,
  `watching.rs`): "Mira's terminal", a live miniature once opened. Receiving starts only when
  you open it, like shares.
  The stage gets higher for it, up to its limit. Where that isn't enough, or someone chose
  the height, the other tiles get smaller first and the terminal's last, never so small that
  an 80 × 24 screen has no letters (`stage/tile_size.rs`).
- **Opened**, it fills the main area, or half of it beside an opened screen share. The
  header is ours and outside the grid: whose it is, its size, watchers, **Copy screen**,
  **Suggest**, Actual size. A program can't draw over it.
- **Our look**: the app's monospace font (`rich_text::MONO`) and theme. The 16 basic colours
  map to theme colours in light and dark; other colours are nudged to a readable contrast.
- **Copying**: drag, double-click a word, Shift+arrows, then the usual copy key. Wrapped
  rows join into one line and trailing spaces go. Never automatic.
- **The sharer sees** their own tile, drawn from what is sent, so hidden things show as
  hidden; the names watching; **Pause**, **Hide last lines**, **Stop sharing**.
- **Keyboard**: the grid is one Tab stop. Arrows, Page Up/Down and Home/End scroll, Esc
  goes back to the call, and Tab always leaves. No trap.
- **Screen readers**: the grid uses the terminal role (AccessKit has `Role::Terminal`, and
  GPUI re-exports `Role`), rows as text lines and the cursor's row as the position. New
  output isn't read aloud unless **Read new lines** is on, then at most the last three. How
  VoiceOver and NVDA read it is *(unverified)*; the slice walks both.

## The app, as built

Slice 3 and the first half of slice 4: run `yapp-term` in a terminal, say yes in YAPP, others
in the call see it live, and Stop ends it everywhere.

- **The app listens for `yapp-term` as long as it runs** (`terminal_door.rs`), also outside a
  call: whoever runs it then reads "Join a call in YAPP first" and not that YAPP isn't open.
  One terminal is taken at a time, only in a call, and each is asked about. Each copy of the
  app that runs has a socket of its own, and `yapp-term` goes to the one that's in a call.
- **The question is a strip at the top of the app, not a dialog.** It comes up by itself,
  perhaps while you're typing a message, so it takes no keys: only **Share** itself shares,
  and a click counts only once the button has been there to be seen (`ui/steady.rs`).
- **While it is shared** the same strip says so wherever you are in the app, with everyone who
  watches by name and **Stop sharing**. The terminal's own window has "Shared in YAPP" as its
  title (`apps/term/src/title.rs`) and gets the earlier title back on a stop, a pause and at
  the end. Nothing is printed into the program on the screen. If the answer was no, or it was
  stopped, one line says so when the shell ends.
- **A locked screen, sleep and another user's session stop it**, as they do the camera: you no
  longer see what the others see, nor that anyone does. You read why when you're back. A
  question that waits then is answered with no. On
  Linux logind tells of them (`apps/desktop-gpui/src/screen_lock/linux.rs`), and of a lock
  only if the desktop tells logind, as GNOME and KDE do. On other desktops, and where there
  is no logind, the strip says before and while you share: "YAPP can't tell when this screen
  is locked. Stop sharing before you leave." A screen that goes dark without a lock ends it
  only on macOS. A closed YAPP window doesn't stop it, as the terminal is still in front of
  you.
- **Sending** (`crates/client-core/src/call/terminals/sharing.rs`): one packet is under way at
  a time and nothing waits behind it, so a blank screen is never late. One that LiveKit
  doesn't take within 1.5 s is given up, and everyone gets a fresh screen instead. Stop
  clears the viewers' screens for up to 2 s and then tells the server.
- **Losing the connection to our server ends the share.** Nobody could say any more who may
  see it, and it doesn't start again by itself. So does a share that the server took away
  while the call goes on, as in a time-out: the app goes by its own seat. On a new connection
  to the call it asks to go on with that one share (`PUT .../shares/{share_id}`), which never
  begins another, and sends nothing until the answer. A share on your seat that doesn't run
  here, as when you cancelled and the request got through after that, is ended.
- **Watching** (`watching.rs` there): only packets from someone whose seat says they share are
  read, and at most 256 KB/s of them. A gap, or 5 s without a first screen, asks for a fresh
  one. So does a new connection to the call; from the drop until then the screen isn't said to
  be live. The screen is forgotten when the share ends, when either leaves, and when our
  server can't be reached. Of what scrolled off, 5,000 lines are kept, or 16 MB if they're
  so colourful. Only the columns and rows in view are drawn, and at most 1,500 different
  characters at a time, with a bar for each word past that; on a tile, text too small to
  tell apart is bars, too. What still takes long is drawn less often, so that it has about
  a quarter of the app's time at most.
- **Opened**, it has the chat beside it like a large share, and ⇧⌘F or its button leaves it
  alone in the window (`apps/desktop-gpui/src/watch_and_talk.rs`). It keeps the keys, to be
  scrolled with, until you go to the message box; Escape closes it before anything you're
  writing.
- **After Stop** the shell goes on, private. To share it again you leave it and run
  `yapp-term` once more, as a shared shell can't hold another.

- **Share a terminal** (`apps/desktop-gpui/src/terminal_start.rs`) is a button in the call's
  controls and an action in ⌘J. It only gets `yapp-term` going; the question comes as ever.
  It isn't there when the server doesn't know `terminal.v1`, while you may not share in this
  room (timed out, in a lockdown, before agreeing to the rules), or while one of yours asks or
  is shared. A microphone that a moderator muted doesn't take it away.
  - **macOS** opens the `yapp-term` beside the app's own binary, as a double click in Finder
    would, so it comes up in the program chosen for that. No script and no permission.
  - **Linux** shows the line: the path beside `yapp`, or `YAPP.AppImage yapp-term`, quoted for
    a shell. The dialog closes by itself when `yapp-term` asks.
  - If `yapp-term` isn't beside the app, or the system won't open it, a line says so.
  - An app with a data folder of its own (`YAPP_DATA_DIR`, as YAPP Dev is often run) first
    leaves word for the helper, which gets nothing of the app's environment
    (`crates/terminal/src/opened.rs`).
- **In the download**: beside the app's binary in the Mac app, beside `yapp` in the Linux
  archive, and `YAPP.AppImage yapp-term` for the AppImage. Windows: [slice 9](#slice-9-windows).

**To walk on macOS** (a call on a server with `terminal.v1`; light and dark, and a window
560 px wide):

1. **Share a terminal** is beside **Share your screen**, in reach of Tab, and VoiceOver reads
   "Share a terminal, button". Nothing in the row is cut off.
2. Press it. A new terminal window opens with the shell, and YAPP asks. Nobody sees it yet.
3. The button is gone while YAPP asks and while you share, and back after **Don't share** and
   after **Stop sharing**.
4. ⌘J, "terminal": the same action, only while the button is there.
5. YAPP Dev with a `YAPP_DATA_DIR` of its own, another YAPP open: YAPP Dev asks.
6. Take `yapp-term` out of YAPP Dev's bundle and press it: a line says that it's missing.

**To walk on Linux** (archive and AppImage): the button opens the dialog; the copied line runs
in a terminal; the dialog closes when YAPP asks.

**Not yet**, in the order it seems worth doing: **Pause** and **Hide last lines**; copying;
**Share again** without leaving the shell; your own tile; taking a watcher off; Actual size,
and half the area beside a screen share; **Read new lines**; the switch and words in
Settings; "these rows moved" for scrolling in vim.

**Fork 11: how it asks.** *A. A strip that takes no keys (chosen).* Weak spot: with YAPP behind
other windows nothing shows but the line `yapp-term` prints. *B. The usual dialog.* It can't be
missed, but there Enter means yes. Look again when people wait for a question they don't see.

**Fork 12: when the app listens.** *A. Always (chosen).* Weak spot: a program of the same user
can find out that YAPP runs, which it can anyway. *B. Only during a call.* Then `yapp-term`
can't tell "no call" from "not open".

**Fork 13: what a lost connection does.** *A. Ends the share (chosen).* Weak spot: a short drop
means running `yapp-term` again. *B. Goes on for a while.* Someone who was just blocked or
removed would go on watching. Look again with **Share again**.

**Fork 14: what the window's title says.** *A. The same words always (chosen).* The app still
has no way to send text to a terminal, which T87 rests on. Weak spot: it doesn't say which
room. *B. The room's name.* Others choose it, so it would have to be cleaned, and the promise
would be weaker for little. Look again if people share in several rooms.

**Fork 15: where it starts from.** *A. A button of its own beside the screen's (chosen).* On
macOS the screen's button opens the system's picker at once, so there is no menu to add to.
Weak spot: one more icon in the row. *B. One Share button with a menu.* A press more for the
screen, which most people share. Look again when a third thing can be shared.

**Fork 16: how a `yapp-term` the app opened finds an app with its own data folder.** *A. Word
left in the person's temporary folder, read once (chosen).* Weak spot: two such apps opening
one within the same second can mix them up. *B. A script that sets the variable.* That is a
line for a shell made from a path.

## Slice 9: Windows

Built 2026-12-23 without a Windows computer at hand: *(CI)* marks what GitHub's Windows
runner is to prove, *(person)* what only someone at one can.

**The pty.** Our own small use of ConPTY, as `shell.rs` is our own use of a pty on macOS and
Linux. `alacritty_terminal`'s loads a `conpty.dll` from wherever `PATH` leads, can't tell "no
output" from "the end", and panics where we want to go on. `windows-sys` 0.61 is in the tree.
- `yapp-term` starts the shell it was started from (PowerShell 7, Windows PowerShell, cmd,
  Nushell, bash), else Windows PowerShell; programs by their full path, never from the current
  folder, where anyone's download may lie.
- The console hands keys over as text (`ENABLE_VIRTUAL_TERMINAL_INPUT`) and says when its size
  changes. Ctrl+C goes to the shell as a key. ConPTY starts at the person's cursor, so what
  was in the window stays.
- **The shell starts only after the yes** *(CI)*. ConPTY draws all it has once more when the
  window changes size, so viewers would get what was there before the yes. On macOS and Linux
  the shell is there at once, and what it showed before stays out. No, or Ctrl+C in the
  terminal, ends `yapp-term`. Keys pressed before the yes are dropped.
- Two processes here too: the outer one puts the console's modes and title back. If it dies,
  the inner one ends.

**The local channel.** A named pipe with a random name, which stands in `terminal/<process>` in
the data folder.
- Its access list names this user and nobody else, and programs of low integrity are kept
  out. No remote clients. The first instance is made with the flag that fails if the name is
  taken. So the system asks who it is as someone opens it, the counterpart of 0600 and the
  app's check.
- `yapp-term` takes only a name of our shape on this computer, and asks who owns the pipe: only
  this user or an administrator could have made that so. The pipe's integrity label has to be
  there, too, and be medium or more. It lets the pipe know who it is, not act for it.

**Lock, sleep, another user.** The app hears of all three already, for the camera
(`screen_lock/windows.rs`). If Windows refuses to tell it, the strip says "YAPP can't tell when
this screen is locked", as on Linux.

**Packaging.** `yapp-term.exe` beside `YAPP.exe` in the zip and in the installer; both count
for the 110 MB. The update inside the app brings it along from this version on. Whoever updates
from 0.0.4 inside the app gets `YAPP.exe` alone, as that version's updater knows only that: the
button then says that `yapp-term` is missing, and the installer puts it there.

**The button** shows the line for PowerShell, with **Copy**. A path with a blank needs `& '…'`
there, which Command Prompt doesn't take: the dialog says where to run it.

**What isn't the same on Windows**
- Not byte for byte: ConPTY draws the shell's screen again by its own idea of it.
- It draws the whole screen anew when the window changes size, and on some versions after a
  full-screen program. So the rest of a wrapped key whose first row has scrolled off can show
  then, as in a split `tmux`; and lines hidden with **Hide last lines** would come back. There
  is no such button yet: it needs an answer to this before it comes to Windows.
- Clearing the window takes the past off viewers' screens only if ConPTY says so: *(CI)* for
  Windows Server 2025, *(person)* for Windows 10, whose ConPTY is older.
- A screen that goes dark without a lock doesn't end the share, as on Linux.
- Git Bash in its own window (mintty) has no Windows console: `yapp-term` says to use Windows
  Terminal. In an old console window, a change of height alone is seen at the next key.
- Colours, the mouse, input in Chinese or Japanese, and speed: *(person)*.

**To walk on Windows** (10 and 11; a call on a server with `terminal.v1`, someone watching):

1. **Share a terminal**, by mouse and by Tab and Enter. The dialog says where to run the line;
   **Copy**, then paste it into Windows Terminal. The dialog closes, and YAPP asks.
2. Before **Share** the terminal says that YAPP asks, and no prompt is there. After it the
   prompt comes, in the same folder, and the viewer sees it.
3. `dir`, a program with colours, an editor (`vim`, `nano` or `edit`), arrows, Tab, Ctrl+C, the
   mouse, `cls`: right in the terminal and at the viewer's. Then a larger and a smaller window.
4. Win+L: the share is over, and the app says why. So with sleep and another user.
5. **Stop sharing**: the viewer's screen goes, the shell stays. `exit` gives the first shell
   back, with its title, its colours and Ctrl+C.
6. The same from PowerShell 7, Command Prompt and an old console window. In Git Bash's own
   window it says to use Windows Terminal.
7. An update inside the app, with `yapp-term` running: both are new after the restart.
8. On Windows 10, in a narrow window: a made-up value with spaces that wraps
   (`MY_PASSPHRASE=several words…`). It may be hidden only to the end of its first row there,
   if the older ConPTY doesn't say that the next row goes on. Look at what the viewer sees.

## Suggest

The viewer types a command under the terminal and presses **Suggest**. The sharer gets a
card in the call (and a system notification if YAPP isn't in front): "Mira suggests", the
whole command, and "Ctrl+Y puts it at your prompt". They press Ctrl+Y in their terminal, it
appears on their line, they read it, and Enter runs it. Or Copy, or Dismiss.

**Ctrl+Y is one key more than "it appears by itself", and it's needed.** If text landed on
the line by itself it could arrive just as the sharer pressed Enter on something else.

### How "it can't run by itself" is guaranteed

The program at the prompt is unknown. In vim, `dd` deletes a line. A script asking "Delete
everything? y/N" acts on one letter with no Enter. So **no text is harmless to type into an
unknown program**, and filtering out newlines isn't enough. The guarantee comes from never
typing it:

1. **Nothing from the network is ever written to the terminal's input.** In
   `terminal.v1` the helper's pty writer accepts one type, `LocalKeys`, made only from bytes
   read from the sharer's own keyboard. There's no function that takes anything else.
2. **The shell fetches it; we don't push it.** The helper starts zsh, bash 4+, fish and
   PowerShell with a small integration that adds one line-editor command. When it runs, the
   shell asks the helper for the text (`yapp-term take`) and puts it in its own edit buffer:
   `LBUFFER` in zsh, `READLINE_LINE` in bash, `commandline -i` in fish,
   `PSConsoleReadLine.Insert` in PowerShell. Vim, a password prompt, a script or Python
   never asks, so they never get it.
3. **In an edit buffer it's text, not keys.** A newline or an escape code there presses
   nothing. Our command never calls the shell's "accept line". In zsh, for instance, running
   the buffer is a separate widget
   ([manual](https://zsh.sourceforge.io/Doc/Release/Zsh-Line-Editor.html)).
4. **Only after the sharer's own key.** `take` answers once, within 2 s of a real Ctrl+Y on
   the sharer's keyboard, and only on an empty line. A script calling `take` gets nothing.
5. **Enter waits half a second.** The helper drops Enter for 500 ms after a fetch, so Ctrl+Y
   and Enter in one breath can't run what nobody has read.
6. **What was shown is what arrives.** One suggestion waits at a time. Another queues and
   never replaces it under the sharer's finger; a withdrawn one gives nothing.

How Ctrl+Y works: only while a suggestion waits **and** the shell has said it's at a prompt
does the helper turn it into the private key code the integration listens for. Otherwise it
passes through as normal. "At a prompt" comes from marks the integration prints (the
OSC 133 idea), signed with a random value per share so a file you `cat` can't fake one. VS
Code uses a nonce [the same way](https://code.visualstudio.com/docs/terminal/shell-integration).
This check is for comfort: were it wrong, a program would get one odd key code, never the
command.

**Where the shell can't fetch** (inside SSH, cmd.exe, Python, or macOS's own bash, which is
3.2 and can't, as slice 0 saw): the card says "This program can't take suggestions" and
offers **Copy**. The sharer pastes it like anything else, into a program they can see, with
their own terminal's paste protection. The text has no newline or control character, so
pasting can't press Enter, though a program that acts on single keys still would: that
paste is the sharer's own act.

**What it doesn't promise**: that the command is good. The sharer can press Enter on
something harmful. Aliases, fish abbreviations and shell plugins act on it as if typed.

### What a suggestion may contain

Checked by the sender's app, the server and the helper, one shared function in
`crates/protocol`, with a fuzz test:

| Found | What happens |
|---|---|
| Newline, tab, escape or any control character; line and paragraph separators | Refused |
| Invisible or direction-changing characters (zero-width, bidi controls, variation selectors, tags), private-use and unassigned ones | Refused, naming it: "contains an invisible character (U+200B)" |
| Any space but the ordinary one | Refused |
| Over 500 characters | Refused: "Too long to suggest. Send it in the chat." So nothing pastes more than the card shows |
| Letters outside ASCII | Allowed (file names have them), each highlighted with its code: "`а` is U+0430, not the letter a" |
| Two or more spaces in a row, or at an end | Allowed, drawn as dots, so nothing hides far to the right |
| `!` | Allowed, with "your shell may replace ! with an earlier command" |

The card wraps the whole command and never cuts it. If anything is marked, the first Ctrl+Y
only brings the card forward and the second inserts. Marking every non-ASCII letter is
blunter than a look-alike table, but it misses nothing and needs no crate.

**Limits**: everyone watching may suggest unless the sharer turns it off or mutes one
person. 10 a minute each, 1 waiting per person, 5 waiting in all. Blocks, time-outs and
the watch list are checked at each send. `POST /v1/voice/terminal/{user}/suggestions`
becomes a `terminal.suggested` frame to the sharer's seat device only; not stored, not
logged. The helper trusts nobody's check but its own.

## Untrusted output (sharer to viewers)

- **Escape sequences stop at the helper.** OSC 52 (clipboard), titles, OSC 8 links,
  notifications and queries aren't in the messages; there's no field for them.
- **Viewers check everything again**, since a changed app can send anything: at most
  500×200 cells, 15 KiB a packet, 64 KB/s, four combining marks a cell; control, bidi and
  invisible characters drawn as a box and left out of copies. More than that closes the
  tile: "Mira's terminal sent something YAPP can't show."
- **Links** are plain text in v1. A link's text and its target can differ.
- **Copied text** can still be a trap you paste at home, as from any web page. It never
  holds hidden characters, and nothing is copied unless you copy it.
- **Fake YAPP messages** drawn in a terminal stay inside the grid, under our header.

## Secrets

Typed passwords aren't echoed, so they aren't on the screen or sent. `env`, tokens in output
and history are.

- **Before**: the Share dialog says "Everyone watching sees what appears here, including
  keys and tokens."
- **Pause** blanks viewers' screens at once and sends nothing until Resume, which starts a
  new `epoch` with an empty history. Also `yapp-term pause`, for when the keyboard is there.
- **Hide last lines** takes the last 20 lines off every viewer's screen and out of late
  joins, together with everything above the screen. The helper forgets their text too. It
  counts at once, like Pause, and also while paused. A full-screen program is hidden whole,
  and shows again what it draws again. The button says what it can't do: "People may already
  have read or copied this."
- **The app blanks viewers by itself** on Hide, Pause and Stop, and when the helper dies. It
  doesn't wait for the helper, which may still have megabytes of output to read. Only a shell
  that ended by itself leaves its last screen. This is `Terminal::next` in
  `yapp_terminal::local`: it returns the blank screen first, then nothing old.
- **Hiding things that look like keys**, on by default, in the helper before anything is
  sent: private key blocks, well-known token shapes (AWS, GitHub, GitLab, Slack,
  Stripe, Anthropic, OpenAI, npm, Hugging Face, JWT),
  passwords in addresses (up to the last `@` of the word), a line that is one long word of
  mixed base64, and the values of names like `MY_TOKEN`, `aws_secret_access_key`,
  `SecretAccessKey`, `client-secret` or `password`, as shells, ini, JSON and YAML write them.
  Viewers see `•••• hidden`, however long it is.
- **Wrapped keys.** Wrapped rows are read as one line. Beside line numbers or a border (vim,
  bat, less, split tmux) the word that goes on below a cut key is hidden too, if it stands
  in the same part of the window and not further right than the text above it.
- **What was found stays hidden** when the program edits, scrolls or wraps the line, or writes
  over a part of it. **Not** when it draws the rest of a key again without its beginning: a
  split `tmux` draws every row anew when a pane scrolls, so the rest of a wrapped key shows
  once its first row has scrolled off, and an editor does when it scrolls sideways.
- **What viewers see before a key is known.** Most shapes are known by their beginning, so
  while a key is typed they see that (`ghp_`, `MY_TOKEN=`) and then `•••• hidden` from the
  next letter on. Later than that: after `ASIA` three letters, after
  `npm_` nine and after `hf_` twelve, as names begin so too; after `://name:` five digits,
  which are mostly a port, or everything up to the `@` if the password begins with `$`, `{`,
  `*` or `/` or the name has an `@`; a line of base64 up to its 40th character; a private key
  of which only the end is printed, line by line until its last line.
- **What still shows**: how many rows a key takes, and that there is one. Text one blank
  after it moves up to it. Text after two blanks or more keeps its column, as
  tables and borders need: where a program puts it at a distance from the key and not in a
  fixed column, that tells the length. A background goes on to the edge.

**The words for people** (Share dialog and Settings, slice 4): "YAPP hides the keys and
passwords it recognises, and misses others, especially in split panes and editors. Pause
first. Hide can't undo what people saw." We never show "protected".

**What it misses**, so that nobody promises more:

- Shapes it doesn't know, passwords after a command's option (`-p`), a secret in a picture or
  with something between its letters.
- Values that look like a program's: without quotes and with a name in small letters, a word
  such as `secret` or `none`, a call that ends with its bracket, or letters only and a `,`
  or `;` after them. Names in capitals have no such exception.
- In a sentence, a password of letters only ("the password: whatever").
- `http://name:22/x@host`: digits and a slash are taken for a port.
- In split panes and editors: what is left of a key whose first row scrolled off (above); a
  key cut within a row or two of its first four letters in a very narrow pane; a border made of other characters than lines or `|`; a sign
  at the beginning of wrapped rows (vim's `showbreak`); rows that go on further right than
  the text above; the rest of a quoted value after its first blank; a private key's header
  that is itself cut.
- Quoted or not, a value with blanks or punctuation other than `. _ ~ + / = - %` is followed for
  400 characters before the cursor; what a program prints after that shows.
- Lone base64 of fewer than 40 characters, and about one in a hundred of just 40.

## Live typing (next, not first)

This is remote control of a computer: with a shell someone can read every file, install
things and use a `sudo` that's still unlocked. The threats are the roadmap's for "Share,
together" stage 3, so the guard rails are too.

| Roadmap's rail for stage 3 | Here |
|---|---|
| Only the sharer grants, one named person, this share | From a watcher's name: **Let Mira type…**. One grant at a time, held on the server's seat and in the helper |
| Never from a link, never to someone just met | No link, notification, suggestion or bot can open the dialog. The server refuses unless you're friends or have both written in your one-to-one conversation (the rule in `direct_calls::eligible`), both are seated in this call, they're watching, no block, no time-out. The refusal says so |
| A banner that can't be missed, with a timer | A strip above all windows (GPUI has `WindowKind::PopUp`): "Mira is typing in your terminal · 8:12 · Stop", also in YAPP and the terminal's title. **Where the strip can't stay on top (Wayland), live typing isn't offered** until solved |
| The sharer always wins; Esc ends it | Any key of the sharer's drops the guest's waiting keys and holds them for 2 s. **Ctrl+] stops it**, caught by the helper with no network involved. Not Esc: vim needs it, and in a terminal Esc also starts every arrow key. Esc works on the strip |
| Ends by itself, logged | 10 minutes; only the sharer can add 10. A local log says who, when and why it ended, and what they typed, kept 30 days, never sent |
| Password fields out of reach | When the terminal is waiting with echo off, the guest's keys are dropped: "Only you can type a password". **We can't see that through SSH or, probably, on Windows**, and say so in the dialog |
| Its own ADR and threat rows before code | Slice 7 |

- **It also ends** when either leaves, moves device, reconnects, loses access, is blocked or
  timed out, when the share stops or pauses, and when the sharer's screen locks
  (where the system tells us, *unverified*). A grant never comes back by itself, not even
  after a one-second drop.
- **What the guest sends** is keys (text, Enter, Tab, arrows, Ctrl and a letter), never raw
  bytes; the helper turns them into what the program expects. No mouse, no files.
- **How it travels**: `POST /v1/voice/terminal/{user}/keys`, one request at a time with
  what piled up meanwhile, checked against the grant each time, then a frame to the sharer's
  seat device. At most 20 a second, 1 KB each.
- **Our server must not be able to type.** With suggestions a hacked server could forge one,
  and the sharer's Enter still stands in the way. With live typing nothing would. So the
  two apps agree a key when granting, the keys travel encrypted with it, and both people see
  the same **two words**, which the sharer hears the other read out in the call before
  pressing "They match". A commit-then-reveal exchange stops someone in the middle from
  trying words until they fit. It also proves that the voice you know is the account you're
  letting in. `ring`, already in client-core, has the pieces; the exchange needs an outside
  look before it ships.
- **Suggestions are off** while live typing is on.

## Forks

**Fork 1: where the terminal comes from.**
- *A. A command that wraps your own terminal (recommended).* People keep their font, keys,
  shell and habits, and tmux and SSH come along. Cost: a command to run, and a program to
  ship (about 1–2 MB, *estimate*).
- *B. A terminal inside YAPP.* One click to start and no command. But it's a terminal
  emulator to build and keep up (keyboard protocols, IME, selection, settings), it adds to
  an app already at its size limit, and few developers would move into it. Later, if people
  ask: A's viewer is most of the drawing.
- *C. `yapp-cli term share`.* The same wrapping in the program that exists. But that's
  12.7 MB more in the download, signed-in and with network access, for a job that needs
  neither. `yapp-cli term` can call the same crate for developers, who get a signed
  `yapp-cli` as a separate download (roadmap, Connect).
- *D. A mode of the app's own program.* No second file, but a Windows windowed program
  can't behave as a console one, and a terminal wrapper would load the whole app.

**Fork 2: what is sent.**
- *A. Screen state and changes (recommended).* No escape codes for viewers, late joining and
  loss are the same small case, output has a ceiling, and hiding happens before sending.
  Cost: the helper needs a terminal parser, and lines can be skipped under load.
- *B. Raw bytes.* Simplest to send, and complete. But every viewer parses hostile input, a
  late joiner needs a replay or a snapshot anyway, one lost packet garbles the rest, and
  redaction in a byte stream is close to impossible.

**Fork 3: how the screen travels.**
- *A. LiveKit's data channel (recommended).* Already connected, one upload whatever the
  number of viewers, keeps the load off the chat server, and future call E2EE can cover it.
  Cost: a live permission change and our own catching up.
- *B. Our gateway.* Exact control and simple tests. But 20 posts a second per share, and
  terminal output would fill the 256-frame queues that carry chat.
- *C. The direct connection.* Only one-to-one calls, and its client half isn't built. A can
  move onto it later without changing the messages.

Starting, watching, suggesting and typing go through **our server** in every case: few,
small, and each needs a rule checked.

**Fork 4: how a suggestion reaches the prompt.**
- *A. The shell fetches it after your key (recommended).* The guarantee above, by
  construction. Cost: an integration per shell, and Copy where there's none.
- *B. Type it in, wrapped as a paste, without the newline.* Works everywhere, but a program
  that didn't ask for bracketed paste sees plain keys, and "end of paste" tricks have beaten
  terminals before ([KDE](https://bugs.kde.org/show_bug.cgi?id=392554),
  [PuTTY](https://putty.cs.utah.edu/wishlist/vuln-bracketed-paste-data-outside-brackets.html)).
- *C. B, but only when the shell says it's at a prompt.* Better, yet there's a gap between
  "at a prompt" and the text arriving in which `vim` can start.

**Fork 5: when it appears.** *A. After one key (recommended).* *B. By itself.* It can land
under an Enter already on its way.

**Fork 6: when something that looks like a key is hidden** (slice 5).
- *A. As soon as its beginning is there, for as long as it is on the screen (chosen).* No
  delay for anyone, and typing looks normal up to the key. Weak spot: a word that only begins
  like a key is hidden too, and the beginning shows.
- *B. Once it is long enough to be sure.* Fewer false alarms, but typed letter by letter
  half of it is out by then.
- *C. Hold back every word until it is finished.* Shows least, but viewers would see each
  command only word by word, and a key that a program prints slowly still ends somewhere.
- Look again when people report hidden words that weren't keys.

**Fork 7: where the hiding is kept** (slice 5).
- *A. As a mark on the cells of the helper's grid (chosen).* It moves with the text, so what
  is left of a key stays hidden without anyone remembering where it was. The line with the
  cursor is looked through before the cursor leaves it, 400 characters each way. Weak spot:
  a program that goes back and forth in a long wrapped line is read at 0.1 MB/s
  ([measured](../benchmarks/terminal.md)), so a few MB of that end the share, not the shell.
- *B. Look through the finished picture before each update.* Simpler, but the rest of a key
  whose beginning was written over or scrolled away would show.

**Fork 8: how viewers hear of hidden lines** (slice 5).
- *A. A full screen without them, in a new `epoch` (chosen).* That exists, empties every
  viewer's past, and needs no new message. Weak spot: they also lose lines above the screen
  that nobody meant to hide.
- *B. A message of its own (`cut`).* Keeps those, but both ends must agree on which lines
  are meant while more is printed, and a mistake there shows a secret.

**Fork 9: who blanks viewers' screens** (slice 5).
- *A. The app, before the helper answers (chosen).* Works when the helper is slow or dead.
  Weak spot: everyone sees a short blank after a hide, and a pause no longer leaves the
  last screen up.
- *B. The helper alone.* No blank, but its answer waits behind output it hasn't read.

**Fork 10: names in small letters** (slice 5).
- *A. Hide their values, unless they look like a program's (chosen).* In this repository's
  360,911 lines it hid something in 326, about half of them made-up passwords in tests;
  in Python 3.9's library in 130 of 571,761, besides 2,954 lines of certificates. Weak spot: the
  exceptions above.
- *B. Always hide.* Misses less, and hides half of any code about tokens.
- Look again when people report either.

**Not built: a switch.** Hiding is always on. Settings can get one in slice 4 with a new
word from the app to the helper; look again when someone needs it.

## Crates

The founder said yes to the first row and what it brings (Answered, 1).

Figures from crates.io on 2026-12-22; built size and quality not checked.

| Crate | For | Licence | Latest | Notes |
|---|---|---|---|---|
| **`alacritty_terminal`** 0.26.0 (chosen) | The grid **and** the pty (Unix and ConPTY) | Apache-2.0 | April 2026, 2.3M recent downloads | One crate for both jobs. New to our tree with it: `vte`, `home`, `miow` (Windows), `rustix-openpty`, `signal-hook`, `cursor-icon`. The rest we have. The whole spike helper is 0.69 MB, none of it in the app |
| `vte` 0.15.0 | The parser under it | Apache-2.0 or MIT | February 2025 | Comes along |
| *Instead:* `vt100` 0.18.1 + `portable-pty` 0.9.0 | Grid; pty | MIT; MIT | October 2026; February 2025 | A smaller grid, but `portable-pty` brings an older `nix`, `winapi`, `serial2` and more |

All these licences are on `deny.toml`'s allow list. No crate for look-alikes, redaction,
compression or encryption. `cargo deny` passes with the first row added (slice 0).

## Limits

| Limit | Value |
|---|---|
| Shared terminals | 1 per person, 4 per call |
| Grid | 500×200; in a bigger window programs get that much of it |
| Updates | 20 a second, 64 KB/s, 15 KiB a packet |
| Late join | The screen and 200 lines |
| Scrollback | 200 lines in the helper, 5,000 at a viewer |
| Output not yet read into the grid | 4 MB; the shell waits for it at most 1 s in all, until it is read |
| App not answering | 2 s |
| Fresh screen | 1 per viewer every 2 s; for one who keeps asking every 4, 8, then 16 s |
| Suggestions | 500 characters, 10 a minute, 1 waiting per person, 5 in all |
| Live typing | 1 person, 10 minutes, 20 messages a second of 1 KB |

New `RateLimitKind`s: `TerminalSuggestions`, `TerminalKeys`. Starting counts as `Voice`.

## Security: threat-model rows (draft, numbers at merge)

| T8x | Shared terminal (`terminal.v1`): a screen reaching someone outside the call, blocked or removed; the new data permission used for something else; hostile output attacking viewers (escape codes, clipboard, links, floods, fake messages); secrets on the screen; a suggestion that runs by itself, hides part of itself or changes after it was read; another program on the computer using the helper |
|---|---|
| **Planned** | `share_terminal` checked at the start and on access changes. `canPublishData` only while sharing. A server-kept watch list, packets addressed to it, blocks and seats checked. Cells, never escape codes, checked again by viewers. Pause, hide, best-effort redaction. Suggestions fetched by the shell after the sharer's key, never written to the terminal; one line of visible characters. A same-user local socket; the app asks before sharing. No content in logs or crash reports |
| **Residual** | The server and LiveKit can read the screen, and forge a suggestion (not run it). Redaction misses secrets. What was seen stays seen. A sharer can press Enter on a harmful command. A program already running as you can read your terminal without our help |
| **Tests (to write)** | `apps/server/tests/terminal.rs`: `only_watchers_in_the_call_receive`, `a_block_or_a_time_out_ends_it`, `data_is_allowed_only_while_sharing`, `an_old_app_sees_no_terminal`. Helper: `a_suggestion_never_reaches_the_pty` against zsh, bash, fish, PowerShell, vim, less, Python and a one-key prompt, recording every byte written; `take_needs_the_sharers_key`, `the_shell_survives_a_panic_in_the_grid`. Fuzz: the text check, the viewer's decoder, output to grid |

| T8y | Live typing (`terminal.typing.v1`): a scammer talking someone into it; a grant by link, by mistake or to the wrong account; a grant outliving the call; the server typing; passwords caught; nobody knowing afterwards |
|---|---|
| **Planned** | The table and list above: people who already talk, two words read aloud, one person, 10 minutes, an always-on-top strip, a local stop key, no grant kept over a reconnect, encrypted keys, a local log |
| **Residual** | **Someone patient enough to become a friend first can still do harm.** Everything the shell can do, the guest can do, and it can outlast the grant (a program left running). Password prompts over SSH aren't seen |

## Slices

Each a squash PR with the usual audit; 1, 6, 7 and 8 get the two-step sign-in level.

| # | PR | Size |
|---|---|---|
| 0 | **Done, go.** `spike(terminal)`: LiveKit's live data permission and addressing on our version, the helper's size and cost, Ctrl+Y in zsh. bash 4+ and fish move to slice 6, PowerShell and ConPTY to slice 9 | S–M |
| 1 | **Built.** `feat(server): who shares a terminal and who watches` (`terminal.v1`, `share_terminal`, seat state, watch list, `allow_data`, the data right in `reconcile`, rechecks, goldens) | M |
| 2 | **Built.** `feat(term): yapp-term on macOS and Linux` (`apps/term`, `crates/terminal`: pty, pass-through, grid, updates, local socket) | M |
| 3 | **Built** ([the app](#the-app-as-built)). `feat(client-core): send and watch a terminal` (LiveKit data, catching up) | M |
| 4 | **First half built** ([the app](#the-app-as-built)): the question, the bar, Stop, tiles, the opened view, keyboard, screen readers. Second half: what is listed there under "Not yet" | M |
| 5 | **Helper built** (`Tell::Hide`, keys, blanking); the button and Settings text come with slice 4. `feat(term): hide lines and things that look like keys` | S |
| 6 | `feat: suggest a command` (the text check, route, card, shell integrations, the never-reaches-the-pty tests; bash 4+ and fish on Linux, and a shell whose tests don't pass gets Copy) | M |
| — | **First version ships here, on macOS and Linux.** Nothing goes to people before 5 | |
| 7 | `docs(adr): live typing` with its threat row, the key exchange written down and reviewed | S |
| 8 | `feat: live typing` (grant, two words, strip, stop key, log), walked between two computers | L |
| 9 | **Built, to be walked** ([Windows](#slice-9-windows)). `feat(term): Windows` (ConPTY, PowerShell) and **Share a terminal** there. Goes before 7 (2026-12-23): most people who use YAPP today are on Windows | M |

**Musts for slices 1 to 4, or Hide doesn't hold:**

- Everything for viewers comes from `Terminal::next`, in its order. Nothing is kept beside it
  and sent later: no queue in the app or in LiveKit's sending that a blank screen waits behind.
- The app goes on calling it after Stop until it returns nothing, and passes on the blank
  screen and "ended" when the helper dies, before it takes the data right away (slices 1, 3).
- Hide on a share that has ended calls it again: a last screen stays up otherwise.
- If the app itself closes or loses the network, viewers blank the screen when the server
  says that the share is over (slices 1, 3, 4).
- Late viewers get only what the helper sends for them, never a copy the app kept.

## Answered

**The founder's answers (2026-12-22):**

1. **`alacritty_terminal` 0.26 and the small crates it brings: yes**, once every licence is
   checked and `cargo deny` passes.
2. **A second program, `yapp-term`, in the app's download: yes.**
3. **Live typing, later, only for people you already talk to: yes**, after both have read two
   matching words aloud.

**Decided by the lead (2026-12-22), on delegation; the founder may still overrule any:**

4. **One key fetches a suggestion** (Ctrl+Y) onto the line, then Enter runs it. By itself it
   could arrive under an Enter already on its way.
5. **People share their own terminal**, not one inside YAPP (fork 1A).
6. **macOS and Linux first**, Windows as slice 9. Windows viewers work from the start.
7. **Data in calls is allowed only for a terminal share**, and only from its sharer. T22 rules
   it out today; the slice that turns it on (1) updates T22 in the same PR.

## Biggest risks

1. **Live typing is the riskiest thing we'd ship.** A mistake there gives away a computer.
   It's a separate feature with its own ADR, and the first version is useful without it.
2. **Secrets.** Someone will show a token. Pause and hiding make it rarer, not impossible.
3. **Shell integration is fiddly**: people's own zsh and PowerShell set-ups differ. When it
   fails the result is Copy, never a command that runs.
4. **Only zsh is proven.** bash 4+, fish, PowerShell, Linux and Windows are still untried.
   LiveKit's part was tried on 1.14.0 and works.
