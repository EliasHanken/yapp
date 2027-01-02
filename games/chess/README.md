# Chess: the page

The board of YAPP's own chess (`docs/plans/2026-12-26-chess.md`). It only draws and asks: the bot
(`crates/official-bots/src/chess`) has the board, the clocks and the rules, and the page believes it.

- `state.js`: what the page knows and what it may ask for. No drawing, so it's tested on its own
  (`crates/official-bots/tests/chess_page.mjs`).
- `settings.js`: what the reader can choose, and its page. The bot keeps it.
- `premoves.js`: where a piece could go some day, for a move made while the other thinks.
- `words.js`: every sentence, and a move in words.
- `places.js`: which button stood where a moment ago, so that no click lands on the next one.
- `board.js`: the board and its pieces, by mouse, by finger and by keyboard.
- `grain.js`: the wood of the board Warm, drawn once.
- `page.js`: puts it together with `yapp`.
- `style.css`: YAPP's colours and measures. It fills whatever room it's given, so it can stand in a window of
  its own or beside the chat.

**Names:** the bot knows seats and numbers, and calls everybody "Guest 3". YAPP tells this page who sits where, as it
comes with the server. Nothing the page says may have a name in it (`State.named`, and the check in `chess_page.mjs`).

The pieces are our own drawings.

The page comes with the server: `crates/official-bots/src/chess/page.rs` names each file here, and a test says so when one
is missing there.

Try it without a server, in two windows: `node scripts/chess-trial.mjs`. With a chess engine the five computers can be
played too (`scripts/build-chess-engine.sh`, and the script says how). To see a premove played alone, make it and let
the terminal move for the other: a premove is taken back as soon as its page loses the keys.
