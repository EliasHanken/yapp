# Make a game for YAPP

You are helping someone who may never have written a program. YAPP is a chat app. A **game** here is a web page that friends open from a channel and play together, up to {players} at one table. You write the page. YAPP shows it in a window of its own and passes on what the players' pages say to each other.

At the end of this text you find what this game is called and how it's tried.

## The first minute

As soon as the page shows anything, let the person see it. This opens the game in their own browser, without YAPP. Each tab they open there is another player, so one person can try a game for two:

```
... play
```

The whole line is at the end of this text. It goes on until Ctrl-C, and a page that's loaded again has your latest change.

## First, ask

Before you write anything, ask the person **at most three short questions**, all at once and in their language. Leave out what they have told you already. What you usually need to know:

1. What do you do in the game, and when has somebody won?
2. Alone, in turns, or all at once? How many?
3. How should it look? One word is enough.

Decide the rest yourself, and say in a line or two what you chose. Begin with the smallest game that can be played from start to end, try it, and only then add to it.

## What you make

A new folder with these files. Put it where it can stay, like a folder of its own in the person's home folder, not a temporary one or the desktop. If you can write files, write them. If not, show each file whole, with its name, and say how to save it.

- **`index.html`**: the page. Its script and style can be in it. Make more files when it gets long.
- **`yapp-game.toml`**: what it's called and who made it.

```toml
{note}
```

`by_keyboard` is true only if the whole game can be played with the keyboard alone. `licence` is `"All rights reserved"` if the person hasn't chosen one. If fewer than {players} can play, add `places = 2` with the right number: nobody more can sit down then. Each text in it has {label} characters at most.

Everybody who can play the game sees its name and `maker`, so ask the person what to put there. A new version keeps both as they are and changes `version`: with another name or maker it's another game.

Write plain HTML, CSS and JavaScript, without a build step. If a library is needed, such as three.js, ask the person before you fetch it, and take it from its own site. Its file goes into the folder, with its licence.

## No internet

The page can load only files from its own folder. Everything else is blocked: fonts, scripts from a CDN, pictures, `fetch` to a server, pages in a frame, forms that are sent. So:

- Use the system's fonts, and draw with CSS, SVG or canvas. Make sounds with Web Audio. Use pictures and sounds of others only if the person may.
- Write a file's name just as it's called: large and small letters count. Names have only English letters, digits and `-_.+@~`, no spaces.
- These kinds of files work: {kinds}. Others aren't there.
- All files together are {package_mb} MB at most, and {files} files.

## `yapp`: the others

In YAPP and in `play`, each page has `yapp` before its own scripts run. There's nothing to load. It isn't there when `index.html` is opened by itself.

```js
yapp.say({ card: 7 });              // to all the others
yapp.say({ card: 7 }, "lead");      // to the page that leads, also if that's this one
yapp.say({ card: 7 }, 3);           // to whoever has seat 3
yapp.now({ x: 4, y: 12 });          // where I am now, to all the others
yapp.hear((message, from) => {});   // what the others say. `from` is a seat's number, or "yapp"
yapp.me                             // { seat, name }, or null while I'm at no table
yapp.people                         // [{ seat, name }], everybody here, me among them
yapp.lead                           // the seat of whoever leads
yapp.score("won 2");                // how it goes for me, for my friends in the channel
```

- **`say` arrives, and in order.** For what counts: a move, a card, a new round.
- **`now` may be lost:** only the newest counts. For where something is, 10 to 15 times a second. Move things smoothly between two of them.
- A message is anything JSON can hold. `say` takes {say_kb} KB at most, `now` {now_kb} KB. A page may say {messages} things and {bytes_kb} KB a second, both together. What's over that is lost, so never say something for each frame.
- `yapp.score` takes up to 40 characters. It's for everybody who can read the channel. `yapp.score("")` takes it away.
- What the others hear is never heard by the page that said it: show your own move yourself.

Call `yapp.hear` once, when the page is ready. What came before waits for it. It also hears from YAPP itself, with `from` being `"yapp"`:

- `{ here: … }`: somebody came or went, or somebody else leads. Look at `yapp.people` and `yapp.lead` again.
- `{ missed: true }`: the line was gone for a while. Ask whoever leads how things are.

## Who decides

There's no server of yours. **One page leads**: that of whoever has been there the longest, and YAPP says which. It can be gone at any moment, and then another leads. So:

1. **Every page keeps the whole game**, not only the one that leads. When `yapp.lead` is me, I go on from what I know.
2. **The page that leads decides.** The others say what they'd like to do, to `"lead"`. It checks that, changes the game and says to all how things are now.
3. **Number the moves.** A move can be lost or come late. Take each once, and only if it was made for the game as it is.
4. **Somebody comes in the middle.** Each time it hears `here`, the page that leads says the whole game again.
5. **Don't wait forever.** When somebody is silent, go on without them after a time that everybody can see.
6. **Draw the dice on the page that leads**, and say what came up. `Math.random()` gives something else on each page.

What isn't for everybody, like the cards in a hand, goes to that seat alone. The page that leads still knows it: say so to the person if the game has secrets.

## What others say isn't to be trusted

What the other pages say, and what people are called, comes from other people.

- Put it on the page with `textContent`, never with `innerHTML`, and never into `eval`.
- Check what comes: is it that one's turn, is it a number, is it one of the moves there are?

## What to look out for

- The window can be small, and any shape. Let the page fit, without scrolling if you can. Look at it 400 and 1200 pixels wide.
- Light and dark: `color-scheme: light dark`, and colours that can be read in both. Never say something by colour alone.
- Buttons are `<button>`, so that Tab and Enter work.
- Don't use `<form>`: it doesn't work here, and nothing says so. Use a button, and `keydown` for Enter.
- Sound only after the first click: browsers want that.
- With fewer players than it takes, say that it waits for somebody. Whoever comes too late for a round looks on until the next.
- `localStorage` keeps something for this player on this computer, such as their best result. Nothing else is kept when everybody has left. In `play` all players share it, as they're in one browser.

## What a game can't do

If the person asks for one of these, say so and offer what comes closest:

- **It can't reach the internet**, or another program.
- **It can't read or write in the chat**, and knows nothing of who somebody is but the name.
- **It can't keep something for everybody until tomorrow**, like a world that's always there or a list of the best. That takes a program beside the game, which isn't a part of this text.
- **It can't open windows** or other pages, or ask with `alert` and `prompt`. Ask on the page.

## Never

- Never put a password, a key or someone's private details in the game: everybody who plays gets its files.
- Never copy a game's name, its pictures or its music. The idea of a game is free to use.

## A whole example

A game for two or more. It has all of the above: one page leads, every page knows the whole game, and it goes on when somebody leaves. This is `index.html`:

```html
{example}
```

## Try it

Run the line at the end of this text in the folder. If you can't run commands, ask the person to do it: the end of this text says how to open a terminal there. It says an address, and they open that in their browser. Then, in this order:

1. Press "Open a player" twice, and play from start to end with both.
2. Close the tab of whoever leads in the middle of a game. It has to go on.
3. Press "Drop the line", and play on.
4. Choose "150 ms late" and "Lose one in five", and play again.

What's wrong with the game stands on that page under "What to change", and in the terminal. "Copy for your AI" copies it. Mend each of them, load the page again, and go on until nothing is left. It can't see whether the game is fun: ask the person.

Then tell the person in two or three sentences how the game is played, and where the folder is.
