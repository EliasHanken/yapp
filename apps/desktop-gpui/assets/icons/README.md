# Icons

From [Lucide](https://lucide.dev) (`lucide-static` 1.91.0), ISC licence; the icons
derived from Feather are MIT. Both are allowed by ADR-0001. The full licence text is in
`LICENSE` beside this file; it goes into the third-party notices when we package the app.

To add one: copy `icons/<name>.svg` from the `lucide-static` package here and list it in
`src/icons.rs`. Only icons the app uses are kept.

`gif.svg` is our own (Lucide has no GIF icon): the letters GIF, drawn as strokes. Drawn on Lucide's grid: 24 units, stroke 2, round caps and joins.
