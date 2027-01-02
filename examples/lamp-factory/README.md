# Lamp Factory

A small game where you press a lamp to light it, and a list of who lit the most beside the chat.

It shows how to make **a game that remembers**: what you did is there again on your other
computer. A page alone can't do that, and nobody could believe what it says. So the game has a
program of its own, which runs on your computer and counts.

| File | What's in it |
|---|---|
| `game.py` | The game's own program. It counts the presses, no faster than hands can. |
| `panel.py` | The list of the ten best, on a tab beside a channel's chat. |
| `factory.py` | What both of them keep: one file, `factory.json`, in this folder. |
| `panel.toml` | How the two are started. One helper, `yapp-panel`, keeps both. |
| `page` | What you see: a web page, and `yapp-game.toml` with its name and licence. |

**Who plays, it isn't told.** It gets a number for somebody who says yes to being known, and
writes that number on the panel, where YAPP puts the name. A guest has no number, so what they
did goes when they get up. When somebody takes their yes back, the program is told to forget the
number, and does.

It needs Python 3, and nothing else.

## Run it

1. In YAPP, in a community you run: **Apps, Make your own, A panel**. That gives you one line for
   a terminal, which makes a folder with a `panel.toml` in it. Copy the files of this folder
   there, over that one.
2. Whoever runs the server adds the game, and lets its program in
   ([how](../../docs/self-hosting.md)). In `page/yapp-game.toml`, `app` has to be the id of the
   app you made in step 1:

   ```sh
   yapp-server admin games add examples/lamp-factory/page
   ```

3. In YAPP again, on the app's card under **Apps**: tick **Run Lamp Factory, and hear what people do
   in it**. Without that the game's program isn't let in to its tables.
4. Start the helper in your folder with `yapp-panel run`. It keeps both programs going, and says
   what's wrong if something is.

## Make it yours

Copy the folder and tell your AI what to change: "bake buns instead of lamps", "a third thing to
buy", "start the list anew each Monday".

You may use it under the MIT licence or Apache 2.0, whichever you like.
