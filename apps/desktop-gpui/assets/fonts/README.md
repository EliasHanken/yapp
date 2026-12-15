# Fonts

## Twemoji Mozilla (country flags on Windows)

`Twemoji.Mozilla.ttf` is Mozilla's colour font of [Twemoji](https://github.com/twitter/twemoji)
14.0.1, release 0.7.0 of [mozilla/twemoji-colr](https://github.com/mozilla/twemoji-colr),
unchanged:

- URL: https://github.com/mozilla/twemoji-colr/releases/download/v0.7.0/Twemoji.Mozilla.ttf
  (tag `v0.7.0`, commit `c0460fdb2654dee584e75c4913bfa9fd2f873338`)
- SHA-256: `6d90152ee0d29e82fe2a87793af5aa4b7ad13e6538360889e141e81ed299ee8e`
  (taken on download, 2026-12-15; GitHub publishes no digest for this 2022 asset)
- Size: 1,474,284 bytes. Built into the Windows app only.

Check a copy with `shasum -a 256 Twemoji.Mozilla.ttf`.

**Why**: Windows' emoji font has no country flags, so 🇳🇴 showed as the letters "NO".
On Windows the app lays out flag sequences in this font and nothing else
(`src/flags.rs`). It is COLR version 0, the colour format GPUI draws on Windows.

**Licence**: the artwork is Twemoji's, © Twitter, Inc and other contributors, under
[CC-BY-4.0](https://creativecommons.org/licenses/by/4.0/) (text in
[`LICENSES/CC-BY-4.0.txt`](../../../../LICENSES/CC-BY-4.0.txt)); Mozilla's build code is
Apache-2.0. Upstream's notice is `LICENSE.md` beside this file; it goes into the
third-party notices when we package the app. Allowed for bundled artwork by ADR-0001's
amendment of 2026-12-15.

**Smaller later**: the font holds all of Twemoji; we use its flags. A subset with only
U+1F1E6–1F1FF, U+1F3F4 and the tags U+E0020–E007F (fontTools' `pyftsubset`, as TalkJS
does for its "Twemoji Country Flags") would be a fraction of the 1.4 MB (not measured:
fontTools isn't installed here). Then the README records the subset command next to the
source's checksum.
