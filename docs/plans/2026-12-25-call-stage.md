# The call stage: tiles that fill, stay and answer

**Status: approved by the founder** (2026-12-25, with all the picks below, and "a friend over your game" moved up). Slices 1
and 2 are on `main`. Slice 4 on the Mac is #680, on Windows #851. Slices 3, 5, 6 and 7 are for 0.0.9
([#769](https://github.com/EliasHanken/yapp/issues/769)). Slice 8, and slice 4 on Linux, have no release yet. Code read at 42288f00d; names are from there, and paths are under `apps/desktop-gpui/src/` unless
they say otherwise. *Not checked* marks what nobody has tried. Sizes (S, M, L) and unmeasured numbers are guesses, and say
so.

**The wishes:** tiles that grow with the window; arranging them freely and in a grid; what you hide stays in its place, grey,
with its buttons; terminals as tiles; something calmer than a bar for each thing you share; a right-click that answers
everywhere; a small sign instead of "30 ms round trip".

**Decided:**

| Question | Choice |
|---|---|
| Moving tiles | They snap and gaps close; order and size are kept, never coordinates. Popping out is for free placing |
| The sign that you're sharing | In the side bar, on the call's own card |
| Pressing Watch | The share gets bigger by itself |
| The connection on a tile | A sign only when it isn't good; the number on hover, in the menu and in Call details |
| Extras | A friend over your game first, then voices that light the room and thrown reactions |

## 1. How it is today

| What | Today | Where |
|---|---|---|
| Tile size | Never above 256 x 144, only shrinks (fixed scales down to 0.25) | `stage/tile_size.rs`, `SHARE_TILE_WIDTH` in `watching.rs` |
| Shape | Faces have another shape than cameras and shares, so rows are uneven | `stage/tile_size.rs` |
| Stage height | 38 % of the window, or a dragged height in pixels, forgotten at restart; at most 65 % | `stage_height()` in `shell.rs` |
| Own share hidden | The tile goes. The only way back is an icon in the banner | `your_share_hidden`, `share.rs::render_sharing_bar` |
| A share not opened | Already a tile with Watch | `watching.rs::ShareTile` |
| Own terminal | No tile, only the banner | `terminals.rs` |
| Banners | Terminal and screen share each a full-width bar at the top of the page | `shell.rs`, about 3584 to 3690 |
| Camera size asked for | Always 256 x 144 times the scale, one size for all | `camera.rs::camera_view`, `camera_view.rs::follow_cameras` |
| Window covered | Cameras stop. A watched share goes on (read, not tried) | `follow_cameras`, `window.visibility()` |
| Label | Face: name in the middle, "Muted" and "115 ms" below. Camera: all in one dark label | `stage.rs`, `call_delay.rs::Figure` |
| Right-click | Works on faces and cameras. Nothing on shares and terminals | `person_menu/opening.rs`, `MenuPlace::Stage` |

## 2. The grid

One rule for every tile, whatever is in it. Tried in the clickable drawing of 2026-12-25.

1. Try every number of columns from 1 to n. A cell is as wide and high as fits, its shape kept between 4:3 and 16:9.
2. Score: 0.4 x cell area + 0.6 x area of the 16:9 picture in it. The highest wins. The columns in use now get 6 % on top,
   so nothing flips back and forth at a border.
3. The gap is 10, or 6 on a stage narrower than 420 or lower than 160. The last row is centred.
4. Order: as today (shares, terminals, people, whoever is being called) at the start of a call. **Newcomers go last.** A
   gap closes. Nobody moves for who is talking.
5. Sizes: **as the others** (1 cell), **bigger** (2 x 2 cells), **large** (fills the stage, the rest in a strip beside it
   if the stage is wider than 1.45 to 1, else under it).

| Stage | 4 tiles | 10 | 25 |
|---|---|---|---|
| 876 x 360 (laptop, chat below) | 311 x 175 | 201 x 113 | 117 x 83 |
| 1100 x 640 | 545 x 315 | | 212 x 120 |
| 2236 x 1100 (big screen) | 969 x 545 | 552 x 360 | 377 x 212 |
| 236 x 96 (window 560 x 400) | 76 x 43 | | |

What a tile shows by its size: under 96 x 54 only the face or picture and one sign; under 210 x 118 the label and one
button; above that all buttons on hover and focus.

**The stage's height** becomes a share of the window, kept on this computer. The chat below keeps at least 190 (150 in a
low window). Chat beside: 300 to 400 wide, only when at least 1.2 times that is left for the stage; otherwise it falls
back to below without changing the choice.

### Snaps or free

Pick: it snaps. What is kept is **order and size, never coordinates.**

| When | It snaps | Free placing |
|---|---|---|
| Someone comes | They get a cell | They land on somebody |
| Someone shares | It gets its cells | It covers people or hides behind them |
| The window gets smaller | All shrink | Tiles end up outside |
| Tomorrow, other people | Same order, no holes | Holes and piles |
| Keyboard | "Place 2 of 5" | Coordinates, hard to say |
| Price | Can't leave a tile alone in the middle | A repair tool, z-order, saving per window size |

Free placing is not lost: **Pop out** makes a tile a real window, and the system's own window handling is better at this
than ours would be. No free mode inside the stage.

**Tidy** (0, and a button that appears only once something is arranged): all sizes and order as at the start. Undo (⌘Z)
brings the arrangement back.

## 3. What you hide stays

Same place, same size, dashed grey, with words and buttons on it.

| Tile | Says | Buttons |
|---|---|---|
| Your share or terminal, hidden | Hidden for you. Others still see it. | Show, **Stop sharing** |
| Someone's, never opened | Nothing is sent to you until you watch | Watch |
| Someone's, stopped watching | You stopped watching | Watch |
| Camera you hid | The person's face, and "You hid this camera" | Show camera |
| Game put away | Put away. The others play on. | Show, Leave |
| Blocked | You blocked them (as today) | none |

A person never turns grey, only their picture goes. The icon `sharing-show-yours` goes away. Narrow tiles drop in this
order: second button, the sentence, the icon, the name. The first button stays down to 96 x 54; under that a press on the
tile does it.

**Watch makes the share bigger by itself** (2 x 2), decided. Watching several leaves each bigger; Tidy evens them.

## 4. The label

One label for faces, cameras, shares, terminals: bottom left, on its own backing (90 % of the page colour), so it reads on
light and dark pictures.

**Name first, signs after it, in one order:** coming in (three dots), muted or deafened, talking aside, sharing, the
connection. The name is anchored left, so it never moves. A sign to the right of one that goes does move by one step; that
is the price for not leaving holes.

| Connection | Sign | Read aloud |
|---|---|---|
| Good (up to 150 ms) | none | nothing |
| Middling (up to 400 ms) | two of three bars, amber | "weak connection" |
| Bad (above) | one of three bars, red | "poor connection" |
| Nothing comes from them | none of the bars lit | "connection lost" |

The lines are today's `CallQuality::of_delay`; the bars are the voice bar's (`voice.rs::signal`), drawn small. Told apart
by the number of bars, not by colour. To keep it calm: it appears after 3 seconds of being worse, and goes after 10
seconds of good (guesses, to be tried).

- **The number, the side and what it is made of:** on hover or focus of the bars (`Figure::hover` as today), as the last
  line of the tile's menu, and in Call details, unchanged.
- **Lost sound per person** ([#636](https://github.com/EliasHanken/yapp/issues/636)): the bars also count LiveKit's word on each person. It comes every five seconds and only
  from about 8 % lost (LiveKit 1.14). Someone gone for 2 to 10 s had "poor" from it 8 to 13 s after it began, when they were
  back. So the app sees itself that nothing comes from someone unmuted while other things do, after three seconds, and
  LiveKit's word on them is passed over for 30 s after. While their camera or share still comes it is their microphone and
  not their connection, and nothing is said. In a direct call what is lost of their voice counts instead.
- **Coming in:** for people being called the state exists (`stage/ringing.rs`). For someone whose sound has not arrived
  yet none was found.
- **Declined and no answer** are signs too where the words don't fit: a phone that's put down, and a clock. They stay as
  long as coming in.
- **A setting for numbers always: no.** Call details has them for everyone at once. Add it only if someone misses it.
- **Narrow:** 200 and up all signs, 130 to 200 two, below that one. What stays longest: coming in, talking aside, muted,
  bad connection, middling connection, sharing.
- **Talking aside** outlasts the others because everyone is to see who does. Whom to stands beside its sign from 130 up;
  on every tile it's under the pointer and read aloud.
- **Fading:** only on a large tile, and there the whole label goes 3 seconds after the pointer stopped. If any sign is on,
  it stays. On ordinary tiles the name stays: 25 names coming and going would be the opposite of calm, and redraws all
  tiles.
- **Screen reader:** one sentence. "Bo, muted, weak connection." The number is not in it, as today, so it does not change
  every second.
- Yours is red when you are muted or deafened (as on the call bar: red means cut off).

## 5. One sign that you're sharing

> **Built otherwise in 0.0.9 (#735):** the fallback named below, a line on top of the page, not a sign on the call's
> card. In the side bar it's easily overlooked, and it must not be; one calm line takes the place of the two bars, for
> all that's shared, also on the call itself. Its button is **Stop both** when both are out, not "all": your camera has a button of its own. Its menu has the notes and a Stop for each. Only the picture: as below, a
> chip in the corner, and one bar at the bottom.

| You look at | You see |
|---|---|
| The call | No sign. **Stop sharing stands on your own tiles all the time**, not only on hover. If a tile is too small for the button (under 96 x 54), or the stage is folded, the sign stays |
| Anything else in YAPP | In the side bar, on top of the call's card: icons, "Sharing your screen and a terminal", "in Lounge, Bo and Mira watch", **Stop sharing** or **Stop all**, and **Each one** which opens a list with a Stop for each |
| Only the picture | The same as a chip on the picture, beside your microphone |
| Another app, YAPP visible | The same as above |
| A full-screen game | Nothing of ours, **today neither** |

It joins `live_call.rs` ("Your call, wherever you are"). In a low window (under 640) that card folds; the sign must not.
One thing shared: one red button, no list. Your microphone is not in the sentence: the button beside it says it.

**Weaker than today, plainly:** it is quieter than a bar across the page, on purpose. In the side bar it can be overlooked
by someone who only looks at the chat. If that turns out to matter, a line on top of the page is the fallback, and both
are one component with two places.

**What makes up for it** (slice 8, outside YAPP):
- Windows and Linux: the icon by the clock (`staying.rs`) turns on while you share, also with the window open, and gets a
  **Stop sharing** row. Today it is there only while the window is closed and has no such row.
- Mac: a menu bar sign while you share. Today only the system's own.
- ⌘. (`StopEverything`) as today.

**Must move with the bars, not vanish:** the sound switch (`share_sound.rs`) goes into the share's menu and stays in the
share picker; the question "Share this terminal in ...?" stays a strip; notes about why something ended stay.

**Who watches a screen is not known today** (it is for terminals: `YourTerminal::On{watchers}`). Until the protocol has
it, the line for a screen says only the room.

## 6. Terminals, and what a kind brings to get a tile

**Small:** the whole screen while its letters are at least 9; else the last lines in letters of 9, cut at the right; under
3 lines or 18 columns only the sign. Reason: a tiny whole terminal is a grey pattern, and the last lines are where it
happens. Full-screen programs (an editor) are the exception: the whole screen tiny. That needs the wire to say "alternate
screen": `apps/term/src/grid.rs` knows it, `crates/terminal` does not send it. Until then they get the last lines.

**Your own terminal** gets a tile: exactly what goes out, `[hidden]` included, and who watches.

The stage knows six things of a kind and nothing else (`trait`-like, one place `stage/kinds.rs`):

1. whose it is, and an id that stays;
2. name and icon;
3. its shape, and the smallest size it can be read at;
4. a view that draws itself at a given size;
5. how it opens, its words while closed, and being told its size or "not on screen";
6. if yours: how it stops, and who watches if known.

Plus its rows for the menu (section 7). Five uses from day one: face, camera, screen, terminal, game.

## 7. Right-click

> **Whatever has buttons answers a right-click with the same actions in words.**

Same words, same order, only what works now. Moving about (arrows, scrolling, seeking) is not an action on the thing and
gets no row. It goes into `docs/design/right-click.md` as its first line, and the tables below into its tables in the same
PR.

Every tile's menu is today's `ui::menu::ContextMenu` with the person menu's rows and submenu rules. Not a second kind.
Opened by right-click, the Menu key or ⇧F10, and the tile's More button.

| Row (key) | Face | Camera | Someone's screen | Someone's terminal | Yours (screen, terminal) | Game | Grey |
|---|---|---|---|---|---|---|---|
| Watch / Show (Enter / H) | | Show camera | | | | | yes, first |
| Large, or Back beside the others (Enter) | yes | yes | yes | yes | yes | yes | |
| Bigger, or As the others (+ / -) | yes | yes | yes | yes | yes | yes | |
| Pop out | | not your own | yes | yes | | yes | |
| Only the picture (⇧⌘F) | | | yes | yes | yes | yes | |
| Hide camera / Hide for me / Put away (H) | | yes | | | yes | yes | |
| Send its sound too (check) | | | | | screen only | | |
| Volume (slider) | theirs | theirs | the share's own | | | | |
| Mute for me | yes | yes | | | | | |
| Message, View profile | yes | yes | yes | yes | | | yes, if a person's |
| Stop watching (H) | | | yes | yes | | | |
| 60 ms, a good connection (a line, not a row) | yes | yes | | | | | |
| **Stop sharing** (red, last) | | | | | yes | Leave the game | yours |

- A face or camera tile: the tile's rows first, then the person menu as it is today, whole (Call, Move to, Mute for
  everyone, Disconnect, Block, Report and so on). That can pass ten rows for a moderator; the person menu has the same
  problem today.
- On your own camera: Hide for me, View profile, your round trip.
- **Quality:** no row. There is no choice of quality today.
- **Save a picture of it: no, for what others share.** They would not know, and one press makes it casual. A screenshot
  stays possible and is the person's own act. For your own share it is not needed.
- **Talk aside** (side talk) gets its row under Message when it is built.
- Right-click on the empty stage: Tidy, Chat below, Chat beside, Only the call.

## 8. Something sicker

| Idea | Cost | Verdict |
|---|---|---|
| **Voices light the room.** A glow round the tile in the person's own colour, following their voice | S. `lit_faces.rs` already draws light over cached views, so the tile itself is not redrawn. Glow off when the window isn't in front | **Yes.** You see who talks without looking |
| **Throw a reaction** at a spot on a tile, everyone sees it there | M. Same way as "Point" in the roadmap (call data channel): place in the picture, not in the window. At most 5 a second for each person | **Yes, after it** |
| **Show everyone this:** one asks, each presses Look or Keep mine | M. A message through the server; only what is large is sent, never your whole arrangement | Yes, after arranging. Never forced |
| **The room's own look** | S to M | Not now. Teams retires its Together Mode; pretty rooms are looked at for a minute. Dimming round a film is the useful part and can come with Large |
| **A friend over your game** | M on the Mac, more for all three systems | **Yes, moved up:** slice 4 |

**Built, 2026-12-27** ([#739](https://github.com/EliasHanken/yapp/issues/739)): from the tile's menu, **Throw a reaction**, at the spot that was right-clicked, or in the middle by the
keys. The menu stays open to throw more. It goes through the server (`POST /v1/voice/reaction`, `voice.reaction`,
`yapp_protocol::thrown`), and not over the call's data channel as planned: media passes let only who shares a terminal send
data, and there nothing but each app would hold anyone to five a second, a block, a mute by staff or a time-out. It works in
a direct call too. The price is a request for each, at most five a second. "Point" sends far more, and stays on the data
channel. Not on terminals, whose text is cut off differently for everyone, and a tile that is popped out shows them on its
place in the call.

120 frames: nothing here may redraw a tile's content for a moving effect. Glides are 180 ms (`glide.rs`). With less
motion: no glide, a steady ring instead of the pulse, the reaction appears and goes.

## 9. Keys and screen reader

The stage is one Tab stop. Arrows go to the next tile by where it is; shift and arrow moves it; + and - size; Enter large
and back; H hide and show; 0 tidy; Menu or ⇧F10; Esc back from large. They are heard only while a tile has the keys, so
alt and arrows (channels) and all ⌘keys stay free. They go into `keys/table.rs`.

After each: "Bo's screen, place 2 of 5, bigger, next to Mira and Tove." Hidden: "Your screen. Hidden for you. Others still
see it." Someone coming is not read out more than today.

By mouse: a drag starts after 8 (as `voice_host/dragging.rs`), Esc during a drag puts everything back, the corner makes it
bigger or as the others, double click is Large.

## 10. What it costs

Today's layers (`crates/media-livekit/src/camera/mod.rs`): 320 x 180 at 160 kbit/s, 640 x 360 at 450 kbit/s, 1280 x 720 at
1.7 Mbit/s. A share is one size, at most 6 Mbit/s. Layers nobody receives are not encoded.

**The rule:** a tile asks for its own width in real pixels. Up to 320 small, up to 960 middle (stretched a little), above
that large. At most three large at a time: biggest tiles first, then who spoke last. Nine cameras at most, as today. Data
saver: never large, as today.

| All cameras on, screen with 2 pixels a point | 4 people | 10 people |
|---|---|---|
| Arrives, laptop | 3 x 0.45 = 1.4 Mbit/s (as today) | 1.4 to 4.1 |
| Arrives, big screen | 3 x 1.7 = 5.1 | 3 x 1.7 + 6 x 0.45 = 7.8 (without the rule 15.3) |
| Each share watched | up to 6 more | up to 6 more |
| You send | 0.6 today, 2.3 once one person has you large | the same |

Worked out, not measured. On screens with 1 pixel a point (many Windows computers) only the small layer arrives today, so
filling the stage raises traffic there from about 0.5 to 1.4 with four people.

**Processor: measured on a Mac (Apple M5 Pro, 2026-12-25)** with made-up cameras through a media server on the same machine
(`crates/media-livekit/tests/tile_cost.rs`), receiving and decoding only, an unoptimised build, 2 pixels a point:

| Others' cameras | Stage | Came | Arrived, kbit/s | Processor, % of one core |
|---|---|---|---|---|
| 4 | before (256 x 144 tiles) | 4 middle | 1131, 1217 | 6.6, 6.4 |
| 4 | 1200 x 760 window | 4 middle | 1122, 1179 | 6.2, 5.8 |
| 4 | 2560 x 1440 window | 1 middle, 3 large | 3897, 4201 | 7.2, 7.4 |
| 9 | before | 9 middle | 2121, 2649 | 11.4, 10.2 |
| 9 | 1200 x 760 window | 9 middle | 2162, 2646 | 11.0, 11.0 |
| 9 | 2560 x 1440 window | 6 middle, 3 large | 5361, 5598 | 11.6, 11.0 |

Two runs, five seconds each. Nine middle pictures cost no more than before, so the middle layer's limit stays at nine. Not
measured: a Windows computer, and what drawing larger pictures costs the app's window.

| The window | Pictures |
|---|---|
| In front | as above |
| Visible, not in front | one layer down, no glow, terminals at most once a second |
| Not on screen, as far as the system says it (below) | none, shares too. Voices go on. **New for shares** |

**What each system says about "not on screen"** (GPUI 0.3, `WindowVisibility`):

| | Minimised or hidden | Covered by another window, a game too |
|---|---|---|
| macOS | yes | yes (`occlusionState`) |
| Windows | yes | **never:** a covered window stays "visible" |
| Wayland | where the desktop says `suspended` | where the desktop says `suspended` |
| X11 | yes | hardly ever, with a compositing desktop |

So on Windows, pictures behind a full-screen game go on arriving, one layer down because YAPP isn't in front.
That's as far as it's certain. Guessing from the size of the window in front comes later, if the measurements ask for it.

A popped out tile counts as its own window. While the size changes (dragging the window), ask for a new layer only after
300 ms of rest. #643 keeps the size already asked for, which this needs.

## 11. What is remembered

| What | Where | How long |
|---|---|---|
| Order and size of tiles | this computer, per room, by person and kind | the last 50 rooms |
| Chat below, beside, away; stage height | this computer | always |
| Own share hidden | this computer (as today) | always |
| Others' shares and cameras you hid | the call | till you leave |
| Temporary rooms and direct calls | the call | goes with it |

Someone absent keeps their number in the order and takes no room. Others see nothing of it, ever, except "Show everyone
this".

## 12. Slices

### Slice 1: the viewer's menu (S, stands by itself)

Right-click in the opened picture, and on pictures, videos and files in the chat. Touches nothing of the stage.

**In the viewer**, right-click anywhere in the picture's room, or Menu / ⇧F10. Always dark, like the viewer.

| # | Row | Key | Shown when | Does |
|---|---|---|---|---|
| 1 | Actual size / Fit to window | 1 / 0 | `zoom_switch` offers it | `switch_zoom`, zooming at the pointer |
| 2 | Zoom in | + | #649 merged; off at its largest, `can_grow` | `zoom_by` |
| 3 | Zoom out | - | the same, `can_shrink` | `zoom_by` |
| | line | | | |
| 4 | Copy image | ⌘C (new) | the file is here | `copy_image`, says "Copied" under the picture |
| 5 | Save... | | always | `save_file` |
| 6 | Show in folder | | the file is here | `reveal_path` |
| 7 | Open in default app | | the file is here | `open_with_system` |
| | line | | | |
| 8 | Reply | | the message is known and may be answered | closes the viewer, then `start_reply` |
| 9 | Go to the message | | the message is known | closes the viewer, then shows it as `activity.rs::open_at` does |
| 10 | Copy link to the message | | the message is sent | `MoreAction::CopyLink`, says "Copied the link to the message" |
| | line | | | |
| 11 | Close | Esc | always | `close_image_viewer` |

- Loading or failed: rows 5, 8 to 11, and "Try again" first when it failed.
- A sticker, or a picture whose message is not at hand: no rows 8 to 10. `message_with` finds only messages in the open
  list. Pictures reached by stepping back into history come from `image_viewer/beyond.rs`, which keeps no message for each
  picture: the gallery has to carry the message's id with the file. That is the one real change under the surface.
- Esc closes the menu first, then the viewer. The menu lies over the viewer's focus trap, and gives the keys back to it.
- A right press must not count as the left press that closes the viewer on the backdrop (`viewer_pressed`).
- **Left out, with reasons.** Open in browser: attachments need a sign-in, so there is no address to open. React: its
  picker belongs to the message; Go to the message gets you there. Previous and Next: moving about.

**In the chat**, right-click on the thing: its rows on top, a line, then the message's More menu exactly as today. Nothing
of today's is lost.

| Picture | Video | File |
|---|---|---|
| Open (Enter) | Play / Pause (Enter) | Save... (Enter) |
| Copy image | Sound off / Sound on | |
| Save... | Save... | |
| Show in folder, Open in default app (once it is here) | | |
| line, then the message's rows | the same | the same |

- One word for one thing: **Save...** everywhere. The viewer's button says "Download..." today and changes with it; the
  doc's "Save as..." too.
- File: "Show in folder" and "Open" would need to know where it was saved. Not kept today, so not promised.
- On a message with several pictures the rows are for the one under the pointer. By keyboard: Menu on the focused picture
  gives its rows; on the row, the message's as today.
- Where a right-click starts inside a picture, `message_row.rs` must not open the message's menu too: the picture handles
  it and stops it.

**Files:** `image_viewer.rs`, new `image_viewer/menu.rs`, `image_viewer/beyond.rs`, `image_viewer/tests.rs`;
`attachments.rs` (`render_image`, `render_file`), `video_message/card.rs`; `message_row/toolbar.rs`,
`message_row/model.rs` (the target gets an optional file); `keys/table.rs` (⌘C in the viewer);
`docs/design/right-click.md`, what's-new.
**Tests:** rows for each state from the model without drawing (loading, failed, sticker, not sent, mine, someone's); right
press then left press on the backdrop; Esc twice; Menu key; keys given back; a picture in a thread.
**Meets:** #649 changes `image_viewer.rs`, its tests, `image_zoom.rs`, `icons.rs`, `ui/shortcut.rs`. It isn't merged yet,
so rows 2 and 3 are left out, with one place where they go in (`image_viewer/menu.rs`).

### Slice 2: tiles that fill, grey that stays, the label (S, two PRs)

The two plainest wishes. Nothing about moving.

**2a.** The grid rule instead of the scales, one shape; the own share stays as a grey tile with Show and Stop sharing;
each camera asks for its own size; the height as a share of the window. Files: `stage.rs`, `stage/tile_size.rs` (mostly
replaced), `watching.rs`, `share.rs` (the icon goes, the banner stays), `camera.rs`, `camera_view.rs`, `terminals.rs`
(size only), `shell.rs` (height), `crates/client-core/src/call/camera.rs` (`CameraView` carries a size for each person;
`to_receive` already answers per person).
**2b.** The label. Files: `stage.rs`, `call_delay.rs` (`Figure::text` goes from the tile, `hover` and `words` stay),
`voice.rs` (small bars), their tests.
**Not in it:** any new menu, and Large and Bigger. Shares stop where the system says for certain that nobody sees them.
**Meets:** Play together, in a few lines of `shell.rs`.
**Done when:** 1, 2, 4, 9 and 25 tiles at 560 x 400, laptop and big screen look right in a render test; processor and
traffic are measured against today.

### Slice 3: one sign, your terminal's tile, menus on tiles (M)

The sign in the call's card and as a chip; the bars go; the own terminal's tile; `stage/kinds.rs`; menus for shares,
terminals and grey tiles with the rows that work by then. The sign is not in slice 2 because without the terminal's own
tile its bar can't go.
Files: `live_call.rs`, `share.rs`, `share_sound.rs`, `shell.rs` (the banners), `terminals.rs`, `terminal_screen.rs`,
`watch_and_talk.rs` (chip), `person_menu.rs`, `person_menu/opening.rs`, `call_menu.rs`, `docs/design/right-click.md`.
**Meets:** Play together. It changes `call_menu.rs`, `shell.rs` and `watch_and_talk.rs`. **After its app half is merged.**

### Slice 4: a friend over your game (M on the Mac, then each system)

A tile popped out into a small window that stays on top, in the corner you choose, while you play.

**Today:** only a game pops out (it runs in a program of its own, `apps/game-window`). Shares, cameras and terminals have no
window of their own; [the game-share plan](2026-12-22-game-share.md) wanted one. Quick capture already opens small windows
over everything, in a corner, without taking the front (`quick_capture/ports.rs`, `WindowKind::PopUp`, and `float` for the
Mac). This starts from there: a face, a camera, a share or a terminal is the same view (`stage/kinds.rs`) at another size.

| What | How |
|---|---|
| Open | **Pop out** in the tile's menu and on a big tile. Its place on the stage says "In a window of its own", with **Bring back** |
| Looks | Only the picture, with rounded corners and the label. **No title bar.** With the pointer on it: Bring back, Corner, Close, and a grip to resize |
| Size | 240 wide at first, 160 to 640, the shape of what's in it |
| By hand | Drag it anywhere. Let go near a corner and it snaps there, 16 from the edges |
| By keys | Its place on the stage is a tile as the others: shift and an arrow moves the place, + and - size it. The window's own corner and size are in its menu, by keys too: **Go to its window**, in the place's menu and the search, gives it the keys; a press never does |
| The game | A press on the window doesn't take the front or the keys from the game. With the pointer caught by the game nothing changes |
| Remembered | Corner and size for each screen, on this computer. A screen that's gone: the same corner of the main one |
| How many | One at first. A second joins it, stacked along the same edge |
| When it ends | The person leaves or stops: it says so for 3 seconds and goes. You leave the call: at once |
| Screen reader | Its place on the stage carries the words. The window is named "Ada, over other windows" |

**What each system can promise:**

| | On top | Not taking the front or the keys | Not promised |
|---|---|---|---|
| **macOS, first** | Yes, over windowed and borderless games. GPUI's pop-up is a [panel that doesn't activate the app][nap], above normal windows, in every space, and [may stand beside a full-screen window][fsa] | The app isn't activated. A press can still give the *panel* the keys, as GPUI says it may have them, so ours has to refuse them. Red test first | Games that take the display for themselves. Over another app's full-screen space: allowed by the setting, reports disagree, *not checked* |
| **Windows** | Yes, [above all windows that aren't topmost][exs], borderless games included | GPUI doesn't set [`WS_EX_NOACTIVATE`][exs], so a press takes the front. We must add it | Exclusive full screen. Over a borderless game Windows may have to put the picture together itself, [which it otherwise skips][flip]; what that costs in frames is *not checked* |
| **Linux, X11** | Yes, as an unmanaged window | Unmanaged windows don't get the keys by themselves | Full screen under some window managers |
| **Linux, Wayland** | Only where the desktop has [layer shell][layer]: KDE and Sway do, **GNOME doesn't** | Layer shell has "no keyboard" as its default | On GNOME: neither on top nor in a chosen corner. There it's an ordinary window, and the menu says so |

**Frames:** GPUI holds windows that aren't in front to about 30 a second, which is right here. While it's popped out the
picture asks for its own size only, which is the small or the middle layer; YAPP's own window is covered and asks for nothing
on the Mac. A camera then costs one small picture to decode at 15 or 20 a second. If the game needs the processor, the
window may drop pictures and never the voice: it draws the newest one and queues none. The founder's way of playing, a game
on the Mac on a second screen, is the first thing to measure: the game's frames with and without it.

Files: new `popped_out.rs` with `popped_out/{mac,windows,place}.rs` (the place is pure, tested without a window), `float`
shared with quick capture, `camera_view.rs` (who's looked at now has two windows), `watching.rs`, `stage/kinds.rs`,
`keys/table.rs`.
**Meets:** Play together's Pop out for games keeps its own program; only the word and the place's look are shared.

[nap]: https://developer.apple.com/documentation/appkit/nswindow/stylemask-swift.struct/nonactivatingpanel
[fsa]: https://developer.apple.com/documentation/appkit/nswindow/collectionbehavior-swift.struct/fullscreenauxiliary
[exs]: https://learn.microsoft.com/en-us/windows/win32/winmsg/extended-window-styles
[flip]: https://learn.microsoft.com/en-us/windows/win32/direct3ddxgi/for-best-performance--use-dxgi-flip-model
[layer]: https://wayland.app/protocols/wlr-layer-shell-unstable-v1

### Slice 5: large, bigger, the chat beside (M)

Large as a tile state with the strip; bigger; chat below, beside, away.
**Built in #736:** large with the strip, and the chat's place. What is large keeps the others' real tiles along it; where
there is no room for them (a stage under 360 x 260) their faces stand by the call's buttons. Until you choose, the chat is
beside what is large and below the tiles, as before; the choice then holds for both. A thread or a panel you open is shown
though you chose only the call. **Bigger** (2 x 2 cells) moved to slice 6: it is a size that is kept with the order.
Files: `watch_and_talk.rs`, `watching.rs`, `stage.rs`, `camera_view.rs`.
**Meets head on:** Play together's place beside the chat (a game becomes one more thing in `watching_large()`). **After
its slice 2b**, and the game comes in as a kind. Building both at once means building it twice.

### Slice 6: arrange (M)

Dragging, the corner, keys, the sentence, Tidy, undo, remembering. New `stage/arrange.rs` (pure, tested without drawing),
`stage/remembered.rs`; `small_moves.rs`, `keys/table.rs`.
**Built in #738.** What moves is in `stage/moving.rs`, the order in `stage/order.rs`, and what's remembered in
client-core's `call/arranged.rs`. Two tiles change places, by keys, by drag and from the menu (**Move the tile**). Where
bigger tiles are close together, sometimes no such change takes a tile the way you ask: it stays, and it's said. A share
you start to watch is bigger by itself while you watch; that isn't kept for the next time.

### Slice 7: light and reactions (S, then M)

`lit_faces.rs`, `stage.rs`; then reactions, `thrown.rs` (section 8).

### Slice 8: outside YAPP (M)

The icon by the clock while sharing with its Stop row (`staying.rs`), the Mac's menu bar sign. The Mac's could go earlier:
it is the best answer to "nobody may forget".

**Later or not:** who watches a screen (protocol), alternate screen on the wire, Show everyone this, a room's look.

## 13. What others do

- **Hiding your own picture is what people ask for and then can't undo.** Long-standing Discord requests: [preview of your
  own stream](https://support.discord.com/hc/en-us/community/posts/4718395070359-Disable-Personal-Stream-Preview), [hide
  self view](https://support.discord.com/hc/en-us/community/posts/360067308892-Hide-self-view-in-video-call), [pop out on
  top](https://support.discord.com/hc/en-us/community/posts/360049594554-Suggestion-Pop-out-stream-video-stay-on-top).
- **Zoom lets you drag the gallery,** and people complain that the order is lost when others join or leave:
  [1](https://community.zoom.com/meetings-2/always-allow-us-to-rearrange-the-screen-18960),
  [2](https://community.zoom.com/meetings-2/save-video-order-v5-9-0-19472). Read only in search summaries; the pages came
  back cut.
- **Google Meet** moved to tiles that adapt to the window, with pins:
  [2025](https://workspaceupdates.googleblog.com/2025/03/dynamic-layouts-for-google-meet.html),
  [help](https://support.google.com/meet/answer/9292748?hl=en).
- **Teams** retires Together Mode:
  [report](https://www.digitaltrends.com/computing/microsoft-is-retiring-the-together-mode-in-teams-in-favor-of-something-cleaner-and-simpler/).
- **Slack** shows two shares, a click enlarges: [help](https://slack.com/help/articles/4402059015315). **Around** floated
  heads over your work: [2020](https://techcrunch.com/2020/03/18/around-video-calling/).
- Layers nobody receives are not sent: [LiveKit](https://docs.livekit.io/transport/media/advanced/).

## 14. Not checked, or least sure

1. Processor cost of large tiles.
2. Whether a quiet sign is loud enough. Only living with it for a few days tells.
3. That a watched share goes on today while the window is covered: read in the code, not tried.
4. Loss per person, and "coming in" for others: not found.
5. What a small window on top costs a borderless game on Windows, and whether it stays above another app's full-screen
   space on macOS.
6. The numbers 3 and 10 seconds, 6 %, 9 px letters: tried in the drawing or guessed, not in the app.
7. The rows beyond ten in a moderator's menu on a camera tile.
