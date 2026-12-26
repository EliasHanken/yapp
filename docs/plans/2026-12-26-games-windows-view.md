# Games on Windows: our own hold on the web view

Step 1 on the way to a game inside YAPP on Windows. `wry` can only put a web view into a window. A game inside the app needs a
picture instead, so `yapp-game` calls WebView2 itself there, with the crate that is in the tree already. On the Mac `wry` stays.
The game still has a window of its own, and the walls round it are the same or more.

## What wry does for us, and what has to prove it

`apps/game-window/trial/run.py` is the proof. A wall can hide behind another: a page whose policy stops a download never gets as
far as the wall that is about downloads. So the part `alone` takes one wall down at a time and sees its attack get through, then
puts it up, without what else would stop that attack, and sees it stopped. Below, "can go missing" means that `wry` goes on
without a word if the web view doesn't know the call. Ours doesn't open the game then.

| What is guaranteed | How | Can go missing with `wry` | Proven by |
|---|---|---|---|
| The page itself goes nowhere else, by no way | Each start of a navigation is asked about | If the address can't be read | `leaving`, `alone` |
| No second window of the browser's | Each is refused | No | `alone`, `asks` |
| No download | Each is cancelled | If the address can't be read | `alone`, `asks` |
| Nobody is asked for a camera, a microphone, a place | Every kind is refused | No | `alone`, `asks` |
| Only the package's files answer, for frames and workers too | `http://game.play/` never leaves the web view | Falls back to a call that leaves workers out | `ways` |
| None of the browser's own tools, menus, zoom, autofill | Settings | Keys, autofill, pinch and swipe | `settings`, `selection` |
| No status bar that shows an address | A setting | No | `settings` |
| No extensions, no private mode, a folder for this game alone | Options as it starts | The private mode | `keep` for the folder |
| The browser's words on its command line | Handed on whole. Naming any takes away `wry`'s own | No | `ways`, `asks` |
| Its window ends with ours | A window of `wry`'s round the web view | | `ends` |

What `wry` leaves open, and step 1 closes:

- It doesn't ask about **frames**. The page's policy allows none and the proxy leads nowhere, so nothing got out. It's a wall more.
- It lets a page say **which part of it drags the window**, and lets people **drop files** on it. A game needs neither: it gets no
  file by its picker either.
- `window.close()` takes the web view out of its window and leaves an empty one. It's ignored from now on, as on the Mac.
- Its window let the page draw over our bar. We set that right from outside already; now the window is made so.
- What is left of a page that crashed goes the browser's own way, where the person's Windows allows that. It stays in the
  game's folder now.

## Steps

1. The list and its attacks, still with `wry`. They have to be clean there first: an attack that is wrong itself shows only so.
2. WebView2 without `wry`, the same attacks. New walls have a new number (`WALLS`), and the twenty clean runs begin again (ADR-0021).
3. Inside the app: docs/plans/2026-12-26-games-inside-windows.md.
