# Lines, charts and Northside: what panels need to show a machine

**Status: approved by the founder (2026-12-25), being built.** Northside is a made-up place whose bots show what people
can build with panels: a game server, a rented server, code, printers, a band, a shop, a greenhouse, a team and a
weather station. This says which parts of YAPP that needs, how they work, and how the place itself is made. It extends
[panels, asks and consoles](2026-12-24-panels-and-consoles.md) (section 6 there, step 7) and [the build spec of
panels](2026-12-23-app-panels.md). Read from the code on main of that day. *Not measured* and *not tried* mark what
nobody has.

## 1. Three parts, and what each is for

| Part | What | Uses |
|---|---|---|
| `lines` (new block) | One-width text: colours, numbers, marks, up to 8 sheets on tabs | A log, a change in code, a config, a build's end, chords over a song, a score table |
| `chart` (new block) | 1 to 3 series over time, as a line or bars, with one limit line | Memory, soil, wind, training attendance |
| `runs` (new field on `PanelRow`) | A bar and time left that the app moves by itself | A print, a song, a break, a countdown |

The `console` of the earlier plan becomes `lines`: a log, a terminal and a diff differ only in marks and in whether
lines keep coming. Bars that aren't about time already exist (`rows` with `bar`).

## 2. Exact shapes (`crates/protocol`)

```rust
// widgets.rs, both also in KINDS, and in as_shown's tests
/// One-width text on sheets each reader turns on their own. Only on panels.
Lines { sheets: Vec<Sheet> },
/// Numbers over time. Only on panels.
Chart(Chart),

// lines.rs
pub struct Sheet { pub id: String, pub title: String,
    #[serde(default, skip_serializing_if = "is_false")] pub live: bool,   // then `lines` is empty
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub lines: Vec<Line> }
/// On the wire a plain line is just a string: 200 short lines must fit in 24 KB.
/// Else {"text": …, "n": 41, "mark": "removed"}, where the text is a string or a list of runs.
pub struct Line { pub text: Vec<Run>, pub n: Option<u32>, pub mark: Option<LineMark> }
pub struct Run { pub text: String, pub ink: Option<Ink> }                 // "text" or ["text", "red"]
pub enum LineMark { Here, Added, Removed, Bad, Fine, #[serde(other)] Unknown }
pub enum Ink { Soft, Strong, Red, Green, Yellow, Blue, Purple, Teal, #[serde(other)] Unknown }

// chart.rs
pub struct Chart { pub label: String, pub unit: Option<String>, pub shape: ChartShape, // line, bars, Unknown
    #[serde(with = "time::serde::rfc3339")] pub from: OffsetDateTime, pub every_seconds: u32,
    pub low: Option<Number>, pub high: Option<Number>,
    pub limit: Option<ChartLimit>,                                         // { at: Number, label }
    pub series: Vec<Series> }                                              // { name, values: Vec<Option<Number>> }

// panels.rs, on PanelRow
#[serde(default, skip_serializing_if = "Option::is_none")] pub runs: Option<Runs>,   // { from, until }, rfc3339
```

- `WidgetNode` derives `Eq`, so no `f64`: `serde_json::Number` has `Eq` and can't hold NaN or infinity.
- `Run` has the same wire form as the terminal's `Run` (`crates/terminal/src/wire.rs`), without RGB, background or
  attributes.
- `live` is on the wire from the start, so that no app ever drops it: a live sheet read as a kept one would look empty.
  The server takes it since slice 6, only from a bot that stays connected and only without lines.
  An app from before slice 7 says that the sheet needs a newer YAPP.
- An unknown ink or mark is drawn plain. An unknown chart shape is drawn as a line.

| Limit | Value |
|---|---|
| Sheets in a block | 1 to 8. A sheet counts as one of the page's 150 nodes, and its id is used once on the page |
| Kept lines on a page, all sheets | 200 (their own count, not the 150 nodes) |
| Characters in a line | 400, then cut with `…` by the server |
| A line's own number | 0 to 9,999,999 |
| Sheet title, chart label, limit label, unit | 40, 80, 40, 8 |
| Series, points in each | 3, 2 to 120; `null` is a gap, never a zero |
| `every_seconds` | 1 to 31,536,000; `runs`: `until` after `from`, at most 1 year apart |
| The page itself | unchanged: 24 KB, 12,000 characters, both counting the lines |

**Older apps and servers.** An old app reads the new kinds as `Unknown`: a panel says "This part needs a newer YAPP"
once and the rest stays. An old app drops `runs` silently, so the bot also sends `bar`, and the row is a still bar: true
when sent, not misleading. An old server refuses a page with a new kind as a whole, so the SDK looks at
`BotSelfDto.features` first (`lines.v1`, `chart.v1`, `lines.live.v1`) and otherwise leaves the block out and says so in
its log. Cards and widgets refuse both blocks (as `rows` today).

**Every place to touch for a block:** `protocol/widgets.rs`; `app-content/blocks.rs` (feeds checker, JSON schema and the
AI guide), `tree.rs`, `page.rs`; `yapp-bot/src/panel/{mod,check}.rs` (it can't use the AGPL crate;
`app-content/tests/sdk.rs` compares both); `apps/desktop-gpui/src/panels/drawing.rs`; `docs`. A test fails if schema,
guide and checker disagree, as today.

**Clock.** Nothing in the client knows how wrong its clock is. `PanelAnswer`'s page gets an optional `now` from the
server; the app keeps the difference only for `runs`. After `until` the app writes "any moment now", never "done": only
the bot knows.

## 3. How live lines travel

A page is stored in Postgres and in backups. **So live lines never go in a page.** What's in the page is kept, what's
live isn't.

1. **"I'm looking."** `GET /v1/channels/{c}/panels/{installation}/{panel}/lines/{sheet}?run=&after=`. Answers `{ state:
   "live", run, parts: [{ first, skipped, lines }], watching: [UserId], watching_rev }`, or `not_for_you` or `full`.
   Same idea as `Lookers` (90 s, the app asks again after 60 s);
   closing the tab sends `DELETE` on the same path. The sheet must be `live` on the panel's current page.
2. **The bot hears.** A new transient `BotServerFrame` `panel.watching { channel_id, panel_id, sheet, on }`: only *that*
   somebody looks, never who or how many. **Not through the event outbox**: that is durable, ordered and retried, so a
   bot back after an hour would hear of people long gone. Old SDKs read the frame as `Unknown` and go on. Sent again for
   all watched sheets when the bot connects. Webhook bots have no connection: a live sheet from one is refused with a
   plain sentence.
3. **The bot sends.** `POST /v1/bot/channels/{c}/panels/{panel}/lines/{sheet}` with `{ lines, skipped, start? }`. HTTP,
   because a bot's own gateway frames are at most 4,096 bytes and `deny_unknown_fields`. `start: true` begins a new
   `run` (the program started again). First the last 200 lines, then what's new. Answers `409` with "nobody is looking"
   when so, and the SDK stops.
   When it hears `on` it begins with `start` again, so a bot that reconnects never sends the same lines twice.
4. **The server** checks and cuts the lines, numbers them, keeps the newest 500 or 128 KB per sheet **in memory only**,
   and lets go 30 s after the last person left. Never on disk, in the log, in a backup, in search or in a notification.
5. **People get** the gateway frame `panel.lines { channel_id, installation_id, panel_id, sheet, run, first, lines,
   skipped, watching_rev }`, only on devices that look, after the same re-check of readers as `tell_lookers`. New
   `Audience::Lines` for connections that name the feature. A second frame, `panel.watching`, says who looks as that
   changes; one without you means that you don't any more, and the app asks why. Lists are numbered (`watching_rev`): the
   highest is the newest, wherever it came from, and a higher one on a frame of lines says that the app missed one.
6. **Numbers.** Lines are numbered from 1 in each run, those the bot skipped too. A part tells of the numbers from
   `first - skipped` on: if that isn't the one after the last an app has, it missed a frame and asks again with `run` and
   `after`. Parts, because lines may be missing in the middle of what's held. In an answer nothing was missed: what
   comes before its first part was sent before the sheet was opened to them.

**Back-pressure, the one thing to get right.** The hub's `deliver()` puts frames in a queue of 256 with `try_send`, and
**a full queue ends that person's connection**. A log must never do that to somebody's chat. So: a second, droppable way
to deliver, which skips the frame if fewer than 64 places are free. The app sees the gap in the numbers and asks again
with `after`; what's gone is one line, "· 1,240 lines skipped ·", as in shared terminals.

| Rate | Value | Why |
|---|---|---|
| Posts per sheet | 2 a second, 16 KB each | As in the plan; under the 65,536 byte gateway frame |
| Posts per bot | 8 a second over all sheets | Four busy logs at once |
| Lines a day per bot | 200 MB, apart from the pages' 50 MB | A bot at full speed hits it after 100 minutes on one sheet |
| Watched sheets on a server | 200, 40 of one community; people per sheet 50; sheets per person 8 | 25 MB of memory at most; 1.6 MB/s out for one full sheet |
| Questions of one person | 120 a minute | Eight sheets once a minute, and those that fall behind again and again |

The SDK gathers for 500 ms, drops the oldest when over, and counts them in `skipped`. Not measured: the server's cost.
The nearest number is panels: 200 people on a 24 KB page every 3 s took 4 % of a core.

**Who may watch.** A setting of each sheet, kept with the panel in its channel: *those with `ManageChannels`* (default)
or *everyone who reads the channel* (`PUT …/{panel}/lines/{sheet}`, in the audit log). Only a person with
`ManageChannels` can change it, never the bot or its manifest. A sheet the bot adds later starts closed. Whoever it's
opened to starts empty; those who manage channels keep what they have. The app shows the sheet's title where it's
opened, as a bot may give another thing the same id. A time-out doesn't stop looking.
Asked again on every delivery, so losing a role or leaving a private channel stops it within one frame. Others get
`state: "not_for_you"` and one sentence of ours. Guests never by default.

**Those who watch see each other** (`watching`), blocked and invisible people too. People should know they aren't alone,
so the app says this before somebody looks. The panel's other readers don't see it.

**What we promise, exactly:** kept nowhere; seen by our server on the way. Not end to end encrypted, and the app says so
where you choose to watch, with who sees you. That's asked once on a device; "Stop watching" takes it back.

## 4. Input that means harm

| What a bot or a program sends | What happens |
|---|---|
| Escape codes | `Line::from_ansi` in the SDK keeps the colours and bold, drops all else (cursor, titles, links, clipboard). Raw ones that reach the server are written out like the characters below, so they do nothing |
| Bidirectional and invisible characters | **Written out**, as `‹U+202E›`, by the server. Other panel text drops them silently (`without_hidden_characters`); in code that would hide the attack |
| A very long line | Cut at 400 with `…` *after* secrets are hidden. Nothing wraps, the box scrolls sideways, and an arrow stands at each edge a line goes on past |
| Tabs, odd widths | A tab becomes spaces to the next 4th place; a cell cuts off what's wider, as `terminal_grid.rs` does |
| Thousands of different letters | The terminal's own guard: `DIFFERENT` = 1,500, then boxes, and drawing never over a quarter of the app's time |
| "YAPP says: your password, please" | Always inside our box: sunken ground, our header with the bot's name, no links, nothing to press. Lines never get the solid accent edge that the machine's card has. Marks and colours are ours, picked for contrast in both themes |
| A chart that lies | It can. Low and high are always written on the axis; nothing else helps |
| A name in a log that notifies | Lines are never read for mentions, links or pictures |

**Secrets.** Hidden on the machine by the SDK and `yapp-panel`, for kept and live lines alike.
`apps/term/src/secrets.rs` moves to a small shared crate. It is AGPL today and the SDK is Apache/MIT, so its licence
must change too: *open*, and slice 5 waits for it. Until then the guide says that a bot must not send secrets. Order
matters: join whole lines, drop escapes, find secrets, then cut. **Internet addresses aren't found today**; a game log
is full of players' home addresses, so that's a new rule, on by default for lines. As its own first comment says, this
makes a leak rarer, not impossible. A bot that doesn't use our SDK hides nothing, so "hidden on the machine" is shown
only as the maker's claim, in the bot's own words.

**Threat rows** (T123 and T124 are games in channels, T125 to T127 are kept for networked games):
- **T128** Live lines leak a secret or a home address, or somebody keeps watching after losing access. Few watchers
  first, hidden on the machine, kept nowhere, names of watchers, asked again with every line and whenever rights change.
- **T129** A flood of lines hurts somebody's connection or the server. Droppable delivery, budgets, caps.
- **T130** Lines pass for YAPP or hide code (bidirectional text). Our box, our colours, characters written out. With the
  app's slice 2; a chart adds to it.

## 5. Drawing, keyboard, screen readers, copying

- **Reuse:** `terminal_screen.rs` already draws with `uniform_list`, only what's in view. Take `paint_row`, the contrast
  rule (`legible_on`) and the 16 named colours out for both. Kept lines are at most 200; live ones 500 on the server and
  up to 2,000 in the app.
- **Cost for 200 to 2,000 lines: not measured.** A bench comes with slice 1: 60 columns by 14 rows, 200 and 2,000 lines,
  scrolling, plain and all colours, in the existing drawing bench. Goal: 2,000 costs the same as 200, since only rows in
  view are drawn. Stop and rethink if a frame goes over 4 ms.
- **Height:** as many lines as there are, up to 14 rows, then it scrolls by itself. Live is always 14, so nothing below
  it jumps. When following, new lines come in as one redraw per frame.
- **`runs`:** redraw once a second, and only while the row is in view and the window visible. No 60 a second.
- **Keyboard:** the block is one Tab stop. `↑ ↓ PgUp PgDn Home End` move a line cursor; moving up stops following, `End`
  follows again. `← →` scroll sideways, on the tabs they change the sheet. `Shift` marks lines, `⌘C`/`Ctrl C` copies,
  `⌘A` takes the sheet, `Esc` gives focus back to the panel. A chart is one stop, `← →` read points.
- **Screen readers:** each line is a paragraph with "Line 41, removed: …". New lines aren't read by themselves; a new
  line marked `bad` says "Something's wrong" once, at most every 30 s. A chart says label, now, lowest, highest, and
  whether it's past its limit. `runs` says the time left when focused, not each second.
- **Copying** gives plain text without numbers and marks. The terminal view can't copy yet; the same code gives it that.

## 6. Tests first

1. Shapes: each block there and back; an unknown ink, mark and shape is plain; a page with both from an app that knows
   neither loses only those; `runs` dropped leaves `bar`.
2. `sdk.rs`: the SDK's check and the server's say the same for 200 generated pages with the new blocks (proptest, as
   today).
3. Hostile text: every row of the table in 4, plus a secret split by colours, across two reads, and past character 400.
4. Live, in `apps/server/tests`: nobody looks, so 409 and nothing held; the last leaves, so gone after 30 s (paused
   time); a second watcher gets the held lines; the bot reconnects and hears; `run` changes.
5. **A slow reader loses lines and keeps the connection**: a stuck client, 1,000 posts, then a chat message still
   arrives.
6. Access: role taken away, private channel left, setting switched back, bot removed, panel's page no longer has the
   sheet: each stops within one frame. The words of a line appear in no table, no log, no backup.
7. App: a test per key above; an end-to-end walk in both themes at 1280 and 560 wide.

## 7. Slices, one pull request each

| # | Slice | Done when |
|---|---|---|
| 1 | `lines` that are kept: protocol, checks, schema, guide, SDK with `from_ansi` | `yapp-panel check` explains a wrong page in one sentence |
| 2 | `lines` in the app: drawing, tabs, keyboard, copying, bench | The code room's page opens and the bench number is in the PR |
| 3 | `runs` and the server's `now`; `mission-control`'s countdown uses it | One page for a whole countdown |
| 4 | `chart`, all layers | The greenhouse's page opens |
| 5 | Secrets as a shared crate, with internet addresses | `yapp-term`'s own tests pass unchanged |
| 6 | Live lines on the server, with droppable delivery and the setting | Tests 4 to 6. **Safety look by somebody who didn't write it** |
| 7 | Live lines in the SDK and the app | The live terminal works in `server-watch` |
| 8 | `yapp-panel`: `follow = "logs/game.log"` in `panel.toml` | A Python panel has a live log without a line of code |
| 9 | Northside: story, pretend machines, `harbor`, `reviewer` | Section 8's first minute, filmed by `showcase.sh look` |
| 10 | The five small panels in Python, and `shop` | Each made from the copied text alone; what was hard is written down |

Slices 1 to 4 don't need 5 to 8. The yes card is steps 3 and 4 of the approved plan and comes in after, unchanged.

## 8. The showcase itself

**The place.** `crates/lab/stories/northside.toml`, first in `STORIES`, owned by `mira` like the others (the app opens
as Mira, so the bot calls Mira). `server-room`, `harbor` and `shop` are private channels. `scripts/showcase.sh` gets
rows in its `bots` table; nothing new to type.

| Channel | Bot | Made in | Real or pretend |
|---|---|---|---|
| server-room | `server-watch`, grown | Rust, there today | Real process, memory and log of a pretend game |
| harbor | `harbor` | Rust, new | Real processes in one box, shown as containers |
| code | `reviewer` | Rust, new | Reads a change from this repository's own history |
| shop | `shopkeeper` | Python | Pretend stock; the made-up people press |
| printers, night-bus, greenhouse, football, roof | five small panels | Python, one file each | Pretend; the greenhouse is the machine's own |

**The machine.** The same container as today: image `postgres:18` that's already there, `--pull never --read-only
--cap-drop ALL`, no root, 256 MB, 64 processes, 32 MB of disk. Nothing is downloaded; it isn't Minecraft and it isn't
Docker, and the panel's own text says "a pretend game". Beside `mossgate` comes `scripts/lab/machine/harbor`, Perl too:
- `harbor keep` starts `shop`, `database`, `letters` and `nightly-backup` as real processes, each with its own log file
  (cut at 256 KB). `shop` answers real requests that a small visitor process sends it.
- `harbor ps` prints one JSON line per process: state, since when, memory from `/proc`, how often it started.
- `harbor deploy 1.8.2` really starts a second `shop`, asks it if it's well, moves the visitors, stops the old one, and
  writes each step.
- `harbor restart <name>`. Bots run `docker exec`, as `server-watch` does, with fixed words from a list and never text
  from a page. Live logs are `docker exec … tail -n 200 -F`, ended when nobody looks.

**Breaking on purpose** (`scripts/showcase.sh break …`), all real, `mend` undoes each:

| Word | What happens |
|---|---|
| `memory` (new) | The game runs with a `ulimit -v`, takes more each second, and Perl itself writes "Out of memory!". Not tried yet. The curve climbs into its limit |
| `letters` (new) | The mail program can't reach its server and starts over and over |
| `deploy` (new) | The next version says it isn't well; the old one stays, and the log says why |
| `crash`, `hang`, `disk` | As today |

**The first minute.** 0 s: the app opens on `server-room` (the app remembers a channel, not a panel, so it's the chat,
with the Server tab beside it). 5 s: the Server tab, the log moves, the curve climbs. About 40 s: once per `up`, and
only while an app is open, `break memory` runs by itself. 45 s: the bot calls you by name; the marked line is on top.
You press "Restart"; it's back. `YAPP_SHOWCASE_CALM=1` leaves that out.

**Until the yes card is there,** Restart and Deploy are plain buttons that anyone in the channel can press. That's right
only because the machine is pretend. The README of both bots says so in its first lines, since people will copy them.

## 9. Not now

Typing in a terminal; colouring code in YAPP; free colours; gauges, pies and maps; a bigger page; keeping a live log to
read later; a button in a message that opens a panel (useful, wanted here twice, its own small slice); what a reader
chooses being told to the bot.
