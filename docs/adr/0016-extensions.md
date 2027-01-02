# ADR-0016: The extension model

- Status: accepted (founder, 2026-12-16: the M3 plan's six decisions)
- Amended: 2026-12-20, registration open to everyone, private and shared apps, Pause
  ([below](#amendment-2026-12-20-registration-open-to-everyone-founder-private-and-shared-apps-pause));
  2026-12-22, bot storage and official apps
  ([below](#amendment-2026-12-22-bot-storage-and-official-apps));
  2026-12-28, a bot asks and a person says yes, **decided, not built**
  ([below](#amendment-2026-12-28-a-bot-asks-a-person-says-yes))
- Date: 2026-12-16
- Deciders: founder, founding engineer
- Supersedes: [ADR-0010](0010-extension-model.md) (the direction it recorded)

## Context

M3 lets a workspace admin install a bot from a manifest, see exactly what it asks for,
approve it, and switch it off or remove it at any time (AGENT.md §8 and §13, the plan in
[docs/plans/2026-12-15-m3.md](../plans/2026-12-15-m3.md)). The bot gets versioned events
for what it may see, answers through a scoped API, adds slash commands and buttons, and
shows a small native widget. No code from a bot runs inside YAPP.

What it builds on: one rule for who may see a channel (`apps/server/src/authz.rs`:
workspace membership, plus channel membership for private channels and conversations);
workspace roles (owner, admin, member) and instance admins; the audit log (M1 slice 9);
opaque random tokens stored only as SHA-256 hashes (ADR-0006); per-kind rate limits
(`limits.rs`); a single post-commit dispatch point for changes (the hub, ADR-0004).

The founder approved the plan's six recommendations: bots are user principals of kind
`bot` with a Bot badge; workspace owners and admins install; events by signed webhooks
**and** a bot WebSocket; a TOML manifest; the first widget in the Details panel; a Rust
SDK and a TypeScript example, nothing published. This ADR records those and pins down the
details later slices build on, so they can be built in parallel without guessing.

## Decision

### 1. Apps, installations and bots

1. **An app** is registered on the instance from a manifest (section 2) by an **instance
   admin**, who becomes its **developer** (the founder's decision, 2026-12-16: admins only
   for now, to be opened to everyone later). Registering gives an app id (UUIDv7) and a
   webhook secret (section 5), shown once. The developer uploads new versions, sets the
   webhook address, rotates the secret and deletes the app (only while it has no
   installations). At most 25 apps per developer. Registering grants nothing by itself: an
   app does nothing until a workspace installs it.
2. **The manifest id is unique per instance**: the first to register `com.example.poll`
   owns it. Every uploaded version is kept, immutable: a version number can't be reused
   with different content, and a new version must be strictly higher (semver).
3. **An installation** is one app in one workspace. Only the workspace's **owner and
   admins** install, approve upgrades, disable, enable, rotate the bot's token and
   uninstall. An app is installed at most once per workspace.
4. **Approval is all or nothing, and of what the admin saw.** The install request carries
   the manifest version and the exact scope list the admin was shown; the server refuses
   it (`409 manifest_changed`) if either differs from the app's current version, so an
   upgrade landing between review and approval can't be approved unseen. What the app asks
   people a yes for counts the same (amendment of 2026-12-28). Partial approval
   (some scopes, not others) is not in M3.
5. **The bot is a user row of kind `bot`** (`users.kind`, `person` by default), created
   by the install and owned by that one installation. Its display name is the manifest's
   `name`; its username is the last segment of the manifest id with a `-bot` suffix
   (`poll-bot`), plus `-2`, `-3`, … when taken. It has no password and can't sign in,
   create sessions, accept invites, join workspaces or start conversations. Every API
   that returns a user says `bot: true` for it, and the app shows a **Bot** badge wherever
   its name appears.
6. **Its membership is an ordinary `member` row** in the one workspace, never `owner` or
   `admin`: the server refuses to give a bot a built-in role. So the bot reads by the same
   rule as a member (public channels, plus private channels someone adds it to), and
   nothing else. *Amended 2026-12-22 (custom roles, T105):* a bot may be given a custom
   role, to let it into the channels that list one (roles slice 7). What the role turns on
   counts for nothing on a bot, unless the switch is on a short list for bots **and** the
   app has the matching scope. That list is empty: no scope covers anything a switch does.
   What only some roles may do in a channel (slice 7) holds for a bot as for anyone; a
   webhook's bot always posts in its own channel. A bot can't be in a direct or group conversation in M3: starting one with a bot,
   or adding one, is refused. Removing or banning a bot as a member is refused with
   `409 uninstall_app`: uninstalling is how a bot leaves.
7. **Its token** is `yapp_b_` and 256 random bits, base64url (like a session's, with its
   own prefix so scanners can tell them apart). It is shown once, to the admin who
   installs (or rotates it), and stored only as its SHA-256 hash in its own table. Bot
   tokens never expire; rotating replaces the token at once. A bot token works only on
   the bot API (`/v1/bot/...`, its WebSocket), and a session token never works there: the
   two are looked up in different tables, so neither can stand in for the other. When
   the admin isn't the developer, they hand the token over themselves; an OAuth-style
   handover is later work. A token reads what its bot reads, so an admin outside a private
   channel the bot was let into can't make a new one, nor approve an upgrade that adds
   `messages:read`, nor enable a disabled bot that has it (`409 conflict`, saying to ask
   an admin who is in the channel, or to uninstall and install again). The app's developer
   gets no exception. Disabling and uninstalling are always open to every admin.
8. **Lifecycle.**

   | State or step | What happens |
   |---|---|
   | **enabled** | The normal state after install. |
   | **disabled** (admin) | The token is refused (`403 app_disabled`), no events are queued (events from while it was disabled are never sent), its commands and widget are hidden. The bot keeps its membership and channels. **Enable** resumes from that point, with no backlog. |
   | **uninstalled** (admin) | The installation, its tokens, queued events, widget content and channel memberships are deleted; the workspace membership is removed. The bot's user row stays, as a tombstone, so its old messages keep an author (shown with its name and the Bot badge). Installing again makes a new bot. |
   | **upgrade** (developer uploads a version) | If the new version asks for no scope the installation hasn't approved, the installation moves to it at once. Otherwise it **keeps running on the version and scopes it has** and shows an upgrade waiting for approval; an admin approves it (same rule as 4) or leaves it. Commands and the widget always come from the installation's approved version. |
   | **kill switch** (instance admin) | Marks the app killed: every installation behaves as disabled, and new installs are refused. Only an instance admin lifts it; the developer can't. |

9. **Audit.** Each step writes an audit log entry in the installation's workspace, never
   with a token or secret in it: `app_installed`, `app_upgraded` (a version that asks for
   nothing new) and `app_upgrade_requested` (neither has an actor: the developer may not
   be a member), `app_upgrade_approved`, `app_disabled`,
   `app_enabled`, `app_token_rotated`, `app_uninstalled`, and `app_killed` and
   `app_unkilled` in every workspace that has the app installed (actor: the instance
   admin). The detail names the app, the version and, for installs and upgrades, the
   scopes. Registering and uploading are instance-level, written to the server log.

### 2. The manifest

`yapp-app.toml`, written by hand, parsed and validated by `crates/app-manifest` (M3 slice
1), stored and served as canonical JSON. Every field is checked, unknown fields are
refused, and each error names its field (`commands[2].name: …`).

```toml
manifest = 1                       # this file's format version
id = "com.example.poll"            # stable, unique on the instance
name = "Poll"
version = "1.2.0"                  # semver
description = "Quick polls in any channel."
host_api = "^1"                    # semver range of the host API it works with
scopes = ["messages:write", "commands", "widgets"]
events = []

[[commands]]
name = "poll"
description = "Start a poll"
usage = "<question> | <option> | <option>"

[[widgets]]
id = "current-poll"
slot = "channel.details"
title = "Poll"

[[config]]                          # settings an admin fills in (values come later)
key = "max_options"
label = "Most options per poll"
type = "integer"                    # string | integer | boolean
required = false

[limits]                            # may ask for less than the instance allows, never more
writes_per_minute = 20              # also reads_per_minute, writes_per_day
```

- **id**: 3 to 64 characters, lowercase letters, digits, `-` and `.`; at least two
  dot-separated segments, each starting with a letter and not ending with `-`.
- **name** 1–32 characters, **description** up to 200, **usage** and command
  **description** up to 100, **title** and **label** up to 32: trimmed, one line, and
  nothing invisible, so one app's name can't pass for another's. That is no character in
  the Unicode categories Cc, Zl or Zp, and none in Cf except where it does visible work:
  a zero-width joiner between two emoji; a zero-width non-joiner between two letters of a
  script that uses it (Arabic with Persian and Urdu, Syriac, the Indic scripts), never in
  Latin, Greek or Cyrillic; and the tags of the flags of England, Scotland and Wales only.
  Tag characters spell ASCII invisibly, so any other tag sequence could smuggle text past
  people to a program that reads names (agents, M9). The same rule as people's display
  names (`yapp_domain::has_hidden_characters`).
- **version**: semver 2.0 (no build metadata). **host_api**: a semver range that must
  include the host API version, `1.0.0` in M3.
- **scopes** and **events**: known names only (sections 3 and 4), no duplicates; an event
  needs its scope, commands need `commands`, widgets need `widgets`.
- At most **25 commands** (names 1–32 of lowercase letters, digits, `-`, `_`, unique),
  **5 widgets** (ids like command names, unique; slot `channel.details` only in M3),
  **20 config** fields (keys of lowercase letters, digits and `_`, unique). Limits are
  whole numbers from 1 to the instance's own (section 6). The file is at most 64 KiB.
- **Canonical JSON** is the validated manifest with fields in a fixed order, text
  trimmed, scopes and events sorted, lists otherwise in the file's order, optional fields
  and empty lists left out, and no whitespace. Its SHA-256 identifies a version's content.
- The **webhook address is not in the manifest**: the manifest says what an app is and
  asks for, so it can be shared; where it runs is a setting of the registration.

### 3. Scopes

Six scopes in M3, `games` since 2026-12-27 `docs:read` and `docs:write` since 2026-12-29. Each names what it allows; nothing else is allowed.

| Scope | Allows | Events it unlocks |
|---|---|---|
| `messages:read` | Read the history of channels the bot may read | `message.created`, `message.updated`, `message.deleted`, `reaction.added` |
| `messages:write` | Post messages (with buttons and a select) in channels it may post in; edit and delete **its own** messages | |
| `reactions:write` | Add and remove **its own** reactions on messages it may read | |
| `commands` | Its manifest's slash commands appear in the composer; it gets `interaction` events for them and for its own buttons, and may answer them | `interaction` (implicit) |
| `widgets` | Set the content of its manifest's widgets | `interaction` from widget buttons |
| `games` | Its game's program connects to the tables of that game in channels the bot may see (`GET /v1/bot/games`, [ADR-0021](0021-web-games.md) points 8 and 9): it gets seats, players' numbers and what they say to it, never a name | |
| `members:read` | List the workspace's members (id, username, display name, picture, bot or not) | `workspace.member.joined` |
| `docs:read` | For agents alone, bots that the server makes for whoever asks for one (`agents.v1`): read the docs their owner let them into (`GET /v1/bot/docs`, `GET /v1/bot/docs/{id}`). No app's manifest may name it, and any other bot gets `404` there | |
| `docs:write` | For agents alone too, and only with `docs:read` (`agents.write.v1`): change what those docs say (`POST /v1/bot/docs/{id}/edits`), where their owner let them in to write and may change the doc themselves. Never a doc's title or place, who sees it, or whether it's there. And there it makes pages inside a doc, seen by whoever sees that one (`POST /v1/bot/docs`), and adds pictures (`POST /v1/bot/docs/{id}/pictures`), both `agents.pages.v1` | |

`GET /v1/bot/me` tells an agent whose it is: `owner`, with an id, a username and a name. No other
bot's answer has it.

`DELETE /v1/bot/token` ends the token it's asked with, for a computer whose person said no to the
bot after all. The bot is silent until somebody makes it a new one, and the audit log has it.

An agent also hears how many people see a page or read a channel, and a digest that changes when
they do, never who, and of a page the ones above it that the agent sees (`agents.readers.v1`):
`GET /v1/bot/docs/{id}/readers` with `docs:read`, and `GET /v1/bot/channels/{id}/readers` with what
reading the channel takes. It has to read that page or channel itself. Other bots get neither.

`app.installed` and `app.uninstalled` concern the app itself and need no scope.

**Scopes only narrow, never widen.** A bot may do something only when all of these hold,
checked in this order on every request and again when each event is sent:

```
installation enabled  AND  app not killed
AND the scope for the action is approved
AND the authz rule holds for the bot's user (authz::can_read / can_post, unchanged)
AND the action's own rule (only its own messages and reactions, blocks, limits)
```

- `authz.rs` is not changed and learns nothing about scopes. Scope checks live in the
  apps module and are called **in addition to** the authz functions, never instead of
  them; no code path takes a scope as an alternative to membership.
- No scope reaches anything a member couldn't, whatever role the bot was given: admin
  actions, roles, invites, other
  workspaces, conversations, presence and typing are out of reach whatever is approved.
- A channel the bot can't read is the same `404` as one that doesn't exist; a missing
  scope is `403 missing_scope` naming the scope (the bot knows its own scopes, so this
  leaks nothing).

### 4. Events

**Types in M3** (`version` 1): `message.created`, `message.updated`, `message.deleted`,
`reaction.added`, `workspace.member.joined`, `app.installed`, `app.uninstalled`, and
`interaction` (M3 slice 5). The `data` types live in `crates/protocol` as their own
types, not reused client DTOs, so a change for the app can't silently change a bot's
contract, and each has a golden JSON test.

**The envelope**, the same on webhooks and the WebSocket:

```json
{
  "delivery_id": "0193b7a2-5c1e-7d40-8a3b-6f2e9c1d0a47",
  "type": "message.created",
  "version": 1,
  "app_id": "0193b79f-1a2b-7c3d-9e4f-5a6b7c8d9e0f",
  "installation_id": "0193b7a0-2b3c-7d4e-8f50-6a7b8c9d0e1f",
  "workspace_id": "0193b700-0000-7000-8000-000000000001",
  "occurred_at": "2026-12-16T10:15:30.123Z",
  "data": {
    "channel_id": "0193b700-0000-7000-8000-000000000010",
    "message": { "id": "…", "seq": 42, "author": { "id": "…", "bot": false }, "body": "hi" }
  }
}
```

- `delivery_id` is a UUIDv7, unique per installation and event, and the same on every
  retry: bots deduplicate by it. `occurred_at` is RFC 3339 in UTC, when the change
  committed. `type` and `version` say what `data` is.
- **Versions**: adding an optional field to `data` keeps the version, so bots ignore
  fields they don't know. A breaking change makes a new version; the server keeps sending
  the old one to installations whose approved `host_api` doesn't include the new one,
  until that version is retired in a later milestone with notice.

- **A forwarded copy** (`bot.forwarded.v1`, 2026-12-29): a message has `"forwarded": true` when
  its author passed on what somebody else wrote. The words aren't the author's, so a bot that does
  what one person says mustn't take them for that person's. Neither whose they are nor where they
  come from is told. It's left out of every other message, and by an older server of copies too:
  `GET /v1/bot/me` lists `bot.forwarded.v1` in `features` where it's told. An answer has never
  held words of what it answers, only `reply_to`.

- **Who gets an event** (M3 slice 4): every installation in the workspace that is enabled,
  whose app isn't killed, whose approved version lists the event and has its scope, and,
  for an event in a channel, whose bot may read that channel. A bot gets no event for its
  own doing (its own message, edit, delete or reaction). A bot joining by install is a
  `workspace.member.joined` like anyone else. `app.uninstalled` is sent by webhook only,
  since the token is gone with the installation.
- **The webhook address** is set by the developer with `PUT /v1/apps/{id}/webhook`
  (`{"url": "https://…"}`, or `null` for the gateway), checked as in section 6, and shown
  only to the developer. Setting it takes the developer's password as `proof`, and their two-step
  code if that's on (`keys.v1`); `null` doesn't. Development webhooks (section 6) are the server's
  `--dev-webhooks` flag.

### 5. Webhook signing

Every webhook is a `POST` of the envelope as `application/json` with these headers:

| Header | Value |
|---|---|
| `YAPP-Delivery` | the `delivery_id` |
| `YAPP-Event` | the `type` |
| `YAPP-Timestamp` | when this attempt was signed, Unix seconds |
| `YAPP-Signature` | `v1=<hex>`, or `v1=<hex>,v1=<hex>` during a rotation |
| `User-Agent` | `YAPP-Webhooks/1` |

- **The signature** is lowercase hex HMAC-SHA256, keyed with the secret's UTF-8 bytes
  (the whole string, prefix included), over `v1:` + the timestamp + `:` + the raw body
  bytes. Verifiers compare in constant time and accept the request if **any** `v1`
  value matches a secret they hold.
- **Replay window**: a receiver refuses a timestamp more than **300 seconds** from its own
  clock, either way, and remembers delivery ids it has handled for at least 10 minutes.
  Each retry is signed again with a fresh timestamp and the same delivery id. The SDK
  does all of this.
- **The secret** is `yapp_whsec_` and 256 random bits, base64url, one per app, shown once
  to the developer. The server must keep it to sign, so it is stored as is (not hashed)
  and never logged or returned again; encrypting secrets at rest is later work (threat
  model, residual).
- **Rotation**: rotating makes a new secret (shown once) and keeps the old one for
  **24 hours**; meanwhile every webhook carries two signatures, new first. The developer
  can end the overlap early. There are never more than two.

### 6. Delivery

- **At least once.** A change and the events it causes are written in the same
  transaction (a Postgres outbox, M3 slice 4), one row per installation that may receive
  it.
- **Ordered per channel.** Each installation has one lane per channel, and one for
  events without a channel (`workspace.member.joined`, `app.*`). A lane sends its next
  event only when the one before succeeded or was dead-lettered. Interactions jump the
  queue and are never retried: whoever used the app is waiting.
- **Re-checked when sent.** Just before each attempt the rule in section 3 is checked
  again (enabled, not killed, scope, the bot may still read the channel); if it fails the
  event is dropped, not sent. So a bot removed from a channel stops getting it. An
  attempt already under way isn't stopped: a message deleted (or edited) while its
  `message.created` is in flight may still reach the bot, as with any delivery that has
  started, and the bot gets `message.deleted` (or `message.updated`) right after. Events
  still queued are never sent with old text: a delete removes them, an edit rewrites them.
- **Webhooks**: success is any `2xx` within **10 seconds** (connect included). Anything
  else, a redirect included (never followed), is a failure. Retries back off with
  jitter: about 10 s, 30 s, 2 min, 10 min, 30 min, 1 h, then hourly; an event still
  failing **24 hours** after its first attempt is **dead-lettered** and the lane moves
  on; one never tried (behind a failing one, or for a gateway nobody connects to) is
  dead-lettered 24 hours after it was queued, so a lane never drains day-old events.
  Dead letters are kept 7 days, for the admin page, then deleted.
- **The WebSocket** (`/v1/bot/gateway`, for apps with no webhook address, M3 slice 4b):
  the bot opens it with its token in the `Authorization: Bearer` header, never in a frame
  (M3 slice 9; slice 4b sent it in a first `hello` frame, which a library logging frames
  could log, and every client could send the header, so it simply switched). An unknown
  or missing token is `401` and one that stopped working `403`, before any WebSocket
  exists. The server's first frame is `{"type":"ready",…}`, naming the installation, app
  and workspace; then the server sends
  `{"type":"event","event":<envelope>}` and the bot answers
  `{"type":"ack","delivery_id":"…"}`. Each lane's next event waits for the ack of the one
  before, and at most 4 lanes wait for an ack at once. An event not acked within 30 s
  counts as a failed attempt; whatever a connection hadn't had acked is sent again, the
  same `delivery_id`, on the next one, in lane order. Retry timing and dead letters are
  as for webhooks, and the same re-check runs just before each send. One open connection
  per installation; a new one replaces the old (close `4010`). The token is checked
  again at each poll (every second): once it stops working (disabled, removed, rotated,
  or the app switched off) the connection closes with `4004`; any frame but `ack` gets
  `4002`. A bot sends at most 4 KiB a frame.
- **An app uses one way**: webhooks when it has a webhook address, otherwise the
  WebSocket. An app with an address that connects to the gateway gets nothing there, and
  loses nothing: its events wait for the webhook. `app.uninstalled` is queued only for
  apps with a webhook, since the gateway can't be reached without the token.
- **Limits that keep a bad bot from hurting anyone else**: at most **10,000** queued
  events per installation (beyond that, new events go straight to dead letters with
  `queue_full`); at most 4 lanes in flight per installation, **16 per app** across all
  its installations (the smaller of 16 and a quarter of the instance's bound), and 64
  webhooks in flight on the instance, so one app installed in many workspaces can't hold
  every slot; an app whose webhook times out or refuses the connection **5 times in a
  row** is paused for 30 s, doubling each time it happens again, up to 10 min, and any
  answer from its webhook (even an error) ends the pause (the counts are in memory, so a
  restart forgets them); an envelope is at most 64 KiB; the response body is never read.
  Delivery runs on its own tasks, after commit, so a slow or dead bot never slows a post.
- **The webhook address** is `https://` (plain `http://` only when the instance is started
  with development webhooks allowed). At connect time the address is resolved and
  refused if any answer is loopback, private, link-local (the cloud metadata address
  included), carrier-grade NAT (Tailscale's range), unspecified, multicast, broadcast,
  reserved or documentation space, IPv4-mapped IPv6 included; the connection goes to the
  address that was checked (no second lookup), ignores proxy settings and sends no
  cookies. The development switch allows loopback and private addresses, never on by
  default.
- **Bot API limits** (M3 slice 3): per installation, writes at 30 a minute and one a
  second per channel, reads at 120 a minute, 5,000 writes a day; a manifest's `[limits]`
  may ask for less, never more. Refusals are `429` with `Retry-After`. What a bot keeps
  (section 9) has its own 60 changes a minute.

### 7. Interactions (M3 slice 5)

An interaction is a person using an app: a slash command from its manifest, or a button
or the select on one of its bot's messages. The bot gets it as an `interaction` event
and answers it once, within 3 seconds, or within two minutes if it says so first.

- **Which commands a person sees**: `GET /v1/channels/{id}/commands` lists the commands
  of installations in that channel's workspace that are enabled, not killed, approved
  with the `commands` scope, and whose bot may read the channel, each with its bot. A
  person must be able to read the channel. Two apps may declare the same name: a use
  always names its installation, and the server sends it to that one alone. Clients
  never guess: a name several apps have goes nowhere until the person picks one, and
  suggestions show each bot's unique username, so an app can't claim a popular name to
  read what people type for another.
- **Using one**: `POST /v1/channels/{id}/interactions` with
  `{"type":"command","installation_id","name","text"}`,
  `{"type":"button","message_id","custom_id"}` or
  `{"type":"select","message_id","custom_id","value"}`. The person must be able to post in
  the channel; the command must be one the installation's approved manifest declares
  (the same rule as the list above); a button or option must be on a message of that
  installation's bot in that channel, not deleted. Anything else is `404`. `text` follows
  the message body rules. Each person may use apps as often as they may send messages
  (20 in 10 seconds by default), counted apart (`429`, limit `interaction`). The answer
  is `202` with the interaction id and when it expires.
- **The event**: `data` has `interaction_id`, `channel_id`, `user` (id, username, display
  name), `expires_at`, and the action: `kind` `command` (`name`, `text`), `button`
  (`message_id`, `custom_id`) or `select` (the same, and `value`). The interaction id is
  the delivery id. The interaction is stored (installation, person, channel, scope,
  expiry) in the same transaction as its event.
- **Delivery**: each interaction is its own lane and is sent before any other event of
  the installation; it is re-checked like any event, and also dropped once answered or
  expired. It is tried once: a failed attempt (or an unacked one on the gateway) deletes
  it, and one not sent by its expiry is deleted. Stored interactions are deleted 10
  minutes after they expire.
- **In the composer**: Enter on an unfinished `/name` takes the first suggestion, as Tab
  does, unless another app has its name: then neither key picks one, the apps sharing
  it are offered, and nothing runs until the person picks one. A `/name` no app in the channel has is not posted (the app says so); `//text`
  posts `/text`.
- **Answering**: `POST /v1/bot/interactions/{id}/answer` with the bot's token, within 3 s
  of the use (more with `later`, below). Only the installation the interaction was for can answer (anything else is
  `404`), it needs the scope the interaction came under, and one with a message counts
  against the installation's writes a minute and a day (a bare `{}` doesn't, since the
  [2026-12-22 amendment](#amendment-2026-12-22-bot-storage-and-official-apps)). An answer
  is once: a second, or one after
  expiry, is `410 interaction_expired`. An answer whose message fails to post gives its
  claim back, so the bot may try again before expiry (the interaction's id is the post's
  idempotency key, so a post that did land is not doubled).
  - `{}` acknowledges without a word.
  - `{"later": true}` (`answer.later.v1`, 2026-12-25), before the 3 seconds are over and
    alone, says that the bot needs longer. It isn't the answer: that's due two minutes
    after the use, which `expires_at` in the response says. Said again it changes
    nothing, so nobody waits for ever. It needs the interaction's scope, and like `{}` it
    doesn't count as a write. The event isn't sent again after it: the bot has it. The
    person's connections that negotiated `answer.later.v1` get `interaction.waiting`
    with the seconds left, and the app says that the bot is working on it. An app from
    before says after its 4 seconds that the bot didn't answer, and shows the answer when it
    comes. `GET /v1/bot/me` lists `answer.later.v1` in `features`; a server from before
    answers `400`, and the bot has its 3 seconds as ever. When the
    answer comes, a message in the channel is refused (`private_only`) if the person can't
    read the channel by then or may not act there: removed, banned or timed out since. The
    right to use commands isn't asked again for a command or a message's button, only for a
    widget's or a panel's (section 8). An answer only for them needs both them and the bot to
    read the channel.
  - `{"body": "…", "components": [...]}` posts a message in the channel as the bot.
    Posting is posting: it needs `messages:write` (and components `commands`) whatever
    the interaction came under, and the bot must be able to post there.
  - `{"body": "…", "ephemeral": true}` is only for the person: sent over the person's own
    connections as `message.ephemeral`, never stored in the database and never sent to
    anyone else, and only while the person can still read the channel. It is text alone (no
    components).
    It comes before `interaction.answered`, so the app can say what it answers ("You
    used /poll Dinner?"); the desktop shows the newest 3 above the composer, each for a
    minute (longer while the pointer is on them), until dismissed or Escape.
  - The person's connections get `interaction.answered` either way, so the app stops
    waiting. A client that has heard nothing in about 4 s shows the use failed; with
    `answer.kept.v1` it asks first (next point).
- **Asking what became of a use** (`answer.kept.v1`, 2026-12-29):
  `GET /v1/channels/{id}/interactions/{interaction_id}` answers
  `{"outcome":"waiting","seconds":…,"at_work":…}`, `{"outcome":"answered","message":{…}}`,
  `{"outcome":"not_answered"}` (its time ran out) or `{"outcome":"unknown"}`. What the server
  says over the gateway is lost to an app that's offline just then, so it asks about its own
  uses that are still open: on each new connection, and once the bot's time is over without a
  word. Until it's told so, it doesn't say that the bot didn't answer.
  - Only the person who used the app is told, and only while they can read the channel. To
    anyone else, and for a use that never was, it's the same `unknown`.
  - `message` is an answer only for them. The server holds it in memory for five minutes, 20
    for one person and 2,000 in all, the oldest going first, and never in the database or a
    log. After a restart, or past those limits, the outcome is `answered` without it, as for
    an answer in the channel or a bare one.
  - Reading doesn't use it up: the answer to the request may get lost too. The app shows each
    use's answer once, whether it comes live, by asking, or both.
  - Asking is limited per person (120 a minute), apart from using apps.
  - A message to open (`take_there`) isn't told: by then the person is doing something else.
- **Components**: a bot's message (posted, edited, or an answer) may carry at most 5
  buttons and one select of 1 to 25 options, and only with the `commands` scope. Labels
  and the placeholder are at most 40 characters, one line, no leading or trailing
  space, and no hidden characters; `custom_id`s are 1 to 100 visible ASCII characters,
  unique within the message; option values follow the same rule and are unique within
  the select. Button styles are `primary`, `secondary` and `danger`. Unknown kinds or
  styles are refused; unknown fields are ignored. Clients draw them in their own style,
  as text: never markup. Editing a message with `components` replaces them (`[]`
  removes them); leaving `components` out keeps them. Deleting a message removes them.
- **A card** (`message_cards.v1`, 2026-12-22) is a component too:
  `{"type":"card","content":[…]}`, at most one a message, holding the nodes a widget has
  (section 8) except buttons, which go beside it. It has less room than a widget: 40
  nodes, 3,500 characters and 40 lines of text. It needs only `messages:write`, since
  there is nothing in it to click. A message still needs text, and the text always shows
  above the card: it's what search, notifications and older apps have, and a report
  keeps the card's words and the ids on it beside it. An app that doesn't know cards skips it and shows
  the text and the buttons; its cache keeps what it skipped as it came, for the version
  that knows it. `GET /v1/bot/me` lists `message_cards.v1` in `features`; the
  SDK leaves the card out for a server that doesn't. Changing a card is an edit: the
  message keeps its place and marks nothing unread.
- **Charts and rows in a card** (`message_cards.v2`, 2027-01-01) are the panels' own blocks,
  with their checks: one chart and 30 rows a card, and no button and no running clock on a row.
  Apps from before them skip both, which would leave a hole. So the server puts a `text` node
  before each, marked `stands_in: true`, that says the numbers that matter: a chart's first,
  last, lowest and highest, a list's first five rows and how many more. It's made in one place
  (`yapp_app_content::stand_in`), never by a bot: what a bot sends with that mark is thrown
  away. An app that draws the block leaves the sentence out. It's written once, with the
  message, so nothing depends on who is connected with which version. The SDK leaves both
  blocks out for a server that doesn't list the feature.
- **Widget buttons** (M3 slice 6, section 8) are interactions too:
  `{"type":"widget_button","installation_id","widget_id","custom_id"}`, under the
  `widgets` scope; the event's action is `kind` `widget_button` (`widget_id`,
  `custom_id`). The button must be in that widget's content as set in that channel. A
  widgets-only app answers only to the person or with a bare acknowledgement: an
  answer in the channel needs `messages:write`, and its components `commands`. It also
  needs that whoever pressed may use commands there (`private_only`, see the panels'
  amendment below).

### 8. Widgets (M3 slice 6)

A widget is a section an app adds to a channel's Details panel, declared in its manifest
(`[[widgets]]`, `slot = "channel.details"`, a title). Its bot sets what it shows per
channel; the app draws it natively, in its own style.

- **Setting it**: `PUT /v1/bot/channels/{id}/widgets/{widget_id}` with
  `{"content": [...]}` replaces what it shows there (its `rev` goes up by one), and
  `DELETE` the same path clears it. Checked in the bot API's order: a write against the
  installation's limits (as a post in that channel), the `widgets` scope, the bot may
  post in the channel, then the widget is declared in the approved manifest (else `404`).
- **Content** is a list of host components, each `{"type": …}`:
  - `heading` (`text`, one line, up to 80 characters)
  - `text` (`text`, up to 1,000 characters on up to 10 lines)
  - `list` (`items`: nodes; lists nest at most two deep)
  - `key_value` (`rows` of `key`, up to 80 characters, and `value`, up to 200)
  - `progress` (`value` of `max`, `max` from 1 to 1,000,000, an optional `label`)
  - `button` (as a message's: `custom_id`, `label`, `style`; at most 5, ids unique)
  - `divider`
  - `time` (`at`, an instant from 2000 to 2199, an optional `label`), shown in each
    reader's own zone with how far off it is
  - `people` (`ids`, 1 to 50 users once each, 100 in all, an optional `label`), shown as
    pictures and names, notifying nobody
  - `channel` (`id`), a way into a channel

  **People and channels are ids and stay ids.** The server doesn't look them up when a
  bot sets them, so a refusal can't tell it what exists, and never puts a name beside
  them. Each reader's app names only the people on its list of who can read this channel
  and the channels on its own list, in the same workspace; both lists come from the read
  rule in `authz.rs`. The rest read "1 person not in this channel" and "A channel you
  can't see", the same words for private, gone and never there.

  At most 64 nodes in all (rows and items count) and 4,000 characters of text. No hidden
  characters anywhere (line breaks only in `text`). Unknown kinds or styles are refused;
  unknown fields are ignored. There is no markup, no link or image, nothing a client
  would fetch: clients draw text as text.
- **Seeing it**: `GET /v1/channels/{id}/widgets` (anyone who can read the channel) lists
  the widgets set there by installations that are enabled, not killed, approved for
  `widgets`, whose bot can read the channel and whose approved manifest still declares
  the widget, with its title and bot. Setting or clearing one sends `widgets.changed`
  (the channel id) to the channel's readers, who fetch again. Widgets go with their
  installation or channel.

## Alternatives considered

- **A separate app identity that isn't a member**: every permission check would need a
  second rule beside `authz.rs`, the most likely place for a leak. Lost.
- **A token per app, valid in every workspace** (as some chat platforms do): one leak
  reaches every workspace that installed it. Per-installation tokens keep the damage to
  one workspace. Lost.
- **Bots see only channels they were added to, public ones too**: narrower, but a second
  read rule. A manifest option for it can come later, as a narrowing. Lost for M3.
- **Partial scope approval**: more honest in theory, but every bot would have to cope
  with missing scopes from the start. All or nothing in M3.
- **Hashing the webhook secret**: impossible, since the server signs with it.
- **Only webhooks**: a hobby bot on a laptop has no public address. Both, as approved.
- **JSON manifests**: no comments, awkward to write by hand. TOML in, JSON stored.

## Consequences

- `authz.rs` stays the one read rule; bots inherit every fix to it.
- Bots' messages are ordinary messages, so search, replies, pins, threads and reactions
  work on them unchanged, and an uninstalled bot's messages keep an author.
- Admins approve the scopes an app asks for, not the channels: a bot with
  `messages:read` reads every public channel in its workspace. The install screen has to
  say so plainly.
- Webhook secrets sit unencrypted in the database until secrets-at-rest is built.
- Revisit at M8 (connectors, workflows) and M9 (agents), which will want principals with
  narrower channel reach and acting on someone's behalf; and before any public
  marketplace (signing, publisher trust, AGENT.md §8).

## Amendment 2026-12-20: registration open to everyone (founder), private and shared apps, Pause

The founder opened app registration to every account on 2026-12-20 (the Connect plan's
answer 1, [docs/plans/2026-12-20-connect.md](../plans/2026-12-20-connect.md)), reversing
the "admins only for now" in §1.1. Connect's slice 0 review read the change against the
code; what follows replaces the parts of §1 and §5 it names. Threat model: T74 and T75.

1. **Who registers (replaces §1.1's first sentence).** Every signed-in person may register
   an app and becomes its developer, unless the operator starts the server with
   `--app-registration admins` (`YAPP_APP_REGISTRATION`), which restores admins only.
   `AccountDto.may_register_apps` tells the app which applies. Registering still grants
   nothing until a workspace installs the app.
2. **Limits.** A developer who isn't an instance admin may hold **5 apps**, register **10 a
   day**, upload **30 versions a day** and keep **100 versions an app**; instance admins
   keep 25 apps. Counted in the database under the developer's row lock, as today.
3. **Names (adds to §1.2).** A non-admin's manifest id starts with their username
   (`alice.dice`). For non-admins, a manifest id, app name or bot username holding a
   reserved word (`yapp`, `official`, `admin`, `system`, `support`, `security`, `staff`,
   `moderator`, matched after folding case and lookalike letters) is refused. The
   install review of a shared app shows who made it. The Bot badge (§1.5, T37) stays
   what tells a bot from a person.
4. **Private and shared.** `apps.shared`, false by default. A **private** app is seen
   (`GET /v1/apps/{id}`, lookup by manifest id) and **installed** only by its developer,
   into workspaces they own or administer, and by instance admins; to anyone else it is
   `404`. **Shared** is today's rule: any workspace's owner or admin who has the id or
   the manifest. The install route checks this itself: an app's id appears in every
   installation list it is in, so hiding it is not a control. Apps registered before
   this amendment become shared. Sharing is the developer's choice (`PATCH
   /v1/apps/{id}`); un-sharing stops new installs and leaves existing ones alone.
5. **Pause, the developer's switch (adds a row to §1.8).** The developer may **pause** an
   app (`apps.paused_at`): every installation behaves as disabled (token refused, nothing
   queued, commands and widgets hidden, no new installs, no test events) until they
   resume, with no backlog. It is audited (`app_paused`, `app_resumed`) in every
   workspace that has the app, at most 10 changes an hour. Pause and the kill are
   separate columns: pausing or resuming never touches the kill, so a developer can't
   lift one. Both are read through one SQL fragment wherever the kill is read today
   (token auth, queue, outbox, commands, the app directory, install), so no place can
   honour one and forget the other.
6. **The kill, sharpened (amends §1.8's kill row).** While an app is killed its
   developer can't upload versions, so lifting a kill never brings back an upgrade
   nobody reviewed. The operator can also **bar a developer** (`yapp-server admin
   bar-developer`): every app of theirs is killed and they can't register more, so a
   kill can't be dodged by registering under a new id.
7. **Delivery bounds (amends §6).** Besides the per-installation, per-app and instance
   bounds, at most **16 lanes in flight per developer** across all their apps, and the
   breaker also trips on answers slower than 5 s. Otherwise one account's five apps, each
   answering just under the timeout, could hold all 64 of the instance's slots. A
   non-admin's webhook port must be 443 or 1024–65535.
8. **Webhook secrets (replaces §5's "stored as is").** Sealed with XChaCha20-Poly1305
   under the server's key file, with `app-webhook:<app id>` as associated data, as
   incoming webhooks' secrets are; existing rows are sealed at the first start after the
   migration. Rotation as §5 already says (two secrets for 24 hours, new first), built in
   Connect slice 2 (`webhook_secret_previous`, `previous_until`).
9. **The developer's log.** Deliveries and the bot's API refusals are kept 3 days (500
   rows an app) for the developer alone, metadata only: never a body, header, message
   or secret, and no stranger's workspace name.

**As built in Connect slice 1 (2026-12-20).** Two details the amendment left open. The
prefix is the username itself as the id's first part (`alice.dice`, `alice.games.dice`).
A username that isn't one valid part of an id as it is (it holds `_` or `.`, starts with
a digit or ends with `-`) gets no prefix, with a clear refusal: rewriting it could give
two people one prefix (`a_b` and `a-b`), and a dot would put one person's ids inside
another's (`a.b.dice` under `a`). Such a person changes their username or asks an
instance admin. Reserved words are looked for in the whole id, username included, and in
the name, at registration and every upload; a non-admin's name holding a letter the
lookalike fold can't judge (scripts other than Latin, Greek and Cyrillic, CJK included)
is refused outright, until a UTS #39 confusables table (a new crate, the founder's call)
replaces the hand-made fold. When a delivery lane frees, the developer holding the fewest
lanes goes first, so cheap accounts answering just under the slow mark can't keep every
lane. Pausing and resuming are recorded without an
actor, as upgrades are: the developer needn't be a member of the workspaces that have
the app.

**As built in Connect slice 2 (2026-12-21).** The columns are `webhook_secret_ct`,
`webhook_secret_nonce` and `webhook_previous_ct`, `webhook_previous_nonce`,
`webhook_previous_until` (migration 0061); the old `webhook_secret` column holds a
secret only until the server's next start seals it, and nothing writes it. The key is
the same key file as two-step secrets and incoming webhooks (`--two-factor-key-file`),
told apart by the associated data, not a key of its own: the plan names "the server key"
and one file is one thing to back up. Rotating again during an overlap drops the oldest
secret. A secret that doesn't open signs nothing: the attempt fails as `no_secret`. The
log's network words are `unreachable` (no connection, however it failed, timed out
included), `tls` and `timeout` (connected, no answer in time); its table checks every
text column against the few words the server writes. Bot API refusals are logged by
method and route template, at most 30 rows a minute an installation. `app.ping` is not
a manifest event: every installation may be sent one, and no subscription is checked.

**Consequences.** The "Webhook secrets sit unencrypted" consequence above ended with
Connect slice 2. More accounts can point webhooks at public hosts, so T33's guard
carries more traffic. The registration gate is no longer what keeps a hostile app out
of a workspace: that is the private default, the install check and each admin's scope
review. Revisit with M7's Library, which replaces "shared with anyone who has the id"
with a reviewed directory.

## Amendment 2026-12-22: bot storage and official apps

From the [official bots plan](../plans/2026-12-22-official-bots.md) (founder, 2026-12-22:
YAPP runs its own bots, on what every bot has).

### 9. Storage

`GET`, `PUT` and `DELETE /v1/bot/storage/{key}`: small JSON values by key, one
installation's its own. No scope: it holds what the bot already had, says nothing about
anyone else, and is of no use to an admin deciding on the app.

- **Bounds**: 500 keys, 16 KB a value (its JSON without whitespace), 1 MB for an
  installation's keys and values together. A key is 1 to 100 letters, digits, `.`, `_`, `:` and `-`,
  starting with a letter or digit. Too large a value is `413`; a full store is
  `409 storage_full`, and replacing or deleting still works. A write takes the
  installation's row before it counts, so writes at once can't pass a bound together.
- **Its life**: it stays through an upgrade, Pause and Disable (the token is refused
  meanwhile) and is deleted with the installation. It is in the server's database, so in
  its backups, and is never logged: refusals are logged by route template, without the key.
- **Limits**: reads count as reads; changes have their own 60 a minute. Counted as
  ordinary writes, a bot that saves each press could answer only half as many.
- No route lists the keys: a bot that needs a list keeps one under a key of its own.

**Bare acknowledgements are free.** Updating a card took two writes of the 30 a minute,
the edit and the `{}` after it. There is at most one `{}` per interaction, and a person's
interactions are limited, so one that lands no longer counts. One that doesn't (unknown,
already answered, expired) still costs a lookup, so those have their own limit of 60 a
minute.

**The word filter reads what's typed into a command** (its text and its text options),
with the same exemptions as a message. A command can't wait for a moderator, so a word
that would hold a message refuses it, with the workspace's own note.

**A bot can ask who is still there**: `POST /v1/bot/channels/{id}/readers` with up to 100
people's ids answers those of them who can read the channel now (`commands`; counts as a
read). A bot that keeps who pressed its buttons isn't told when one of them leaves the
workspace or loses the channel, and would go on counting and naming them. It names nobody
new: the bot must have the ids, can read the channel itself, and learns neither why someone
is missing nor whether they exist. `members:read` would have told it everyone in the
workspace instead. An event for leaving is the better answer once a bot needs to know at
once; "Who's in?" looks every two minutes and before each message.

**Text before a time takes every word up to it.** `/whosin Rocket League 21:00 5` gave
"Rocket" to the text option and "League" to the time. A text option followed by a time now
takes the words before the time that ends the line; the app's pills and the server read a
line the same way. A number alone is unsure: it's the time where one is required ("bins
9", as before), else the number option behind it ("Valorant 5" is five people), else text.

### 10. Official apps, and the key that runs them

YAPP's own bots come with the server's program and run beside it as `yapp-server bots`: the
same binary in a process and a user of its own, so a bot that fails can't stop chat. They
use the SDK, the bot API and the bot gateway as every bot does.

- **Registered by the server, by no route.** The program carries their manifests; at its
  start the server writes each as an app with `official` set and no developer (migration
  0072), and a changed one as a new version, which installations take or wait for as any
  upgrade. Ids starting `yapp.` are refused to everyone else, instance admins included. An
  app that already had such an id stays its developer's and never becomes official.
- **Known by `official`** on the member-readable app list, never by a name. Official names
  are still refused, with their lookalikes, to other developers' apps and to webhooks.
  The app draws **Official**, with a tick, for the authors that list names, and says which
  server it runs on; anything it can't tell is a Bot. The list also names the official
  bots that were switched off or removed (migration 0074): what they wrote stays theirs. Its admins see `official` on the
  installation too, and there no token to make.
- **Installed as any app**, by an admin who approves its scopes, but nobody gets a token:
  the answer's `token` is empty and rotating is refused.

**One key for all their installations.** This ADR turned down a key that reaches every
installation of an app: a leak would hand over every workspace at once. Official bots get
one, `yapp_k_…`, because its holder is a process on the server's own machine, whose
operator could read the database anyway, and because of how little it's worth elsewhere:

- **Made at each start**, 256 random bits. The server keeps its SHA-256 in memory and
  compares in constant time. There is nothing to back up, rotate or revoke: a restart ends
  the key and every official bot's token with it.
- **Passed in a file** (`--bots-key-file`) that only the two processes' users may read:
  `0600`, or `0640` in a set-group-id folder, whose group is the bots'. Written aside and
  renamed; refused if others may write in the folder.
- **Good at one door**: `GET /v1/app/installations` (waits for changes) and `POST
  /v1/app/installations/{id}/token` are on a listener of their own, on 127.0.0.1 and a
  port picked at each start, which the file names. They are **not** on the server's
  address, so no proxy setting can expose them, and the server needn't tell a neighbour
  from a stranger by a header. (The plan had them among the server's routes; a server
  doing its own TLS on a public address has no loopback address to serve them on.)
- **For one process at a time**: while one waits for changes, a second is answered `409`
  and the server's log says so once. Two would end each other's tokens for ever. A process
  that stops frees its place as its connection closes.
- **Good for one thing**: a new bot token for an installation of an official app that is
  enabled and neither paused nor killed. The token before it dies. With that token the
  process is one bot in one workspace, under every rule above.

**When it can't run** (no key file, as under an older unit file; `--no-official-bots`; a
folder that's missing or open to others), the server starts as ever. Official apps are then
paused, so nobody can add one and their commands aren't offered, and resumed at the next
start that runs them. The audit log says both.

**Consequences.** Whoever can read the key file or the process's memory can act as every
official bot on that server until its next start: post as them, and read what their scopes
let them read. That is the server's user, the bots' user and root. A bug in one official
bot reaches all of them, so they stay few, small and ours. Revisit before 50 installations
(one gateway connection for a whole app), or if anyone but YAPP is to have such a key.

## Amendment 2026-12-24: panels, and host API 1.1

From the [app panels plan](../plans/2026-12-23-app-panels.md) (approved by the founder, 2026-12-24). A second place
for what section 8 describes: a page on a tab of its own in a channel.

- **A slot, not a new kind of thing.** `slot = "channel.panel"` in a `[[widgets]]` entry, under the `widgets` scope, whose
  buttons come back as `widget_button`. The host API goes from 1.0 to 1.1. An app that says `^1` runs on both; one that
  says `^1.1` offers nothing on an older server, so we keep telling people to write `^1`. An older server
  doesn't run on this database at all, as 1b adds a migration: going back takes `rollback.sh --restore`, and what
  happened since the deploy is lost.
- **An id belongs to one slot.** Looking a widget up by its id alone would let a panel's page be set as a widget, so each
  lookup names the slot too.
- **A person puts it there.** Unlike a widget in Details, which a bot sets wherever it may post, a panel is only where
  someone who manages the channel added it. So the bot needs to read the channel, and not to post in it.
- **What a bot sends is checked more strictly, and answered more kindly**, than section 8 says for widgets: an unknown
  field is refused by name, words are mended, and all that's wrong is told at once (`invalid_page`). Widgets and cards
  stay as they were.
- **Limits of its own**, beside section 6's: 60 pages a minute counted before they're read, 20 changes a minute, one in 2
  seconds for each panel, 50 MB a day. Counted as writes, a live score would use up what the bot needs for answers.
- **`panel.added` and `panel.removed`** reach the bot without a subscription, as `app.ping` does, and are checked again
  before they're sent. They're a hint: `GET /v1/bot/panels` is the truth.
- **`take_there`** in an answer takes the one who pressed to the message it posted. Only for a press on a panel, which has
  a place to go from.
- **A press isn't a way around a channel's rights**, on a panel or on a widget in Details. Pressing needs only that someone
  sees it, but an answer for the channel needs that the one who pressed may use commands there. A button on a message
  stays as it was: reading is enough, since the message put it before everyone. `private_only` in the event says that they may not, and
  is the error an answer for the channel then gets.
- **A new block is a feature of the server's.** `lines` (`lines.v1`, [plan](../plans/2026-12-25-lines-and-charts.md),
  2026-12-25) is text in letters of one width on up to 8 sheets. An older server refuses a whole page for a block it
  doesn't know, so a bot looks in `features` of `GET /v1/bot/me` first, as the SDK does. An older app shows the rest of
  the page and says that this part needs a newer YAPP. Its limits and what's mended are in `yapp_protocol::lines`, for
  the server and the SDK alike.
- **A bot can be a program that knows nothing of YAPP.** `yapp-cli app run` holds the connection and the token, and starts
  the maker's program for each page and each press, one at a time: a line of JSON in, one out. It's an ordinary bot to the
  server. `app check` runs the program once and says what's wrong with its page, with the server's own checker
  (`crates/app-content`) and without a server.

## Amendment 2026-12-25: lines that come live

From the [lines and charts plan](../plans/2026-12-25-lines-and-charts.md), section 3, with `lines.live.v1`. A bot can
let people follow a log as it's written, on a sheet of a panel's page.

- **They never stand on the page.** A page is stored and in backups. The page only says that a sheet is `live`; its lines
  go through `POST /v1/bot/channels/{channel}/panels/{panel}/lines/{sheet}` and are held in memory while somebody looks.
- **The bot is told that somebody looks, never who** (`panel.watching` on its connection). With nobody there it sends
  nothing: the server answers `409`. A bot that only gets webhooks can't be told, so it can't have a live sheet.
- **A person says who may look**, never the bot or its manifest: those who may manage channels, until one of them opens
  that sheet to everyone who reads the channel.
- **Those who look see each other**, and are told so before they do.

## Amendment 2026-12-28: a bot asks, a person says yes

**Decided. Built so far:** the card's types and its fingerprint (`yapp_protocol::asks`), the manifest's scope and actions, and
the whole of the server's side. No app shows the card yet, so asking is switched off: the server refuses a new ask
(`503`), and tells no bot that it can ask (`asks.v1`). From the [plan](../plans/2026-12-26-needs-your-yes.md)
(approved by the founder, 2026-12-26), for its slice 1. It decides who may do what, so it's read by someone who didn't
write it before the code, with the rows T181 to T188 of the [threat model](../security/threat-model.md). **(new)** marks what adds to the
approved plan or changes it. The founder said yes to all of those on 2026-12-30.

A bot shows one exact thing it wants to do. Someone who may says Yes or No. A Yes counts once, for exactly what was
shown, and not after its time. The server keeps the ask and the answer. The bot does the thing, and YAPP can't check
that it did.

### What a bot may ask, and where

- **A scope, `asks`** ("Ask people for a yes"), beside `messages:write`, since the card is a message. The host API
  goes from 1.1 to 1.2. An installed bot gets the scope only when an admin approves it (section 1.8).
  A manifest whose `host_api` ends before 1.2, such as `~1.1` or `<1.2`, doesn't fit any more: it's refused. An app
  that is installed with one loses its commands and panels until its developer uploads another version; its bot goes on
  otherwise. With `^1` nothing changes.
  The scope needs `messages:write` with it.
- **An agent never gets `asks`** ([ADR-0022](0022-agents.md)), whoever would allow it. An agent's command runs on
  somebody's own computer, and here any admin may say yes, in front of the whole channel. So an agent has
  [a question of its own](../plans/2026-12-29-agents-server.md#endpoints): only its owner sees the command and can say
  yes, and it's gone after 10 minutes. The rules are the same: the exact words, one yes for one time, not after its
  time. The card isn't. What an agent may be given is a fixed list on the server, and `asks` doesn't go on it.
- **Actions are in the manifest**: `[[actions]]` with an `id` and a `title`, shown when the app is installed. An ask
  names one of the approved version's. A version that adds an action or changes one's title waits for an admin, as one
  that asks for a new scope does **(new: the plan has this in slice 4)**. Otherwise the list an admin approved could
  change unseen. **The action is on the card**, by its id and by its title as the admin approved it
  **(new, 2027-01-01)**: the bot picks what it does by the action, so whoever says yes has to see which one it is. The
  server puts both there, never the bot, and the app says the title in YAPP's own words.
- **An approval names the actions**, each by its id and title, beside the version and the scopes, at installing as well
  as for a version that waits **(new, 2027-01-01)**. What counts is what the admin saw. One that names others is
  refused, by any letter. So is one that names none though the app has some: that's an app from before the actions, which
  can't show them, and it's told to update. If the server itself can't read all of a version, which a newer one stored,
  nobody can approve it, and the app says so for a waiting version too.
- **Where the bot may post**, in a channel of its workspace, and not in a forum. If nobody who may answer reads that
  channel, the ask is refused and says so.
- **At most** 3 open and 20 a day for each app and channel, and 10 open for each app in a workspace. They're counted
  with the installation's row held, so asks at once can't pass a bound together. Deleted ones count too.
- **The same `client_ask_id` gives the same ask**, for one installation, and only if everything in it is the same.
  Otherwise it's refused: a bot must not believe that a new text was asked.

### What is frozen

- **Everything the bot wrote, its name and the action.** No route changes it: not the bot's edit of its own message, and not new
  buttons or a card on it. A bot that wants other words takes the ask back and asks anew.
- **Refused, never mended.** Each line holds nothing hidden (`has_hidden_characters`) and nothing that draws nothing
  (`only_whats_drawn` leaves it as it is). Line breaks are only in the exact text. So the bot's own copy, ours and the
  one on the screen are the same, letter for letter. The end is in whole seconds, as a database rounds finer ones.
- **The fingerprint** is SHA-256 over the bytes below, made by one function that the server, the app and the bot kit
  share. It isn't made from JSON, which can be written in more than one way.

```
"yapp-ask" and a zero byte, then for each field that is there, by rising number:
number (1 byte) · length of the value in bytes (4 bytes, big-endian) · value
```

| | Field | Value |
|---|---|---|
| 1 | The format, `1` | 4 bytes, big-endian |
| 2, 3, 4 | The ask, its channel, the bot | The 16 bytes of each id |
| 5 | The bot's name on the card | Text |
| 6 | Who does it: `bot` | Text |
| 7, 8 | The title; where it goes | Text |
| 9, 10 | The kind of the exact thing: `text`; the thing | Text |
| 11 | The bot's words on the button, after "Yes, " | Text |
| 12, 13 | Can it be undone: `no`, `yes` or `unknown`; how | Text |
| 14 | Why | Text |
| 15 | Until when | Seconds since 1970, 8 bytes, big-endian |
| 16, 17 | Who may answer: `admins`; how many yeses it takes: `1` | Text; 4 bytes, big-endian |
| 18, 19, 20 | Who used the app before it; `command` or `press`; the command's name | 16 bytes; text; text |
| 21, 22 | The action's id; its title as the admin approved it | Text |

Text is its UTF-8 bytes as they are. A field that isn't there is left out, and none is there and empty. What a program
made from this table has to refuse too, as a card with it has no fingerprint:

- **Too long**, in Unicode characters: more than 64 in the bot's name, 100 in the title and in where it goes, 4000 in
  the exact text, 24 on the button, 200 in how it can be undone, 300 in why, 32 in the command's name, and 60 in the
  action's title. An action's id is 1 to 32 of `a` to `z`, `0` to `9`, `-` and `_`, as in the manifest.
- **Empty**, and that includes a text of nothing but blanks: white space, and the empty Braille sign (U+2800).
- **"Can be undone" without saying how**, and a number of yeses other than 1.

Whatever else
a card comes to show that decides what a yes means gets a field and a new format number. An app that doesn't know the
number shows no buttons.

`crates/protocol/tests/ask_cards.txt` has cards with their bytes and fingerprints written down.

- **The app makes it from what it drew**, and sends it with the answer. The server doesn't put it in the message
  **(new)**, or an app could send back what it was given without looking. The bot gets it with the yes, to compare
  with its own.
- **People's names aren't in it**, as they change. The ids are.

### Who may answer

One function decides, for the answer and again when the yes is fetched. It asks all of this:

1. A person's own session. A bot's token and an AI token are other kinds, on other routes. The server can't tell the
   app from another program that holds the person's session, so `yapp-cli` gets no command for it, and T183 says
   what's left.
2. They read the channel now, aren't timed out, and the workspace isn't locked down. This looks at the lockdown
   itself: `peace::Gate` never holds back an owner or admin.
3. They're the owner, or have been admin for 24 hours. It goes by the built-in role. A custom role gives it to nobody,
   whatever it turns on. `memberships` gets `role_since`, which the database sets by a trigger (our first) whenever
   the role changes, so no path can forget it. Lowered and raised again, the day starts anew. A workspace's first
   owner has never to wait. Handing a workspace over has no route today; whoever gets one that way waits the day too.
4. The app runs, is approved for `asks`, and its bot may still post there.
5. The fingerprint is the frozen one.

To someone who can't read the channel there is no such ask (`404`). Someone who reads it and may not answer is told
why.

**Locks, then questions.** The answer holds the workspace (`FOR SHARE`, which a change of role, a removal, a ban and a
time-out wait for), the channel, the app, the installation and the ask, always in that order, and asks only then.
Being kept out of one channel doesn't wait for any of these today. An answer at that same moment counts as given just
before, and the question at the take finds it. The session is looked at again too, and one that ended while the answer
waited gives `401`. It isn't held: signing out never waits for an answer. Time is `clock_timestamp()`. `now()` is when
the transaction began, and one that waited for a lock would say yes after the end.

**Deleting an ask's message holds its app before the ask.** The bot may hear of the delete, and storing that event needs
the app. Pausing, killing, uninstalling and a new version hold the app and then want its asks.

### Once

`open` → `yes` → `begun` → `done` or `failed`. From `open` also `no`, `ran out`, `taken back` and `stopped`. From
`yes` also `void`.

- **The first answer recorded wins.** Whoever comes second sees what was answered. The same answer again from the same
  person is no error, since a reply can be lost.
- **The event is a hint.** `ask.answered` and `ask.over` come without a subscription, as `panel.added` does, and may
  come late, twice or never. They don't wait behind the channel's other events: one that fails can hold those up for
  longer than a yes lasts. This holds for webhooks and the gateway alike. A forged or replayed webhook gets nobody a
  yes.
- **The bot takes the yes** with its token and a `run`, a new random number for each try. It gets the frozen text and
  the fingerprint, once. The same `run` gets them again for one minute, for a reply that was lost, and never after a
  result **(new)**. A bot that starts again makes a new one and hears "taken already".
- **At the take it's all asked again (new)**: the app, the bot, and whoever said yes, by the function above. If they
  may no longer answer, the yes is void. The message is still there. The hour since the yes isn't over.
- **An answer counts until the time shown. A yes given then can be taken for an hour after it**, so the thing itself
  can happen later than the card's time.
- **Taking, taking back and the result aren't held to a bot's writes** a minute and a day. Else a busy bot couldn't
  fetch its yes. They have a limit of their own, as bare acknowledgements do.

### What ends an ask

| What happens | Open | A yes not taken |
|---|---|---|
| Its time or its hour is over. A job writes it down; every question looks at the clock itself, so a late job changes nothing | Ran out | Void |
| The app is disabled, paused, killed or uninstalled. In the same step, and enabling it brings none back | Stopped | Void |
| A new version without `asks`, without that action, or under another name | Stopped | Void |
| Somebody makes a new token for the bot **(new)**: whoever held the old one may have asked | Stopped | Void |
| The message is deleted: by a moderator, or by the bot while nobody has answered | Gone, with its text | Void |
| A backup is restored: `scripts/restore.sh` does it before the server starts | Stopped | Void |
| The channel turns private with the bot outside, the bot is put out or may no longer post, or the last who may answer leaves | Goes on. Nobody can answer while it's so, and then it runs out | Void, if the bot tries to take it while it's so |

- **An uninstalled app's asks stay on their cards**, as its messages do. Installed again, it's a new bot and can't
  take a yes given to the old one.
- **A bot can take back an open ask, and can't delete an answered one (new)**, or it could ask, act and wipe the card.
- **After a restore admins wait a day (new)**: a role that was taken away since is back, so `role_since` starts anew.

### Who learns what

- **The card is for whoever reads the channel**, and so are the names of who answered and the line they wrote.
- **The message's own text is always the same: "Asks for a yes. Update YAPP to see it and answer." (new: the plan has
  the title in it.)** That's what older apps, notifications, search, other bots and AI tools get. A title there would
  show on a locked screen, and could hold a link or an `@name`.
- **The bot hears yes or no and the line, not who said it (new).** It may not have `members:read`. A field can be
  added later.
- **"After Lena used /order" (new: the plan says "Lena started it").** The server knows that Lena used it, not that
  the ask came of it. The use must be of this bot, in this channel and at most 15 minutes old, by someone who still
  reads the channel. It counts for one ask. A press on a panel that someone is only trying doesn't count, as nobody
  else knows of it.
- **The audit log** has who answered what, the app, the action's title and the fingerprint, for those who may read an
  entry of that channel. It has neither the text nor the ask's id: with the id, a short text could be guessed from the
  fingerprint.
- **Server logs** hold ids and states. The types that carry a card's text don't write it out.
- **A report** keeps the card's words, as the message has none. A card can't be forwarded.
- **An export** has your answers and your lines, not the bot's text. When an account is deleted its lines go, and the
  card says "Deleted account".

### Consequences

- A yes is trust in whoever made the bot. We can show the exact words, and that a yes was given out once. We can't
  show that the bot did it, did only that, or did it once.
- `does` and `exactly` are types with one kind each, so that a machine's card, or something the server does itself,
  can come later. Each gets a look of its own.
- An older server refuses a manifest with `asks` or `[[actions]]`. A bot looks in `features` of `GET /v1/bot/me`
  first, and never does the thing without a yes.
- **One switch for asking, off for now** (2027-01-01): `asks` in the server's `Config`. Off, `POST …/asks` is refused
  and `asks.v1` isn't in that list. It's for us and not for who runs a server, so there's no flag: the card in the app
  turns it on for every server. Only a new ask hangs on it: one sent again gets the ask it made. Installing and approving an app that asks, answering, taking
  a yes and taking an ask back work either way, so nothing gets stuck if it's turned off again.
- **Before the switch goes on,** the audit log has to name the actions an admin approved, when an app is installed and
  when a waiting version is approved. Today it names the version and its scopes.
- Agents are bots, so none can say yes here either.

## Amendment 2026-12-30: bots that play in a voice room

From the [plan](../plans/2026-12-30-bots-that-speak.md), with `bots.voice.v1`. A bot can send one stereo sound into a voice
room, with the scope `voice:speak`.

- **The scope isn't enough.** Whoever manages apps also says yes for each room (`bot_voice_rooms`), and the bot has to be
  able to join and speak there itself. A row there means that it may play, and nothing else: another right would get a row
  or a table of its own.
- **It has a place and no seat.** So it takes nobody's room, keeps nothing open, and has none of what people get by being in
  a call. Its sound is listed as an only-sound share, so each person chooses to hear it.
- **A bot's pass for the call never subscribes, also later.** The media port has a call of its own for that pass, without a
  switch for hearing, and what tells the media server about people's rights is never used for a bot. The server's own look
  takes out one that could hear all the same. If a bot may hear somebody one day, that's another right and a decision of its
  own, and it won't be by this pass.
- **Everything is asked again**, not only as it joins: at each change of the app, its token, the yes or the bot's rights, and
  every 15 seconds.
- **A lockdown reaches it here.** A bot goes on writing in one, as before. It isn't heard if its app came in the hour before
  or since, as people aren't.
- **Agents ([ADR-0022](0022-agents.md)) can't have it.** Their scopes are a short list, and this isn't on it.
- **Such bots run where their maker runs them**, never beside the server.

Checked against four uses: music (long, stereo, changes its words), radio (never ends), game sounds (short and often: the bot
keeps its place and is silent between) and spoken notices (rare: join, speak, leave; who didn't press Listen misses it, so
it's no alarm). Nothing in the interfaces is about music.
