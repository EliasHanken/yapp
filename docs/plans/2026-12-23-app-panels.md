# App panels: a page in a channel that a bot keeps

The founder's decision (2026-12-23): YAPP makes no finished AI workflows. It gives people the parts to build their own,
AI helpers included. **Status: approved 2026-12-23, nothing built.** The screens are drawn; section 9 has what
is decided. Our code was read on main at 54b7a6fe; **not checked** marks the rest. What a person may set off from a panel,
with rules and approval, and live consoles are in [panels, asks and consoles](2026-12-24-panels-and-consoles.md) (2026-12-24,
a proposal). If it's approved, the lines marked *asks* here follow it.

**In short.** A panel is a tab beside a channel's chat. A bot says what's on it, our server keeps it, and the app draws
it with our own parts, so nothing of the developer's runs on anyone's computer. It is the Details widget we already
have, given room, a front door and an owner's name.

**The first design rule: architecture, not features** (the founder, 2026-12-23: native parts, yes, but not too
specialized). We test every part and every rule here against it:

1. A part has at least three clearly different uses, and is never named after one of them.
2. Nothing in the app or the server knows about one bot. Game night gets only what everyone's bot gets, so its Scores
   panel is the proof that the parts are enough. What only one bot needs, that bot says itself.
3. What fails is dropped, or waits until two different bots ask. Each part is for good.

## 1. What people do and see

A channel with a panel gets a row of tabs under its header. A channel without one looks as it does today.

```
Friends / # games                                               ( bell  pin  people  details )
 Chat   [ Scores ]   Server                                                            [ + ]
──────────────────────────────────────────────────────────────────────────────────────────────
 Scores · from Game night [Official] · changed 2 min ago                                [ ⋯ ]

 December
 1  (A) Ada            ████████████████████████  14
        Won November                             4 wins
 2  (B) Bo      You    ███████████████████       11
                                                 3 wins
 [ Start a quiz ]  [ Ask for a duel ]
```

- **Adding.** Details › **Panels** › **Add a panel** (*pick 2*), also in ⌘K and the channel's right-click menu. The sheet
  lists panels of apps installed here whose bot can read this channel: whose each is, what its bot may do, and its own
  note. It takes someone who may manage the channel. At most 5 a channel.
- **Removing.** ⋯ › **Remove from this channel**, with Undo. After a minute the page is deleted for good.
- **Whose it is.** The line above the panel is drawn by the app and always there: title, bot, Bot or Official, and when
  it last changed. The bot's name opens its app card.
- **Chat comes first.** A channel always opens on Chat. A panel never makes a channel unread, never plays a sound and
  never pings. A bot that has news writes a message. While someone is on a panel, new messages don't count as read, and
  the Chat tab shows how many there are.
- **A press can lead to the chat** (*pick 3*). A bot may answer a press with a message in the channel and ask that the
  person is taken to it: a quiz to join, a new poll, a sign-up list. Only its own new message, in this channel, and only
  for the one who just pressed and is still on the panel. If it doesn't ask, a line says "Game night wrote in Chat".

| State | What shows |
|---|---|
| The bot is quiet | The last page stays, faded, so nobody trusts an old "Online": "last heard from 3 hours ago. This is what it showed at 14:02. Its buttons may not answer." An unchanged page from a bot we do hear from is not quiet |
| Just added, nothing sent yet | "Server watch hasn't put anything here yet." |
| App disabled, paused or switched off by the server | The tab goes; if you're on it, Chat opens with one line saying why |
| You're offline | The last page this app fetched, buttons off |
| A narrow window | Chat and the open tab stay, the rest fold into "2 more" |

## 2. What a developer writes

Today's SDKs do the talking; `Panel`, `Row` and the calls about panels are **new**. In the manifest a panel is a
`[[widgets]]` entry, with an `id`, a `title` and the new `slot = "channel.panel"`, under the `widgets` scope we have.

**Rust**: who's on the game server. `Bot::new(yapp).button("wake", …)` answers the button as today.

```rust
async fn keep_fresh(yapp: Client) {
    loop {
        let game = ask_server().await; // yours
        let page = Panel::new()
            .progress("Players", game.playing, game.room)
            .rows(game.players.iter().map(|p| {
                Row::new(&p.id).title(&p.name).note(&p.doing).value(&p.time_on)
            }))
            .primary("wake", "Start the server");
        let _ = yapp.set_panel_everywhere("server", page).await; // the next minute tries again
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}
```

**TypeScript**: a list of tasks, from a script on a timer: it only sends, so it needs no public address. `yapp` is a few
lines around `fetch` with the bot's token (the starter has them), and `myTasks` is yours.

```ts
async function refresh() {
  const { done, open } = await myTasks();
  const content = [
    { type: "progress", label: "Done", value: done, max: done + open.length },
    { type: "rows", rows: open.map((t) => ({ id: t.id, person: t.who, title: t.what, note: t.due })) },
  ];
  const { panels } = await yapp("GET", "panels"); // where people have added it
  for (const p of panels)
    await yapp("PUT", `channels/${p.channel_id}/panels/${p.panel_id}`, { content });
}
setInterval(() => refresh().catch(console.error), 60_000);
```

**The building blocks** are a closed set. Each is ours to draw, read aloud, test and later bring to phones.

| When | Blocks, and for the new ones three uses |
|---|---|
| **There today** (`WidgetNode`) | heading, text, list (two deep), key and value rows, progress, button, divider, time, people, channel |
| **Slice 1** | **rows**: scores, players on a server, tasks, backups |
| **Slice 3** | more for a row (below); **link**: a map, a document, an event's page |
| **Slices 5 and 6** | **form** (opens from a button): add a task, sign up, ask. **chart** (lines or bars): players each evening, a temperature, money spent. **image**: a map, a photo of the day, a floor plan |
| **When two bots ask** | **table** with real columns, columns side by side, sub-tabs, video. Never free drawing: that's Play |

**Rows** is a list of up to 50, each counting as one block. Only `id` and a `person` or a `title` are needed.

| In a row | What it is |
|---|---|
| `id` | The bot's own name for the row, used once in the list |
| `lead` | Up to 4 characters in front: "1", "Fri" |
| `person` | A person's id. Draws the picture, and the name if there is no title. Someone the reader can't see is "Someone else", without a picture |
| `title`, `note` | One line, and a small one under it |
| `value`, `value_note` | On the right, and a small line under it. Words, so "14", "−4°" and "1 h 12 min" all work |
| `bar` | 0 to 100, whole numbers. The bot decides what full means |
| **Slice 3:** `tone`, `icon`, `button` | A state for the value (good, busy, warning, bad, off), each with its own shape; one of a few icons of ours in front; one button at the end |

The app does what is general: lines up the columns, puts the bar under the title when it's narrow, marks the row whose
person is the reader ("You"), gives a person's bar their colour, and moves a row smoothly when a new page has it in
another place (not with reduced motion). It doesn't sort, count or know who is first. Everyone gets the same page, so a
bot can't write "you" in its text.

**What rows replace.** The planned **status** is a value with a `tone`. The planned **table** waits: players and tasks
were its reasons, and rows show them better. Key and value, progress, people and list overlap with rows, but bots use
them on cards and in Details, so they stay and the guide teaches rows first. **Rows are for panels only at first:** an
app that doesn't know them would leave a hole in a card.
**Buttons** after one another share a line. Today each takes its own.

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
| An answer in the channel says nothing about where the person should look | `take_there` on the answer, off unless the bot sets it |
| Nothing says when a bot was last heard from: the gateway only knows it for an open connection | Kept for each installation: any call or live connection counts, written at most once a minute |
| A bot isn't told where it's wanted | `panel.added` and `panel.removed`, and `GET /v1/bot/panels` for scripts |
| A press says who pressed, not what they may do | *Asks:* named actions with roles, held by the server |
| Pausing or killing an app isn't told to open apps (`apps/http.rs`, a known gap) | It clears open panels at once |

- **Who keeps it.** The server: the newest page for each panel and channel, no history. A new table, `app_panels`, also
  says who added it and its place in the row. It goes with the channel or the app. The bot keeps its own data itself.
- **How an update travels.** Bot `PUT` → the server checks, stores, and sends `panel.changed` (channel, panel, revision,
  no content) → apps showing that panel fetch the whole page.
- **Size and rate.** A page is at most 24 KB of JSON (the bot API takes no request over 32 KB, `app.rs`). Slice 1 keeps
  today's write limits. Slice 2 gives panels their own: 20 a minute for each installation, not counted by day.
- **Traffic and disk.** From slice 2 the server says "changed" at most every 2 seconds for each panel, and apps spread
  their fetches over the next second: at worst about 65 kbit/s for each person looking. The newest page is held in memory
  and stored at most every 30 seconds, or one busy bot could write 700 MB a day. A crash loses half a minute.
- **The same for everyone, except** what the app fills in for its reader, as on cards today: times in their own zone,
  and only the people and channels they can see. What's for one person is an **answer to a press**. We don't keep
  a page for each person, as [Slack's App Home][slack] does: its app is told whenever someone opens it.
- **Older apps and servers.** `panels.v1`. An older app shows only the chat. A block an app doesn't know reads "This part
  needs a newer YAPP" (today it's left out). The host API becomes 1.1, so a manifest can ask for a server with panels.
- **Staying alive.** A script on a timer has no connection, so we never say "online", only when we last heard. A bot may
  add `fresh_for` (3 minutes, say) when an old page is a wrong one: a server, a price, the weather.

## 4. Safety

| Question | Answer |
|---|---|
| **What can a bot see?** | No more than before. A panel gives no right to read messages. It isn't told who opens it, nor how many. A press tells it who pressed |
| **Who may add one?** | An admin installs the app, then someone who may manage the channel adds the panel. A bot can't add itself |
| **Private channels** | The bot must have been let in, as today. Reading and pressing go through the one read rule (`authz.rs`), so someone kept out of the channel gets neither page nor buttons. A bot that's in two channels can carry words from one to the other, as any member can: the Add sheet says what else it reads |
| **Links** | `https` only. The real host is always written beside the text, and the app asks before the first visit (`links.rs` does this for misleading links in messages) |
| **Images** | The app never fetches from a bot's address: that would tell its owner who looked, from where and when. The bot uploads to our server, which re-makes the picture and serves it only to the channel's readers |
| **Posing as YAPP** | The line above the page is ours and can't be covered. No block looks like our dialogs, badges or sign-in. Only `people` and a row's `person` draw someone's picture, from an id. Panel titles get the checks app names have |
| **Asking for passwords** | A form always says "Goes to Server watch, run by Bo" and has no hidden-text field. **Weak spot:** someone may still type one |
| **A button that breaks something** | *Asks:* it has to be a named action, which chosen roles press or approve. A plain button is for harmless things |
| **Stopping it** | Remove the panel, disable the app, or the server's kill switch. From slice 2, all three empty open screens at once |
| **Reporting** | Reports know messages, people and friend requests, not panels (`reports.rs`). **Report this panel** has to exist before strangers meet other people's bots on our server |

**First:** before slice 1, an amendment to [ADR-0016](../adr/0016-extensions.md) and new rows in the threat model.
Before slice 3, a security review by someone who didn't write it.

## 5. People's own AI

**A bot with its owner's model and key.** It runs where its owner runs it, calls whatever model they like, and sends the
result to a panel. **YAPP never asks for, holds or sees the key.** The manifest's `[[config]]` fields are read but used
by nothing today; if we build them, a key must never go there, and the guide says so.

**What such a bot lacks today:**

1. **Time**, the one real blocker. A private answer must come within 3 seconds. Slice 4 gives it 2 minutes.
2. **Reading less.** `messages:read` means every public channel. Commands, buttons and forms need no reading at all. A
   scope for "only when I'm mentioned" would be a good next step, outside this plan.
3. **Being open about it.** Any bot may send words somewhere: to a model, a spreadsheet, a translation service. So the
   manifest gets one general `data_note`, in the bot's own words ("Questions go to a model Bo pays for"). It shows when
   installing and adding, on the app card, and always under the panel's own line, since most people who press never saw
   the Add sheet. It reads "Nook says: …", because we can't check it.

**The MCP server** lets a person's own AI tool **read** as that person, and should stay so. What could help is a small
bridge on the owner's computer, `yapp-cli app mcp`, that sets a panel under the **bot's** token and name (slice 8).

**What we don't build:** a model picker, a place for keys, prompts, "ask AI" anywhere in the app, memory, agents of our
own, or any call to a model from our server.

## 6. Why this way

**Picked: grow widgets into panels.** The server keeps the page and we draw it. Most of it exists, it's safe by design,
and it works while the bot is off. **Not picked:** asking the bot each time someone opens the page (empty when the bot is
off, and it tells the bot who looked), and a web page in a frame (a browser in a lean app, strangers' code and tracking;
AGENT.md rules it out). **The weak side:** every panel looks like YAPP, and someone will want the one thing we don't have.

**What would make this fail**, worst first:

1. **Nobody builds one.** The founder's friends may play games, not write bots. So slice 1 brings a panel that's useful
   as it is, and we stop and look after slice 3.
2. **Nobody opens the tab.** A bot can post a message that leads to its panel; if that isn't enough, slice 7 moves up.
3. **A graveyard.** Bots on laptops stop, and the pages stay. So the age is always shown, a channel has five at most,
   and a panel nobody has filled for 30 days asks a manager whether it should go.

## 7. Slices

| | What | Useful alone | Days (a guess) |
|---|---|---|---|
| **1a** | **The server.** `app_panels` and its rules, `GET /v1/bot/panels` and `PUT`, a page's limits, `rows` checked, `panel.changed`, added and removed events, last heard from, `take_there`, a minute to undo, the audit log | Nothing yet on its own | 2 |
| **1b** | **The app.** Tabs under the header, the line above, Panels in Details and the Add sheet, unread on Chat, private answers and `take_there`, the states in section 1 | A panel made of today's blocks | 2 |
| **1c** | **Rows drawn**, with their movement and what a screen reader says; buttons on one line; `Panel` and `Row` in `yapp-bot`; **Game night gets Scores**, with its two buttons | The friends see who's ahead and start a game from there | 1–2 |
| **2** | Made for being live: own limits, page in memory, spread fetches, `fresh_for`, pause and kill clear open screens. A test with 200 people looking | A page can change every few seconds without hurting chat | 1–2 |
| **3** (*asks:* before 2) | `tone`, `icon` and `button` in a row; link; `data_note`; a TypeScript starter in `yapp-cli app new`; a guide that builds the game server panel | **A friend can make their own** | 2 |
| | *Two weeks of use, then decide* | | |
| **4** | A private answer may take up to 2 minutes. **Report this panel** (moves up to slice 3 if strangers come first) | People's own AI helpers work properly | 2 |
| **5** | Forms: up to 5 fields, with the kinds and checks commands have (`command_options.rs`), and the word filter | Add a task, sign up, ask a question | 1–2 |
| **6** | Chart, then image with upload | Dashboards | 2 |
| **7** | Show a panel beside the chat; a workspace panel with its own row in the sidebar | A home for the whole server | 2 |
| **8** (*asks:* right after them) | `yapp-cli app mcp` | An AI tool keeps a panel without code, and may look and ask | 1 |

**Slice 1 is 5 to 6 days, not the 2 first written here.** The first guess left out rows, the events, last heard from,
unread, Undo, the way to the chat and most states. It's three pull requests. If it must shrink, Undo and movement wait.

**Why Scores first.** Game night already keeps each channel's scores (`scores.rs`), so the slice tests the panel and not
a new bot. It needs the `widgets` scope, so an admin approves the upgrade once. **Go on after slice 3 if** at least two
panels not made by us are in use, or friends open Scores unprompted. We collect no usage data, so we ask.

## 8. Later, and where Play begins

- **Panels without code (M5 Studio).** The same blocks, put together by a person in the app, with data we already have. So
  the page format must not assume that a bot owns it.
- **Play begins** where a page must draw freely, react within a fraction of a second, or show each player something else.

**Decided here:** the word is **Panel** in the app. The `widgets` scope covers it, since a person says yes to each
channel; its text at install changes to say so. Text channels first; voice channels and forums when someone asks; not in
direct messages, where bots can't be. Widgets in Details stay. Adding and removing are in the audit log, updates aren't.

**Not checked:** the examples (not compiled), how a 150-block page scrolls on a slow computer, memory with many panels
held on the server, and what it takes in GPUI to line up columns across rows and move them.

## 9. What is decided

**By the founder (2026-12-23):** a tab in the channel, so chat and panel aren't seen together until slice 7. Game night's
Scores first. Whoever may manage the channel adds one. Slices 1 to 3, then two weeks of use. General, not specialized.

**The designer's three picks, confirmed by the founder the same day:**

1. **Tabs in their own row under the header**, not inside it: room for five, and the topic stays. It costs 36 px, only in
   channels with panels.
2. **"Add a panel" in Details**, not a plus in every header for something people do once.
3. **A press can lead to the chat** when the bot asks for it, instead of always staying with a line that says so.

[slack]: https://docs.slack.dev/surfaces/app-home
