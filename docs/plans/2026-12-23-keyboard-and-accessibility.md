# The whole app by keyboard, and with a screen reader

The founder's wish (2026-12-23): YAPP should be fully usable with only the keyboard, GIFs included, "people love this".
**Status: decided (section 11), slices 1 and 2 are being built.** The findings: our code was read on main at bc665b12, GPUI 0.3.0 and AccessKit from
their source. Nothing was run for them, so **every row is "by reading"**: a fix starts by trying the thing on screen.
Paths are under `apps/desktop-gpui/src`. ⌘ is Ctrl on Windows and Linux unless a row says otherwise.

**The bar.** A person who never touches a mouse can do everything, quickly, and always sees where they are. A person
with a screen reader can too.

## 1. How far we are

376 mouse actions checked, after taking out the ones two readers both listed.

| Area | Checked | Work | Partly | Not | Only on screen |
| --- | --- | --- | --- | --- | --- |
| Sidebar, pages, dialogs, members, people | 108 | 69 | 33 | 6 | 0 |
| Messages, writing, threads, media | 97 | 47 | 31 | 19 | 0 |
| Calls, sharing, terminals, capture | 77 | 58 | 13 | 4 | 2 |
| Settings, sign-in, first start | 74 | 56 | 10 | 7 | 1 |
| Emoji, sticker and GIF picker | 20 | 6 | 2 | 12 | 0 |
| **Total** | **376** | **236 (63 %)** | **89 (24 %)** | **48 (13 %)** | **3** |

*Work*: a key reaches it, does it and leaves it. *Partly*: slow, only by a detour, or the focused thing can be out of
sight. Settings rows count as *work* though its page doesn't follow Tab either, so by the bar above that area is weaker
than its number. The three only the screen can judge: the Mac's own share picker, system notifications, and where the
call details come in the Tab order.

Already good, and the pattern to copy: ⌘K, ⌘J, menus with arrows (`ui/menu.rs:46-87`), message keys
(`message_row/keyboard.rs:55-80`), Activity (`activity/page.rs:432-483`), Catch up, terminals, the capture frame.

## 2. Findings by surface

K = keyboard, S = screen reader. Worst first in each group.

| Surface | What a mouse can do | Today | Proof |
| --- | --- | --- | --- |
| **Recovery codes after sign-up** | Copy, save, "I saved them", Later | **Stuck.** Drawn before the form's key context is set, so Tab is unbound; no Esc | `sign_in.rs:661-666`, `recovery_sheet.rs:240` |
| Codes step for old accounts | Make codes, Later | Enter in the field works, then the stuck sheet; Later unreachable | `codes_step.rs:180-218` |
| **Invite card** | Continue, Join, Cancel | **Stuck**, and it covers the app. No trap, no Esc. Closing it gives the keys back to nobody | `invite_offer.rs:508`, `root.rs:374-378` |
| **GIF, sticker, emoji picker** | All of it | See section 3 | `emoji_picker.rs`, `gif_shelf.rs`, `sticker_shelves.rs` |
| **Saved, Pins, Mentions, Reminders, Threads** | Open a row | Mouse only: `on_click` without focus. The × is reachable, but not whose | `message_panel.rs:226-237, 256-275` |
| **Pictures in messages** | Open, try again | Mouse only; the viewer itself is fine once open | `attachments.rs:626-655` |
| **Links and @mentions in text** | Open | Mouse only (a mouse listener, not an element) | `selectable_text.rs:181-205` |
| Code block, GIF star in a message | Copy, star | Hidden until hover; GPUI paints no tab stop for hidden elements | `message_body.rs:158-166`, `gif_shelf.rs:449-452` |
| Controls inside a message (reactions, polls, files, app buttons, Retry) | Press | Partly: Tab starts at the top visible row, not the row you're on | `shell.rs:2992`, `message_row/keyboard.rs:189` |
| Quick reactions | Pick one | Partly: E opens them, focus stays outside | `reactions.rs:137-207` |
| Message you jumped to | Act on it | No: lit, but the row cursor isn't moved | `shell.rs:2130-2140` |
| Tall message, long thread root | Read on | No key scrolls | `message_row/keyboard.rs:55-80`, `thread_panel.rs:717` |
| Text boxes | Move and delete by word, undo | Missing: word, line and page moves, ⌥⌫, ⌘⌫, undo. ⌘Z only answers a toast | `text_input.rs:144-201`, `main.rs:459` |
| Forum posts | Open | Partly: no focus style, not scrolled to | `forum_view.rs:404-417` |
| Send, Send ▾, Scheduled, ⌘J button, link card | Press | Reachable, focus not drawn | `composer.rs:842, 878`, `send_menu.rs:264, 310`, `link_card.rs:141` |
| **Ringing call** | Accept, Decline | Partly: Tab only, last in order, 30 s, none under a dialog | `calls.rs:186-250`, `shell.rs:3300` |
| Share picker (Windows, Linux) | Pick, Try again | ↑↓ Enter Esc work; Tab dead, Try again unreachable | `share_picker.rs:258-287` |
| Faces and camera tiles | Person menu | Partly: the same menu from the voice list only | `stage.rs:507`, `camera_view.rs:373` |
| Stage | Height, scroll a crowd | No | `stage.rs:278-297, 450-462` |
| Join, Leave, enlarge, shrink | Press | Work, then focus falls to the window with nothing lit | `tabbing.rs:89-99` |
| Push to talk | Hold | Hold only, no press-to-toggle | `push_to_talk.rs:35-55` |
| **⌘K and Forward** | Pick a row | Partly: the lit row leaves the view; S: never told which row | `search.rs:703-715, 1074-1083`, `forward.rs:106-186` |
| Sidebar channels | Open | Partly: neither Tab nor ⌥↑↓ scrolls to it; S: open one not told | `shell.rs:2501-2507, 2729` |
| Members (up to 16 sections) | Moderate | Partly: nothing below the fold is scrolled to; S: "Revoke", "Unban", "Lift" don't say whose | `members.rs:615, 1168`, `members/peace.rs:443` |
| Friends, Requests, Details | Message, accept, open | Partly: not scrolled to; afterwards the keys aren't in the message box; no ⇧F10 on rows | `friends/page.rs:480-673`, `friends.rs:272`, `dm_requests.rs:212` |
| Rules, What's new, crash report, long request | Read on | No key scrolls; S: the words are missing | `welcome_page.rs:302`, `whats_new/sheet.rs:103`, `crash_sheet.rs:129`, `dm_requests/page.rs:723` |
| Settings | Every page | Partly: page and menu don't follow Tab; finder shows a setting but keys don't go to it; a button that goes sends you to the top | `settings.rs:1513, 1727`, `settings/finder.rs:88-104`, `tabbing.rs:89` |
| Dropdowns | Pick | Partly: lit option leaves the 260 px list | `dropdown.rs:217-243` |
| Two-step setup key | Copy | No: ⌘C only after a click, no button | `settings/two_factor.rs:103-123, 599` |
| Role switches | Flip | Partly: each flip loses the keys while it saves | `person_roles.rs:246`, `ui/switch.rs:36` |
| Icon buttons | Read name and key | No for K: tooltip on hover only | `ui/icon_button.rs:83, 108` |

## 3. The GIF, sticker and emoji picker

**Today, key by key.** `/gif` Enter, or + and arrows, opens it with the keys in the search box. Letters search after
350 ms. Enter searches now (GIF), takes the first hit (emoji) or does nothing (stickers). ↑ ↓ and Tab do nothing: the
frame has no `form::trap_focus`, and `step_control` returns at once under a dialog (`tabbing.rs:36`). So picking, tabs,
categories, skin tone, stars, Trending / Favorites / Recent, More, and adding, editing or deleting a sticker all need the
mouse. Esc closes, and the keys go back to the message box. Its name is "Emoji" even on GIFs. Ways around: `:name`
and the sticker suggestions in the message box.

**Then.**

| Key | In the search box | In the grid |
| --- | --- | --- |
| ⇧⌘G (from anywhere in the chat) | opens on GIFs | |
| ↓ | into the grid | next below, by place on screen; loads more near the end |
| ↑ | | above; from the first row back to the search box |
| ← → | move the caret | nearest in the other column; emoji: by one of nine |
| Home, End, PgUp, PgDn | caret | first, last, a page |
| Enter | first hit (emoji); into the grid (GIF, sticker) | GIF into the message, emoji into the text, sticker sent, as a click does |
| ⌘Enter | | sends the GIF at once |
| ⌘S | | star on or off |
| ⌘1–4 | All, Emoji, Stickers, GIFs (only while it's open, as ⌘J's tabs do) | the same |
| Tab, ⇧Tab | round: search, tabs, grid, footer | the same |
| a letter | types | goes back to the search box and types |
| Esc | closes, keys in the message box | the same |

The grid is one Tab stop with real focus and an active descendant, so a screen reader hears "Party balloon, 4 of 20,
starred". Editing stickers: Enter asks to delete the one you're on.

## 4. What sits under many rows

1. **No trap in some dialogs**: picker, share picker, Forward, codes sheet, codes step, invite card. `form::trap_focus`
   is there; they never got it. #177 is closed, these are its leftovers.
2. **Focus is never scrolled into view.** GPUI's `div` ignores `request_autoscroll`; only `List` honours it. About 30
   plain scroll areas don't follow Tab.
3. **Focus you can't see.** The ring on a filled button is the button's own colour: 1.00:1 light, 1.44:1 dark. Switches,
   check rows and Settings tabs show only the hover colour, about 1.1:1.
4. **Little is announced.** AccessKit speaks only nodes with `live` set, and GPUI doesn't set it. `ui/say.rs` does,
   through `.a11y_synthetic_children(|b| b.parent_node().set_live(..))`, for errors, toasts, the notices of a call, the
   offline line, and what comes to the open channel (#866; when that's quiet is in
   [notifications.md](../design/notifications.md#read-out-by-a-screen-reader)). Still silent: replies in a thread, posts of a forum, mute,
   and someone joining your call. macOS also needs a value on the node, not only a label
   (`accesskit_macos event.rs:236-299`).
   The lit row under a search field is silent too: ⌘K, the pickers and Find in Docs keep the keys in the
   field, and GPUI passes on an active descendant only from inside what has the keys. The rows say that they're chosen
   and which they are of how many, for whoever goes to them. Speaking them as the arrows move is one job for all of
   these, with `ui::say` (slice 4).
5. **Plain text isn't there for a screen reader.** Text without an id has no role (`gpui text.rs:181`). Names, rules,
   warnings and log lines are missing unless someone gave them a role and a name. A sentence
   that explains is made with `ui::note` now, which does both (#870); names and log lines are left.
   Other text (`Role::Label`) gets its words with `aria_value`: Windows and Linux take its name from there, and
   leave out an `aria_label` (#934). `a11y_tree.rs` fails any test that draws one.
6. **`[` can't be pressed on a Norwegian Mac or Windows keyboard**, where it needs AltGr or ⌥. `KeyBinding::new` uses no
   key equivalents. ⌘[ is `BackToActivity` today (`main.rs:455`).

## 5. Contrast, size, motion, sound

Computed from `theme/palette.rs`.

- **Text passes** 4.5:1 in both themes, but for: `faint` hints 2.89–3.29 (light), success on a selected row 4.39 (light).
- **Marks below 3:1**: accent on hover or selected 2.80–2.96 (light), field and button borders 1.25 / 1.24, focus as above.
- **Colour alone**: the open channel and workspace (said in words since #869 and #669), the chosen colour in Profile next to a ring.
- **Size**: no text size setting; 11.5–15 px. About 414 places use `t.size`, 8 don't, so one factor in `Theme::load`
  reaches the text; fixed heights must follow. Only Linux tells us the system's text size (`App::text_scale_factor`).
- **Small targets**: New channel and New message are 20 px (WCAG 2.5.8 asks 24).
- **Motion**: follows the system (`motion.rs`). Shares, cameras and the level meter move on purpose.
- **Sounds**: calls, moves and mute also show in words or an icon. Others joining or leaving doesn't. A line in the
  sidebar's voice list ("Ada joined") would serve as caption and announcement both.
- **Push to talk**: add "press once to talk, again to stop".

**What GPUI 0.3 gives screen readers.** One tree for all three systems: VoiceOver through NSAccessibility, Narrator and
NVDA through UI Automation, Orca through AT-SPI. It gives role, name, value, states, active descendant (only under a
focused parent) and focus. Press is a simulated click at the middle. It gives no live regions of its own, no
high-contrast signal, and no tooltip on focus. On macOS a screen reader can't set the selected text
(`text_input/a11y.rs:108`). Whether each reader really speaks our live lines is **not checked**.

## 6. Rules

1. Whatever a mouse can do, a key can do. A hover-only thing has another way in, and it's in the menu too.
2. One Tab stop per list, grid, strip or group of choices; arrows inside. Tab moves between parts.
3. The focused thing is on screen and has a 2 px ring **outside** it, with a gap, in `focus_ring`.
4. Esc closes one thing and puts the keys back where they were. When a button goes, the keys go to its neighbour.
5. Opening a conversation puts the keys in its message box.
6. Single letters work only while a list has the keys, never while typing (WCAG 2.1.4).
7. Every pressable thing has a role and a name that says whose: "Unban Bo", not "Unban".
8. What changes by itself and matters is said once, politely: errors, a toast, mute, someone joining your call, a
   message in the open channel (at most one line every few seconds, and fewer while it goes on; never under Do not
   disturb, in a muted channel, or in a call unless you chose so). Words with a number that changes are said as they
   begin, not each time. Nothing else.
9. A new key goes in the key table, with a check on Norwegian, US and German layouts. Never a key the system, a screen
   reader or a game in YAPP uses. No ⌥ + digit, no AltGr. Windows and Linux never get a second Ctrl twin on macOS.
10. Held down, only what moves or writes goes on (the table says which). What acts is done once a press, and what a
    press began in one place it doesn't go on with in the next: a held Enter picks a GIF and doesn't send it.
    X11 doesn't say what is a repeat, so on Linux the same key without a key-up between is one (`keys/held.rs`; not
    tried on a real X11 desktop yet).

## 7. The keys

**Kept.** ⌘K search · ⌘J actions · ⌘, settings · ⌘I details · ⌘U attach · ⌘1–9 workspace · ⌥↑↓ channel, ⌥⇧↑↓ unread ·
⇧Esc mark read · ⇧⌘T thread · ⇧⌘R voice message · ⇧⌘M mute · ⇧⌘D deafen · ⇧⌘F only the picture · ⇧⌘2 capture · ⌘B ⌘I ⌘E
⇧⌘C ⌘K on selected text · ⇧F10 or Menu: right-click menu · ↑ in an empty box edits your last · ⇧Tab from the box to the
messages, then E R T S P M Space Enter ⌫ ⌘E ⌘C · Tab, arrows, Home, End, Enter, Space, Esc.

**New.** None is bound today or named in `docs/`.

| Key | Does | Checked |
| --- | --- | --- |
| ⇧⌘G | GIFs | Free. Letters are safe on all layouts |
| F6, ⇧F6; on Mac also ⌥⌘→ ⌥⌘← | next, previous part: servers, channels, messages, box, side panel | Mac laptops need fn for F6, hence the pair. Not Ctrl+Alt+arrows on Linux: desktops use them |
| ⌘/ or `?` outside typing; F1 on Windows and Linux | keys for where you are | `/` is ⇧7 in Norway and still arrives as `cmd-/`: bind **without** key equivalents. The Mac menu bar must not take ⌘? |
| ⌘I on an icon in the rail | what goes on there, as the pointer shows it | ⌘I is the details elsewhere, so it means the same |
| ⇧⌘J | jump letters | Free. ⇧⌘Space is a password manager's |
| ⌘+ ⌘− ⌘0 | text size | Bind `=` and `+`: a key of its own in Norway |
| ⇧⌘P | the sounds of your call | Free. ⇧⌘S is your screen's; ⇧⌘B sends a file by Bluetooth on some Macs |
| ⇧⌘A, ⇧⌘X | answer, decline a ringing call | Free; only while it rings |
| On a message: 1–8, F, U, O, → ← | react, forward, mark unread, open, into and out of its parts | Free in `MessageList` |
| PgUp, PgDn, Space in a page of text | scroll | Only when no control there wants them |
| ⌥← → ⌥⌫ ⌘← → ⌘⌫ (Mac); Ctrl+← → Ctrl+⌫ (others); ⇧ selects | words and lines | The systems' own |
| ⌘Z, ⇧⌘Z (also Ctrl+Y) | undo, redo typing | A toast with Undo wins until you type again |
| ⌘[ plus Alt+← on Windows and Linux | back | Load ⌘[ **with** key equivalents: a Norwegian Mac gets ⌘Ø, and we must show ⌘Ø |

On macOS, drop our Ctrl twins that take ⌃A, ⌃E and ⌃K from text boxes. Give macOS a menu bar (`set_menus` is never called):
it lists our keys, and brings Hide, Minimize and the system's own key remapping.

### Smart keys

Keys that feel clever, not only complete. Each does what you'd expect without having learned it. All keys below were
checked on paper for Norwegian, US and German layouts on macOS, Windows and Linux; none was pressed on a real one yet.

| Key | Does | Better than today | What can go wrong | Layouts and systems | Size, slice |
| --- | --- | --- | --- | --- | --- |
| **⌃Tab** (Ctrl+Tab) | The last place you were; again, and you're back | ⌘K, Enter, or finding it in the sidebar | The place is gone: it takes the one before. Never leaves a dialog | No letters. The same key on all three, as in a browser | S, 1 |
| **Hold ⌃Tab** | Peek at that place, let go and you're back. Peeking marks nothing read | Two switches, and the badge gone | A slow tap looks like a hold: needs a clear sign that you're peeking | As above. Needs key-up from the system, to try on each | M, 5 |
| **⇧⌘N** | The next thing that needs me, wherever it is: mention, request, missed call, reminder. In Activity's order | Open Activity, find the row, Enter | It takes you out of what you're reading: ⌃Tab brings you back | Free. ⌘. was dropped: "cancel" on a Mac, emoji on many Linux desktops | M, 5 |
| **Enter on a message** | The most likely thing: try again if it wasn't sent, its thread if it has one, else open its picture | Enter only opened a thread | Two likely things in one message: the order is fixed, and T always means thread | Everywhere | S, 1 |
| **`.` on a message** | Your last reaction again; once more takes it back | E, then find it | Nothing used yet: opens the quick ones | A key of its own on all three layouts | S, 1 |
| **⌘K with words** | "mute 1h", "status lunch until 13": the top row says exactly what will happen, Enter does it | Two menus | Misreading: nothing happens before Enter, and a channel with that name still shows | English words only at first | M, 6 |

Left out: holding a key to talk quietly to one person (the microphone needs a design of its own), and Enter twice (a
slip does it twice).

## 8. Ideas, and what to drop

Looked at how Linear, Superhuman, Slack and VS Code describe theirs. **Build:** a key sheet for where you are; the key shown
beside each action in ⌘K (`palette.rs:216` knows few of them) and in a tooltip when Tab stops; parts with F6; one-key
message actions; jump letters; text size. **Later:** own keys, once the table exists. **Drop:** G then a letter (the keys
are nearly always in the message box); ⌥ + digit (types signs on a Norwegian Mac); a mode that turns the mouse off
(jump letters teach the same).

## 9. One shared way, and a test that keeps it

- **`ui::reach`**: `reachable` also records where it was painted. From that one list come scroll-into-view (`ui::scroll_area`
  answers a `Reveal` action), the tooltip on focus, jump letters and the test. **Needs a half-day try first**: not built.
- **`ui::list` and `ui::grid`**: one model for arrows, Home, End, pages, active descendant and scrolling. Pickers, ⌘K,
  Forward, dropdowns, the message panel, sidebar and Settings menu move onto it one at a time.
- **`ui::say`**: one polite line for announcements. **`keys.rs`**: one table for bindings, tooltips, ⌘K, the sheet, the
  Shortcuts page and the menu bar. Each entry has a short plain name, a group, where it works, and its keys per system,
  shown as the person's keyboard has them.
- **The test** opens every surface in `shell_fixture` with a `match` over `ModalKind`, so a new dialog doesn't compile until
  it's listed; pages, menus, sign-in and the invite card are added by hand. It Tabs all the way round with `a11y_tree.rs`
  and fails when something that accepts `Click` isn't reached or has no name, when two in one view share a name, when the
  keys land nowhere after Esc, or when the focused thing is outside its scroll area.
- **It can't catch**: things with `on_click` but no role (a source scan like `bare_tab_stops` in `ui/focus.rs` finds
  those), drags and mouse listeners, whether the ring can be seen (a contrast test for ring against each fill does),
  `live` (GPUI's debug tree leaves it out: test `ui::say` alone), what a screen reader says, and keys the system takes.
  Those need a walk on each system per release.

## 10. Slices

S is under a day, M a day or two, L more and should be split.

| # | Slice | Size | Useful alone because |
| --- | --- | --- | --- |
| 1 | **No dead ends**: picker by keyboard (section 3) on `ui::grid`; `trap_focus` on the six in 4.1; rows in the message panel and pictures open with Enter; ⇧⌘G, ⌃Tab, Enter and `.` on a message; `keys.rs` begins with the new keys; first version of the test over all `ModalKind`s | M | GIFs, sign-up and Saved work without a mouse |
| 2 | **One key table**: every binding, tooltip and ⌘K entry moves to `keys.rs`; a test finds bindings written elsewhere; Norwegian fix for ⌘[; the picker's kinds, categories and tones are one Tab stop each (`ui::tabs`); every dialog in the test | M | Keys shown are always the keys that work |
| 3 | **See where you are**: outside ring everywhere, `Reveal` and `ui::scroll_area`, ⌘K, Forward and dropdowns follow the lit row, scroll keys in text pages, keys to the neighbour | M | Settings, Members and the sidebar become usable |
| 4 | **Say it**: `ui::say`, text with roles, names that say whose, selected state; tried with VoiceOver, then NVDA and Orca | M | First version a blind person can use |
| 5 | **Typing, inside a message, between parts**: word and line keys, undo and redo, no Ctrl twins on macOS; → into links, code, reactions, polls (the quick reactions came with slice 2: E puts the keys on them); 1–8 F U O; F6; the row cursor follows a jump; ⇧⌘N; peek | L: typing first | Closes what's left of #238 |
| 6a | **Shortcuts page** in Settings: every key, grouped, one box that takes words or the keys themselves | 1 day | The answer to "what does this key do" |
| 6b | **Key sheet**, ⌘/: the keys for where you are | 1 day | Teaches without leaving |
| 6c | **Learn YAPP**: things to try for real | 2 days | New people find what's fast |
| 6d | **The hint** after three clicks on the same thing | half a day | Easy to drop |
| 6e | Keys beside actions in ⌘K and on focus, ⌘K with words, menu bar on macOS | M | |
| 7 | **Jump letters** on `ui::reach` | S–M | The one people show their friends |
| 8 | **Text size**, faint and border contrast, 24 px targets, press-to-toggle talk, stage height by key | L: size first | Tired eyes, small screens |
| Later | Own keys in Settings; words for people joining and leaving | S each | |

`keys.rs` moves every old key in slice 2 and not in 1, because Back in Settings changes the same lines first; 6a to 6e
all come after it. Slice 1 comes before the try-out of `ui::reach`; the grid scrolls itself. #142 closes with 3, #238
with 5.

**Slice 6, as decided**

- **The sheet** opens low, above the message box. No search of its own, so its letters work at once, with "All
  shortcuts" leading to the page. At most eight keys for the place and three more in a call: a key in the table says
  which place it belongs to and its order there.
- **Learn YAPP** is one row at the bottom of the sidebar. It can be put away, and goes by itself after a week. No box
  after sign-in.
- **The hint** comes at most once a day, and is gone for good once the key is used or the hint was seen twice. Never in a
  call, while sharing, while writing or with Do not disturb. Settings has a switch for it.
- What someone has used stays on their computer.
- **Not built**: tours, points, a practice room, lessons per feature or from bots, own keys for now.
- Of the drawing's example keys, ⌃Tab is in. Holding ⇧⌘M to talk while muted waits for the microphone's own design. Tab
  to act on a search result is out: Tab moves on there, as in every dialog, and ⇧F10 opens the same menu.

**Showing keys as this keyboard has them.** GPUI tells enough on macOS and Windows, and not on Linux.

| | ⌘[ | ⌘/ |
| --- | --- | --- |
| macOS | `get_key_equivalents()` maps `[` to `ø`: bind and show **⌘Ø** | It stays on `/`, bound without equivalents. The same table says which key types `/` (`&` maps to `/`, and `&` is ⇧7 on a US keyboard): show **⇧⌘7**, in Germany too. In France `>` maps to `/`: ⇧⌘: |
| Windows | Alt+←, no question | `map_key_equivalent` gives the key and the ⇧ it needs: **Ctrl+Shift+7** |
| Linux | Alt+← | No table: we show Ctrl+/ as it's written, and F1 beside it |

`on_keyboard_layout_change` says when to do both again. `keys/layout.rs` does the first column for every ⌘ key that ends
in one character; the second comes with the key sheet. An unknown layout shows the US name. Tried on real keyboards:
not yet.

**Two places write keys down outside the table**: client-core describes the composer's own actions, their keys with
them, and a test holds those to the table. Quick capture's key is the person's own; the table has what it is until then.

**What the work in progress must get right**

- **Back in Settings**: ⌘[ with key equivalents, the key shown as the layout has it, Alt+← too; keys return to the row you came from.
- **Profile card**: focus visible on opening, status by arrows, Message puts the keys in the box (`profile_card/opening.rs:436`).
- **Panels in channels**: the tab row is one stop with arrows, a panel is a part for F6, a refresh never moves focus.
- **Direct calls**: ⇧⌘A and ⇧⌘X on the buttons, first in Tab order, announced, reachable over a dialog.
- **Sections**: fold with ← →, move with a menu item, not only a drag. **Events**: date by typing, not only a grid.
- **Soundboard**: `ui::grid`, Enter plays; no global single keys.

## 11. Decided (2026-12-23)

1. **Enter on a GIF** puts it in the message, as a click does. ⌘Enter sends it at once.
2. **Jump letters**: yes, after the gaps (slice 7).
3. **Text size**: yes, five steps from 90 to 150 % (slice 8).
4. **Own keys**: later, once the table exists.
5. **Smart keys** (section 7): yes.
6. **Shortcuts page, key sheet, Learn YAPP and the hint**: yes to all, as in slice 6.

## Sources

[Slack's keys](https://slack.com/help/articles/201374536-Slack-keyboard-shortcuts) ·
[Linear](https://linear.app/now/invisible-details) ·
[Superhuman](https://help.superhuman.com/hc/en-us/articles/45191759067411-Speed-Up-With-Shortcuts) ·
[VS Code](https://code.visualstudio.com/docs/configure/accessibility/accessibility) ·
[W3C on keyboard interfaces](https://www.w3.org/WAI/ARIA/apg/practices/keyboard-interface/) ·
[WCAG 2.1.4](https://www.w3.org/WAI/WCAG21/Understanding/character-key-shortcuts.html)
