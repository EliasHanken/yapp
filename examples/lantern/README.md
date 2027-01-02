# Lantern

A word game: guess a word of five letters in six tries. There's a new word every day, the same
one for everybody, and as many as you like for practice.

It shows how to make **a web game for YAPP**: plain pages, no libraries, nothing from the
internet.

| File | What's in it |
|---|---|
| `words.js` | The words. |
| `rules.js` | The rules, and what's remembered between visits. |
| `game.js`, `index.html`, `style.css` | What you see. |
| `yapp-game.toml` | Its name, its maker and its licence, for whoever runs the server. |

At the end of a day's word it gives you a line for your channel, such as `/daily Lantern 12 3/6`.
YAPP's Game night bot takes it and keeps the score. The game itself can't write to anybody.

It also says how it goes, `yapp.score("4 of 6 tries")`, and YAPP shows that to your friends over the
chat you play in.

Open `index.html` in a browser to try it, or run `yapp-panel play` in this folder: then it has `yapp` as in
YAPP, and each tab is another player. Whoever runs a server adds it with
`yapp-server admin games add examples/lantern` ([how](../../docs/self-hosting.md)).

## Make it yours

[Copy it](../README.md#make-one-yours) and tell your AI what to change: "use bird names", "six
letters instead of five", "make it look like our club".
