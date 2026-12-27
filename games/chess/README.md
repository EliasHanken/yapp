# Chess: the page

The board of YAPP's own chess (`docs/plans/2026-12-26-chess.md`). It only draws and asks: the bot
(`crates/official-bots/src/chess`) has the board, the clocks and the rules, and the page believes it.

- `state.js`: what the page knows and what it may ask for. No drawing, so it's tested on its own
  (`crates/official-bots/tests/chess_page.mjs`).
- `words.js`: every sentence, and a move in words.
- `board.js`: the board and its pieces, by mouse, by finger and by keyboard.
- `page.js`: puts it together with `yapp`.
- `style.css`: YAPP's colours and measures. It fills whatever room it's given, so it can stand in a window of
  its own or beside the chat.

The pieces are our own drawings.

Try it without a server, in two tabs: `node scripts/chess-trial.mjs`.
