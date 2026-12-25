# Harbor

**The machine it shows is a pretend one, and the buttons really do what they say.** Before you point
a copy at a real one, read [What to watch](#what-to-watch).

A rented server on a tab: how busy it is, what runs on it, a restart for each program, a new version
for the shop, and the end of each program's log on a tab of its own. When something goes wrong, the
bot reads that program's log and says why in one sentence, with the line that shows it, which is
marked in the log too. If it was the new version, the button says "Go back". In the
chat it says two things: what isn't well and why, with a button to say "I'm on it", and that it's
back.

| File | What's in it |
|---|---|
| `harbor.toml` | Which machine, which programs, and who may press |
| `src/lib.rs` | How to read the logs: these words mean that, and this helps |
| `src/page.rs` | What the panel shows |
| [`machine`](../machine/README.md) | Asks the machine, says the news, decides who may press. A copy of this bot gets its own |

## See it at work

```sh
scripts/showcase.sh                           # Northside, #harbor, the Machine tab
scripts/showcase.sh break northside deploy    # a new version goes live, and orders fail
scripts/showcase.sh break northside letters   # something a restart can't mend
```

## Run it

```sh
cd examples/harbor
yapp-cli app install "<your community>"      # writes .yapp/bot-token
YAPP_SERVER=https://… YAPP_BOT_TOKEN_FILE=.yapp/bot-token cargo run
```

Then, in a channel only the right people can read: Details, Panels, Add a panel, **Machine**.

## What to watch

- **Who may press is the list `admins` in `harbor.toml`.** Everyone in the channel sees the buttons.
  The bot looks at who pressed and tells the others no. It isn't told who is an admin in YAPP: when
  somebody stops being one, take them off the list.
- **One press is enough**, nobody is asked for a second yes. A deploy goes live for everyone who uses
  your server, so have a way back before you put it on the machine's list.
- **The machine has the last word.** Its own program does only what's on its list
  ([how to write one](../machine/README.md#ask-your-own-machine)).
- **A log has things in it that aren't for everybody.** `logs` in `harbor.toml` names what can be followed
  on the panel. At first only people who may manage channels see it; one of them can right-click it
  and let everyone there watch. The bot hides the passwords and addresses it recognises and will miss
  some, so use a private channel. For a page without logs, leave `logs` out.

## Make it yours

[Copy it](../README.md#make-one-yours) and tell your AI what to change: "these are the containers on
my server, here is what `docker ps` says", "say it too when the disk is over 90 %", "only show the
website and its database".
