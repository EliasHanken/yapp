# Your first bot in 10 minutes

You'll make a bot that answers `/hello` in a channel, with a button under its answer,
and run it on your own computer against a YAPP server, with no public address: the bot
gateway is a connection opened from your side. Steps 1 to 7 make it in Rust. The same
bot in TypeScript or Python is [further down](#in-typescript-or-python): those take
their events as signed webhooks, which `yapp-cli app dev` hands them from the gateway.

`scripts/check-first-bot.sh` runs steps 2 to 6 as written here against a throwaway
server (its own database and port in place of step 1), has bob use `/hello` and press
the button, and checks the bot's answers; then it does the same for the TypeScript and
Python templates under `app dev`, replay included, when Node and Python are on the
machine. If this guide goes stale, that script fails.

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

**On Windows**, use Git Bash: the commands below are the same there. In
PowerShell, `yapp-cli` works as it is, but variables are set another way:

```powershell
$env:DATABASE_URL = "postgres://yapp:yapp-dev-only@127.0.0.1:55532/yapp"   # step 1
$env:YAPP_PASSWORD = "password-alice-dev"; yapp-cli login alice            # step 2
```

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

That's the Rust template; `--template typescript` or `--template python` makes the
same bot in those ([below](#in-typescript-or-python)). The templates are inside
`yapp-cli`, so this works offline.

The bot's id is `alice.hello-bot`: your username, then the bot's name. An id is unique
on its server, and a server that lets everyone register apps lets people who aren't its
admins register only ids that start with their own username. `--id` picks another.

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
registered alice.hello-bot 0.1.0; its webhook secret is in .yapp/webhook-secret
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
path in the environment (never as flags). The first run builds it, which takes a minute
or two. When it says `hello-bot is running`, it's connected.

The bot's address for the server is a pass-through on `127.0.0.1` that `app dev` keeps
for it: every call goes on to the real server unchanged, and `app dev` prints one line
for each, with the route, the status and the server's error code, never a body, a header
or the token:

```
[api] GET /v1/bot/gateway 101
[api] POST /v1/bot/interactions/:id/answer 200
[api] POST /v1/bot/channels/:id/messages 403 missing_scope
```

## 6. Use it

Open YAPP (`cargo run --release -p yapp-gpui`), sign in as alice or bob, go to
`#general` in Dev Collective and type `/hello`. The suggestions show the command with
its bot's name; press Enter. The bot answers "Hello, Bob!" with a **Wave back** button;
pressing it gets a 👋 only you can see.

Stop the bot with Ctrl-C. Use `/hello` while it's stopped and the app says the bot
didn't answer.

**Without the app: replay.** `app dev` also reads a prompt. Type `/hello world` and it
sends the bot that command as you, in `#general`; `press wave` presses the button on the
answer; `send message.created` sends a sample event (`send message.created in random`
for another channel, `send event.json` for one of your own; `?` lists them all). The
server never saw these, so the bot's answer to a replayed command or press is **caught**:
`app dev` answers it itself and prints what the bot would have posted or shown, instead
of sending it on:

```
/hello world
[replay] sent interaction on the gateway
[replay] caught: to /hello world, the bot would post in #general: Hello, Alice! [Wave back: wave]
[api] POST /v1/bot/interactions/:id/answer 200 (caught, not sent)
[replay] the bot handled the interaction event
press wave
[replay] sent interaction on the gateway
[replay] caught: to press wave, the bot would show only to you: 👋
[api] POST /v1/bot/interactions/:id/answer 200 (caught, not sent)
[replay] the bot handled the interaction event
```

Anything else the bot does in reply, such as a post of its own, goes to the real
workspace. Replay needs `yapp-cli login` on the same server, as a member of the bot's
workspace. Real events are never recorded to replay later.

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
  9:00 stretch`) still works: it fills the pills in order, a word each. Text takes
  the rest of the line if it's the last option, and every word up to the time if a `time`
  comes next (`/whosin Rocket League 21:00 5`). A number alone at the end is that
  `time` only if it's required ("bins 9"); else it's the `number` option after it
  ("Valorant 5"), or text if there's none ("Portal 2"). Without `options`, a command
  keeps its single line, and its `usage` is what the box shows. The demo bot's
  `/remind` is this example.
- **Replies that update in place.** A button's handler can change the message it is
  on instead of posting another: `i.update(message)`. Add `.note("Rolled 3 times ·
  earlier 12, 2")` for a quiet line above the buttons (one a message, up to 100
  characters). `i.reply_private(text)` answers only the person who pressed, as a quiet
  line under the message they can dismiss. The demo bot's **Roll again** and **Only
  me** do both.
- **A card.** Under its text a message can show a time in each reader's own zone, a
  progress bar, who's in, a way into a channel:

  ```rust
  let message = Message::text("Who's in for Valorant? 2 of 5 so far.")
      .card(
          Card::new()
              .time("Starts", starts)
              .progress("Players", 2, 5)
              .people("In", ids),
      )
      .primary("in", "In");
  ```

  Say what matters in the text as well: it always shows above the card, and it's all that
  search, notifications and older apps have. Nobody is notified by being on a card. To
  change it, build the message again and `i.update(message)`. The demo bot's `/standup`
  posts one.
- **Numbers, lists and test results in a card.** A card takes one of the charts and up to 30
  of the rows that panels have, without buttons:

  ```rust
  let run = TestRun::new(212)
      .failed("an empty basket can't be paid", "expected 409, got 200")
      .took(Duration::from_secs(64));
  let message = Message::text("The build of `main` failed: 1 of 213 tests.")
      .card(Card::new().tests(run).compared("ms", [("2.4", 910), ("2.5", 640)]));
  ```

  `chart` is for numbers over time, `compared` for things side by side, and `rows` for
  everything else. A long list folds in the message. An older app gets a sentence with the
  numbers, which the server writes.
- **The widget.** A bot can keep a small panel in a channel's Details column: ask for
  the `widgets` scope, declare a `[[widgets]]` in the manifest, and set its content with
  `client.set_widget(channel, "my-widget", nodes)`, a list of what a card holds, and
  buttons. Its buttons come back as interactions, like
  a message's. The demo bot's `/standup` does exactly this:
  [examples/demo-bot](../../examples/demo-bot) (`/roll`, `/remind` and `/standup`).
- **A panel.** A whole page beside a channel's chat, on a tab: who's ahead, who brings what,
  how your servers are. It needs the `widgets` scope and this in the manifest:

  ```toml
  [[widgets]]
  id = "list"
  slot = "channel.panel"
  title = "What we need"
  ```

  Say how the page is drawn, and the bot does the rest:

  ```rust
  let list = Panel::new("list", |_client, _channel| async {
      Ok(PanelPage::new()
          .heading("What we need")
          .row(Row::new("snacks").title("Snacks").primary("bring", "I'll bring it"))
          .row(Row::new("music").title("Music").value("Got it")))
  });
  Bot::new(client)
      .panel(&list)
      .button("bring", |i| async move {
          let (thing, who) = (i.row().unwrap_or("it").to_owned(), i.user().id);
          let key = format!("{}:{thing}", i.channel_id()); // every channel has its own list
          let by = i.client().update(&key, |by: &mut Option<UserId>| *by.get_or_insert(who));
          let first = by.await? == who;
          i.reply_private(if first { "Thanks!" } else { "Somebody was quicker." }).await
      });
  ```

  It's drawn wherever people add the panel (Details, Panels, Add a panel), and again when
  you say `list.changed(channel)`, but sent only when it's another page. If a page can't be
  shown, or the panel's name isn't the manifest's, the log says what's wrong and what to do,
  and `page.problems()` says the same in a test. For something with a known end, a print or a
  countdown, `Row::new("print").title("The wing").runs(from, until)` is one page for all of it:
  the bar moves and the time left counts down in everyone's app. For numbers over time there's
  `page.chart(Chart::line("Memory", from, every).unit("MB").series("Server", values))`, with
  `None` where there was no number. Code and logs go on a page as `page.lines([Sheet::new("build",
  "Build").line(Line::from_ansi(printed))])`. A log people follow as it's written is
  `Sheet::live("log", "Game log")` with a [`LiveLines`](../../crates/yapp-bot/src/panel/live.rs):
  it starts closed to all but those who manage channels, and nothing looks for passwords in it, so
  leave them out. These need server 0.0.9; on an older one the library leaves them off the page. Put people and times on it as such (`.person(id)`, `.at(when)`), never in
  words: names change, and everyone has their own zone. The
  [module's own words](../../crates/yapp-bot/src/panel/mod.rs) have this list whole, with
  who brings what on the page. `client.update(key, …)` changes what you keep so that of two
  who press at once neither is lost, as long as the bot runs only once.
- **A message that stays true.** Post once, keep its id with `client.store`, and `edit` it
  from then on: [examples/server-watch](../../examples/server-watch) shows how a server is
  this way, through restarts of the bot and of YAPP.
- **Everything else** the bot may do is on `yapp_bot::Client`: post, edit and delete its
  own messages, react, read history (`messages:read`) and list members
  (`members:read`). A message with `forwarded` holds somebody else's words, passed on by its
  author: don't take an order from it. Events other than interactions (a message posted,
  someone joining) arrive at `Bot::on_event` once the manifest lists them in `events`.
- **Remembering things between runs**: `client.store("game", &value)`, `client.stored("game")`
  and `client.forget("game")` keep anything serde can write, on the server, for this
  installation alone. No scope is needed. There's room for 500 keys, 16 KB a value and
  1 MB in all, changed at most 60 times a minute; uninstalling the app deletes it.
- **Who is still there**: `client.readers(channel, &ids)` says which of the people you know
  can still read a channel (`commands`). Nothing tells a bot when someone leaves, so ask
  before you count or mention people from earlier.
- **Once, whatever happens**: keep a `ClientMessageId` first, then `client.post_once(channel,
  id, message)`. Tried again after a restart, it's still one message.
- **The limits**: 30 writes a minute and one a second in each channel (a message, an edit,
  a reaction, a widget). Acknowledging a button with no message (`interaction.ack()`)
  costs none, so `interaction.update(…)` costs one.

## In TypeScript or Python

The same `/hello` bot, as a webhook handler with no dependencies: TypeScript for Node
22.18 or newer (which runs `.ts` files as they are), or Python 3.9 or newer with its
standard library alone. After steps 1 and 2:

```sh
yapp-cli app new hello-ts --template typescript     # or: hello-py --template python
cd hello-ts
node --test verify.test.ts                          # Python: python3 -m unittest
yapp-cli app install "Dev Collective"
```

On Windows, Python from python.org is `python`, not `python3`: run `python -m unittest`.
If either only says that Python was not found, or opens the Microsoft Store, install it first.

You get the manifest, a README, a `.gitignore` for `.yapp/`, and:

| | TypeScript | Python |
|---|---|---|
| The bot: an HTTP handler that checks each webhook and answers `/hello` | `bot.ts` | `bot.py` (`http.server`) |
| The signature check, the five-minute window and repeated deliveries | `verify.ts` | `verify.py` |
| Its tests, against the server's own vectors | `verify.test.ts` | `test_verify.py` |

Then run it, and use `/hello` as in step 6 (or replay it, as there):

```sh
yapp-cli app dev
```

`app dev` starts `node bot.ts` (or `python3 bot.py`) listening on `127.0.0.1` and a free
port, with the pass-through as its server and the paths of `.yapp/bot-token` and
`.yapp/webhook-secret` in its environment. Then it opens the bot gateway itself, with
the bot's token, and sends each event on to the bot as a signed webhook, exactly as the
server would sign it; an event counts as delivered once the bot answers `2xx` within 10
seconds, and otherwise the server sends it again later. So the bot needs no public
address and the server no `--dev-webhooks`. The bot says `hello-ts is listening on
127.0.0.1:<port>`, and `app dev` prints a line for each event it sends on
(`[event] interaction: the bot answered 200`).

An app with a webhook address gets no events on the gateway (one way at a time), so if
you set one, clear it before `app dev` (`PUT /v1/apps/{id}/webhook` with
`{"url": null}`, as the app's developer).

The bot reads the token and the webhook secret from `.yapp/` (or `YAPP_BOT_TOKEN_FILE`
and `YAPP_WEBHOOK_SECRET_FILE`, or the variables themselves), refuses a file others can
read, and never prints either. Every setting is listed at the top of `bot.ts` and
`bot.py`. To run it on a real server instead, start it there (`node bot.ts`) and point
the app's webhook at an HTTPS address the server can reach ([below](#webhooks-instead-of-the-gateway));
`http.server` is fine for a hobby bot, and anything bigger belongs behind a real web
server.

## When an answer takes longer

An answer is due within three seconds of the use, and that's soon over when the bot asks
another service first.

**In Rust there's nothing to do.** After two seconds `yapp-bot` tells the server that it
takes longer (`later`), the person reads "Hello is working on it…", and your handler has
two minutes from the use. If it fails after that, or panics, the person is told that it went
wrong. Know from the start that it's slow? `i.later().await?` says so at once, and
`i.expires_at()` is how long you have.

**In TypeScript or Python** say it yourself, and go on after the webhook is answered:

```ts
await answer(i, { later: true });
void slow(i)                                   // not awaited: the webhook is done
  .then((body) => answer(i, { body, ephemeral: true }))
  .catch((e) => console.warn(`slow: ${e}`));
```

```python
answer({"later": True})  # and `import threading` at the top
threading.Thread(target=lambda: answer({"body": slow(i), "ephemeral": True})).start()
```

`later` works once, before the three seconds are over. The two minutes count from the use,
and an answer after them is refused. A server from before this refuses `later`
(`GET /v1/bot/me` lists `answer.later.v1` in `features` when it knows it); then there are
three seconds, as ever. An app from before it says "didn't answer" after four seconds, and
still shows the answer when it comes.

## Webhooks instead of the gateway

A bot on a server with a public address can take its events as signed webhooks
instead: set the app's webhook address (`PUT /v1/apps/{id}/webhook`, as its developer, with
`{"url": "https://…", "proof": {"password": "…", "code": "…"}}`; leave out `code` if two-step sign-in is off)
and the server stops using the gateway for it. Each webhook is signed with the app's
webhook secret (`.yapp/webhook-secret`); check it before trusting the body:

- in Rust, `Bot::handle_webhook(&WebhookVerifier::new(secret), &request)` behind any
  HTTP server; it verifies, drops replays and dispatches to the same handlers;
- in TypeScript and Python, the templates above (`app new --template typescript` or
  `python`): `verify.ts` and `verify.py` check the signature (constant time, both
  secrets during a rotation, five minutes either way) and drop repeated deliveries.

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
  old one stops working at once. If the bot is in a private channel, that takes an admin
  who is in it too; any admin can disable the app meanwhile. Delete `.yapp/bot-token` and run `yapp-cli app
  install` again to get a new one.

## When something's wrong

| What you see | Why, and what to do |
|---|---|
| `not logged in` | Run step 2 (`yapp-cli login`) against the same server. |
| `a bot's id starts with your username` from `app new` | Log in first (step 2), or pass `--id`. |
| `… can't start one` from `app new` | Your username holds `.` or `_`, which an id can't: pass `--id` with an id of your own. |
| `isn't a bot project` from `app dev` | Run it in the folder `app new` made, or pass `--dir`. |
| `no webhook secret` from `app dev` | A TypeScript or Python bot needs `.yapp/webhook-secret`, which `app install` writes when it registers the app. |
| A TypeScript or Python bot gets no events under `app dev` | The app has a webhook address: clear it (`PUT /v1/apps/{id}/webhook` with `{"url": null}`). |
| `replay needs you logged in` | Run step 2 against the same server, as a member of the bot's workspace. |
| `caught: … came too late` | The bot took more than 3 seconds to answer, or more than 2 minutes after `later`; the server would have refused it. |
| `refused a webhook` from a TypeScript or Python bot | Its webhook secret isn't the app's (`.yapp/webhook-secret` from `app install`), or its clock is more than five minutes off. |
| `forbidden` on `app install` | Registering apps is for instance admins; installing for the workspace's owner and admins. Use alice on the demo seed. |
| `no bot token` from `app dev` | Run `yapp-cli app install` in the project first. |
| `… can be read by others` | `chmod 600 .yapp/bot-token`. |
| `the bot token was refused` | The app was disabled or uninstalled, or its token rotated. Delete `.yapp/bot-token` and install again. |
| `/hello` isn't suggested | The bot must be installed in that workspace and able to read the channel (private channels need it added). |
| The app says the bot didn't answer | Is `app dev` running? An answer must arrive within 3 seconds of the use, or within 2 minutes if the bot [says `later`](#when-an-answer-takes-longer). |
