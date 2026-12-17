# Your first bot in 10 minutes

You'll make a bot that answers `/hello` in a channel, with a button under its answer,
and run it on your own computer against a YAPP server. No public address needed: the
bot opens a connection to the server itself (the bot gateway).

`scripts/check-first-bot.sh` runs steps 2 to 6 as written here against a throwaway
server (its own database and port in place of step 1), has bob use `/hello` and press
the button, and checks the bot's answers; it runs the TypeScript webhook example too. If
this guide goes stale, that script fails.

How bots work, in one breath: an **app** is described by a manifest (`yapp-app.toml`).
A workspace admin **installs** it, approving the **scopes** it asks for, and gets a
**token** for its bot. The bot receives **events** (someone used its command, pressed
its button…) and answers through the **bot API**. The full design is
[ADR-0016](../adr/0016-extensions.md).

## 1. A server to talk to

You need Rust, Docker and this repository. From the repository's root:

```sh
docker compose -f deployment/compose.dev.yaml up -d --wait
export DATABASE_URL=postgres://yapp:yapp-dev-only@127.0.0.1:55532/yapp
cargo run -p yapp-server -- serve --migrate     # leave it running: http://127.0.0.1:7171
```

In a second terminal, add the demo people and workspace, and put `yapp-cli` on your
`PATH`:

```sh
cargo run -p yapp-server -- seed --profile demo
cargo install --path apps/cli
```

The demo seed makes `alice` (an instance admin, who may register apps), `bob` and
`carol`, each with the password `password-<name>-dev`, and the workspace "Dev
Collective". More in [running.md](../running.md).

`yapp-cli` talks to `http://127.0.0.1:7171` unless you set `YAPP_SERVER` (or pass
`--server`).

## 2. Log in

```sh
YAPP_PASSWORD=password-alice-dev yapp-cli login alice
```

(Leave `YAPP_PASSWORD` out to be asked for it.)

## 3. Make a bot

```sh
yapp-cli app new hello-bot
cd hello-bot
```

You get:

- **`yapp-app.toml`**: what the bot is and what it may do. It asks for two scopes,
  `commands` (its slash commands appear in the composer) and `messages:write` (it may
  post), and declares the `/hello` command.
- **`src/main.rs`**: the bot, on the `yapp-bot` SDK. The important part:

  ```rust
  let bot = Bot::new(client)
      .command("hello", |i| async move {
          let name = i.user().display_name.clone();
          let message = Message::text(format!("Hello, {name}!")).button("wave", "Wave back");
          i.reply(message).await?;
          Ok(())
      })
      .button("wave", |i| async move { i.reply_private("👋").await });
  ```

  `i` is the **interaction**: someone used the bot. Answer it once, within three
  seconds: `reply` in the channel, `reply_private` only to that person, or `ack` without
  a word.
- **`README.md`**, and a **`.gitignore`** that keeps `.yapp/` (where the token goes) out
  of git.

## 4. Install it

```sh
yapp-cli app install "Dev Collective"
```

```
registered local.hello-bot 0.1.0; its webhook secret is in .yapp/webhook-secret
approving the scopes it asks for: commands, messages:write
installed Hello bot 0.1.0 in Dev Collective; its token is in .yapp/bot-token (only you can read it)
next: yapp-cli app dev
```

This registers the app on the server (instance admins only, for now) and installs it in
the workspace (its owners and admins), approving exactly the scopes the manifest lists.
The bot's token is written to `.yapp/bot-token`, readable by you alone. It's never
printed.

## 5. Run it

```sh
yapp-cli app dev
```

This runs `cargo run` in the project with the server's address and the token file's
path in the environment. The first run builds it, which takes a minute or two. When it
says `hello-bot is running`, it's connected.

## 6. Use it

Open YAPP (`cargo run --release -p yapp-gpui`), sign in as alice or bob, go to
`#general` in Dev Collective and type `/hello`. The suggestions show the command with
its bot's name; press Enter. The bot answers "Hello, Bob!" with a **Wave back** button;
pressing it gets a 👋 only you can see.

Stop the bot with Ctrl-C. Use `/hello` while it's stopped and the app says the bot
didn't answer.

## 7. Make it yours

- **Another command.** Add it to the manifest, raise `version`, and install again:

  ```toml
  version = "0.2.0"

  [[commands]]
  name = "roll"
  description = "Roll a die"
  ```

  ```sh
  yapp-cli app install "Dev Collective"
  ```

  Then handle it in `main.rs` with another `.command("roll", …)`, and `yapp-cli app dev`
  again. A version that asks for a scope the workspace hasn't approved waits for an
  admin; `app install` approves it for you and lists the scopes it approves.
- **Typed options.** Instead of one line of text, a command can ask for its values one
  by one. Each becomes a pill after the command's chip in the box, Tab and ⇧Tab move
  between them, and a person, channel or choice pill lists what fits:

  ```toml
  [[commands]]
  name = "remind"
  description = "Remind someone in this channel"
  options = [
    { name = "who", kind = "person", required = true },
    { name = "when", kind = "time", required = true, hint = "tomorrow 9:00" },
    { name = "what", kind = "text" },
  ]
  ```

  Kinds are `text`, `number`, `person`, `channel`, `choice` (with `choices = ["a",
  "b"]`) and `time` ("in 2 hours", "tomorrow 9:00", "monday", or a full date). At most
  10 options; required ones come first. The server checks every value before your bot
  sees it: a person is in the workspace, a channel is one the person can read, a time is
  ahead and within a year. Your handler reads them typed:
  `i.person_option("who")` (their id and names), `i.time_option("when")` (an
  `OffsetDateTime`), `i.text_option("what")`, and likewise `number_option`,
  `channel_option` and `choice_option`. Typing the whole line (`/remind @bob tomorrow
  9:00 stretch`) still works: it fills the pills in order. Without `options`, a command
  keeps its single line, and its `usage` is what the box shows. The demo bot's
  `/remind` is this example.
- **Replies that update in place.** A button's handler can change the message it is
  on instead of posting another: `i.update(message)`. Add `.note("Rolled 3 times ·
  earlier 12, 2")` for a quiet line above the buttons (one a message, up to 100
  characters). `i.reply_private(text)` answers only the person who pressed, as a quiet
  line under the message they can dismiss. The demo bot's **Roll again** and **Only
  me** do both.
- **The widget.** A bot can keep a small panel in a channel's Details column: ask for
  the `widgets` scope, declare a `[[widgets]]` in the manifest, and set its content with
  `client.set_widget(channel, "my-widget", nodes)`, a list of headings, text, lists,
  key–value rows, progress bars and buttons. Its buttons come back as interactions, like
  a message's. The demo bot's `/standup` does exactly this:
  [examples/demo-bot](../../examples/demo-bot) (`/roll`, `/remind` and `/standup`).
- **Everything else** the bot may do is on `yapp_bot::Client`: post, edit and delete its
  own messages, react, read history (`messages:read`) and list members
  (`members:read`). Events other than interactions (a message posted, someone joining)
  arrive at `Bot::on_event` once the manifest lists them in `events`.

## Webhooks instead of the gateway

A bot on a server with a public address can take its events as signed webhooks
instead: set the app's webhook address (`PUT /v1/apps/{id}/webhook`, as its developer)
and the server stops using the gateway for it. Each webhook is signed with the app's
webhook secret (`.yapp/webhook-secret`); check it before trusting the body:

- in Rust, `Bot::handle_webhook(&WebhookVerifier::new(secret), &request)` behind any
  HTTP server; it verifies, drops replays and dispatches to the same handlers;
- in TypeScript, [examples/typescript-webhook](../../examples/typescript-webhook):
  `verify.ts` checks the signature (constant time, both secrets during a rotation, five
  minutes either way) and `bot.ts` answers `/roll`, with Node and nothing else.

A development server only sends webhooks to `http://` or local addresses when started
with `--dev-webhooks`.

## Keeping the token safe

- The token is in `.yapp/bot-token`, mode `0600`. The SDK refuses a token file others
  can read, and `yapp-cli` never takes a token as an argument: arguments show up in
  `ps` for everyone on the machine. On a server, put it in `YAPP_BOT_TOKEN` or a file
  named by `YAPP_BOT_TOKEN_FILE`.
- The SDK never logs or prints it (`Debug` says `<redacted>`). Keep `RUST_LOG` from
  turning `tungstenite` up to `trace`, which logs the bytes of every WebSocket frame;
  the template's logging setup holds it at `info`.
- If it leaks, a workspace admin rotates it (`POST /v1/installations/{id}/token`); the
  old one stops working at once. Delete `.yapp/bot-token` and run `yapp-cli app
  install` again to get a new one.

## When something's wrong

| What you see | Why, and what to do |
|---|---|
| `not logged in` | Run step 2 (`yapp-cli login`) against the same server. |
| `forbidden` on `app install` | Registering apps is for instance admins; installing for the workspace's owner and admins. Use alice on the demo seed. |
| `no bot token` from `app dev` | Run `yapp-cli app install` in the project first. |
| `… can be read by others` | `chmod 600 .yapp/bot-token`. |
| `the bot token was refused` | The app was disabled or uninstalled, or its token rotated. Delete `.yapp/bot-token` and install again. |
| `/hello` isn't suggested | The bot must be installed in that workspace and able to read the channel (private channels need it added). |
| The app says the bot didn't answer | Is `app dev` running? An answer must arrive within 3 seconds of the use. |
