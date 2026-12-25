# Examples to copy

Small bots, and a game, each in a folder of its own. Copy the one that's closest to what you
want, and tell your AI what to change. They use only what everyone has: the bot SDK
([`crates/yapp-bot`](../crates/yapp-bot)) and plain web pages.

| Folder | What it does | Copy it for |
|---|---|---|
| [`tour`](tour) | A list of things to try, ticked when done | A welcome, a checklist, a packing list |
| [`mission-control`](mission-control) | A crew launches a pretend rocket | Something live that people do together |
| [`workshop`](workshop) | A pretend printer, lamps, a door, a heater | Things you can switch |
| [`build-line`](build-line) | Pretend builds, what's red, who fixes it | Work that sometimes needs a person |
| [`front-desk`](front-desk) | What people need, and who's on it | A list that people share |
| [`server-watch`](server-watch) | How a server or a website is, in one message | Keeping an eye on something real |
| [`demo-bot`](demo-bot) | Dice, reminders and a daily standup | Commands ([the guide](../docs/guides/first-bot.md)) |
| [`lantern`](lantern) | A word game with a new word every day | A web game |

See them all at work, with people in them:

```sh
scripts/showcase.sh
```

What to tell your AI: *"Read examples/README.md and copy examples/front-desk into a folder of my
own. I want a list of who waters which plant."* It finds the rest: each folder has a README that
says which file is for what, and how to run it.
