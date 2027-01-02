# App panels, and making your own: the build spec

**Status: approved by the founder** (panels 2026-12-23; the whole and its order 2026-12-24: "this is the plan"). Slice 1a
is being built, the rest starts right after 0.0.7. Three choices are still open (section 14) and written here with a pick.
A second reader's points, as a builder and as someone misusing it, are worked in, and what the test lab's bot couldn't do
well (2026-12-24).

**Two documents, one truth.** This one says **how** steps 1 to 3 are built. [Panels, asks and
consoles](2026-12-24-panels-and-consoles.md) says **why**, the order of all steps, and steps 4 to 8. Where they differ on
steps 1 to 3, this one is right. It replaces the panels plan that stood here.

Today's code was read at 67b69efc. *Not checked* marks what nobody has tried. Sizes (S, M, L) are guesses.

**In short.** A panel is a tab beside a channel's chat. A bot sends a page made of our blocks, the server keeps it, the
app draws it. Nothing of the maker's runs on a reader's computer. Then anyone can make one with their own AI: a small
program reads one line and prints one line, and our helper does the rest. YAPP has no AI of its own.

**The rule for every part:** at least three clearly different uses, never named after one, and nothing in the app or
server knows a certain bot.

## 1. What people see

```
 Friends / # games                                              ( bell  pin  people  details )
  Chat 3   [ Scores ]   Thursday                                                        [ + ]
 ─────────────────────────────────────────────────────────────────────────────────────────────
  Scores · Game night [Official] · changed 2 min ago                                    [ ⋯ ]
  1  (A) Ada    You   ████████████████  14
  2  (B) Bo           ████████████      11
  [ Start a quiz ]  [ Ask for a duel ]
```

- A text channel with a panel gets a **row of tabs**, 36 px, under its header. Without one it looks as today. Voice
  channels, forums and direct messages have none for now.
- **Chat comes first.** A channel always opens on Chat. A panel never pings, makes no sound and makes nothing unread.
  While someone is on a panel, messages stay unread and Chat shows how many.
- **The line above the page is ours,** always there: title, bot, Bot or Official, when it changed. The name opens the app
  card. ⋯ has *Copy as text*, *About this app*, and for those who may: *Show to everyone*, *Remove from this channel*.
- **Adding:** Details › Panels › **Add a panel**, the same in ⌘K and the channel's menu, and the + in the tab row (in the header while a channel has no panels). The
  sheet lists panels of installed apps, whose each is, and what its bot may do. A bot that can't see this private channel
  is listed, switched off, with a way to let it in for whoever may. At most 5 in a channel, in the order added; trials
  and stopped ones count.
- **A panel starts as a trial,** the only button in the sheet: whoever adds it sees it alone, with a line that says so
  and *Show to everyone* beside it. So nobody shows a channel something they haven't seen.
- **Removing** asks first: "Remove Scores from #games? You can add it again." In a private channel the bot stays when its
  panel goes, so the question says that it's still in, what it can read, and where to take it out. If it was let in for
  this trial, the same question offers to remove both.
- **Letting a bot in** says what it gets, also that it can read what was written before. Until it's known what the bot
  may do, nobody can let it in.

| State | What shows |
|---|---|
| Loading | The tab at once, then grey lines after 300 ms |
| Couldn't load | Our "couldn't load" page with Try again (`ui/load_failed.rs`). A page we already had stays, with a line above it |
| Nothing sent yet | "Team sheet hasn't put anything here yet." For the one who added it: "Is its program running?" |
| Empty page (`[]`) | "Nothing here right now." |
| Quiet | The last page, faded, under "Not heard from since 20:41. This is what was true then." Buttons still work, since the bot may be fine |
| You're offline | The page you had, "You're offline", buttons off. Pages are held in memory only, and dropped with the channel |
| It goes while you look | Chat opens, with one line: "Scores was removed", "Game night was stopped", "Game night can't see this channel any more", or if we don't know, "Scores isn't here any more" |
| A part this app doesn't know | "This part needs a newer YAPP", once for each run of them. Today it's left out (`app_nodes.rs`) |

## 2. The parts of a page

A page is a list of blocks, `WidgetNode` in `crates/protocol/src/widgets.rs`, the same type that widgets in Details and
cards use.

| Block | Three uses | When |
|---|---|---|
| heading, text, list, key and value, progress, divider, time, people, channel, button | There today | Step 1 |
| **rows** | Scores, lifts with free seats, machines, tasks | Step 1 |
| **link** | A map, a document, a shop's order page | Step 2 |
| **chart** | Memory, how wet the soil is, who came each week | `chart.v1`, below |
| **small text** | What the colours mean, "twice a day at most", that it's a pretend shop | `panels.v2`, below |
| form, picture | A sign-up, a floor plan | When two makers ask |

**Rows** ship whole in step 1, so there's never an app that knows rows but not their buttons:

```rust
Rows { rows: Vec<PanelRow> }                 // "type": "rows", 1 to 50
pub struct PanelRow {
    pub id: String,                          // the bot's own name for it, unique in the page, written as a custom_id is
    pub lead: Option<String>,                // up to 4 characters: "1", "Fri"
    pub icon: Option<RowIcon>,               // one of ours, below
    pub person: Option<UserId>,              // draws the picture, and the name if there's no title
    pub title: Option<String>,               // up to 80. A person or a title is needed
    pub note: Option<String>,                // up to 120, under the title
    pub value: Option<String>,               // up to 24, on the right: "14", "−4°", "1 h 12 min"
    pub value_note: Option<String>,          // up to 40, under the value
    pub at: Option<OffsetDateTime>,          // a moment, in the reader's own zone: below
    pub tone: Option<RowTone>,               // good, busy, warning, bad, off, unsure: a shape and a colour on the value
    pub bar: Option<u8>,                     // 0 to 100. The bot decides what full means
    pub runs: Option<Runs>,                  // from and until, a year apart at most: below
    pub button: Option<RowButton>,           // custom_id, label, style, on: below
}
```

- **`at`** is the value when there's none ("18:00"). With a value it stands under it, after `value_note`: "Down", and
  below it "since 20:41". A server, a lift that leaves, a task that's due.
- **`tone`:** `warning` is "runs, but something's wrong". `unsure` is "we don't know": a machine nobody can reach, a guest
  who hasn't answered, a parcel without news. Without a value the shape stands alone, and a screen reader says the word.
- **`on`** lists the people the button is on for. For them it's drawn as pressed in, with a tick, and read as "pressed".
  The bot decides what the next press does. "I'm in", "I'm on it", a vote, a seat. The ids are as open as those in
  `people`.
- **`runs`** is for something with a known end: a print, a song, a break, a countdown. The app moves the bar and counts
  down by itself, so the whole of it is one page. The time left stands where `at` would, the value if there's none, else
  under it. After the end it's "any moment now", never "done": only the bot knows. An app from before it drops the field
  and shows `bar`, standing still, so a bot sends both, and the SDK does that by itself.
- **A press names its row,** so every row's button may be called "in".

**The first 16 icons:** person, people, clock, calendar, place, home, car, food, game, trophy, music, book, computer, tool,
money, star. Ten are new files in `assets/icons`, from the set we have. Both lists will grow, and one value an app doesn't
know would fail the whole page (`kinds.rs` reads a known block strictly). So `RowIcon` and `RowTone` end in
`#[serde(other)] Unknown`, as `ButtonStyle` does: drawn as no icon and no tone, and refused from bots.

The app lines up the columns, marks the reader's own row, and moves a row that changed place, unless motion is
reduced. It never sorts or counts. A person the reader can't see is "Someone else", with no picture, by the rule `people`
follows today (`cards::Reader`). **The mark for "you" has to look like something words can't imitate:** a bot can write
"You" in `lead` or `title`, so the word alone says nothing. It's a tinted ground across the row with a bar in the page's
margin, where no block reaches, and "You" in a filled shape.

**`panels.v2`** added two pictures, code and box. An app from before shows none in their place. An older server refuses a
word it doesn't know, so the SDK leaves the picture out there, and the row stays.

**A row without a button ends with its value,** at the page's edge, and rows with one line their values up beside the
buttons. Only where a row has a bar and a button both does every row with a bar leave that room, so the bars stay as long
as each other and can be compared.

**Small text** is a text with `small: true`: a remark, small and grey.

- **After `lines`** it stands at the foot of their box, one for each. Not if a sheet comes live: YAPP's own words are
  there, and a bot's could pass for them, so then it's under the box.
- **After buttons** it stands beside the last, or under them where there's no room. Anywhere else it has its own line.
- **It's only a look.** An app from before `panels.v2` shows it like other text, and to an older server, which would refuse
  the field, the SDK sends the words without it.
- **A screen reader** reads it as any text: small to the eye isn't less said.

**How old a page is** stands over it. It's "changed" and since when, but on a page with a chart "heard from" and since when:
of something measured it matters how old it is, also if nothing changed.

**Chart** is numbers over time, one to three series with the same steps, as a line or as bars:

```rust
Chart { label, unit, shape,                  // line, bars
        from, every_seconds,                 // the first number's moment, and a second to a year between two
        low, high,                           // where the axis ends, unless a number goes further
        limit: Option<{ at, label }>,        // one line across that means something
        series: Vec<{ name, values }> }      // 2 to 120 each, and as many in each; null where there's none
```

- **A gap isn't zero.** A line has a hole there, a zero bar is flat and a missing one isn't there, and it reads "no number".
- **It can't hide what it does with the axis.** Low and high are always written. Bars always grow from zero, whatever `low`
  says. A number outside `low` and `high` makes the axis longer, it's never cut off. Numbers with next to nothing between
  them count as the same all along: the axis begins at zero or makes room for a whole one, so its ends always read apart.
- **Numbers go as they came** (`serde_json::Number`), up to 1,000,000,000,000 either way, and none nearer to zero than
  1e-300 that isn't zero. Only the app rounds, to write them.
- **At most 8 charts on a page:** each is drawn and measured anew whenever the page is, and is a Tab stop.
- **The app draws all of it:** three colours of its own, each with a contrast of 3 to 1 or more in both themes, and lines that
  go differently too (whole, dashed, dotted; bars filled, striped, light). A bot chooses none of it. The first, one between and
  the last moment stand under it on the reader's own clock, and the last is "now" while it is.
- **The limit's words** stand by its line where nothing is drawn, over or under it, left or right. Where there's no such place
  they stand beside the title.
- **One Tab stop.** ← and → read its steps, Home and End go to the ends, and the pointer reads what it's over. The keys stay on
  a moment when newer numbers come. A screen reader hears what it's about, the number now, the lowest, the highest, and which
  side of the limit it's on. It can't know which side is the bad one: the label says that. What the bot wrote is in quotes
  there, and the side comes before the limit's name, so a bot's words can't pass for what the app found.
- **Beside the plot numbers are whole while the plot keeps half the page's width.** Where it wouldn't, they're written short,
  all the same way and 8 characters at most: the unit goes first, then it's three digits in thousands, millions and so on
  ("240 bn"), or "2e-7" under one. Read with the pointer, the keys or a screen reader they stay whole.
- **Only on panels,** like rows, and not in a list. `yapp_client_core::chart` works out places and words, so every app says
  the same.
- **An older server** refuses a page with a block it doesn't know, so it says `chart.v1` in `BotSelfDto.features`. The SDK leaves
  charts out where that's missing, says so once in the log, and asks again when the bot is connected again.

**Limits for a page:** 24 KB of content, counted as we store it, without the maker's spaces (a request may be 32 KB,
`MAX_REQUEST_BYTES`), 150 blocks (a row counts as one), 12,000 characters, 15 buttons besides one in each row, 200 people,
those on rows and in `on` too. Outside rows each `custom_id` is used once. Cards and widgets keep theirs, and **rows are
refused in them**: an older app would leave a hole there. What buttons learn later goes on a row's button only, so widgets
and cards stay as they are.

**Link:** `label` and an `https` address, at most 10. The real host is always written beside the label, and the app asks
before the first visit, as `links.rs` does for misleading links. The app fetches nothing from it.

**Drawing.** Colours, sizes and spacing come from `theme.rs`, so light and dark follow. A tone has a shape as well as a
colour. The page is at most 720 px wide, on the left, and scrolls by itself. Under 480 px of its own width (a window may
be 560, `NARROWEST_WINDOW`) the bar goes under the title and a row's button gets its own line. Buttons after one another
share a line and wrap. Titles and notes wrap to two lines, then end in "…" with the whole text in a tooltip and for screen
readers.

## 3. What a bot sends and gets

**Manifest.** A panel is a `[[widgets]]` entry with `slot = "channel.panel"`, under the `widgets` scope we have. It's
refused before 1b-1. `HOST_API` goes from 1.0.0 to 1.1.0. `^1` still fits, as in every template and official bot, and
stays what we tell people to write: after a rollback, an app that says `^1.1` offers nothing at all. Checked 24 December
2026: every range in use is `^1`. A title may not be one of our own tab names (Chat, Panels, Details). Nor may it hold a
word that app names can't (`reserved_word_in`), unless a server admin made the app.

**The wire, all of it built in 1a** (`crates/protocol/src/panels.rs`, a golden file for each), so server and app are built
against the same thing. `quiet_since`, `added_by`, `why`, `went`, `take_there` and `mended` may be left out.

```
GET /v1/bot/panels                                  where people added it
    {"panels": [{"channel_id", "panel_id", "state": "shown", "rev": 41}]}
PUT /v1/bot/channels/{id}/panels/{panel_id}         fresh_for: 60 to 604,800 seconds, may be left out
    {"content": [...], "fresh_for": 180}  ->  {"rev": 42, "changed": true, "mended": [...]}
DELETE the same                                     back to "nothing here yet"; the tab stays  ->  {"rev": 43}

GET /v1/channels/{id}/panels                        state: shown, trying. why (it isn't running): stopped, bot_left
    {"panels": [{"installation_id", "panel_id", "title", "bot": {...}, "state", "why", "rev", "added_by", "quiet_since"}]}
GET /v1/channels/{id}/panels/available              left: how many more fit
    {"panels": [{"installation_id", "panel_id", "title", "bot": {...}, "bot_reads": true}], "left": 3}
GET /v1/channels/{id}/panels/{installation}/{panel}?rev=42
    {"type": "page", "rev": 42, "content": [...], "changed_at", "sent_at", "quiet_since", "now"}
    {"type": "unchanged", "rev": 42, "sent_at", "quiet_since"}       you have it already
    {"type": "nothing", "rev": 43}                                   nothing sent yet, or cleared

panels.changed          {"channel_id", "went": [{"installation_id", "panel_id", "why"}]}
                                                    why: removed, stopped, bot_left
panel.changed           {"channel_id", "installation_id", "panel_id", "rev"}
interaction.answered    today's, and "take_there": the id of the message to open
```

- **A press** is today's `widget_button`, both ways, with the panel's id as `widget_id` and a new `row` when the button is
  in one. No new kind, so today's SDKs understand it.
- **An answer** (`POST /v1/bot/interactions/{id}/answer`) may say `take_there: true` with a message in the channel: the
  one who pressed goes to it, if still on the panel. `later: true` asks for more time first ([ADR-0016](../adr/0016-extensions.md), section 7).
  The server keeps with each press whether it was on a panel (`app_interactions.from_panel`), and refuses `take_there` for
  any other. **In a trial every answer comes to the one who pressed alone** (`from_trial`), as private answers do: its
  words, without buttons, not kept, and `take_there` goes nowhere. The bot's `message` is left out of what it gets back.
- **Events** `panel.added` and `panel.removed` carry channel and panel, and need no subscription. `queue::take` drops a
  kind it doesn't know, so they get their own case beside `app.ping`, with the check that the bot may read the channel.
  They are a hint: the list is the truth.
- **`rev` never comes back,** also when the bot clears its page or a panel is added again: it's the time of the change in
  milliseconds, or one more than before. Of its own panel alone, so it tells a bot nothing of others. After a reconnect the
  app asks without `rev`, since a restored backup may count again.
- `PUT` needs: the bot may read the channel, a person added the panel there, and the approved manifest has it. It doesn't
  need the right to post: a panel in an announcement channel is fine. Answering in the channel still does.
- **The same page again is no change:** the server compares a SHA-256 and notes only the time. Most bots do that mostly.
- `WidgetSlot` is checked wherever an id is looked up. `declaring()` in `apps/widgets.rs` goes by id alone, so today's
  `PUT …/widgets/…` would take a panel's id, and Details would show it.

**Errors say what to change, all of them at once.** Today `widget_tree.rs` stops at the first problem, and a field it
doesn't know is dropped without a word (ADR-0016 says so). For panels the answer is `400` `invalid_page` with `problems`
in `ErrorDetail`, at most 20:

```json
{"at": "content[2].rows[0].colour", "what": "There is no field `colour` here.", "fix": "Did you mean `tone`?"}
```

**Words are mended, not refused.** One invisible character in a player's name must not turn off a page about the whole
game. In a page's texts we take out what nobody can see, make a line break in a one-line text a space, and cut what's too
long with "…". An optional text with nothing left is left out. A heading, a key, a value or a row's only name with nothing
in it becomes "–". The answer lists each in `mended`, in the same shape as `problems`. A missing field, an empty paragraph
or button, names the bot gives (`id`, `custom_id`), kinds, numbers and the page's limits are still refused.

**One place knows the blocks:** a new crate, `crates/app-content`, for the server, `yapp-cli` and the tests. In two
layers:

- **The core** is today's checker on typed blocks, moved whole with `label` and `custom`, for widgets, cards and panels,
  each with its limits. It collects every problem in reading order. Widgets and cards report the first, in today's words,
  and still ignore unknown fields.
- **A front for panels only** reads the raw JSON before it: unknown blocks and fields, wrong types, "did you mean", and
  the mending. Blocks that read well go on to the core.

The crate is AGPL, so what's Apache or MIT can't use it: not `yapp-bot`, not our examples. Its own tests check the
examples' pages, and that `yapp-bot` finds the same problems, in the same words, before a page is sent.

One table holds each block, its fields, limits, one line on what it's for, and an example. The front, the JSON Schema and
the page for AIs (section 7) come from it, and a test fails when a `WidgetNode` kind is missing.

**Older and newer.** The feature is `panels.v1`, in `ready` and `BotSelfDto.features`, listed from 1b-1 (1a only gives it
its name).

| | |
|---|---|
| Old app, new server | No tabs. Presses and messages as before. Frames go only to apps that named `panels.v1` (`Audience` in `hub.rs`) |
| New app, old server | No tabs, no Add a panel |
| New bot, old server | The manifest is refused with the field's name. The SDK asks `features` before it sets a page |
| New field on a known block | An old app drops it silently. So a field that would mislead by its absence is a new block |
| A known field | **Never changes its type, and never becomes needed or stops being it.** A change is a new field or block. Should we break that, an app shows "needs a newer YAPP" for that block or row, not for the page. What bots send stays strict |
| New word in a list (icon, tone, state, why) | Every such list has `Unknown`. A panel in an unknown state isn't shown |

## 4. The server

```sql
CREATE TABLE app_panels (
    installation_id uuid NOT NULL REFERENCES app_installations (id) ON DELETE CASCADE,
    panel_id        text NOT NULL,                    -- its id in the manifest
    channel_id      uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    added_by        uuid REFERENCES users (id) ON DELETE SET NULL,
    added_at        timestamptz NOT NULL DEFAULT now(),
    trying          boolean NOT NULL DEFAULT false,   -- only added_by sees what's in it
    content         jsonb,                            -- NULL: nothing sent yet
    content_hash    bytea,
    rev             bigint NOT NULL DEFAULT (extract(epoch FROM clock_timestamp()) * 1000)::bigint,
    fresh_for_s     integer,
    changed_at      timestamptz,
    sent_at         timestamptz,                      -- the last accepted PUT, to 10 seconds
    PRIMARY KEY (installation_id, panel_id, channel_id)
);
CREATE INDEX app_panels_by_channel ON app_panels (channel_id, added_at);
ALTER TABLE app_installations ADD COLUMN heard_at timestamptz;
```

A new file after 0085, whatever number is next. The same file gives the `audit_log` CHECK `panel_added`, `panel_shown` and
`panel_removed`, or the first Add fails. An older server refuses a database with this migration, so going back takes
`rollback.sh --restore`, which loses everything since the deploy. Widgets aren't moved: Details stays as it is.

| Route for people | Who | What |
|---|---|---|
| `GET` the list | Whoever reads the channel | The shown ones. Your own trials. With `Power::ManageChannels` also others' trials and stopped ones, by name |
| `GET` one | The same, but a trial only for the one trying | The page |
| `GET /v1/channels/{id}/panels/available` | `Power::ManageChannels` | What could be added, and whether its bot reads the channel |
| `POST /v1/channels/{id}/panels` | `Power::ManageChannels` | `{installation_id, panel_id, state}`: shown or trying. `201` with the panel as in the list. Only in text channels. Sixth, there already, or its bot can't read the channel: `409`, in plain words |
| `PATCH` one, `{"state": "shown"}` | The one trying it, **with `ManageChannels` at that moment** | Show it to everyone. The answer is the panel. Shown already: the same answer |
| `DELETE` one | `Power::ManageChannels`, or the one trying it | Gone, with its page. Also when the app is stopped or its bot lost the channel |

**A trial and other managers:** Details › Panels says "Ada is trying Thursday", with Remove, and doesn't show the page. If
Ada leaves, it stays there as "someone who left" until a manager removes it.

Every page and press checks `installation_live!`, the `widgets` scope and `readable_predicate!`, for the reader and for
the bot, as `commands::reachable` does. Someone kept out of the channel gets `404` for page and press alike. Adding,
showing and removing go in the audit log with `record_in_channel` and `name_in_log`, so a private channel stays private
there. Pages don't.

**A press** takes today's road, `InteractRequest::WidgetButton`: `pressable()` looks in `app_panels` too, by row and
button. The right to press is the right to see, plus `peace::ensure_may_act`. **What a press has the bot say in the channel needs
the right to use commands there** (`ChannelUse::Commands`), or a button would be the way around it. The event says
`private_only: true` when the one who pressed lacks it, so a bot can know before it begins something, and the right is
asked again when the answer comes: one for the channel is then refused (`403` `private_only`), one for them alone isn't.
**In steps 1 and 2 there are no roles on
buttons, and the guide says so: a plain button is for harmless things.** Step 3 brings roles. If the button is gone from
the newest page, the app says "That just changed" and fetches.

## 5. Updates

**The one new idea: only those who look are told.** Today `widgets.changed` goes to every app that may read the channel.
For a page that changes every few seconds that's wasteful, and wakes people's laptops.

1. Fetching a page means "I'm looking": the server remembers that session (a device) and panel for 90 seconds, in memory.
2. When a page changes, `panel.changed` goes to the connections of those sessions that are still subscribed to the
   channel, at most every **3 seconds** for each panel. So someone who loses the channel hears nothing more. The last
   change is always told.
3. The app waits a random 0 to 700 ms and fetches. After the reader's own press it doesn't wait.
4. While a panel is on screen in an active window, the app asks again every 60 seconds with `?rev=`. That renews the 90
   seconds, brings new times, and heals anything missed, a server restart included. In the background it stops asking, and
   asks at once when it's back.

The list of tabs is told to everyone in the channel with `panels.changed`: when one is added, removed or shown, when an
app is stopped, paused, killed, started, upgraded or removed, and when **its bot gains or loses the channel** (below).
Widgets have none of the last two today. Of a trial only the one trying it hears, with `went` too: another manager may
have taken it out. Each app that hears asks for the list, so a crowd hears a hundred people at a time, half a second apart,
and what changes meanwhile is one more round. An app that already is as someone wants it tells nobody, and one person stops
and starts apps as often as they make other small changes, 60 a minute.

**Not every change of a bot's channels goes through `AppState::access_changed` and `access_grew`,** checked in 1b-1. So
since 1b-2 the server listens in the hub, where the first four meet, and the others call by themselves
(`apps/panels/telling.rs`):

| A bot | Told by |
|---|---|
| gains a channel: added by name, a role, a changed access, a ban that ended | `access_grew` |
| is taken out by name, uninstalled, or its role was lowered | `access_changed` |
| loses it by the channel's access or a role | `hub.channels_lost` (`channel_access/reach.rs`) |
| is kept out itself | `hub.channel_lost` (`channel_bans/mod.rs`) |
| is kept out, or let back in, because its token's holder or its developer is (`bot_keepers`) | `lost` and `regained` in `channel_bans/mod.rs` |
| gets a new token from someone else (`rotate_token`), which may change what it's kept out of | `rotate_token` in `apps/http.rs`, and the member lists too |
| gets back in as a banned holder's account is deleted (`account/deletion.rs`) | `account/deletion.rs` |

Stopping isn't about channels: disable, enable, kill, pause, a new version and uninstalling each tell by themselves.
What the server's operator does with `yapp-server` on the command line runs beside the server and tells nobody. That
heals at the next ask, as each one checks everything.

**Limits.** Pages don't use the 30 writes a minute and 5,000 a day. **Every `PUT` and `DELETE` counts first, before we
read it:** 60 a minute for each installation, also unchanged and refused ones. Then, for changed pages: 20 a minute, one
every 2 seconds to each panel, and **50 MB a day**, so a page of 2 KB may change 25,000 times and one of 24 KB 2,000. An
unchanged page writes only `sent_at`, at most every 10 seconds. Over it: refused with when to try again, as today.

**Quiet.** We never say "online", only when we last heard. `heard_at` is any call with the bot's token, an open gateway or
a delivered webhook, at most one write a minute.

- With `fresh_for`: quiet when `sent_at` is older than that and 10 seconds. The page itself is what counts, not the bot.
- Without: quiet when the bot hasn't been heard from for an hour. A webhook bot has no reason to call, so for it only when
  the latest delivery also failed (`last_delivery_error`).
- One function on the server decides (`apps/panels/quiet.rs`), and sends `quiet_since`. A stopped panel has none. Apps don't compare clocks.
- Only for `runs`: a page comes with `now`, the time on the server, and the app counts by that clock, since its own may be
  wrong. A server from before doesn't say, and then its own has to do.
- What runs is drawn again when it looks different, at most once a second, only while it's in view in a window that shows
  (`panels/moving.rs`). A screen reader hears the time left when the keys come to the row, not each second.
- Gone for good? The age is always shown, and an admin removes it. We don't delete by ourselves.

**Private answers** ("You owe 200 kr") show on the panel under our line, "Only you see this", with a ×, by today's rules
(60 seconds, never stored, `client-core/src/interactions.rs`). The newest shows, and the one before once it's closed. So
do answers to a command or a widget, whose place is out of sight. If the reader has gone to Chat they show above the
composer. The app gives up after 4 seconds (`WAIT_FOR_ANSWER`); `later: true` moves that to 2 minutes from the press with
a new frame, `interaction.waiting`, and says "Scores is working on it…" in the same place. An older app says "didn't
answer", and still shows the answer when it comes.

## 6. Keyboard and screen readers

| Part | Keys | What a screen reader hears |
|---|---|---|
| Tabs | One Tab stop, ← → Home End (`ui/tabs.rs`). **Ctrl+Page Down** and **Ctrl+Page Up** go to the next and last tab from the message box, on Windows and Linux (Ctrl+Tab is taken: the last place you were). On a Mac, and everywhere: ⌘K finds the open channel's panels by name (only those, since we load no others). They go in `keys/table.rs` | "Scores, tab, 2 of 3". Chat adds "3 unread" |
| Page | Tab from the tabs. Arrows, Page Up and Down, Home and End scroll (`ui/scroll_keys.rs`). Esc goes to Chat, with focus in the message box. A part of its own for F6, once F6 is built ([keyboard plan](2026-12-23-keyboard-and-accessibility.md)) | A region: "Scores, from Game night, a bot" |
| Rows | **One Tab stop for the list,** ↑ ↓ Home End and the page keys to move, → or Enter to a row's button, ← back. Enter then presses it. 50 buttons aren't 50 stops | A list. "1, Ada, you, 14, 4 wins, 100 percent". The tone as a word: "Warning: 3.6 of 4 GB" |
| Buttons | Tab, then Enter or Space | Label, then "waiting for Team sheet", then the answer |
| Link | Tab, Enter | "Map, link to example.com" |
| Progress, time, people | Not a stop | As today on cards (`spoken` in `client-core/src/cards.rs`) |
| Add sheet, ⋯ | As all our sheets and menus | |

- **A new page is never read aloud** by itself, or a live page would talk all day. A private answer is, politely.
- **Focus holds on to the row's `id`** when a new page comes, not to its place. If the row is gone, the nearest one gets
  it: the row, not its button, so Enter can't press what nobody chose. The scroll place stays too. A button waiting for an answer stays the same button.
- **A press is for the row it began on.** A row may move away between down and up: held still, the pointer has pressed
  that row, wherever it is by then.
- A row must have a name, so the checker refuses one with neither `title` nor `person`.

## 7. Make your own, with your own AI (step 2)

Written for Ada, who can't code and has an AI. Ada needs the right to manage apps in the workspace.

1. **Settings › Apps › Make your own,** and under the list in *Add a panel*. A name, a channel, and which kind of computer
   keeps it going. The server makes the app itself, all of it or nothing: one panel that Ada tries, the scope `widgets`
   (and `messages:write` if Ada ticks the box for it), the id `ada.thursday`, and Ada as its developer. So **the AI writes
   no manifest,** and Ada approves what's on that page. It counts as one of Ada's 5 apps (`developers.rs`). A username that
   can't start an id gives `made-7f3a9c1e.thursday`: only for apps the server makes, and never shown.
2. **Copy for your AI.** One text, in English: the rules below, every block, the limits, and one whole example, Thursday.
   It's made from the table the check goes by, so the two agree. **The app brings it, and never takes it from the
   server** (changed 2026-12-25, before any release: it was `GET /v1/apps/panel-guide`). People paste it unread into an
   AI that may run commands, so whoever runs the server could have told that AI what to run. The helper checks with the
   app's own table anyway. The price: a server that's newer or older than the app may know a block that the text doesn't,
   or the other way round, and then its refusal says so. The app adds the panel's name and its channel, in quotes and 80
   characters at most, Ada's system and the line that checks it, on Ada's computer. That line and the one below have
   `$HOME` or `$env:APPDATA` for Ada's own folder, so Ada's user name isn't in them. If YAPP's data is elsewhere, the
   whole path is, and the page says that. The text ends: "Now ask what the panel should show, unless the person has said
   so already."
3. **The AI makes a folder:** a program and a `panel.toml`.
4. **One line to run it:** `…/yapp-panel run --server https://… --link K7QM-4M2B`, copied from the page with the address
   in it, and the path of the helper on this computer. The code gives the helper this bot's token, once (*The link*, below). `--link` again on another computer moves
   it there. **It's `rotate_token` by another door, so it runs the same checks for Ada again when it's used:** still
   managing apps, not an official bot, and reading every channel the bot reads. Then Ada is the token's holder, and it's
   in the audit log.
5. **Try it in private.** The panel is in the channel, but only Ada sees it (`trying`), with "Only you see this. **Show to
   everyone**". ⋯ › *See how it looks* shows it as it will be one day: when its program stops, with nothing on it, with
   long names, in a small window. The app changes the page it has, nothing is sent. Real buttons, real answers, but a `post` comes to Ada alone, marked, until it's shown.
6. **Problems** in the panel's ⋯ shows the latest thing that went wrong, with **Copy for your AI**: the problem, the
   block's rules, and the page as sent. It's what the checker refused, or the last 4 KB the program printed as errors,
   which the helper sends with anything that looks like a key taken out. Only the maker sees it. It goes with the next
   good page, or after a day. The app log can't hold it: that one never keeps content (`apps/app_log.rs`).

**The contract. One line of JSON in, one line out,** in any language:

```toml
run = ["python3", "panel.py"]     # never through a shell
every = "1m"                      # 10 s to 1 day. Without it: at the start, when it's added, and for each press
```

```json
{"why": "press", "channel": "0193…", "maker": "0193…", "button": "in", "row": "lift-2", "by": {"id": "0193…", "name": "Mira"}, "pressed_at": "2026-12-24T18:02:11Z"}
{"page": {"content": [], "fresh_for": 180}, "say": "See you Thursday!", "post": "Mira is in: 8 of 10."}
```

- `why` is `time`, `press` or `added`: the first page in a channel it came to while the helper ran. A channel it's in
  when the helper starts gets `time`, so a restart greets nobody. `channel` and `maker` are in every line, and in a
  check `"check": true`. The line is plain ASCII with `\u` escapes, so no system's encoding spoils a name. `stays =
  true`, a program that's started once and gets a line for each thing, isn't built: the helper says so. Each part of the
  answer may be left out. `say` is for the one who pressed, `post` is a message in the channel; with both, `say` wins
  the answer and `post` is an ordinary message. A panel never pings, so what people must hear about is a new `post`,
  each time: a second outage is news again. The page goes first, so chat never says more than the panel. While only the
  maker sees the panel, a `post` isn't posted: after a press the maker reads it alone, marked. Without the right to
  write in the chat the page still goes, and the helper's window says which box to tick. If it was the maker who
  pressed, YAPP says so to them too. `page` is exactly what the bot API takes: there's one format, not two.
- **The helper does the rest:** token, connection, retries, `later` when a press takes more than 2 seconds, and sending
  only changed pages. It runs **one at a time** for each folder, `app check` included, so a program may keep its notes
  in a plain file. 30 seconds for `time`. A press waits up to 90 seconds for its turn, and the program has to be done
  105 seconds after it; whoever waited too long is told, and it isn't run. 64 KB of answer. A program that fails three
  times waits longer and longer, an hour at most.
- **A program that's stopped has 3 seconds to finish its notes,** after too long and on Ctrl-C: on Mac and Linux it's
  told (`SIGTERM`), on Windows it isn't. Then it goes with all it started. What it started and left behind when it ended
  by itself goes on, as a game server must; its output has to go to a file or nowhere.
- The program never sees the token: it isn't in its environment, and the file is only for the helper's user (as
  `yapp-cli app install` keeps it today). A program of the same user could still read that file. We say so.

**`yapp-panel check`** runs the program once with `time` and prints every problem with its fix, `--json` for an AI
that runs commands. It never presses a button, since that may do something. It ends with 0 for a good page, 1 for one
that can't be shown and 2 if there was none.

**`yapp-panel keep`** starts it with the computer: a systemd user unit, a launchd agent, Windows Task Scheduler. *Not
checked* on any of the three.

**The program must run somewhere.** We don't host people's code. On a laptop it sleeps with the laptop, and the page goes
quiet. So the page says when, and **a press can wait**: a row's button with `keep = true` says "Saved. Team sheet gets it
when it's back", for up to a day. One for each person, row and button, the newest wins, 200 for each app. Never for an
ask.

- It goes out when the bot connects. A webhook bot gets it at the times we retry events (`retry_after`), until one works.
- **Then the whole press is checked again,** as if new: the person may read the channel and act there, and the button is
  still on the page, still with `keep`. If not, it's dropped. Bot and program get `pressed_at`, so a late "in" can be told
  from a new one.
- An older app says "didn't answer", though the press is saved.

**Examples to copy**, in `examples/panels/`, each checked in CI by the same checker: **Thursday** (first: who's coming,
free seats; no server needed) and **My server** (who plays, memory). Each in Python on its standard library. The page's JSON Schema, from the same table, is
`crates/app-content/panel-page.schema.json`.

**When a panel goes quiet, YAPP can say so in the chat.** Off until whoever adds it picks a time, 5 minutes to a day. One
message for each silence, changed in place when it's back: "Server watch was quiet from 20:41 to 22:10." It pings nobody.
YAPP writes no such line today, so it's a message by the bot's user with a new field `notice`, which only the server can
set. New apps draw it as "From YAPP", older ones as the bot's words, which are written to be true either way. The bot
can't edit or delete it. After a server start nobody counts as quiet until their time has passed again.

**What step 2 stores:** `app_link_codes` (only a keyed hash and until when), `app_linked_computers` (its name, since
when), `app_kept_presses`, `messages.notice`, and
on `app_panels` the latest problem, how long until quiet is said, and the message that said it. All go with the app.

**New routes:** `POST /v1/channels/{id}/panels/make` (the right to channels and to apps; the bot is called as its tab
is, unless `bot` says another name), `GET` and `POST
/v1/installations/{id}/link` for the maker (how the linking goes, and a new code), `POST /v1/installations/{id}/writes` for
whoever may approve apps, `POST /v1/app-links`, the guide, and `PUT /v1/bot/channels/{id}/panels/{panel_id}/problem` for the
helper.

### The link, and what the helper does with it

The contract between the server, the page and the helper (`yapp-panel run`), agreed on 25 December 2026.

**Least rights.** The app starts with `widgets` alone: it can show panels, get presses and answer the one who pressed. One
box adds `messages:write`, "**Write messages in the chat**", on the page or later on the app's page, for whoever may
approve apps. A `say` needs no more than `widgets`; a `post` without the box is refused with `missing_scope`, and the
helper says it in a sentence that names the box by those words. If other workspaces have the app too, only its maker may
tick the box, and each of them approves for itself. A second box comes once a game names the app as its program
([networked games](2026-12-25-networked-games.md), section 6).

**Uninstalled.** An app made here goes with the last workspace that has it, so its maker has room for another.

**The code.** 8 characters out of 30 that can't be mixed up (no I, L, O, U, 0 or 1), shown as `K7QM-4M2B`. It lives 10
minutes and works once. One for each app: a new one ends the last. 30 made a day for each person; 10 tries in 10 minutes
from each address, right or wrong. The server keeps a keyed hash.

**The trade.** `POST /v1/app-links`, without signing in:

```json
{"code": "K7QM-4M2B", "computer": "ADA-LAPTOP"}
{"token": "yapp_b_…", "installation_id": "0193…", "name": "Thursday", "maker": "0193…"}
```

- Small letters, spaces and dashes in the code don't matter. `computer` is the computer's own name, 1 to 40 characters
  without control characters. It often holds a person's name, so only the maker sees it: it isn't in the audit log, and
  admins don't get it.
- `404` with one sentence for every code that gives nothing: unknown, used, run out, or its maker may not any more. So a
  guess learns nothing. The maker's page says which it was. `429` has Retry-After.
- The checks of `rotate_token` run again for the maker, at that moment. The token before it ends at once, and an answer
  that got lost costs a new code.
- `maker` is the id of whoever made the panel. The program gets it in each line, to compare with who pressed: a restart
  can be for the maker alone, and nobody has to press first to be known.
- Where its panel is, the helper asks as ever: `GET /v1/bot/panels`. It doesn't guess the panel's id.

**The helper:**

- **It comes with the app:** `yapp-panel`, a small program beside it in every package. `yapp-cli app run` and `app check`
  are the same code. The app keeps a copy in its data folder and the line names that one, since the app's own folder
  moves (an AppImage) or gets in the way of an update (Windows). The copy is made when the line is shown, and renewed
  when a newer app starts. A running one goes on, and says in its window that there's a newer one. Nobody else may write
  where it is, or there's no line. For another kind of computer the page says to open it there.
- `yapp-panel run --server <address> --link <code> [folder]`. It takes `https`, or `http` to this computer only, and
  follows no redirect with the code.
- **Everything local comes before the trade,** so a mistake doesn't cost the code: `panel.toml` is there and reads, the
  folder's `.yapp/` takes a file and gives it back, and the program runs once without a server and its page passes.
- That run has `"check": true` beside `why`, so a program can leave out what it does to the world. It must answer with
  the same page as a real run. `yapp-panel check` does the same.
- It keeps the token outside the folder since 31 December 2026, in a folder of its own on this computer
  (`yapp-panel/tokens` in the system's folder for app data), for this user only: an AI works in the panel's folder, and
  people zip it. Each has a place that only its own folder names, by a random number, and is given for one server and
  one app; from a folder that was moved or copied, only after a question. So a folder from somebody else gets at no
  other's. A folder from before gives its token up at the next start, after one question, since nothing outside it says
  whose it is; where there's no terminal to ask in it goes on as it was, and says how to move it. Links in `.yapp` are
  never followed. A copy made before that still has a token that works, so the window says to link anew if the folder was
  ever given away. Where it can't be kept outside, it stays in `.yapp/bot-token`, and the helper says so and asks at each
  start. In the folder is
  `.yapp/link.toml`: server, installation, name, maker, this computer's name, and a random number it has for itself.
  Never the code. `.yapp` has a `.gitignore` of its own, so git leaves it alone. After that `yapp-panel run` is enough.
  `--link` in a folder linked to another app asks first, and so does a folder that was linked on another computer. Where
  there's nobody to ask it refuses.
- It warns in one sentence when the folder looks synced or shared, and goes on. The guide says: send `panel.toml` and your
  program to a friend, not `.yapp`.
- A refused token can mean several things, so it says only what's sure, and doesn't try again: "This computer isn't
  linked to Thursday any more. Someone linked another one, or removed the app. Get a new code in YAPP." An app that's
  switched off isn't that: the helper says so, asks every minute, and goes on once it's on again.
- After the computer slept, every page is due at once.
- It prints the server's sentences as they are.

**The line on the page is made in one place,** with the whole path of the helper's copy, quoted for the shell: `sh` and its
like, or PowerShell, which the page tells people to open on Windows. A path without anything to quote works in `cmd` too.
An app that updated itself on Windows from a version that didn't know the helper has none until the next one: the page
says so, with the way to the download.

## 8. Step 3, one level less deep: a bot's promise

"Send this reply?" The bot asks, chosen people answer, once. **No machine yet:** the card says that the bot promises.

- **An ask** belongs to an installation, an action and a channel, not to a panel, so removing a panel ends nothing: `POST
  /v1/bot/channels/{id}/asks` with an action's id, a title, the **exact thing** (text, up to 4,000 characters), `why`,
  whose words that is, and until when (7 days at most). The server freezes it. It's a message in the channel with an `ask`
  field and a plain sentence for older apps, which can't answer. The bot may take it back, not change it.
- **Actions** are declared once: `[[actions]]` with an id, a title, and fields with the kinds commands have, plus lowest,
  highest and unit. In `panel.toml` too: the helper proposes them with the bot's token, only for apps made in YAPP, as a
  new version. **Any change** to an action waits for an admin, sets its rules back to admins only and ends its open asks.
  `rules::upgrade()` compares only scopes today, so it compares a fingerprint of the actions as well.
- **Rules, under the roles we have.** Details › Panels › *Thursday* › **Who may do what**: for each action, which roles
  press and which say yes, one person or two. Starts with admins only. Looser takes `ManageApps`, the password, and the
  two-step code where it's on (`account::check_password` and `two_factor::check_sign_in`, as for an AI token). Nobody may
  open an action to a role they don't hold themselves, or they'd give themselves the yes by a detour. Tighter takes
  `ManageChannels`.
- **24 hours:** a yes counts only from a role held that long. `member_roles.created_at` knows. `memberships.role` has no
  time, so it gets `role_since`, set to now for everyone but the owner when we migrate. **So admins can say yes a day
  after the update,** and What's new says it.
- **Answers:** the first Yes or No recorded wins, in one transaction. With two people every yes is checked again when the
  last comes. No may carry a line back. The bot gets `ask.answered` with a fingerprint of the thing and compares it with
  its own.
- **What happened:** asks, answers, and what the bot reports, kept for the installation and action with their channel. The
  panel's ⋯ and the app's page open it, and each reader sees what's from channels they read. Kept as long as the audit
  log.
- **Stop everything:** any admin. All asks end, presses on actions stop, in the whole workspace, until an admin turns it
  on again with a password. Pages go on.
- **The card** has the dashed edge. The solid one is only for a machine's signature, so nothing in step 3 may draw it.

## 9. What steps 4 to 8 need from us now

1. **A panel may have several writers** (step 4: a section for each machine). So the app takes a page as one value from
   the server, never "the bot's page", and `rev` belongs to the panel.
2. **One connection for each bot** today (close `4010`). Nothing in the helper may assume it's the only one for ever, and
   a link code already names a computer.
3. **"Who's looking"** (section 5) is also what a live log needs: it starts when the first looks. Keep it apart from
   pages.
4. **An ask has a kind and a `by`** (bot or machine) from its first day, and its thing is a type with one variant, text.
5. **Answers are signed later.** The server keeps the fingerprint of what the approver's app drew with every answer.
6. **The helper and the runner are two programs.** The helper gets no way to run a named command, also not "for now".
7. **Nothing signs with a key in Postgres.** The signing key of step 4 is a file beside `two-factor.key`.
8. **The lab's pretend machine** (section 11) is the one step 4's runner is tested against, so its services and files have
   the names that the runner's example list uses.

## 10. What can go wrong

New rows for [the threat model](../security/threat-model.md), with the next free numbers, in the slice that builds each.
ADR-0016 gets one amendment in 1b-1, and one before step 3.

| Threat | What stops it | What's left |
|---|---|---|
| A panel passes for YAPP, or for another bot | Our line above it, closed blocks, titles without our tab names or reserved words, no block looks like our dialogs. The ask card can't be drawn from blocks | A title that sounds official |
| It asks for a password | No typing on a page. The guide and the app card say YAPP never asks there | Someone answers in chat |
| It shows up where nobody wanted it | A person who may manage the channel adds it and shows it, also after a trial. 5 at most. Every manager sees trials by name, and can remove any, stopped or not | A manager who adds everything |
| Someone without access reads or presses | One rule (`authz.rs`), checked for page, list, press, and again for a kept press. Frames only to connections subscribed to the channel. A trial's page is `404` to everyone else | A bot in two channels can carry words, as any member can |
| It tells the bot who looks | It isn't told, nor how many. The app fetches nothing from outside | A press names who pressed |
| It floods us | Every `PUT` counts before it's read, bytes a day, 3 seconds, only lookers | 200 people on a 24 KB page: 4 % of a core and 1.5 MB a second ([measured](../benchmarks/panels.md)) |
| A leaked link code | 10 minutes, once, few tries from one address, and using it ends the old token | Whoever gets it in time is the bot until the next link |
| An admin links a bot to read channels they can't | The code runs `rotate_token`'s checks for its maker when it's used, not only when it's made (`ensure_reads_as`) | If the bot is let into more later, its holder reads along, as with every bot today |
| A copied example or folder runs bad code | We don't open or run folders from the app. The guide says: only what your own AI or a friend made | A program does what its user may do. That's true of any program |
| An AI is misled by the page it's shown | *Copy for your AI* marks the page as data. YAPP sends nothing to an AI by itself | The AI |
| A false quiet message | Only the server sets `notice` | |

## 11. Tests, and the lab

GitHub runs the full suites, a slice runs what's near it.

- **`crates/app-content`:** every limit at its edge, all problems at once, "did you mean", each example in the table
  passes, random JSON never panics. Widgets' and cards' tests move unchanged, error words too: that's the proof that
  nothing else moved.
- **Wire:** golden files for everything in section 3. A page with a block from the future reads and writes back unchanged,
  one with a new icon or tone still opens.
- **Server** (`tests/panels.rs`, as `tests/widgets.rs`): someone who must be refused for every route; a trial seen by one,
  and not shown by someone who lost the right; removing a stopped one; a `rev` never seen twice; the slot mix-up of
  section 3; the same page twice changes nothing; three changes in a second give two frames; a killed app's tab goes at
  once, and one whose bot leaves the channel; 61 refused pages in a minute; quiet with and without `fresh_for`, and for a
  webhook bot; a manifest read after a rollback.
- **App:** window tests for each state in section 1 at 560 and 1280 px, light and dark; focus on a row that moves, and one
  that goes; Tab reaches everything once; what's spoken for a row; messages stay unread on a panel.
- **Helper:** a program that prints nonsense, nothing, 65 KB, or hangs; two presses at once; the token never in its
  environment.
- **By hand, on screen:** each slice with something to see, by keyboard only, and once with VoiceOver.

**The lab** (the founder, 2026-12-24) is our own first place to try things: `scripts/lab.sh`, on its own branch. A seeded
community, bots, and a pretend Linux machine in Docker with a game server that can be broken on command. It's being built
now, so section 12 says what it must do for each slice, not how it's called.

**Step 4's runner is tested against that machine:** restart the game, read its log, set its memory; break the game between
card and yes; stop the runner in the middle; a list changed by hand; two machines with one key; a bot that runs as the
runner's user. Each is a test that runs by itself, not a walk.

**What a container can't show, and where we try it:**

| Can't show | Where instead |
|---|---|
| systemd, as an ordinary machine has it. A plain container has none, so the lab restarts its game another way | A Linux virtual machine or a small rented server, before 2g and again before step 4 is let out. Renting costs money: the founder decides |
| A reboot: does it start by itself? | The same machine for Linux. The founder's Mac, and a real Windows computer, for theirs (2g) |
| A power cut: is "started" really on the disk? | A virtual machine switched off hard, 50 times, by a script (step 4). Stopping a container keeps what the system had not yet written |
| macOS and Windows | Real ones, in 2d and 2g |
| A laptop that sleeps and wakes on another network | The founder's laptop, in 2f |
| Real people finding it useful | Friends: Scores after 1f, a friend's game server for two weeks after the lab, and two people who can't code for 2e |

**The real test of step 2** is the last line: two people who can't code make one with their own AI, without help from us.
We watch, and fix the guide where they get stuck. No lab can answer that.

## 12. Slices, one pull request each

| | Slice | After it | Size | Tried in the lab |
|---|---|---|---|---|
| **1a** | The wire of section 3 with golden files, `rows`, and `crates/app-content`: the checks move, the front for panels, the table | Nothing to see | L | The lab's bots, with their widgets and cards, work as before |
| **1b-1** | Server: ADR and threat rows, slot, `HOST_API` 1.1, table, routes with trials, press, events, limits, audit | Nothing to see: no app declares a panel | L | A bot sets a page by API, and someone tries what they may not |
| **1b-2** | Server: lookers, both frames, `heard_at` and quiet, tabs told when an app stops or its bot leaves | Nothing to see | M | 200 pretend readers, 24 KB, a change every 3 seconds, for a minute: [the numbers](../benchmarks/panels.md) |
| **1c** | App: tabs, the page with today's blocks, states, presses, private answers, `take_there`, unread, ⌘K and the tab keys | Nothing to see until one is added | L | Seeded panels, one in each state of section 1. Stop a bot, kill an app, stop the server |
| **1d** | App: rows drawn, moving, spoken, by keyboard; buttons on a line; narrow | The same | M | A seeded page with 50 rows that change place, and long names |
| **1e** | App: Add a panel (Details, ⌘K, menu, +), remove, words for the scope at install (`app_scopes.rs`) | An admin can add panels | M | As owner, as member, and with a bot that can't see a private channel |
| **1f** | SDK `Panel` and `Row`; **Game night gets Scores** with its two buttons. Asks for `widgets`, so admins approve once | **Friends see who's ahead** | M | A seeded month of games. Then friends |
| | *Look: do people open the tab?* | | | |
| **2a** | `later`: an answer may take 2 minutes | Slow bots work, everywhere | S | A bot that answers after 1, 20 and 130 seconds |
| **2b** | App: trying in private (the server knows it since 1b-1), and looking at it as quiet, empty, long, narrow | Any maker can test on a real server | S to M | Two seeded people side by side: one sees it, one doesn't |
| **2c** | Make your own: the page in Settings, the app made by the server, link codes with their threat row | Hidden until the helper shipped | M | A code used twice, late, from another machine, and by an admin who lost the role or can't read one of the bot's channels |
| **2d** | The helper: `run`, `check`, the contract, and its place beside the app (built; not walked on Windows or Linux yet) | Works from the line in YAPP | L | On the pretend machine: it shows the game, and the game is broken on command |
| **2e** | The guide for AIs from the table, JSON Schema, Copy for your AI, Problems, the two examples | **Ada makes one** | M | Both examples run there. Whether an AI gets it right: by hand, then two people |
| **2f** | A press can wait (`keep`) | Thursday works with a sleeping laptop | M | The machine is stopped, presses come, one person is removed from the channel, it starts again |
| **2g** | `yapp-panel keep` on three systems | It survives a restart | M | No: section 11 says where |
| **2h** | Quiet, said in the chat | A dead machine is noticed | M | The machine is stopped for longer than its time, and started. The server is restarted meanwhile |
| **2i** | `link` | Maps and documents | S | A seeded page with a link that says one host and goes to another |
| | *Go on when two people made one without us. If not, stop here* | | | |
| **3a** | ADR, threat rows, read by someone who didn't write them. Server: actions, fingerprint of a version | Nothing to see | M | An app update that changes an action |
| **3b** | Server: rules, `role_since`, 24 hours, password | Nothing to see | M | Seeded roles: one old, one an hour old |
| **3c** | Server: asks, answers, two people, taken back, expired | Nothing to see | L | A bot that asks, and pretend people who answer at the same moment |
| **3d** | App: Who may do what | Admins set rules | M | As owner, admin, helper |
| **3e** | App: the card, Activity, by keyboard | **A bot can ask for a yes** | L | A seeded support inbox with the exact text |
| **3f** | What happened, Stop everything, `ask` in the SDK and the contract | Step 3 is whole | M | Stop everything while asks are open |

**1d:** the mark on the reader's own row is the app's own shape, not only a word (section 2). **1f:** `yapp-bot` and Game
night can't use `crates/app-content` (section 3). The SDK checks a page itself, with rules of its own, and a test in
`crates/app-content` sends made-up pages through both: they must say the same.

1c can start against the golden files once 1a is in, and runs against a server from 1b-1: without frames it asks every 60
seconds. 1b-2 goes beside it. 2a, 2b and 2i wait for nothing but step 1.

**Step 0** is being built with the lab: its bot, Server watch from today's parts, watches the pretend machine. `yapp-cli`
as a download was the other half of step 0. The helper comes with the app instead (section 7), so nobody needs it for a
panel.

## 13. What I cut, and why

- **Undo after removing.** We ask first instead. Adding it again takes two presses, and the bot fills it.
- **Keeping pages in memory and storing every 30 seconds.** The limits hold the cost down, with nothing to lose in a
  crash.
- **A preview without a server.** Trying in private is more honest: real buttons, real people's names, one way to draw.
  `app check` covers the rest without a server.
- **A manifest for the AI to write.** The server makes it. Makers who want commands or events use `app new`, as today.
- **Running or opening folders from the app.** One press would run a stranger's program.
- **Sorting tabs, asking about old panels after 30 days, Report this panel.** The last has to come before a shared app's
  panels meet strangers on our server.
- **A panel beside the chat, a panel for the whole workspace, forms, charts, pictures.** When asked for, in that order.
- **Never, or not here:** free drawing (that's [Play](2026-12-18-play.md)), a page for each person, web pages in a frame,
  a model picker, a place for keys, any call to an AI from our server.

## 14. Choices

**Decided by the founder:** a tab in the channel under its header, Chat first, Add a panel in Details, Scores first,
whoever may manage the channel adds one, a press may lead to the chat (2026-12-23). Our own lab is the first place to try,
a friend's server comes after (2026-12-24).

**Open, with my pick:**

1. **The machine's list on Linux first, Windows and Mac at step 6?** *Yes.* Nothing in steps 1 to 3 depends on it: pages,
   the helper and promises are for all three from the start.
2. **Which example do people copy first?** *The sports team.* It's why presses can wait (2f). If the answer is *the
   server*, 2f can come after step 3.
3. **An outside look, paid, before step 8?** *Yes,* and the founder sees the price first. Nothing here waits for it.
