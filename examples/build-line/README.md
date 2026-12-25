# Build line

Commits are tested one after the other. One goes red, everything waits, and somebody presses
**I'll fix it**. **Ship it** makes a version of what's ready and says so in the chat. The builds
are pretend.

It shows how to keep an eye on **work that goes on by itself and sometimes needs a person**.

| File | What's in it |
|---|---|
| `src/line.rs` | How the line is now. This is where your own builds go. |
| `src/page.rs` | What the panel shows. |
| `src/lib.rs` | The buttons, and the news of a version. |

## Run it

```sh
cd examples/build-line
yapp-cli app install "<your community>"      # writes .yapp/bot-token
YAPP_SERVER=https://… YAPP_BOT_TOKEN_FILE=.yapp/bot-token cargo run
```

Then, in a channel: Details, Panels, Add a panel, **Build line**.

## Make it yours

[Copy it](../README.md#make-one-yours) and tell your AI what to change: "show our real builds from
this address", "ask me twice before it ships", "tell whoever broke it".
