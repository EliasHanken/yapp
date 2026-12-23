# App panels: a page in a channel that a bot keeps

The founder's decision (2026-12-23): YAPP makes no finished AI workflows. It gives people the parts to build their own,
AI helpers included. **Status: plan, nothing built.** What this says about our code was read on main at 54b7a6fe; **not
checked** marks the rest.

**In short.** A panel is a tab beside a channel's chat. A bot says what's on it, our server keeps it, and the app draws
it with our own parts, so nothing of the developer's runs on anyone's computer. It is the Details widget we already
have, given room, a front door and an owner's name.

## 1. What people do and see

A channel with a panel gets a row of tabs under its header. A channel without one looks as it does today.

```
Friends / # games                                               ( bell  pin  people  details )
 Chat   [ Scores ]   Server                                                            [ + ]
──────────────────────────────────────────────────────────────────────────────────────────────
 Scores · from Game night [Official] · updated 2 min ago                                [ ⋯ ]

 December
   1. 14 points, 4 wins    (A) Ada
   2. 11 points, 3 wins    (B) Bo
 [ Start a quiz ]   [ Duel someone ]
```

- **Adding.** Channel menu › **Add a panel…** lists the panels of apps already installed here whose bot can read this
  channel. Each row says whose it is and what its bot may do. It takes someone who may manage the channel.  At most 5
  panels a channel.
- **Removing.** ⋯ › **Remove from this channel**. What it showed is deleted, and the bot can't put it back.
- **Whose it is.** The line above the panel is drawn by the app and always there: title, bot, Bot or Official, and when
  it last changed. The bot's name opens its app card.
- **Chat comes first.** A channel always opens on Chat. A panel never makes a channel unread, never plays a sound and
  never pings. A bot that has news writes a message.

| State | What shows |
|---|---|
| The bot is quiet | The last page stays: "last heard from 3 hours ago. This is what it showed at 14:02. Its buttons may not answer." |
| Just added, nothing sent yet | "Server watch hasn't put anything here yet." |
| App disabled, paused or switched off by the server | The tab goes; if you're on it, Chat opens with one line saying why |
| You're offline | The last page this app fetched, buttons off |

## 2. What a developer writes

Today's SDKs do the talking; `Panel` and the calls about panels are **new**. The manifest gains four lines:

```toml
scopes = ["widgets"]          # the scope we have
[[widgets]]
id = "server"
slot = "channel.panel"        # new; today only "channel.details" is taken
title = "Server"
```

**Rust**: who's on the game server, and a button to start it.

```rust
use yapp_bot::{Bot, Client, Interaction, Panel, Result};
#[tokio::main]
async fn main() -> Result<()> {
    let yapp = Client::from_env()?;
    tokio::spawn(keep_fresh(yapp.clone()));
    Bot::new(yapp).button("wake", wake).run().await
}
async fn wake(i: Interaction) -> Result<()> {
    start_server().await; // yours
    i.reply_private("Starting it. Give it a minute.").await
}
async fn keep_fresh(yapp: Client) {
    loop {
        let game = ask_server().await; // yours
        let page = Panel::new()
            .progress("Players", game.playing, game.room)
            .text(game.names) // "Ada, Bo", or "Nobody is on"
            .primary("wake", "Start the server");
        if let Err(e) = yapp.set_panel_everywhere("server", page).await {
            eprintln!("couldn't update: {e}");
        }
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}
```

**TypeScript**: a list of tasks. Node and nothing else. It only sends, so it needs no public address, and a script on a
timer is enough. `myTasks` is yours: two lists of words, `open` not empty.

```ts
const { YAPP_SERVER, YAPP_BOT_TOKEN } = process.env;
async function yapp(method: string, path: string, body?: object) {
  const headers = { authorization: `Bearer ${YAPP_BOT_TOKEN}`, "content-type": "application/json" };
  const r = await fetch(`${YAPP_SERVER}/v1/bot/${path}`, { method, headers, body: body && JSON.stringify(body) });
  if (!r.ok) throw new Error(`${path}: HTTP ${r.status}`);
  return r.json();
}
async function refresh() {
  const { done, open } = await myTasks(); 
  const content = [
    { type: "progress", label: "Done", value: done.length, max: done.length + open.length },
    { type: "list", items: open.map((text) => ({ type: "text", text })) },
  ];
  const { panels } = await yapp("GET", "panels"); // where people have added it
  for (const p of panels)
    await yapp("PUT", `channels/${p.channel_id}/panels/${p.panel_id}`, { content });
}
setInterval(() => refresh().catch(console.error), 60_000);
```

**The building blocks** are a closed set: each is ours to draw, read aloud, test and later bring to phones, for good.

| When | Blocks |
|---|---|
| **There today** (`WidgetNode`) | heading, text, list (two deep), key and value rows, progress, button, divider, time, people, channel |
| **Next** (slice 3) | **table** (6 columns, 50 rows, plain text), **status** (a word with good, busy, warning, bad or off), **link** |
| **Then** (slices 5 and 6) | **form** (opens from a button), **chart** (lines or bars, 4 series of 100 points), **image** |
| **When asked for** | columns side by side, sub-tabs, sorting and search in a table, video. Never free drawing: that's Play |

## 3. How it works

**What we have:** a bot sets a widget's tree in a channel (`apps/widgets.rs`). It's checked strictly
(`apps/widget_tree.rs`), kept in Postgres, and drawn by the code that draws cards (`app_nodes.rs`). Presses reach the
bot. **What's missing:**

| Today | Needed |
|---|---|
| A widget shows in any channel its bot may post in; nobody chose it there | A person adds a panel to a channel, and only then may the bot fill it |
| 64 blocks, 4,000 characters, 5 buttons | 150 blocks, 12,000 characters, 15 buttons |
| `widgets.changed` makes every app with the channel open fetch all its widgets again, Details shown or not | Only those looking at the panel fetch, and only that panel |
| 5,000 writes a day for everything, which is one every 17 seconds in **one** channel | Its own limit, below |
| A private answer is one line of text within 3 seconds, drawn above the composer | It shows on the panel (slice 1), and may take longer (slice 4) |
| A press says who pressed, not what they may do | Buttons for managers only, held by the server |
| Pausing or killing an app isn't told to open apps (`apps/http.rs`, a known gap) | It clears open panels at once |

- **Who keeps it.** The server: the newest page for each panel and channel, replaced whole, no history. A new table,
  `app_panels`, also says who added it and its place in the row. It goes with the channel or the app. The bot keeps its
  own data itself, or in bot storage.
- **How an update travels.** Bot `PUT` → the server checks, stores, and sends `panel.changed` (channel, panel, revision,
  no content) → apps showing that panel fetch it. The whole page each time: sending only differences saves little at
  this size.
- **Size.** A page is at most 24 KB of JSON. The bot API takes no request over 32 KB today (`app.rs`).
- **Rate.** Slice 1 keeps today's write limits. Slice 2 gives panels their own: 20 a minute for each installation, not
  counted by day. Sending the same page again only renews its time.
- **Traffic.** The server says "changed" at most every 2 seconds for each panel, and apps spread their fetches over the
  next second. Worst case, 24 KB every 3 seconds is about 65 kbit/s for each person looking. A usual page is nearer 3
  KB.
- **Disk.** With slice 2 the newest page is held in memory and stored at most every 30 seconds. Otherwise one busy bot
  could write about 700 MB a day to our small server's database. A crash loses half a minute, and the bot sends again.
- **The same for everyone, except** what the app fills in for its reader, as on cards today: times in their own zone,
  and only the people and channels they can see. What's for one person is an **answer to a press**. We don't let a bot
  keep a page for each person: [Slack's App Home][slack] works that way, and its app is told whenever someone opens it,
  which we don't want.
- **Older apps and servers.** `panels.v1`. An older app shows no tabs, only the chat. A newer block in an app that
  doesn't know it reads "This part needs a newer YAPP" (today it's silently left out). A bot asks `GET /v1/bot/me` for
  `panels.v1` first. The host API becomes 1.1, so a manifest can ask for a server that has panels and get a clear
  refusal from one that doesn't.
- **Staying alive.** We can't promise "online", since a script on a timer has no connection, so we say when we last
  heard. A bot may add `fresh_for` (say 3 minutes); after that the page is marked old.

## 4. Safety

| Question | Answer |
|---|---|
| **What can a bot see?** | No more than before. A panel gives no right to read messages. It isn't told who opens it, nor how many. A press tells it who pressed |
| **Who may add one?** | An admin installs the app, then someone who may manage the channel adds the panel. A bot can't add itself |
| **Private channels** | The bot must have been let in, as today. Reading and pressing go through the one read rule (`authz.rs`), so someone kept out of the channel gets neither page nor buttons. A bot that's in two channels can carry words from one to the other, as any member can: the Add sheet says what else it reads |
| **Links** | `https` only. The real host is always written beside the text, and the app asks before the first visit (`links.rs` does this for misleading links in messages) |
| **Images** | The app never fetches from a bot's address: that would tell its owner who looked, from where and when. The bot uploads to our server, which re-makes the picture and serves it only to the channel's readers |
| **Posing as YAPP** | The line above the page is ours and can't be covered. No block looks like our dialogs, badges or sign-in. Only a `people` block draws someone's picture, from an id. Panel titles get the checks app names have |
| **Asking for passwords** | A form always says "Goes to Server watch, run by Bo" and has no hidden-text field. **Weak spot:** someone may still type one |
| **A button that breaks something** | A button can be for channel managers only, and the server refuses others. |
| **Stopping it** | Remove the panel, disable the app, or the server's kill switch. From slice 2, all three empty open screens at once |
| **Reporting** | Reports know messages, people and friend requests, not panels (`reports.rs`). **Report this panel** has to exist before strangers meet other people's bots on our server |

**First:** before slice 1, an amendment to [ADR-0016](../adr/0016-extensions.md) and new rows in the threat model.
Before slice 3, a security review by someone who didn't write it.

## 5. People's own AI

**A bot with its owner's model and key.** It runs where its owner runs it, calls whatever model they like, and sends the
result to a panel. **YAPP never asks for, holds or sees the key.** The manifest's `[[config]]` fields are read but used
by nothing today; if we build them, a key must never go there, and the guide says so.

**What such a bot lacks today:**

1. **Time.** A private answer must come within 3 seconds, and a model often needs longer. Slice 4 gives it 2 minutes.
   This is the one real blocker.
2. **Reading less.** `messages:read` means every public channel. Commands, buttons and forms need no reading at all. A
   scope for "only when I'm mentioned" would be a good next step, outside this plan.
3. **Being open about it.** People should know that their words go to a model. The manifest gets a `data_note` ("Sends
   your question to a model Bo pays for"), shown when installing, adding and on the app card. We can't check that it's
   true.

**The MCP server** (`apps/server/src/mcp`) lacks nothing for this. It lets a person's own AI tool **read** as that
person; it can't write, and gives it no widgets. It should stay so. What could help is a small bridge on the owner's
computer, `yapp-cli app mcp`, with two tools under the **bot's** token: where is my panel, and set it. Then an AI tool
can keep a panel without anyone writing a bot, under the bot's name (slice 8).

**What we don't build:** a model picker, a place for keys, prompts, "ask AI" anywhere in the app, memory, agents of our
own, or any call to a model from our server.

## 6. Three ways to build it

| | For | Against |
|---|---|---|
| **A. Grow widgets into panels (picked).** The server keeps the page, we draw it | Most of it exists: checks, drawing, buttons, scope, limits. Safe by design. Works while the bot is off, and from a simple script | Developers get our blocks and nothing else |
| B. Ask the bot each time someone opens the page | Always fresh, a page for each person, nothing stored | Empty when the bot is off, slow when it's slow, and it tells the bot who looked and when |
| C. A web page in a frame | Any web developer can start today, and it can look like anything | A browser inside a lean app, strangers' code on people's computers, tracking. AGENT.md rules it out |

**The weak side of A:** every panel looks like YAPP, and someone will want the one thing we don't have. The rule: a
block is added when two different bots need it, since each one is for good.

**What would make this fail**, worst first:

1. **Nobody builds one.** The founder's friends may play games, not write bots. That's why slice 1 brings a panel that's
   useful without writing anything, and why we stop and look after slice 3.
2. **Nobody opens the tab.** Without unread marks it's easy to forget. A bot can post a message that leads to its panel;
   if that isn't enough, showing it beside the chat (slice 7) moves up.
3. **A graveyard.** Bots on laptops stop, and the pages stay. So the age is always shown, a channel has five at most,
   and a panel nobody has filled for 30 days asks a manager whether it should go.

## 7. Slices

| | What | Useful alone | Days (a guess) |
|---|---|---|---|
| **1** | The tab: adding, removing, the line above, the away states, today's blocks with a page's limits. `GET /v1/bot/panels` and `PUT`. **Game night gets Scores**, with its two buttons | The friends see who's ahead and start a game from there | 2 |
| **2** | Made for being live: own limits, page in memory, spread fetches, `fresh_for`, added and removed events, pause and kill clear open screens. A test with 200 people looking | A page can change every few seconds without hurting chat | 1–2 |
| **3** | Table, status, link; buttons for managers; `Panel` in the SDK; a TypeScript starter in `yapp-cli app new`; a guide that builds the game server panel | **A friend can make their own** | 2 |
| | *Two weeks of use, then decide* | | |
| **4** | Private answers on the panel, and up to 2 minutes for one. `data_note`. **Report this panel** (moves up to slice 3 if strangers come first) | People's own AI helpers work properly | 2 |
| **5** | Forms: up to 5 fields, with the kinds and checks commands have (`command_options.rs`), and the word filter | Add a task, sign up, ask a question | 1–2 |
| **6** | Chart, then image with upload | Dashboards | 2 |
| **7** | Show a panel beside the chat; a workspace panel with its own row in the sidebar | A home for the whole server | 2 |
| **8** | `yapp-cli app mcp` | An AI tool keeps a panel without code | 1 |

**Why Scores first.** Game night already keeps each channel's scores and draws them on a card (`scores.rs`), so the
first slice tests the panel and not a new bot. It needs no internet, which our official bots don't have. It does need
the `widgets` scope, so an admin approves the upgrade once, and the old version runs until then. **Go on after slice 3
if** at least two panels not made by us are in use, or friends open Scores unprompted. We collect no usage data, so we
ask.

## 8. Later, and where Play begins

- **Panels without code (M5 Studio).** The same blocks and the same checks, put together by a person in the app, with a
  draft and Publish, and data from things we already have: events, polls, scores. So the page format must not assume
  that a bot owns it.
- **Play begins** where a page must draw freely, move, react within a fraction of a second, or show each player
  something different. Four in a row on buttons fits a panel. Pong doesn't.

**Decided here:** the word is **Panel** in the app. The `widgets` scope covers it, since a person says yes to each
channel; its text at install changes to say so. Text channels first; voice channels and forums when someone asks; not in
direct messages, where bots can't be. Widgets in Details stay. Adding and removing are in the audit log, updates aren't.

**Not checked:** the examples (not compiled), how a 150-block page scrolls on a slow computer, memory with many panels
held on the server, and how the row of tabs looks with today's header.

## 9. Questions only the founder can answer

1. **Where should a panel live first?** (a) A tab in the channel. (b) Beside the chat, where threads open. (c) Its own
   row in the sidebar. My pick: **(a)**: it has room and changes nothing for channels without one. The cost: you can't
   see chat and panel together until slice 7.
2. **What should the first one be?** (a) Game night's Scores. (b) A game server's players, which needs a friend to run a
   bot from day one. (c) A task list. My pick: **(a)**, with (b) as what the guide builds.
3. **Who may add a panel to a channel?** (a) Whoever may manage the channel. (b) Admins only. (c) Everyone in it. My
   pick: **(a)**. (c) is more playful, but one person then changes the channel for all.
4. **How far now?** (a) Slices 1 to 3, about 5 or 6 days, then two weeks of use. (b) Through slice 4 as well, about 2
   days more, if a friend already wants to connect their own AI. (c) Slice 1 alone. My pick: **(a)**.

[slack]: https://docs.slack.dev/surfaces/app-home
