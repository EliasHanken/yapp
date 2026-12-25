# Mission control

A pretend rocket on a panel. The crew says Go or No-go, each for their own station, somebody
starts the count, and everyone in the channel watches the same flight: height, speed and fuel
move, stages fall away, and it lands or it doesn't.

It shows how to make **something live that people do together**.

| File | What's in it |
|---|---|
| `src/flight.rs` | The rules: stations, the count, how it flies. Nothing of YAPP in it. |
| `src/page.rs` | What the panel shows for a flight. |
| `src/lib.rs` | The buttons, the clock, and what's kept between flights. |

## Run it

```sh
cd examples/mission-control
yapp-cli app install "<your community>"      # writes .yapp/bot-token
YAPP_SERVER=https://… YAPP_BOT_TOKEN_FILE=.yapp/bot-token cargo run
```

Then, in a channel: Details, Panels, Add a panel, **Mission control**.

## Make it yours

[Copy it](../README.md#make-one-yours) and tell your AI what to change: "make it a submarine", "add
a station for the band", "it should fly for two minutes". The stations are the list at the top of
`flight.rs` and the flight is the table under it.

The count is one page: it says when it began and when it ends (`Row::runs`), and everyone's app
counts down by itself. The flight can't do that, since somebody may press at any moment. A bot's
panels get 18 new pages a minute in all, so a flight has a slower page the higher it is
(`Flight::next_page`).
