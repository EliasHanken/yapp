# Tour

A panel called **Start here** with things to try, ticked when somebody did them. Some tick
themselves: the bot sees that somebody wrote or reacted. The rest have a button.

It shows how to make **a list people work through**: a welcome, a checklist for an evening, what
has to be done before the doors open.

| File | What's in it |
|---|---|
| `tour.toml` | The list. Change this and you have your own. |
| `src/list.rs` | Reads the list, and knows what's done. |
| `src/page.rs` | What the panel shows. |
| `src/lib.rs` | The buttons, and what the bot sees by itself. |

## Run it

```sh
cd examples/tour
yapp-cli app install "<your community>"      # writes .yapp/bot-token
YAPP_SERVER=https://… YAPP_BOT_TOKEN_FILE=.yapp/bot-token cargo run
```

Then, in a channel: Details, Panels, Add a panel, **Start here**. `TOUR_FILE` names another list.

## Make it yours

[Copy it](../README.md#make-one-yours) and tell your AI what to change: "make it our packing list,
with who brings what", "clear it every Monday", "say in the chat when everything is done".
