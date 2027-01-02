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

Two things you have to delete yourself, as the numbers of people it was told to forget can still be
in them: `factory.json.broken`, where the program puts a file it can't use, and `factory.json` too
once you've removed the app from your community, as the program hears nothing from then on.

It needs Python 3, and nothing else.

## Run it

1. Copy this folder to a place of your own, such as `lamps` in your home folder. The rest happens in
   that copy.
2. In YAPP, in a community you run: **Apps, Make your own, A panel**. Give it a name and press **Make it**.
   Then look it up under **Settings, Developer**: below its name is its id, such as `ada.lamps`. Put that id
   after `app =` in `page/yapp-game.toml`, in your copy.
3. Whoever runs the server adds the game from your copy, and with it lets that app's program in
   ([how](../../docs/self-hosting.md)):

   ```sh
   yapp-server admin games add ~/lamps/page
   ```

4. In YAPP again, on the app's card under **Apps**: tick **Run Lamp Factory, and hear what people do
   in it**. Without that the game's program isn't let in to its tables.
5. Back on the page you made it on, start it: choose your folder, or paste the line it shows into a terminal
   in that folder. After that first time `yapp-panel run` in the folder is enough. It keeps both
   programs going, and says what's wrong if something is.

## Make it yours

Tell your AI, in your copy, what to change: "bake buns instead of lamps", "a third thing to
buy", "start the list anew each Monday".

You may use it under the MIT licence or Apache 2.0, whichever you like.
