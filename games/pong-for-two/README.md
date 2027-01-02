# Pong for two: a game without a program

Two people play, up to 14 more watch, and nobody runs anything for it: the pages talk to each other at YAPP's table.
It's here to be played and to be copied.

- `rules.js`: the ball, the points and who wins. Nothing in it knows of YAPP.
- `table.js`: who plays, who watches, and whose page runs the ball. **This is the part to copy.**
- `words.js`: every sentence and button. `page.js` draws and takes keys and the mouse. `style.css` has YAPP's colours.
- `yapp-game.toml`: what the server is told of it ([self-hosting](../../docs/self-hosting.md)).

**How it stays one game.** One page leads: it runs the ball and says with `yapp.now` how the whole game stands.

1. **Every page keeps the whole game,** watchers too. When the leader goes, the next in line goes on from there.
2. **Each time YAPP says who is here, every page says how it is** (`{me: …}`). It's true however often it's said, so nothing
   is lost if a leader goes before they answered.
3. **A page that isn't seen stands still,** so the first one in line *that is on a screen* leads.
4. **Who says nothing for 1.5 seconds is away,** and the ball waits. YAPP itself needs up to 20 seconds to notice a dead line.
5. **A place belongs to a page's own number, not to a seat:** seats change after a long absence.
6. **What others send is checked before it's used** (`gameIn`, `meIn`): one page with a fault would stop everybody's picture.

Whoever leads is believed, so this is for friends. A game where nobody may cheat needs a program.

Its tests need no server: `node crates/web-game/tests/pong_page.mjs`.
