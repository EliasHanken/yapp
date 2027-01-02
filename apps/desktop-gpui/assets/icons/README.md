# Icons

From [Lucide](https://lucide.dev) (`lucide-static` 1.91.0), ISC licence; the icons
derived from Feather are MIT. Both are allowed by ADR-0001. The full licence text is in
`LICENSE` beside this file; `crates/licences/by-hand.toml` names it, so that it goes along with
the app.

To add one: copy `icons/<name>.svg` from the `lucide-static` package here and list it in
`src/icons.rs`. Only icons the app uses are kept.

`gif.svg` is our own (Lucide has no GIF icon): the letters GIF, drawn as strokes. Drawn on Lucide's grid: 24 units, stroke 2, round caps and joins.
`terminal-window.svg` is our own too, drawn the same way.
`play.svg`, `pause.svg` and `square.svg` (stop) are our own too, on the same grid: a triangle, two
bars and a square.
`video-solid.svg`, `screen-share-solid.svg` and `terminal-window-solid.svg` are ours, made from the
icons without `-solid`: filled, for what you're sending now.

`talk-aside.svg` is our own, on the same grid: a head in profile and one arc of sound, for talking
aside to someone in a call. Headphones are for Deafen alone.

`bolt.svg` and `stack.svg` are our own, on the same grid: what's fast, and what goes deep.

`map-pin.svg`, `house.svg`, `car.svg`, `utensils.svg`, `gamepad.svg`, `trophy.svg`, `book-open.svg`, `banknote.svg` and
`star.svg` are our own, on the same grid: what a bot may put on a panel's row. So are `wrench.svg`, `box.svg`, and
`circle-help.svg` for a value that nobody knows yet.

`move.svg` and `layout-grid.svg` are drawn by hand too, in Lucide's style; so are
`git-pull-request.svg`, `circle-dot.svg`, `workflow.svg`, `list-tree.svg`, `arrow-up.svg`, `music.svg`, `maximize.svg` and `minimize.svg`, after Lucide's
icons of those names (no package at hand); replace them with the package's at the next
update. `panel-top-close.svg` and `panel-top-open.svg` are Lucide's own, from the older 1.49.0:
replace them then too.

The marks of a page's text (`strikethrough.svg`, `heading-1.svg` to `heading-3.svg`, `list*.svg`,
`text-quote.svg`, `square-code.svg`, `table.svg`, `minus.svg`, `image.svg`, `scissors.svg`,
`clipboard-paste.svg` and `type.svg`) are Lucide's own from 1.70.0.

## Why Lucide

Chosen again on 2026-12-14 after comparing Lucide, Tabler (`@tabler/icons` 3.58.0, MIT)
and Phosphor (`@phosphor-icons/core` 2.1.1, MIT) in the running app, side by side on a
1080p screen. Tabler was a close second (a little crisper at 16 px); Phosphor read too
light at 16 px.

Switching sets is quick: every icon is named by its role in `src/icons.rs`, so a switch
is new SVGs here, the file names in `src/icons.rs`, and this folder's `LICENSE`. Commit
87832ac did exactly that for Tabler (reverted in the next commit) and is a template.
`examples/icon_sheet.rs` draws candidate styles side by side before you choose.
