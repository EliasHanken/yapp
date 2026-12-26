# Games inside the app on Windows, and Linux on paper

**Status: the trial ran once, on 26 December 2026, and the way works in the main. Three points failed and are being looked
at ([below](#the-trial)). Games stay off on Windows.** Issues #709 and #792. The rule it has to keep:
[ADR-0021](../adr/0021-web-games.md).

## What there is on Windows today

A window of its own, in `yapp-game`, with WebView2 behind the four walls. The first attack run there, on 24 December 2026,
let calls past the proxy; two walls more closed that. From 17:25 that day on it ran 18 times in full, all with WebView2
158.0.4370.61, and nothing got out. 17 were clean. In one, on 25 December, a page that hangs was ended before the run had
heard that it was open: about time, not a wall. It covers every way out, leaving the page, what needs a yes, memory,
saves and hanging pages.

**Missing on Windows:** the inside, `yapp` (a page can't talk to its table), full screen, the question about a page that
hangs, and a run with a newer WebView2. Twelve ways out get nowhere there even without walls, so about those the run says little.

## How a game could be inside

| | Its picture by a handle | Capturing its window | Its window as a child of ours |
|---|---|---|---|
| How | WebView2 draws into a visual in no window. Windows captures the visual; `yapp-game` copies it to a surface; YAPP shows that | The window as it is today, captured | `SetParent` over the two programs |
| The page's process | Its own, as now | Its own | Its own, but Windows ties our input to its program's: **one that hangs, hangs YAPP** |
| Who else gets the picture | Nobody: YAPP copies the handle out of the program it started | Any capture sees windows | – |
| Speed | One copy on the graphics card. 60 a second; more from Windows 11 24H2 | The same | No copy |
| Sharp at 125 and 150 % | We say the scale, pixel for pixel | The window's display decides | Windows decides, and mixes badly |
| Menus over it | Yes, with the change to GPUI below | The same | No: the pointer goes to the child |
| Keys back | They never leave YAPP | Needs the window in front | They're the child's: Esc is the page's to give |
| Out, and full screen | The same visual in its own window; ours over the whole screen | A window that must show, and must not | Taken out and put in again |

**We'd take the first.** The second costs the same and needs a window somewhere on the screen. The third fails on the hanging alone.
Drawing the page straight into our window from the other program isn't possible: Windows refuses a visual tree on a window
of another program.

**What it asks of us**

- **`wry` goes from `yapp-game` on Windows.** It only makes web views in windows. We'd call WebView2 ourselves, with the
  crate that is there already, and every wall `wry` puts up for us is put up again and attacked again.
- **A small change to GPUI.** Windows gives a window two layers. GPUI 0.3 takes the lower one, so a game could only lie over
  our menus. We need the upper one, and a hole where the game is: GPUI has a word for that (`PaintNativeView`), which on
  Windows does nothing. That means a copy of `gpui_renderer_d3d11` in `third_party`, and offering the change to GPUI.
  Seeing through the whole window instead would cost the sharp letters everywhere.
- **Keys** go to the page by the browser's own protocol, as WebView2 has a call for the pointer and none for keys. Typing in
  Japanese or Chinese needs more, as on the Mac.
- **Lists, dates and colours** open in windows of the browser's own. They have to be refused, as on the Mac.
- **The pointer's shape** would be the first thing besides the picture that comes back: a number from a short list.

## The trial

`apps/game-window/examples/inside_windows`: one program that is both sides. It presses the mouse and the keys as a person
would, reads the screen, and says what held: a click and a key arrive and when they're seen, pictures a second, every pixel
sharp at 100, 125 and 150 %, a menu over the game, put away, full screen, its own window and back, a page that keeps the
pointer, a list, and its program ending.

**The first run** (GitHub's Windows, no graphics card, WebView2 158.0.4370.61):

| Held | Didn't, or isn't known |
|---|---|
| The page's picture in the other program's window; 60 handed on a second, 0.15 ms of work each | At 125 and 150 % the test for sharpness failed. It allowed no shade of difference, so it may be the test |
| 20 of 20 clicks, at their pixel, and 20 of 20 keys; seen after 63 ms, of which the looking takes about 30 | After its own window and back inside, the picture didn't come |
| Our menu over the game, and a click on it ours alone; Esc gives the keys back | One window of WebView2's counted as visible. Whether anybody could see it wasn't asked |
| Another size after 106 ms; put away it draws nothing; full screen; its own window with the page as it was | The pointer kept, and the last picture after its program ended: asked when the picture was gone already, so the answers mean nothing |

**The second run** (the same Windows and WebView2) told what was open:

- **125 and 150 %: the trial's own page was wrong, not the way.** It set its canvas to a new size only when the number of
  pixels changed. At another scale that stays the same, so the browser stretched the canvas (720 points wide where 576
  were right, by the page's own word). It's mended, and sharpness at both is still to be seen in the next run.
- **Its own window and back inside holds** the way we'd build it, with the game's own separate window. The first trial's way, where the
  page moves into the other window, stays black afterwards. We don't take that one.
- **The one window that counted as visible** lies far off the screen, 32,000 points to the left.
- **When its program is killed the picture goes too.** The app goes on with an empty place, so it has to put something there.
- **Keeping the pointer isn't known.** The page asked, and neither got it nor was refused, inside and in its own window alike. That's for a
  laptop, where somebody plays.

**GitHub's machine can't show** how fast it is with a graphics card, two cards in one laptop, a screen faster than 60, two
screens of other sharpness, a trackpad, how it feels, or Windows 10. It runs without a card and is a server.
So the same file goes to somebody's laptop: start it, hands off for a minute, then play with it. It writes the
answers and the pictures of its own window beside itself, in `game-trial`. Nothing is sent.

**Not in the trial:** the walls the page's answers and `wry` put up, GPUI itself, sound.

## Steps

| # | What | Size | Done when |
|---|---|---|---|
| 1 | WebView2 without `wry`, behind the same walls, in the window of today | L | The whole attack run is clean, in more than one run |
| 2 | GPUI's layer and its hole | S to M | A menu, a dialog and a drag lie over a game; letters stay sharp |
| 3 | The picture, keys and pointer inside; out and full screen; lists refused | L | `run.py --inside` holds on Windows |
| 4 | `yapp` in the page, and the question about one that hangs | M | The `talk` and `busy` parts hold there |
| 5 | A laptop, then on | S | 60 a second, the walk, and the rule below |

## The rule for Windows, proposed

ADR-0021 says a system gets games once the window has attacked itself there, and the plan asks for a second clean run from
24 January. The run repeats every week now. Proposed, and no looser:

> A system gets games once the attack run has been clean there **every week for four weeks**, on the walls as they ship, the
> last time with a newer main version of its web view than the first. One run that isn't clean, or a change to the walls, starts the count
> anew. After that the run goes on every week, and one that isn't clean stops games there until it's understood.

The change that counts is step 1: with it the four weeks begin again. Stopping games in apps people already have needs a
switch the server can turn; there is one for each game, and none for a system.

## Linux, on paper

- **Which web view.** WebKitGTK is what `wry` takes, and what many desktops have through other programs. It draws into a
  window of GTK's. **WPE WebKit** is the same engine without a toolkit: it hands its host each picture as a buffer, which is
  what we want, but few people have it and its interface is still changing.
- **Inside the app: likely with WPE, not with WebKitGTK.** `yapp-game` would pass each buffer (a DMA-BUF) over a socket, and
  YAPP would draw it as a texture. That way doesn't care whether it's X11 or Wayland. GPUI draws with wgpu there and takes no
  picture from outside, so it needs a change too, larger than on Windows. A slower way out without it: copying the picture
  through memory, about 500 MB a second for a full screen.
- **X11** lets one program's window be put in another's, with the same hanging and menus as above. **Wayland** has nothing
  for it: a program can't place another's window, on purpose. So no way that rests on windows.
- **A window of its own** works on both with WebKitGTK, and is a fair first step to try the walls with. It isn't the goal.
- **The walls.** Policy, block list, switches and proxy exist in both. Its sandbox needs `bubblewrap` and user namespaces,
  which some distributions switch off: then no game. All untried.
- **What a person must have:** WebKitGTK 4.1 (`libwebkit2gtk-4.1-0` on Ubuntu, about 24 MB before what it needs itself) or WPE
  WebKit. Whether a fresh Ubuntu or Fedora brings either hasn't been checked. We don't pack one: the download has 110 MB at most, and we'd have
  to keep a browser safe. If it's missing, YAPP says which package.
- **First step:** a trial of WPE's headless side on GitHub's Linux, with the attack run. **M**, and the inside after it **L**.
