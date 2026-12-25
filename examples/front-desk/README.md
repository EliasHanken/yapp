# Front desk

People write down what they need with `/request`. Whoever can help presses **I'll take it**, and
**Done** when it is. The panel shows what waits, who has what, and how long the oldest has waited.

It shows how to keep **a list that people share**, with a command that adds to it.

| File | What's in it |
|---|---|
| `src/desk.rs` | The list and its rules. |
| `src/page.rs` | What the panel shows. |
| `src/lib.rs` | The command and the button. |

## Run it

```sh
cd examples/front-desk
yapp-cli app install "<your community>"      # writes .yapp/bot-token
YAPP_SERVER=https://… YAPP_BOT_TOKEN_FILE=.yapp/bot-token cargo run
```

Then, in a channel: Details, Panels, Add a panel, **Requests**.

## Make it yours

[Copy it](../README.md#make-one-yours) and tell your AI what to change: "make it a shopping list for
our flat", "tell whoever asked when it's done", "two lists: broken and missing".
