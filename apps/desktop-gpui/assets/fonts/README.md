# Fonts

## Twemoji Mozilla (country flags on Windows)

`TwemojiFlags.ttf` holds only the flags of Mozilla's colour font of
[Twemoji](https://github.com/twitter/twemoji) 14.0.1, release 0.7.0 of
[mozilla/twemoji-colr](https://github.com/mozilla/twemoji-colr):

- Source: https://github.com/mozilla/twemoji-colr/releases/download/v0.7.0/Twemoji.Mozilla.ttf
  (tag `v0.7.0`, commit `c0460fdb2654dee584e75c4913bfa9fd2f873338`), SHA-256
  `6d90152ee0d29e82fe2a87793af5aa4b7ad13e6538360889e141e81ed299ee8e` (taken on download,
  2026-12-15; GitHub publishes no digest for this 2022 asset), 1,474,284 bytes.
- Cut with fontTools 4.60.2 (2026-12-16), keeping the regional indicators, the black
  flag and the tag characters, the `ccmp` ligatures that make them flags, and the COLR v0
  colour layers:

  ```sh
  pyftsubset Twemoji.Mozilla.ttf --unicodes='U+1F1E6-1F1FF,U+1F3F4,U+E0020-E007F' \
    --layout-features='*' --name-IDs='*' --name-languages='*' --notdef-outline \
    --output-file=TwemojiFlags.ttf
  ```

- That cut: SHA-256 `623faac86ddead82294f75fa31f663787d852b787f65fbb208237738a211fadf`,
  182,980 bytes (88% smaller), 261 flag ligatures, family name still "Twemoji Mozilla".
- Then stand-ins for England, Scotland and Wales (#98), with fontTools 4.69.1
  (2026-12-16). DirectWrite doesn't join a black flag and its tag characters into the
  font's flag, so the app lays those three out with Private Use Area stand-ins
  (`for_shaping` in `src/flags.rs`): U+F0000 maps to the black flag's glyph and U+F0020
  to U+F007F to the tags' glyphs, so the font's own ligatures make the flag from them.
  The tags' glyphs, which draw nothing, also get no advance, so a tag left unjoined takes
  no room:

  ```python
  from fontTools.ttLib import TTFont
  f = TTFont("TwemojiFlags.ttf")
  for t in f["cmap"].tables:
      t.cmap[0xF0000] = t.cmap[0x1F3F4]
      for cp in range(0xE0020, 0xE0080):
          if cp in t.cmap:
              t.cmap[cp + 0x10000] = t.cmap[cp]
  for cp in range(0xE0020, 0xE0080):
      glyph = f.getBestCmap().get(cp)
      if glyph:
          f["hmtx"][glyph] = (0, 0)
  f.save("TwemojiFlags.ttf")
  ```

- Result: SHA-256 `fb51e5fda227983654a59a04230f03e8988cf039f94840562c83c99b8d403fee`,
  183,164 bytes, family name still "Twemoji Mozilla". Built into the Windows app only;
  its tests shape it on every platform.

Check a copy with `shasum -a 256 TwemojiFlags.ttf`.

**Why**: Windows' emoji font has no country flags, so 🇳🇴 showed as the letters "NO".
On Windows the app lays out flag sequences in this font and nothing else
(`src/flags.rs`). It has no flags newer than Twemoji 14, so the pickers there leave out
Sark (Unicode 16, `NEWEST_FLAG` in `crates/client-core/src/emoji.rs`). It is COLR version 0, the colour format GPUI draws on Windows.

**Licence**: the artwork is Twemoji's (cut and changed here as described above), © Twitter, Inc and other contributors, under
[CC-BY-4.0](https://creativecommons.org/licenses/by/4.0/) (text in
[`LICENSES/CC-BY-4.0.txt`](../../../../LICENSES/CC-BY-4.0.txt)); Mozilla's build code is
Apache-2.0. Upstream's notice is `LICENSE.md` beside this file; `crates/licences/by-hand.toml`
names it, so that it goes along with the app. Allowed for bundled artwork by ADR-0001's
amendment of 2026-12-15.
