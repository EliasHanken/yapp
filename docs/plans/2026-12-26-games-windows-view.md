# Games on Windows: our own hold on the web view

Step 1 on the way to a game inside YAPP on Windows. `wry` can only put a web view into a window. A game inside the app needs a
picture instead, so `yapp-game` calls WebView2 itself there, with the crate that is in the tree already. On the Mac `wry` stays.
The game still has a window of its own, and the walls round it are the same or more.

## What wry does for us, and what has to prove it

`apps/game-window/trial/run.py` is the proof. A wall can hide behind another: a page whose policy stops a download never gets as
far as the wall that is about downloads. So the part `alone` takes one wall down at a time and sees its attack get through, then
puts it up, without what else would stop that attack, and sees it stopped. Below, "can go missing" means that `wry` goes on
without a word if the web view doesn't know the call. Ours doesn't open the game then, and it reads the settings back before
it loads a page. The words on the command line and the two entries in the browser's files are different, with `wry` and without:
one that the browser doesn't know any more is ignored in silence, and only the runs show it.

| What is guaranteed | How | Can go missing with `wry` | Proven by |
|---|---|---|---|
| The page stays the game's own. **Not a wall for data**, see below | Each start of a navigation is asked about | If the address can't be read | `leaving`, `alone` |
| No second window of the browser's | Each is refused | No | `alone`, `asks` |
| No download | Each is cancelled | If the address can't be read | `alone`, `asks` |
| Nobody is asked for a camera, a microphone, a place | Every kind is refused | No | `alone`, `asks` |
| Only the package's files answer, for frames and workers too | `http://game.play/` never leaves the web view | Falls back to a call that leaves workers out | `ways` |
| None of the browser's own tools, menus, zoom, autofill | Settings | Keys, autofill, pinch and swipe | `settings`, `selection` |
| No status bar that shows an address | A setting | No | `settings` |
| No extensions, no private mode, a folder for this game alone | Options as it starts | The private mode | `keep` for the folder. Extensions: set, not tried |
| The browser's words on its command line | Handed on whole. Naming any takes away `wry`'s own | No | `ways`, `asks` |
| Its window ends with ours | A window of `wry`'s round the web view | | `ends` |

## What keeps a request from getting out

Refusing a navigation keeps the page where it is. It isn't what keeps data in: the web view asks us beside the request and not
before it, with `wry` and without, so a request may have begun by the time we say no. These carry that instead. The trial
puts up each with none of the others (`TRIAL_ONLY`), and then the page tries every way:

| Wall | How | Holds by itself | Doesn't |
|---|---|---|---|
| The proxy | All goes to a port of ours that hangs up, this computer's own addresses too, and calls only through it | Every way, leaving too | |
| No names | No name is looked up and no address found | Every way, leaving too, and no look-up | Calls |
| The page's policy | It comes with every file | Every way in which a page asks for something | Leaving: a policy isn't asked about that |
| Our own answer (new) | A request comes to us first, and what isn't the package's gets an empty no | What the page and its workers fetch: files, pictures, scripts, styles, sound | Calls, sockets, connections made ahead. For a page or a frame that goes elsewhere it has the request, but a connection for it begins without a word |

So whatever a page fetches has four walls before it, leaving has two (the proxy, and no names) and a call has two (the proxy, and
the policy), each proven alone. Seen on 26 December 2026 with WebView2 158 to 162, thirteen runs, all of them alike. `OUTWARD`
in `run.py` has the right column, and more than that is wrong. Two things weren't seen alone: what a page only gets if it came
safely, which no game's page does (service workers, web transport), and a few ways that no page has here, walls or none
(`NEVER`). With all walls up both are tried in `ways`.

What `wry` leaves open, and step 1 closes:

- A request that isn't for the package goes on to the walls behind. Now it gets our answer first.
- It doesn't ask about **frames**. The page's policy allows none and the proxy leads nowhere, so nothing got out. It's a wall more.
- It lets a page say **which part of it drags the window**, and lets people **drop files** on it. A game needs neither: it gets no
  file by its picker either. The dropping is set and read back, and no run has tried it.
- `window.close()` takes the web view out of its window and leaves an empty one. It's ignored from now on, as on the Mac.
- Its window let the page draw over our bar. We set that right from outside already; now the window is made so.
- What is left of a page that crashed goes the browser's own way, where the person's Windows allows that. It's set to stay in
  the game's folder now, which no run has tried. There it counts, and goes the next time the game opens.

## What a page says and hears

`yapp` (`apps/game-window/src/yapp.js`) is put into the page by `AddScriptToExecuteOnDocumentCreated`, before any script
of the page's, and nothing loads until it's there. It posts through the web view's own messages, which are on for
that. They go one way: what the page hears is handed to it as a script, as on the Mac. Only text from the page itself is taken,
never a frame's, a text longer than a word of ours can be is refused (WebView2 copies it once before its length can be seen), and all of it goes through the same door as on
the Mac (T131). Until `WALLS` 3 the page had no `yapp` here, so chess, which can't draw without it, was an empty window.
The parts `talk` and `chess` of the attack run try it.

## A run that wasn't clean

26 December 2026, job 160709435625, WebView2 161.0.4465.0 (Dev), the first of two rounds: "silent for good, no answer", 2 wrong. **It was
the trial's.** That page was never there: for 20 seconds from its start it answered nothing. Pages needed up to 14 seconds before,
with 158, 159 and 162. While a page loads, somebody is asked about it after 20 seconds instead of 5, and the trial had it given up on
after just as long. So it ended unasked, which can't happen in the app: there it's asked about after 20 seconds and ended after 180.
The trial then measured its own waiting for a window that was gone. Now it gives such a page 25 seconds, looks that somebody is
asked before it ends and that it ends as one given up on, and tries what it came for with another page. One that crashes meanwhile
stays wrong. After three such pages it's "not known", which isn't clean either. Why the web view took so long isn't known.

## Steps

1. The list and its attacks, still with `wry`. They have to be clean there first: an attack that is wrong itself shows only so.
2. WebView2 without `wry`, the same attacks. New walls have a new number (`WALLS`), and the twenty clean runs begin again (ADR-0021).
3. Inside the app: docs/plans/2026-12-26-games-inside-windows.md.
