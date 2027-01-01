# Hover surfaces

A hover surface is anything that appears because the pointer is over something: a
message's toolbar, a tile's star, a row's buttons. Each one follows these rules, so the
pointer never chases a control that runs away.

1. **It stays while the pointer is on it,** not only while the pointer is on what it
   belongs to. A surface that reaches outside its owner's bounds (the message toolbar
   sits half above its row) keeps itself shown with its own hover, and doesn't rely on
   the owner's hover alone.
2. **It blocks what's beneath it.** It occludes (`.occlude()`), so the element under it,
   such as the message above, doesn't light up or show its own surface while the
   pointer is on this one.
3. **Its owner stays lit while the pointer is on it,** so it's always clear what the
   surface acts on.
4. **A pending action holds it open:** an open menu that came from it. (A delete asks in
   the confirm dialog, which sits over everything.)
5. **Where it can, it lives inside its owner's bounds.** Overlapping a neighbour is
   allowed (it keeps rows compact) only together with rules 1 to 3.
6. **The hit area is at least the size of what you see,** and small handles get a band
   wider than their visible mark (the call stage's resize edge is 10 px tall for a 4 px
   bar).
7. **A hidden surface isn't drawn at all.** An invisible element still has a hit area in
   GPUI, and one that blocks the mouse leaves a dead zone. Draw it only while it's shown.
8. **It never steals the scroll wheel.** Block hover with `.block_mouse_except_scroll()`,
   not `.occlude()`, over anything that scrolls.

In code:
- Keep the "is the pointer on it" state on the view: `Shell::hovered_row` for the
  owner, `Shell::over_toolbar` for the surface.
- Decide visibility in a small pure function with a test, for example
  `message_actions::toolbar_shown`.
- Clear that state when the surface can vanish without a "pointer left" event: starting
  an edit, or switching channels.

## The keyboard's row (#238)

A message list can be walked by keyboard, and the row it's on is treated like the
hovered one:

- ⇧Tab in a composer (or "Go to the messages" in ⇧⌘J) puts the keyboard on its list's
  newest row, or back on the row it was on. ↑ ↓ Home End move; ↑ at the top loads older
  messages. Escape goes back to the composer; Tab and ⇧Tab move focus as anywhere.
- That row shows its bar and is lit; while it does, the row under a resting pointer
  doesn't show its own too (one bar, the one the keys act on). The pointer on a bar
  still wins. A click on a row hands the keys back to the pointer.
- The bar's keys act on it (E R T S P, Backspace; T, the thread, has a key but no button,
  since Reply asks where the reply goes), and Enter opens its thread, ⌘E edits
  it, M opens More, ⌘C copies its words when no text is selected.
- Focus stays on the list; the row is the list's active descendant, so a screen reader
  reads it as the focused item. The list describes its keys.
- A row that goes (deleted) leaves the keyboard on its neighbour.
- ⇧Tab goes to the list only from a composer, and moves focus back where there's no
  list to go to.
- Keys act only while the list itself has focus: in a box inside it (an edit) they're
  handed back and type.

Not yet covered: a short grace period before hiding, for a pointer crossing a gap on its
way to the surface. Add it if a gap appears between an owner and its surface.
