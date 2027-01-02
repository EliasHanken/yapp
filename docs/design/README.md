# Design

The interface is original, premium and calm: compact spacing, neutral surfaces, clear
type hierarchy, minimal accent color, no gratuitous cards or gradients. It follows native
desktop conventions; it is not a mobile layout enlarged.

[`ui-concepts.html`](../../ui-concepts.html) is a **reference**, not a mandate or a
prototype.

## Direction: clean, darker, black and white first (#1236)

Chosen by the founder on 2027-01-01, in place of the grey Workbench of 2026-12-16 (#140). It keeps
Workbench's order (what's where didn't move) and changes how it looks. The page it was chosen from
is [`new-look.html`](new-look.html); how things move is in [`motion.md`](motion.md).

- **Black and white first.** Dark is a black ground with near-black sheets on it; light is a soft
  grey ground with white ones. They're equals: each has the same pieces and passes the same tests.
- **One main action**, white on dark and black on light. Where everything is quiet, one thing
  stands out without a colour.
- **Colour only where it means something**: lilac is new, red is for you or can't be undone,
  green is live, amber is idle. Besides those only people and communities bring colours.
- **Soft sheets with room between them** instead of hairlines between areas. A line stays only
  where two things share one sheet, such as a call over its chat.
- **Soft corners**: what you press is a pill or a circle, what holds something is round by its size.
- An icon on everything clickable, with a tooltip that names it and shows its shortcut; undo for
  what can be taken back (a toast), a confirm only for what can't.

### What GPUI can't draw

It can't blur what's behind something, scale a panel, or cut what's inside by round corners: it
clips to straight edges. So nothing is designed with glass, and round corners are drawn:

- The page's sheet has the ground painted over its corners, last (`ui/sheet.rs`). What scrolls
  under them looks cut round.
- A camera or a shared screen gets the same from `live_call::rounded_off`.
- A picture rounds itself. What fills a panel to its edge has the panel's corner less its line.

## Tokens

The tokens live in code: `apps/desktop-gpui/src/theme.rs` names every colour token and
what it's for, `theme/palette.rs` holds both palettes, `theme/scale.rs` the scales. Views
use them through `Theme`; no view writes a colour, and new pieces use the component kit
(`src/ui.rs`).

### Colours

| Token | Light | Dark | For |
|---|---|---|---|
| `bg` | `#ffffff` | `#0b0b0c` | The page: the sheet |
| `sidebar` | `#eeeef0` | `#000000` | The ground of the window, which the channel list and the details lie on |
| `rail` | `#eeeef0` | `#000000` | The same ground, under the rail. The two are always one colour |
| `panel` | `#f3f3f5` | `#1a1a1c` | Menus, dialogs, cards, tiles in a call |
| `raised` | `#f1f1f3` | `#1a1a1c` | The composer |
| `edge`, `edge_focus` | black 4 %, black 18 % | white 6 %, white 22 % | A hairline around what's raised, and the composer's while you write |
| `lift` | black 8 % | black 55 % | The composer's shadow while you write |
| `line` | black 8 % | white 9 % | Hairlines, where two things on one sheet need one |
| `hover` | black 4 % | white 6 % | Under the pointer |
| `selected` | black 8 % | white 11 % | The chosen row, and a button whose menu is open |
| `fill` | black 6 % | white 9 % | A quiet button, a tag, the rail's own tiles, the box you're in at the foot of the sidebar |
| `code` | black 6 % | white 8 % | Behind code among words |
| `text` | `#0a0a0b` | `#f5f5f7` | Body text |
| `soft` | `#47474d` | `#bcbcc2` | Rows not chosen, quiet icons |
| `muted` | `#5f5f66` | `#9b9ba3` | Labels, hints, times |
| `faint` | `#84848c` | `#6e6e76` | A hint that only repeats what is taught elsewhere: a command's usage after the caret (held to 3:1) |
| `act` | `#000000` | `#ffffff` | The one main action, and what's switched on or chosen: Send, Save, a switch, a tick |
| `on_act` | `#ffffff` | `#000000` | Words on that |
| `accent` | `#4250d6` | `#8a98ff` | New, or for you. Marks without words: dots, the line over new messages |
| `accent_strong` | `#4250d6` | `#8a98ff` | The same under words: counts, a mention of you |
| `accent_text` | `#4250d6` | `#98a5ff` | Accent words: links, mentions of others |
| `on_strong` | `#ffffff` | `#000000` | Words on the accent |
| `accent_pill` | accent 10 % | accent 16 % | Behind a mention of someone else |
| `mention_me` | accent 6 % | accent 8 % | Behind a message that mentions you |
| `selection` | accent 22 % | accent 32 % | Selected text |
| `focus_ring` | `#0a0a0b` | `#f5f5f7` | Keyboard focus: the text colour, so it's never taken for news |
| `danger` | `#b52922` | `#ff6b62` | Errors, what can't be undone |
| `danger_strong` | `#b52922` | `#d63a31` | Under words: Delete, Leave, and the count of what's for you |
| `on_danger` | `#ffffff` | `#ffffff` | Words on that |
| `danger_pill` | danger 11 % | danger 17 % | Behind the icon of what you've cut off: muted, deafened |
| `added_pill` | `#e3f1e9` | `#11291e` | Behind words that came, where two versions of a page are compared. They're underlined in `success` too |
| `removed_pill` | `#fde5e3` | `#3a1513` | Behind words that went, in `danger` and struck through |
| `success` | `#0c6a39` | `#34c77b` | Live: online, in a call, speaking |
| `warning` | `#8a5200` | `#ffb84d` | Idle, reconnecting |
| `toast`, `toast_text` | `#000000`, `#ffffff` | `#ffffff`, `#000000` | Tooltips and the notes about your call (inverted). "Done  Undo" isn't: it has a menu's surface, `text` and `accent_text` |
| `toast_muted`, `toast_line` | `#a6a6ad`, `#3c3c41` | `#55555c`, `#c9c9ce` | A shortcut hint on a tooltip |
| `toast_action` | `#9aa8f8` | `#4250d6` | What a note offers to press |
| `scrim` | black 28 % | black 60 % | Behind a dialog |

`line`, `hover`, `selected`, `fill` and `code` are see-through, so they're as plain on the ground as
on a sheet. What needs one solid colour, such as the rim a status mark cuts out of a picture,
asks `theme::contrast::over` for what it looks like there.

### Scales

- Spacing: 4 / 8 / 12 / 16 / 24 (`Theme::space(1..=5)`).
- Radii: 6 (tags, hints), 10 (rows), 12 (messages, cards, tiles), 15 (menus), 18 (sheets), 20
  (dialogs, the box at the foot of the sidebar). The composer is 22, nearly half its height at
  rest. Buttons are pills, icon buttons and people circles.
- Type: 12 caption, 13 small, 14 body, 17 title. The UI font is the system's (SF on
  macOS, Segoe UI on Windows); we don't ship a font, to keep the app small.
- Shell: rail 64 with tiles of 40, sidebar 244, details 268, header 52, 8 around a sheet, icon
  buttons 30 with 16 px icons; pictures 18 (sidebar rows), 24 (Details, the call's box), 36
  (messages, you at the foot).
- The header has no line under it. What's scrolled away under it fades out over 14 px
  (`sheet::soft_top`), and nothing does while the list is at its start.
- A 1440 × 900 window shows 13 of the messages it showed 14 of before this look. Measure that again
  when a message row, the header or the composer gets higher.
- Someone without a picture has their initials on a colour from their id, one of 24, quieter than
  those people choose. Whoever isn't here is paler, less so on light, where white letters fade.
- The open row in a community's sidebar takes the community's colour only if somebody chose one.
- The sidebar is beside the page in windows from 760 wide, unless you hid it (`⇧⌘B` /
  `Ctrl+Shift+B`). Away, a button at the top left lays it over the page until you choose
  something, press `Esc` or press beside it. The rail always stays, and has your call
  meanwhile: the room, the microphone and Leave (`sidebar.rs`).
- Home is at the top of the rail, a house over a hairline (`your_place.rs`; `HOME_ICON` is its
  icon everywhere). It has a sidebar of its own, with what's yours.
  That sidebar is as long with 60 friends as with 3: Friends is one row, Messages lists a few,
  and All messages unfolds the rest 50 at a time.
- **Red is for you, and only that.** A red number (`pill::Count::ForYou`) is a mention, a reply, a
  private message or a request: on Home, on a community's icon and on their rows. Never one
  from someone you blocked, or sent silently. Other new messages have the accent's number on
  a row, and a quiet dot on an icon.
- A green speaker on a community's icon: a friend is in a voice room there.
- A community's sidebar has only the community's things: its rows, channels and rooms. Friends,
  messages and what's yours are in Home. Run is first in the menu under the community's
  name, for those who help with that; the name has a number while reports wait for them.
- You are at the foot of every sidebar (`profile_bar.rs`): your picture and name open your card,
  the badge on the picture or a right-click how you're shown, the gear Settings, with a dot while
  an update waits. When what you're up to ends is in the tooltip: the words need the room.
- Your call stands over you in the same box (`call_box.rs`): the room's name, how long you've been
  in it, and a small face for each of the others (`call_faces.rs`), lit while they speak and with
  a sign for muted, camera or screen. What doesn't fit is a number, and whoever speaks from there
  gets the last place, unless you're on the face that has it. Its community is in the
  tooltip of the name. While the call isn't on screen the name leads back, and what others
  share is over the faces: a small picture of what you watch, and a line with Watch for each of
  the rest, or one line for more than two. The picture folds to such a line, and begins as one in
  a short window. The box in the settings has neither the time nor the faces.
- Inside a page, the way back and where you are are two things (`ui/way_back.rs`). Back is a
  framed icon button with only the arrow, named after where it leads ("Back to Docs") with its key.
  Beside it is the path, "Docs / Raids / Bosses": the names before the last are `muted` links, the
  last is the heading. It's there once, at the top. With less room the middle names go behind "…",
  which has them in a menu, then a long last name is cut. The button and what's at the right end
  never give way. By Tab: back, the names, the rest. A page in Docs opened from For you says "For
  you / Raids / Bosses" in that one row, and back leads to For you. From the list of Docs, Events or
  the message requests, Escape leads there as the back key does, once nothing is open on the page.
- Beside an open page in Docs stands the tree of pages (`docs/page/side_tree.rs`): 240 wide on the
  page's own ground with a line at its right, the list's rows with only their names, each level 12
  further in. The open page has the ground of a chosen row; in a closed folder, the folder has it. A
  name that's cut is whole in its tooltip. Its button is the first in the header, before back. Without
  room it lies over the page as the sidebar does, on a scrim, until you choose a page, press beside
  it, press Escape or go on with Tab.
- The channel's name in the header is never cut for a button's sake: with less room the buttons
  go into its ⋯ menu first (`channel_header.rs`).
- Your settings and the page that runs a community lie over the app in the middle of the window,
  960 × 700 or all there is but 16 around (`paged.rs`). Nothing fills the window. The list on the
  left is 212 wide, 168 in a small window; the page is a column of at most 640 in the middle, under
  a 20 px title, with Close in the corner. Your call is at the foot of your settings' list, in
  short in a small window (`settings_popup.rs`).
- Workspace icons: 40 in the rail, corners 32 % of the size, white letters over a darker shape
  on one of the eight colours (`workspace_icon.rs`). Each colour is darkened until white reads
  at 4.5:1. Someone may choose other letters (three at most, smaller), one emoji on the colour, or
  a picture over all of it; until a picture is here, the letters stand in. The open one has a ring in the text colour, 2 wide with a gap of 2; the ring turns
  `focus_ring` while it has the keys.

### Buttons that are on

A button says what it means, not just that it's on (`ui/look.rs`). The shape changes with the
colour, so it also reads in grey.

| Look | Means | Drawn |
| --- | --- | --- |
| Rest | nothing out of the ordinary; an open microphone too | grey line icon |
| On its way | starting or stopping | accent outline |
| Sending | people get it from you: camera, screen, terminal | `act` fill, solid icon |
| Cut off | you're muted or deafened, or someone muted you | `danger_pill`, a line through the icon |
| Open | the menu or panel it shows is there | `selected` |

A line through an icon means muted or deafened and nothing else.

### The call's bar

`call_bar.rs` says what's in it, from how the call is and how wide the bar is. Microphone,
headphones, camera, screen and More are always there, in that order. What else runs comes out
on their left, so they never move under your hand. Something at rest may wait in More;
something that isn't at rest never hides. Leave stands apart, and fold is alone at the far
right.

Before the call is connected, what needs it (camera, screen, terminal) is there already,
dimmed and with the reason in its tooltip. So nothing slides under a press when the call
comes up.

By keyboard it's one Tab stop (`ui/toolbar.rs`): ← → Home End move in it. Leave and fold are
stops of their own, so no arrow lands on Leave by mistake.

**Quick settings.** The microphone, headphones, camera and share have a panel with the few things
people change in a call (`call_menu.rs`): in the bar, in the call box and in the rail. Its first
line is what a press on the button does, in the tooltip's place. The choices are the ones Settings
has, made with the same calls; those of the first three are in More too.

- It opens clear of its button (`Edge::OverMiddle`, `OverLeft`, `Beside`), so the button can still
  be pressed. The call box's open over its top edge, all four in the same place, and beside it in a
  low window: nothing in the box is covered, Leave least of all. The box under the settings' list
  has none.
- **By the pointer** (`call_menu/rest.rs`) it opens after 350 ms of rest, and the next button's at
  once while one is open. It stays while the pointer heads for the panel, whatever it crosses
  (`heads_to`, as for a submenu), and closes 200 ms after it left, or 400 ms after it stopped on the
  way. A step aside on the way opens the next button's only if it stays there for 100 ms. It goes for
  whatever else opens, and Esc closes it first, wherever the keys are. It never takes the keys, and
  never opens after a press on the button or Esc until the pointer has been away, in a drag, over
  something else that's open, or while you write.
- **A right-click, ↓ or ⇧F10** opens the same at once, with the keys in it. That, or a press inside,
  pins it until Esc or a press outside.
- **How loud you are** is what the ring around your face shows. No microphone is opened for it.

### Arranging a call's tiles

Tiles snap (`stage/tile_size.rs`): what's kept is their order and which are bigger, never
where they were. Two tiles change places and nobody else moves. A bigger one takes two by two
places, and the others close up round it.

The stage is one Tab stop (`stage/moving.rs`), and these are heard while a tile has the keys:

| Keys | What they do |
|---|---|
| ← → ↑ ↓, Home, End | To another tile, by where it stands |
| ⇧ and an arrow | The tile changes places with the one there |
| + and - | Bigger, or as the others |
| H | Hide what it shares, or stop watching it, also when it's popped out; again, back on its tile. A share you weren't just watching opens as by a press: on a tile too small to say that others will see you watch, by way of its menu |
| 0 | Tidy: all as at the start. ⌘Z brings your arrangement back |
| Enter | Large, or what a press does |

A screen reader hears where it is after each: "Bo's screen, place 2 of 5, bigger, next to Mira
and Tove." By mouse a tile is dragged onto another, or by its corner to make it bigger; `Esc`
during a drag puts everything back. The same is in the tile's menu.

Beside bigger tiles there's sometimes no change of two that takes a tile the way you ask (about
one time in twenty with several bigger ones). Then it stays, a screen reader hears that it can't
go further, and the menu doesn't offer that way. It never goes another way instead, and no third
tile moves to make room.

A share you start to watch is bigger by itself until you stop watching, and that isn't kept.
The rest is kept on this device, for the 50 rooms you arranged last and 100 tiles of each, where
whoever is away longest makes way. Temporary rooms and direct calls have it for as long as the
call. Whoever is away keeps their number in the order and takes no room; whoever is new stands
last.

### Scrolling

Whatever scrolls up and down has our scrollbar (`ui/scrollbar.rs`), so it's plain how much there
is and where you are. One call at the end of what scrolls gives it: `.scrolls(&t)`, or
`.scrolls_with(&handle, &t)` when the view keeps the place; a `list` or `uniform_list` gets
`.scrollbar(id, &state, &t)`. Nothing uses `overflow_y_scroll` by itself, and a test says so.

- The handle is thin and `faint` at half strength as long as there's more than fits. Under the
  pointer it's wider and `faint` in full, and `muted` while it's dragged. When all fits there's none.
- It lies over the last 10 px (`LANE`) and moves nothing. Words and buttons end before that.
  Where the icons of a rail come nearly to the edge it's `.slim()`, half as wide.
- A press beside the handle goes most of a screen that way. The handle is never under 28 px.
- It's for the pointer: no Tab stop, and nothing for a screen reader. It has no movement of its own.
- In a list whose rows' heights aren't known yet it counts rows, not pixels. A channel also counts
  the messages that aren't loaded, so the handle stays put as they come.
- A notch of a mouse wheel goes 40 px a line on a Mac and 100 px in all where it's three lines,
  the same everywhere. A trackpad's own pixels are left as they are.

### Lists

A list of things (pages, friends, roles, bans) is drawn by `ui/list.rs`, so all of them have one
height and one way to use them. Docs is the first; the others follow a few at a time.

- One line is 32 px. The name is the only strong text in it. No lines between rows, and no cards.
- What's to know about a thing stands in columns that start in the same place in every row, under
  their names in `caption`. An empty place says something too: nobody is in it, everyone sees it.
- A group's name is 36 px high with the space over it, with an icon or a count if that helps.
- In a tree each level stands 18 px further in (12 in a narrow list), with a line down from what
  it's in. Rows with nothing in them keep the arrow's place, so names line up.
- The list loses columns by its own width, not the window's. Under 720 px the names of the columns
  and the words beside faces go; under 420 px a name, one face or lock, and a short time stay.
- What stands after a name gets cut before the name does. Small marks (a dot, a count) never do.
- The pointer fills a row with `hover`, the keys with `selected` and a `focus_ring` frame. At most
  two actions show with either, at the right end, and all of them are in the row's right-click menu.
- In a list of people (`ui::list::People`) ⋯ always shows, or the one thing there is to do, such as
  Unblock. Tab or → goes from the row to it, and ↑ ↓ ← back to the rows. A picture is 24 px, and
  lighter for whoever isn't here, but not its status mark. The keys stay with a person as others
  come and go. A menu closes when its row is far out of sight. Up to two roles show where they fit,
  then how many more. A narrow list leaves out the @name, but not of two with the same name, nor
  where a press gives or takes access.
- Where the chosen one is shown beside the list, its row stays `selected` as the keys go elsewhere,
  as in the history of a page.
- Something is dragged *into* a row, never between two, where the order isn't yours. As a person over
  the voice rooms: the row under the pointer is `selected` with a frame and says "Move here", what
  can't take it is dimmed and says why in a few words. Held over a closed one it opens, held at the
  top or bottom the list scrolls, `Esc` or another button lets go. It lands in what had the frame, or
  nowhere. The menu has the same move, for the keys.
- The list is one Tab stop: ↑ ↓ Home End move, Enter opens, → and ← show and hide what's inside.
  A row says all of itself to a screen reader, as it has no columns to walk.
- A dot is `accent_text`, which reads on `hover` and `selected` in both themes; `accent` doesn't.
- Only the rows in sight are drawn (`Heights`), with empty space for the rest.

### Contrast

WCAG AA asks 4.5:1 for text and 3:1 for marks without words. `theme/contrast.rs` checks
every pairing the views draw, in both themes, on every test run, and the see-through tokens on
every surface they lie on. Colour is never the only sign: what's for you has an @ in a list, and on
a community's icon only what's for you is a number, where the rest is a dot.

## Shell anatomy (M0 workload)

```
┌──────┬────────────┬──────────────────────────────────┬─────────────┐
│ rail │ sidebar    │ header: Workspace / # channel    │ details     │
│ 64px │ 244px      ├──────────────────────────────────┤ (optional,  │
│      │ search     │ virtualized message list          │  ⌘I)        │
│ ws1  │ channels   │  grouped by author + 5 min        │ members     │
│ ws2  │            │  day separators                   │             │
│ +    │ your call  ├──────────────────────────────────┤             │
│      │ you, gear  │ composer (delivery state visible) │             │
└──────┴────────────┴──────────────────────────────────┴─────────────┘
          ⌘K / Ctrl+K: everything in the app: places, people, actions, settings, messages
```

## Interaction rules

- Every interactive element is reachable by keyboard and has a visible focus ring. Only
  what covers the window keeps Tab to itself (`form::trap_focus`), and `Esc` leaves it. A
  page in the main area doesn't, and neither does a text box, unless it asks for Tab
  (`TextInput::takes_tab`).
- Every error is made with `ui::problem`, which a screen reader says too; plain text is
  silent. A test finds one that isn't.
- Going to a channel leaves the keys in the message box, from a page too. Enter on its row
  keeps them on the row: a second Enter must never send what was already written.
- `⌘J` / `Ctrl+J` has the channel's message field ask an agent, and again, or `Esc`, has it be for
  the chat (`ai_field.rs`). It's one field that grows from one into the other, with a light round
  its edge while it asks; what you wrote is the same in both. It's offered where an agent of yours
  reads the channel, and nothing is that doesn't work yet. Under the field your agents say what
  they do, each with its ball; only people are typing.
- `⌘K` / `Ctrl+K` finds everything the app can do, by its name or the other words people
  use for it. Before you type it shows where you were last and what fits right now.
  `⇧⌘J` / `Ctrl+Shift+J` is the same list over the composer, starting at the composer's part.
  `⌥↑/⌥↓` (`Alt+↑/↓`) moves between channels. `⌥⇧↑/⌥⇧↓` (`Alt+Shift+↑/↓`) jumps to the previous or next channel or conversation with something unread (muted ones only for mentions).
  `⇧Esc` marks the open channel read. `⌘1…9` / `Ctrl+1…9` switches workspace. `Esc` closes the overlay and returns focus.
- A game inside YAPP (not in a release yet, #804) and its chat are one surface: a hairline
  between them, no frame around either, and the channel's header over both. Our bar is
  always over the game, also with only the picture. The line under it says whether the game
  has your keys. A click or `Enter` on it gives them, `Esc` takes them back, and the next
  `Esc` puts the game away; it's never closed by going elsewhere. While the game has them,
  only `Esc`, push-to-talk and what goes with `⌘` (`Ctrl` on Windows and Linux) are YAPP's:
  `Tab`, `⌥↑` and `⇧Esc` are the game's. What lies over it has them only meanwhile. When the
  game ends, its place says so and keeps the keys. When it doesn't answer, the line under it asks
  whether to wait or to close it.
- Where the keys go when what had them is gone (`escape.rs`): back to what had them before,
  if that's drawn; if not, and you closed it, to where you write; if it went by itself, they
  stay on the window. What happens by itself never takes you from a game to a text box.
- `⇧⌘F` / `Ctrl+Shift+F` leaves only the share, camera or game you made large; again, or
  `Esc`, brings the rest back. A small sign on it still says whether your microphone is on.
- A row says less where there's less room, by its own width and not the window's
  (`ui::fitting`): under the message box the key hint goes first, then the words on `⇧⌘J`,
  then the word on Send, and last `@`, emoji and Aa move into the + menu. Send and its
  arrow are always whole.
- The message you're brought to (a reply's quote, search, a pin, a mention, For you) has a wash
  in the accent and a mark at its left edge that gets wider twice, and both are gone after 2.4
  seconds (`small_moves/found.rs`). With less motion they stand still that long.
- A thread stands beside the chat while both are at least 300 points wide; with less room
  it takes the chat's place until it's closed. The window is at least 560 wide.
- Messages are grouped by author when consecutive and less than 5 minutes apart, with day
  separators.
- Delivery states are visible: _pending_ (muted, clock), _sent_ (normal), _failed_
  (danger color, with a retry action).
- What was just done is said at the bottom right of the page ("Done  Undo  ⌘Z", `toasting.rs`):
  16 from its edges, or above what you write in and a call's buttons. It goes above the newest
  message's words where they reach that far, but never into the upper half for them.
- Themes: light, dark and system. Honor reduced-motion (`motion.reduced_ms`).
- No constant idle animation. Render on demand.
- Four movements say what just changed (`small_moves.rs`): a new message settles into
  place, a reaction's number rolls, someone joining a call steps in, a side panel slides
  from its edge. Each is under a fifth of a second, plays once, and never for what was
  there already or with reduced motion on. A new one takes its timing from there.
- An agent at work is a small ball of dots (`ball.rs`), today over the page of its job. Each
  agent has its own pattern, and each kind of work its own movement, shown for at least 0.6
  seconds. Only an agent really at work goes on moving: waiting, stuck and done come to rest,
  and then nothing is drawn. It shows only what's known to be so; with less motion the same
  dots stand still. Every state has to be a full shape at 20 points, which a test checks.
- Pointing at a workspace in the rail says what goes on there: who's online, who's in voice and
  what's unread, under its name and shortcut (`rail/pointed.rs`). It's the icon's tooltip, beside
  the rail: the same delay, gone as the pointer leaves, nothing in it to press. What isn't known
  is left out, never shown as none; only who is there is asked for, and its line has its place
  until that comes. While the hint beside Home shows, it goes under that. It says more of the
  icon's marks: "3 for you" is the red number, and with the speaker, who is in which room. For
  a screen reader the icon's name has the number and that a friend is in a voice room, or else
  how many are. Home has a plain tooltip.
- By keyboard ⌘I on the icon opens that card, as does "What's going on" in the icon's menu
  (`rail/pointed/by_keys.rs`). A screen reader says it once, when all of it is there. ⌘I again
  or Escape closes it, and so does going on with Tab.
- The details panel answers "what's going on here?": who's in voice nearby, what's pinned,
  the latest files and links, apps' cards, then people. It keeps still: what comes while
  you're here waits for "Show new", or for you to look at another window (then at most
  every half a minute).
- Catch up deals what's unread one conversation at a time, people first. It's a button you
  choose, never how the app opens, and has no streaks or scores. Nothing dealt counts as
  read before you say Done, or answer. Its letters are keys on the strip only, once per
  press; after a reply the caret stays in the message box, and Escape goes to the strip.
  "All caught up" is never said while something new waits.
- The Friends page shows what people are up for: a card for each voice room friends are in,
  then who's online, then the rest, folded. A card names friends only; others in the room
  are a number. Join opens a microphone, so it goes by `ui::steady` and only ever to the
  room its button showed. Rows move as people come and go; the keys stay with the person
  they were on. A row's buttons show under the pointer or with the keys, but Wave back
  and ⋯, which has all of them, always do. A wave makes no sound and no notification, waits an hour for its answer, and isn't passed on to someone who set Do
  Not Disturb. Calling and ending a friendship are in the ⋯ menu.
- Where the caret goes: a click on a channel or conversation puts it in the message box
  there; a click on a button leaves it where it was (`ui::focus::reachable`). Someone going
  by Tab keeps their place, and nothing takes the caret out of a dialog, an edit or a
  thread's reply box that stays open.
- A double-click is a shortcut, never the only way: a button, the right-click menu or a key
  does the same. The first click does what it always does, at once, and never waits to see
  whether a second comes. Both must be on the same thing (`double_click.rs`), so not on
  what the first one brought under the pointer. A drag, a press that slips, the click that
  brings the window to the front or a third click adds nothing, and the first click is
  forgotten when you go to another window. It never sends, deletes, rings, answers or ends
  anything. These are all there are:

  | A double-click on | does | Also by |
  |---|---|---|
  | a voice channel or temporary room in the side bar | joins it, as Join does, if you could at the first click already; the one you're in, on any of your devices, only opens, and so does any while reconnecting | Join on its row, its card, its menu and its stage |
  | a conversation in the side bar with a call going on | joins the call, if it was there at the first click; without one it only opens, as that would ring them, and so it does while it's ringing you: Answer has its button | Join on its stage |
  | a person under People in Details | opens your messages with them | Message on their card and in their menu |
  | what's large in a call (a share, a camera, a terminal) | goes back to the tiles | `Esc`, Back to the call |
  | a picture that's open | pixel for pixel, or fitted | `1` and `0`, its buttons |
  | a screen or window to share | shares it, as you're choosing just that | Share, `Enter` |
  | text in a message or a text box | selects the word, or whatever is under the pointer, never a line break; held down in a text box it goes on by words; a third click everything; a hidden password always as a whole | `⇧` and the arrows, `⌘A` |
- Tone: a workspace is Focus, Mixed or Play, and anyone may choose their own in Settings.
  It changes four things and nothing else: whether GIFs play by themselves (never, once,
  always), whether GIFs and stickers have buttons by the message box, how big a lone emoji
  is, and how a poll's end is shown. Layout, colours and what you may do are the same in
  all three. Something new that moves by itself goes by it (`tone.rs`, `gif_play.rs`).
- Every view has empty, loading, error, offline and permission-denied states. No
  misleading disabled controls in demos.
- Loading (#835):
  - What was seen before is in the first frame, also right after a start and offline. The
    newest is fetched behind it, and only what changed changes. An answer that fails leaves
    what's there. Say so when what's shown couldn't be refreshed, and never call what's
    from before today's: who can read a private channel least of all. `Known` (`remote.rs`) holds such a value, and the client keeps them
    (`remembered_…`).
  - Not known yet never looks like none: no initials for someone with a picture, no "no
    roles", no default colour. Its place is kept, empty, at the size of what comes
    (`ui::waiting`).
  - What comes within 150 ms comes without a sign of loading, also where there's only a word:
    `ui::waiting` has both the empty place and "Loading…" (`loading`).
  - What's remembered is only for looking at. What someone may do, and every button that
    acts, goes by what the server just said.
  - A form filled from what was remembered takes the newest where nothing was typed, and
    saves only what was typed.
  - Channels and people are asked for as the pointer or the keys rest on them, before the
    click (#837). Only what the click would ask for, and nothing is marked as read or seen.
    The limits are in `docs/benchmarks/opening.md`.
  - Never remembered: passkeys, recovery codes, tokens, two-factor and sessions.

## Sound

[`sounds.md`](sounds.md): the principles, the set and its loudness targets. Listen in
[`sounds-preview.html`](sounds-preview.html); rebuild with `tools/sounds/generate.py`.
