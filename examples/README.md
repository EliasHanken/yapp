# Examples to copy

Small bots, and a game, each in a folder of its own. Make a copy of the one that's closest to what
you want, and tell your AI what to change. They use only what everyone has: the bot SDK
([`crates/yapp-bot`](../crates/yapp-bot)) and plain web pages.

| Folder | What it does | Copy it for |
|---|---|---|
| [`tour`](tour) | A list of things to try, ticked when done | A welcome, a checklist, a packing list |
| [`music`](music) | Songs and radio in a voice room | Sound in a call: music, jingles, a notice |
| [`mission-control`](mission-control) | A crew launches a pretend rocket | Something live that people do together |
| [`workshop`](workshop) | A pretend printer, lamps, a door, a heater | Things you can switch |
| [`build-line`](build-line) | Pretend builds, what's red, who fixes it | Work that sometimes needs a person |
| [`front-desk`](front-desk) | What people need, and who's on it | A list that people share |
| [`server-watch`](server-watch) | How a server or a website is, in one message | Keeping an eye on something real |
| [`minecraft`](minecraft) | A game server: who plays, why it went down, and what brings it back | A game or a program of yours |
| [`harbor`](harbor) | A rented server: what runs on it, restarts, new versions | Several programs on one machine |
| [`machine`](machine) | Not a bot: asks a machine how it is, reads its logs, restarts things | Bots for a machine of yours |
| [`demo-bot`](demo-bot) | Dice, reminders and a daily standup | Commands ([the guide](../docs/guides/first-bot.md)) |
| [`bots`](bots) | Bots that answer, each one small Python file: whose plants need water | A question people ask often. Made in the app: Apps, Make your own |
| [`lantern`](lantern) | A word game with a new word every day | A web game |
| [`lamp-factory`](lamp-factory) | A game that remembers what you did, and a list of the ten best | A web game with a program of its own, and its panel |
| [`last-match`](last-match) | A game for two or more, in one small page: one page leads, and it goes on when somebody leaves | A game that friends play together |

See them all at work, with people in them:

```sh
scripts/showcase.sh
```

## Make one yours

```sh
examples/copy.sh front-desk ~/bots/plants ada
```

The copy is called `plants`, builds without this repository around it, and has the id
`ada.plants`. "ada" is your username on the server: an id is taken only once there, and unless you
run the server yours has to start with your name. The bot's own README says how to run it.
[`music`](music) runs only from this repository for now: make a copy of the whole repository and
change it in there.

Then tell your AI, in that folder: *"Read README.md. I want a list of who waters which plant."*

One rule for your buttons: **a button says how things should be, not that they should change.**
People press twice, and two people press at once. "Turn on" and "Turn off" are two buttons with two
ids, and "Turn on" pressed twice leaves it on. One button that flips would turn it off again.
