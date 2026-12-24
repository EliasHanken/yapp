# Server watch

A bot that keeps **one message** in a channel that always shows how something is: a game
server, a website, a greenhouse. It changes that message in place and never posts another.

- While all is well, it says so, with the numbers you choose.
- When something breaks, it says what and since when, and names the people you picked, so it
  reaches their Activity. A button, **I'm on it**, shows who is looking into it.
- When it's well again, it says for how long it wasn't.
- When it can't reach the thing, it says that, and when it last heard from it. It doesn't
  guess: a silent server may be fine.

It only looks. It can't restart or change anything on your machine.

It's an example to copy and make your own. The code is small and split by job: `source.rs`
(how to find out), `watch.rs` (what's known), `page.rs` (what the message says) and
`keeper.rs` (doing it all, again and again).

## See it in the test lab

```sh
scripts/lab.sh up             # it's in #control-room, watching a pretend game server
scripts/lab.sh app            # open the app as mira, who owns the place
scripts/lab.sh break crash    # or hang, or disk
scripts/lab.sh mend
```

More in [testing-on-screen.md](../../docs/testing-on-screen.md#the-test-lab).

## Set it up

You need Rust and this repository, and to be the owner or an admin of the workspace. Run it
on the machine you want to watch, or on any other that can reach it.

1. **Say what to watch.** Copy [`server-watch.toml`](server-watch.toml) and change it; it
   explains itself. A thing is either a `command` that prints how it is, or a `url`.
2. **Install the bot** from this folder. This keeps its token in `.yapp/bot-token`, which
   only you can read.

   ```sh
   cargo install --path ../../apps/cli
   yapp-cli --server https://chat.example.org login <you>
   yapp-cli --server https://chat.example.org app install "<your workspace>"
   ```

3. **Run it.** Use whatever keeps programs running where you are (systemd, a container).

   ```sh
   cargo build --release -p yapp-server-watch
   YAPP_SERVER=https://chat.example.org YAPP_BOT_TOKEN_FILE=.yapp/bot-token \
     SERVER_WATCH_CONFIG=server-watch.toml ../../target/release/yapp-server-watch
   ```

4. **Put its message up.** Make a channel for it, private if not everyone should see this,
   add the bot to it like a person, and type `/watch mossgate` there. Only the people named
   under `admins` in your settings can. To move it, delete the message and type `/watch`
   somewhere else.

## Say more than up or down

A program that ends well, or an address that answers, is up. For more, answer with JSON:

```json
{
  "state": "trouble",
  "since": "2026-12-24T14:02:00Z",
  "why": "The disk is full, so the world isn't being saved.",
  "rows": [{ "title": "Players", "value": "3 of 12" }]
}
```

`state` is `up`, `trouble` (it runs, but something's wrong) or `down`; the rest is
optional. A program should print this and end well also when the thing is down: one that
fails says nothing about the thing, so that shows as "I can't reach it".

## Good to know

- It looks as often as you say (`every`). News shows at once; new numbers alone show at most
  once a minute.
- What it knows is kept in the bot's storage in YAPP. It goes on where it was after a restart
  of the bot, the computer or YAPP, and says "some time after" where it can't know.
- If the bot itself stops, its message can't tell. That's what **Last looked** is for: it's
  never more than about 15 minutes old while the bot runs.
- It reaches people through Activity, not with a notification: YAPP doesn't notify about a
  changed message. And whoever marks it **Done** in Activity while it's broken isn't told the
  next time, as it's still the same message. Press **I'm on it** instead: that clears it for
  everyone, and the next time counts as new.
- One copy of the bot runs per workspace. To watch two machines, let one bot ask both.
