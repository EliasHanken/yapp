# Quick capture: send a part of your screen from anywhere

Founder decision 2026-12-22: a shortcut that works anywhere on the computer; drag over
part of the screen, pick a channel or friend, send, without opening YAPP's window. **The
first version sends a part of the screen only.**

**Status:** slices 1a and 1b (macOS, from ⌘K and by the shortcut) are built; what changed on the way is under "While
building". Claims about our code and GPUI 0.3 were read in the source. Claims about an OS
come from the linked documentation, or are marked **to verify**.

## The founder's answers (2026-12-22)

1. YAPP may ask for macOS's Screen Recording permission, only when quick capture is turned
   on in Settings or first used.
2. The shortcut is off until turned on, and ⇧⌘2 is suggested.
3. macOS first, then Windows; Linux after its window fix.

The `SCScreenshotManager` feature is agreed to for 1a; `windows` 0.62 as a direct
dependency waits for slice 2.

## Today

| Piece | What's there | What it means here |
|---|---|---|
| Global key | None. Push-to-talk works in YAPP's window only (`push_to_talk.rs`), and GPUI has no global keys | New |
| Screen capture | Video only: every source writes frames into a call's track (`media-livekit/src/capture`, `FrameOut`). On macOS the person picks in the system's picker, so YAPP needs no Screen Recording permission, and Settings › Sharing says so | A way to take one still is new, and on macOS so is the permission |
| Pasted images | Written to a temporary folder until sent (`attachments.rs`, `PendingFile::pasted`) | Not used: it puts the picture on disk |
| Uploads | `upload_attachment` takes a path and **needs a connection; uploads aren't queued** | The outbox can't take a capture while offline |
| Undo Send | **Text only.** `send_with` drops the hold when a message has files (`client.rs`), and take-back returns only text | It can't undo a picture as it is |
| Picking a place | ⌘K finds channels and people (`search.rs`); ⌘J is the composer's own palette. Forward has a "type to find a channel or conversation" list (`forward.rs`), without recent places | Reuse Forward's matching and rows |
| Windows | One. macOS hides the whole app when it's closed; elsewhere closing it quits (`lifecycle.rs`) | Needs care, below |
| Second start | Hands over `yapp:` links only (`app_links.rs`) | Not needed: the running app owns the shortcut |
| Shortcut settings | No page | A small group on an existing page |

## Goals

- Shortcut, drag, Enter, Enter: sent, with the app you were in still in front.
- You always read where it's going, in plain words, before it goes, and can take it back.
- Nothing leaves the device before you press Send, and nothing is written to disk before it.

## Non-goals (later)

Drawing on it; short clips; quick text notes; whole windows by click; several pictures at
once; sending into a thread. The card below takes "a thing to send", not a screenshot, so
the first three can be added without changing it.

## Design

### The shortcut

**Off until you turn it on, with a combination already filled in.** A global key is taken
from every other app, and on macOS turning it on leads to a permission prompt, so it should
be a choice. Suggested: **⇧⌘2** on macOS (beside the system's 3, 4 and 5) and
**Ctrl+Shift+2** on Windows. Some screenshot tools use ⇧⌘2, so it can be changed.

- **People find it** by ⌘K › "Send part of your screen", which works with the shortcut
  off; the first use offers to turn the shortcut on. Also a What's new note, and a "Quick
  capture" group in Settings › Sharing: on or off, the keys, "Works while YAPP is running".
- **Which keys are allowed:** ⌘ or Ctrl plus one more modifier. Refused: Ctrl+Alt on
  Windows (it is AltGr, which types characters), ⌃⌥ on macOS (VoiceOver's keys), the
  Windows key (reserved) and F12 on Windows ([RegisterHotKey][rhk]).
- **Taken by another app:** Windows refuses it, and Settings says "Another app uses this.
  Pick other keys". macOS may not tell us (**to verify**), so Settings has "Press it now to
  test".
- It's registered only while signed in, so signed out the keys go back to other apps.

| OS | How | Permission |
|---|---|---|
| macOS | Carbon `RegisterEventHotKey`, declared by us | None, by developers' reports; **to verify**. Event taps do need one |
| Windows | `RegisterHotKey` on its own thread with a message loop | None |
| Linux, Wayland | The [GlobalShortcuts portal][gs]: the desktop shows its own dialog, and our combination is only a hint. Not every desktop has it | The desktop's dialog |
| Linux, X11 | `XGrabKey` | None |

These give "pressed", which is all we need. Global push-to-talk also needs "released", which
`RegisterHotKey` doesn't report, so it stays separate work.

### Our overlay or the system's region tool

| | Verdict |
|---|---|
| macOS `screencapture -i` | No. It writes a file or replaces your clipboard, and by [one developer's report][sc] still uses our Screen Recording permission (**to verify**), so it saves nothing |
| Windows Snipping Tool | No. An app can only fetch the picture if it's [installed as a Windows package][snip]; ours is a plain installer and a zip |
| Linux portal ([Screenshot][ps], with an area target) | **Yes, on Wayland**, where an app can't read the screen or cover it reliably. It hands back a file, which we read and delete at once |
| Our own overlay | **Yes on macOS and Windows:** one piece of code for both, no file, no clipboard |

### Selecting

**Freeze the picture when the shortcut is pressed.** You get exactly what you saw, open
menus included, and our overlay can't end up in it. A live screen would close menus and
move under your hand. The cost is memory for a moment: about 60 MB for a 5K display.

1. Take one still of each display, then open one `WindowKind::PopUp` window per display
   showing its own still, slightly dimmed. Goal: under 200 ms (measure).
2. Drag a rectangle; its size in pixels shows beside it. **Enter** without a drag takes the
   whole display.
3. **Esc**, a right click, a display being plugged or unplugged, or the screen locking
   cancels, and the stills are dropped.

- **Several displays, mixed scaling:** a selection stays on the display it began on. Points
  become pixels by still size ÷ window size, never by a scale factor, so 1×, 1.5× and 2×
  each crop exactly.
- **Full-screen apps:** on macOS GPUI's pop-up is a non-activating panel above other
  windows, on every Space and beside full-screen apps (`gpui_platform_macos/window.rs`), and
  can take the keyboard. On Windows it's topmost. A game in *exclusive* full screen may
  minimize; borderless is fine (**to verify**).
- **YAPP's window closed on macOS** means the app is hidden, and a hidden app's windows
  don't show. **Try this first when building:** let the capture windows ignore hiding
  (`canHide`), or else make closing order the window out instead of hiding the app.
  `bring_back` must also stop raising every window.
- **Keyboard only:** the first arrow key puts a rectangle in the middle. Arrows move it, Shift+arrows resize
  it (10 px; 1 px with Alt), Tab goes to the next display, Enter takes it.
- **Screen readers:** the overlay is a labelled dialog that reads out display, position and
  size as they change. Taking the whole display is the easy path, and the overlay says so
  first.

### macOS permission

Apps that capture without the system's picker need **Screen Recording**, which YAPP has so
far avoided. macOS also [asks again from time to time][monthly].

- **Asked** only when you turn quick capture on or first use it from ⌘K, after one line of
  ours: "macOS will ask to let YAPP record your screen. YAPP only looks when you press the
  shortcut." Never at launch. Capture code still never asks (its rule today); the app does.
- **Refused:** the shortcut shows a small card, "YAPP isn't allowed to see your screen", with
  **Open System Settings** and **Turn off quick capture**. Never a blank picture. macOS may
  want YAPP restarted after allowing; the card says so.
- Settings › Sharing's line becomes: sharing in a call needs no permission; quick capture does.

### Picking where, and sending

The overlay closes and a small card opens on that display: the picture, where it goes, an
optional caption.

1. **Where:** the last five places you wrote in (from this device's cache), then type to
   search channels, conversations and people. **Enter picks; it doesn't send.** Forums and
   voice channels aren't offered, as in Forward.
2. **Caption:** the cursor moves here, and the button now names the place. **Enter sends.**

**Avoiding the wrong place**, the worst mistake here:

- Nothing is chosen until you choose it, not even last time's place.
- The button says it in full: "Send to **# design** in **Acme**", with "private channel" when
  it is; "Send to **Bob**, only the two of you"; "Send to **Bob, Eve and 2 others**". The
  workspace is always named, since many have a # general.
- **Undo holds the picture on this device.** After Send the card says "Sending to # design in
  Acme · Undo" for this device's Undo Send time (5 s unless changed; none if it's off).
  **The upload starts only when that ends**, so an undone picture never reached the server.
  Undo brings the card back with its picture and caption.
- Once the upload has begun it's too late to undo: the card says so and offers **Show
  message**, where it can be deleted.

*Rejected:* letting the outbox hold messages with files. The picture would already be on the
server, kept for up to a day after an undo.

A person you have no conversation with yet: it's created when the hold ends, not on picking.
If they, slow mode, the size limit or your role refuse it, the card says why and keeps the
picture.

### Privacy and the other states

- **On disk:** nothing before the upload. No temporary file, no clipboard, no draft; a new
  `upload_bytes` beside `upload_attachment` avoids the path. Once sent, YAPP keeps its
  normal local copy, as for any image you send.
- **In the file:** a PNG we encode from pixels: no location, device or app name, no window
  titles. Named like a pasted image: "Capture 2026-12-22 at 15.30.12.png".
- **Offline:** Send is off, with "You're offline. The picture stays here until you're back."
  We don't queue it: a private picture shouldn't send itself hours later.
- **Quitting** with the card open or during the hold drops the picture; nothing is sent. (Held
  text is different: it goes at the next start.)
- **Signed out:** no shortcut. Signing out closes the card and drops the picture.
- **In a call:** voice carries on, but push-to-talk lets go if YAPP was in front. If you're
  **sharing a whole screen**, watchers could see the card and your recent places. macOS leaves
  our windows out from 15.2 (`capture/mac.rs`). On Windows we ask for the same with
  [`WDA_EXCLUDEFROMCAPTURE`][wda] (**to verify** with our capturer). There, and where it can't
  be done, the card shows no recent places and says "People watching your screen can see
  this".
- **Threat model:** a new row when built: capture without a key press, the picture leaving
  early, the wrong place, watchers seeing the card.

## Code

- `crates/global-keys`: a port (`register`, `unregister`, a stream of presses) with an adapter
  per OS and a fake. New `unsafe` stays here, in the still, and in the two window settings
  GPUI doesn't offer (`canHide`, hiding from capture).
- `media-livekit/src/capture/still.rs`: a `StillSource` port: permission, ask, one still per
  display. macOS: `SCScreenshotManager`'s sample-buffer call (macOS 14). Windows: one frame
  from the SDK's `DesktopCapturer`; matching its screens to GPUI's displays is **to verify**.
- `client-core`: `upload_bytes`, and the hold-then-upload with its undo, so it can be tested
  without a window.
- `apps/desktop-gpui/src/quick_capture/`: `region` (pure geometry), `overlay`, `card`, `places`.

**Dependencies: no new crates in the app.** Two manifest changes:

- Slice 2: `windows` 0.62 (MIT OR Apache-2.0) as a direct dependency on Windows. GPUI already brings
  it in, so almost no added size.
- Slice 1a: the `SCScreenshotManager` feature of `objc2-screen-capture-kit`, which we
  already use, and `CGColorSpace` of `objc2-core-graphics`. The app also names
  `objc2-app-kit` and `raw-window-handle`, both already in the tree through GPUI.

*Alternative:* `global-hotkey` 0.11 (Apache-2.0 OR MIT, a 79 KB crate; size in the app not
measured) covers macOS, Windows and X11, not Wayland. Our own is about 150 lines for one key,
so not worth it now.

## Tests

**No automated test may capture the real screen.** The real `StillSource` and global keys are
made only in `main.rs`; everything else takes the port, and tests pass a fake that draws
numbered tiles, so a wrong crop is obvious.

- `region`: crops at 1×, 1.5× and 2×; drags in every direction and past the edge; keyboard
  moves stop at the edge.
- GPUI's headless windows: one overlay per display; Esc drops the stills; the first Enter
  never sends; the button's words for a public and a private channel, a person and a group;
  the refused, offline and signed-out states; labels in the accessibility tree.
- Against our test server: no request before Send or during the hold; Undo means no request
  ever; quitting during the hold sends nothing; a failed upload keeps the picture.
- Files: the temporary and data folders are unchanged up to the upload; the PNG has only
  picture chunks.
- `still.rs` on macOS: compiled, and its "not permitted" answer mapped. Its pixels are checked
  by hand only.
- **By hand**, on a spare display showing only a test window: permission asked, refused and
  allowed (from the `.app`, since Terminal's own permission hides the prompt); YAPP's window
  closed, minimized and full screen; two displays with different scaling; VoiceOver; a second
  person watching a whole-screen share.

## Delivery

| Slice | What | Size |
|---|---|---|
| 1a | macOS, from ⌘K: hidden-app check first, still and permission, overlay, card, hold and undo, threat-model row | L |
| 1b | macOS: the global shortcut, its Settings group, the What's new note | S |
| 2 | Windows: still, shortcut, hiding from shares, checks on a real Windows computer | M |
| Later | Linux: both portals | M |

**Linux** waits for its window fix: `gpui_platform` was built without its `x11` and
`wayland` features, so the Linux app couldn't open a window.

## While building

- **YAPP's window closed:** GPUI's pop-up is an `NSPanel` that never says it can't be
  hidden, and AppKit hides every window of a hidden app that can be. So each capture window
  sets `canHide` to no and is ordered to the front (`quick_capture/mac.rs`). By Apple's
  documentation that's enough; **to check on screen**. `bring_back` now raises only the main
  window.
- **After Send the card closes** and a small note in the corner of that display says
  "Sending to … · Undo" without taking the keyboard, so you're back in your app at once.
  When a capture can't be sent the note stays, with the picture, until it's opened or
  discarded. Two notes stack.
- **Undo by keyboard:** the shortcut, then ⌘Z on the overlay, brings the last one still held
  (or not sent) back to its card.
- **A second press** while something is open brings it to the front as it was. During the
  undo time a new capture may begin.
- **One Enter too many:** nothing is highlighted until you type or press an arrow key, and
  the Enter that picked a place has to be let go before Enter can send, however long it's
  held. For 0.4 s after picking it does nothing either way, for a second press meant for
  the list.
- **What's highlighted is a place, not a row:** when the list changes under it, the same
  place stays highlighted, and none if it's gone.
- **Posted at once, not through the outbox**, as GIFs are: the outbox tries again by
  itself, so slow mode or a lost connection would have said "Sent" and sent it later. Now
  "Sent" means the server has it. If the answer never came, the note says it may have been
  sent, and trying again there can't make two: the picture keeps its message key for each
  channel. If the first had arrived, it gets the new caption.
- **The word filter** refuses a picture whose caption has a word that would hold plain
  text for a moderator: the server never holds files.
- **Signing out** ends it before the server is told: windows close, the shortcut is given
  back, and a send that's waiting or on its way stops. What had already reached the server
  stays there. No file is kept on this device after its data was deleted, for ordinary
  uploads and downloads too (`client-core/src/kept_files.rs`).
- **Our own notes and cards** are left out of the next picture, by window number. YAPP's
  main window stays in it.
- **A display with no picture** (a mirror, or just unplugged) is left out, and the others
  can still be chosen. Only if there is none at all does it say so.
- **Keys macOS has everywhere** are refused, from [Apple's list][keys]: lock, log out,
  screenshots, the emoji picker, Finder search, look up, the Dock, full screen,
  accessibility.
- **Letting go of a drag takes it**; the Enter in step 2 is for the keyboard's rectangle.
- **Starting from ⌘K** waits 0.2 s, or the palette would be in the picture.
- **The screen locking** isn't told to apps by GPUI; the computer going to sleep is, and
  cancels choosing. A card already open stays.
- **The shortcut has its own crate**, `crates/global-keys`: the port, a fake, which
  combinations are allowed, and the macOS side with Carbon's functions declared by hand
  (no crate in the tree has them).
- **Keys as you know them:** GPUI reports ⇧⌘2 by what it types, ⌘@ on an American keyboard
  and ⌘" on a Norwegian one, so the new keys are read back through the keyboard's layout.
  The shortcut is a place on the keyboard: after switching layouts it stays on that key
  until YAPP starts again or the shortcut is changed.
- **In Settings › Sharing** the group is called "Send part of your screen", as in ⌘K.
  Turning it on brings our explanation, then macOS's question, and takes no picture. If
  macOS already said no, that's said at once; the same card can turn the shortcut off.
- **The offer** comes once, in the note after the first picture sent, and goes by itself
  after 20 seconds.
- **To check by hand** (no test takes a real key): the shortcut with YAPP hidden and with
  another app full screen, a combination another app holds, and a non-American layout.
- **`YAPP_TEST_SCREEN`** puts drawn pictures in place of the screen in debug builds
  (docs/running.md).

### Windows (slice 2)

- **The shortcut:** the thread that takes the keys starts with the first shortcut and stays
  until YAPP ends. A new one each time could be refused the very keys the last one was
  still giving back. If YAPP is stopped, Windows gives them back itself.
- **A press is told on that thread**, not the main one, so the port says "any thread" now:
  the talk key ([#722](https://github.com/EliasHanken/yapp/issues/722)) must hear it while
  the window is busy.
- **Ctrl and Shift are the only pair left**, as Ctrl+Alt and the Windows key are refused.
  Settings says just that there, without ⌘.
- **Keys go by what they type**, asked of Windows the way GPUI asks, so a Norwegian
  keyboard's Ø can be picked, and its Shift+2, which types ", is still 2.
- **No automated test takes a key.** Two, marked `#[ignore]`, take Ctrl+Alt+Shift with F23
  and F24 for a moment on a real computer: `cargo test -p yapp-global-keys -- --ignored`.
- **The overlay:** GPUI's pop-ups are above everything there, YAPP's window open or not. But
  it takes a window's place from the main display's corner, so on another display an overlay
  would open in the middle, and the frame Windows gives it would leave a gap. So each is
  laid over its display once it's open (`quick_capture/windows.rs`).
- **Our own windows** are kept out of every capture from the moment they open until they
  close, so out of the next picture and out of what people watching see. A share without
  YAPP in it leaves out all of YAPP's windows, and at its end puts back all but these
  (`media-livekit/src/capture/leave_out.rs`). The window itself is marked, as Windows may
  give a closed one's number to another.
- **The still** is one frame of each display from the SDK's capturer
  (`media-livekit/src/capture/win_still.rs`). It counts the outputs of the graphics cards,
  0, 1, 2, where GPUI has Windows' handle of the display; the display's name joins the two.
  Windows 10 before 2004 has no quick capture, as our windows couldn't be left out there.

[rhk]: https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registerhotkey
[gs]: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html
[ps]: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Screenshot.html
[sc]: https://developer.apple.com/forums/thread/760112
[snip]: https://learn.microsoft.com/en-us/windows/apps/develop/launch/launch-snipping-tool
[monthly]: https://www.macrumors.com/2024/08/15/macos-sequoia-screen-recording-app-permissions/
[keys]: https://support.apple.com/102650
[wda]: https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowdisplayaffinity
