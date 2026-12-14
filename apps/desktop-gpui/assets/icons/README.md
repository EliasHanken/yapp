# Icons

From [Tabler Icons](https://tabler.io/icons) (`@tabler/icons` 3.58.0), MIT licence, which
ADR-0001 allows. The licence text is in `LICENSE` beside this file; it goes into the
third-party notices when we package the app. Outline icons, stroke 2, except
`bookmark-filled` (from the filled set) for a saved message.

To add one: copy `icons/outline/<name>.svg` (or `icons/filled/<name>.svg`, saved as
`<name>-filled.svg`) from the `@tabler/icons` package here and list it in `src/icons.rs`.
Only icons the app uses are kept.

To compare styles before a change, `examples/icon_sheet.rs` draws icons side by side the
way the app does.
