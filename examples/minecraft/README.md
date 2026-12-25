# Minecraft

**The game server it shows is a pretend one, and the buttons really do what they say.** Before you
point a copy at a real server, read [What to watch](#what-to-watch).

A game server on a tab: who plays, how full its memory is, when it was last backed up, and the end
of its log, which follows what the game writes every few seconds. When it goes down, the bot says
why in one sentence, and the line that shows it is marked in the log. An admin
presses, it's back, and the page tells what happened. In the chat it says two things: that it's down,
why, and what else it looked at, with a button to say "I'm on it"; and that it's back, with what
happened when.

It isn't Minecraft and it isn't from its makers: it's a small bot that works for any game server.

| File | What's in it |
|---|---|
| `minecraft.toml` | Which machine, and who may press |
| `src/lib.rs` | How to read the game's log: these words mean that, and this helps |
| `src/page.rs` | What the panel shows |
| [`machine`](../machine/README.md) | Asks the machine, says the news, decides who may press. A copy of this bot gets its own |

## See it at work

```sh
scripts/showcase.sh                          # Northside, #server-room, the Server tab
scripts/showcase.sh break northside memory   # it runs out of memory, and somebody has to press
```

## Run it

```sh
cd examples/minecraft
yapp-cli app install "<your community>"      # writes .yapp/bot-token
YAPP_SERVER=https://… YAPP_BOT_TOKEN_FILE=.yapp/bot-token cargo run
```

Then, in a channel only the right people can read: Details, Panels, Add a panel, **Server**.

## What to watch

- **Who may press is the list `admins` in `minecraft.toml`.** Everyone in the channel sees the
  buttons. The bot looks at who pressed and tells the others no. It isn't told who is an admin in
  YAPP: when somebody stops being one, take them off the list.
- **One press is enough**, nobody is asked for a second yes. Keep what can't be undone off the
  machine's list.
- **The machine has the last word.** Its own program does only what's on its list
  ([how to write one](../machine/README.md#ask-your-own-machine)).
- **A log has things in it that aren't for everybody.** `logs` in `minecraft.toml` names what can be followed
  on the panel. At first only people who may manage channels see it; one of them can right-click it
  and let everyone there watch. The bot hides the passwords and addresses it recognises and will miss
  some, so use a private channel. For a page without a log, leave `logs` out.

## Make it yours

[Copy it](../README.md#make-one-yours) and tell your AI what to change: "it's a Valheim server, here
is the end of its log from when it crashed", "show how long everybody has played this week", "add a
button that saves the world".
