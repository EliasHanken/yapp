# Workshop

A 3D printer, lamps, a door and a heater on a panel. Press a button and the thing changes for
everyone who looks. When a print is done the bot says so in the chat. All of it is pretend.

It shows how to put **things you can switch** in a channel.

| File | What's in it |
|---|---|
| `src/shop.rs` | How things are now. This is where your own lamps go. |
| `src/page.rs` | What the panel shows. |
| `src/lib.rs` | The buttons, and the news when a print is done. |

## Run it

```sh
cd examples/workshop
yapp-cli app install "<your community>"      # writes .yapp/bot-token
YAPP_SERVER=https://… YAPP_BOT_TOKEN_FILE=.yapp/bot-token cargo run
```

Then, in a channel: Details, Panels, Add a panel, **Workshop**.

## Make it yours

[Copy it](../README.md#make-one-yours) and tell your AI what to change: "make these the lamps in my
flat, they're on my home network", "add the coffee machine", "only people with the Workshop role may
open the door".
