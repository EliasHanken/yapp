# Agents: what slices 2, 3 and 4 are built from

Belongs to [Agents, Docs and MCP](2026-12-28-agents-in-docs.md). The rules and why are in
[ADR-0022](../adr/0022-agents.md), the threats in [T142–T147](../security/threat-model.md).
**Status: spec, nothing built.** Read against main (`1e1a7cba6`) and the branch of Docs (`docs/all`) on 2026-12-28.
Paths in Docs hold once that branch is on main. Migration numbers start after its last.

**The first trial** (founder, 2026-12-28): the founder's Mac and a friend's Windows PC, in a private
community. Two agents, two owners, one page, one channel. The slices are cut for it.

## What was wrong in the plan

| The plan said | What is so | What we do |
|---|---|---|
| An agent sees nothing until it's let in, though it's a member | Today a bot reads **every public channel** as soon as it's installed (`belongs_predicate!`), and Docs shows a new page to every member | Slice 2 builds it, first |
| Permissions `channel:post`, `channel:read` | Bots have `messages:write` and `messages:read` | Use those. New are `docs:read` and `docs:write`, and `docs:suggest` in slice 5 |
| A join code is to be made | There is one, with its tests (`apps/server/src/apps/making`, T121) | Use it |
| A program called `yapp agent` | No program is called `yapp`, and `yapp-cli` doesn't come with the app | `yapp-agent`, beside the app like `yapp-panel` |
| Claude Code's channels bring the news, on a server too | Our own channel needs a flag for developers that works only in a session at a terminal, and is ignored without one | Two ways, see [Claude Code](#how-news-reaches-an-ai-tool). Without a terminal, `yapp-agent` starts the AI itself |
| Each ask is limited to the page it came from | The server can't know why a change is made | A change can name its request, and is held to it then. When `yapp-agent` starts the AI, it names it |
| Orders come from its owner | True for one owner. Two agents of two owners would be deaf to each other | "Work with Ada's agent here", ADR-0022, 5 |
| Stop ends it at once at its connection | A connection notices at its next look at the token | Slice 2 closes it |

## Words used here

*Owner*: who made the agent. *Place*: a channel, a page or a folder. *Partner*: an agent of another owner that the
owner allowed in one place. *Request*: something an agent may take up, from its owner or a partner. *News*: whatever it
hears, requests among it.

---

## Slice 2: bots in Docs, let in one by one

**Gives:** a bot of ours keeps a page, and nothing else is open to it.

### Tables (one migration)

```sql
ALTER TABLE apps ADD COLUMN agent boolean NOT NULL DEFAULT false CHECK (NOT agent OR made);
-- True for agents: "everyone" doesn't mean this member.
ALTER TABLE memberships ADD COLUMN only_let_in boolean NOT NULL DEFAULT false;
CREATE TABLE agents (                    -- one row for each installation that is one
    installation_id uuid PRIMARY KEY REFERENCES app_installations (id) ON DELETE CASCADE,
    bot_id          uuid NOT NULL UNIQUE REFERENCES users (id) ON DELETE CASCADE,
    owner_id        uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    computer_label  text CHECK (char_length(computer_label) BETWEEN 1 AND 40),
    stopped_as      text CHECK (stopped_as IN ('owner', 'manager', 'itself')),  -- null: it isn't
    stopped_by      uuid REFERENCES users (id) ON DELETE SET NULL,              -- for people to read, decides nothing
    started_at      timestamptz NOT NULL DEFAULT now()                          -- its last start
);
CREATE TABLE agent_places (
    bot_id     uuid NOT NULL REFERENCES agents (bot_id) ON DELETE CASCADE,
    channel_id uuid REFERENCES channels (id) ON DELETE CASCADE,
    doc_id     uuid REFERENCES workspace_docs (id) ON DELETE CASCADE,
    may        text NOT NULL CHECK (may IN ('read', 'suggest', 'write')),
    let_in_by  uuid REFERENCES users (id) ON DELETE SET NULL,
    let_in_at  timestamptz NOT NULL DEFAULT now(),
    CHECK (num_nonnulls(channel_id, doc_id) = 1),
    CHECK (channel_id IS NULL OR may <> 'suggest'),
    UNIQUE NULLS NOT DISTINCT (bot_id, channel_id, doc_id)
);
-- Whom an edit was made for, for History: the owner, or the partner agent.
ALTER TABLE workspace_doc_edits   ADD COLUMN asked_by uuid REFERENCES users (id) ON DELETE SET NULL;
ALTER TABLE workspace_doc_authors ADD COLUMN asked_by uuid REFERENCES users (id) ON DELETE SET NULL;
-- The version before this agent's first change of a day.
ALTER TABLE workspace_doc_versions ADD COLUMN before_agent uuid REFERENCES users (id) ON DELETE SET NULL;
```

Audit actions: `agent_added`, `agent_let_in`, `agent_taken_out`, `agent_stopped`, `agent_started`.

*Why a table of its own and not the ones for people:* a name in `workspace_doc_access` closes an open page to
everybody else, and `channel_members` counts only in private channels.

### The two read rules

- **Channels**, `apps/server/src/authz.rs`, `belongs_predicate!`. The branch for a workspace's channels becomes: if
  `m.only_let_in`, there is a row in `agent_places` for this channel **and its owner belongs there**; else as today. That leaves out roles
  too (`let_in_by_role!`), since a role everyone has can open a channel. For the owner's part, today's text becomes
  `person_belongs!($u)`, used once for `$u` and once for `agents.owner_id`. The row of `memberships` is read there
  anyway. Who keeps the owner out keeps the agent out already (`kept_out_predicate!` with `bot_keepers`). History, search, the hub, the queue's look
  before sending (`apps/queue.rs`) and `readers!` all go by it, so none can ask about the agent alone. Its cost is measured on
  a workspace with 5,000 members before and after: a person's row must not get slower. `invites.rs`,
  `welcome.rs` and `rooms` ask `kind = 'public'` for other reasons and need nothing.
- **Docs**, `docs/tree.rs`. `Who` gets `agent: Option<Agent>`, with the places it was let into and its owner's own
  `Who`. `Tree::sees` for one: walk `up_from(doc)` to the first place it was let into, and refuse if anything passed
  on the way, that place not counted, has a `seen_by` of its own; then ask `sees` for the owner. `may_change` the same, with `may = write`.
  `View::who` is the one place that makes a `Who`, so no route can forget it. `is_open` stays for people.
- **Writing in a channel**, `authz::uses_of_each`: for a member with `only_let_in`, posting needs `may = 'write'` and that the owner may post there. So
  `messaging::post_within` asks it inside its own transaction, as it does for people, before and after it has the channel's row. The same goes for a message that
  waited for a moderator or for its time (`post_in`).
- **Closing a place that agents were let into takes them out**, in the same transaction. That's a page's own setting in `docs::access::set`, a page moved
  into a closed folder (`docs::move_to`), and a channel made private (`channel_access`); for a folder it's also the agents let in to anything inside. **All of them go, but only some are named:** the answer (`agents_taken_out`) and `keep_agents: [..]`, which keeps those whoever closes it
  picked, are about places that person sees. An agent let in to a page inside that they don't see goes too, without a word to them, and naming it in `keep_agents` is `404` like anything not there. Its owner
  is told, by the audit log's rule and a line in the app: they saw the page. *Why out and not a question:* an older app doesn't know the
  question, and closing a page must never fail because of an agent.

### Who it is on a call

`apps/bot.rs`: `BotPrincipal` gets `agent: Option<AgentOf { owner }>`, read in the same query. For an agent that
query also asks that `agents` has its row, that the owner is a member, isn't banned or barred, and that the workspace's switch for
AI tools is on. And `standing::ensure_may(owner, workspace, Power::ManageApps)`: **an owner who may not have agents any more has none that runs**. The first call that finds
that out, or the sweeper within a minute, stops it (`stopped_as = 'itself'`) and closes its connection, so getting the right back starts nothing. An app marked as an agent without that row is refused, never taken for another bot. `installation_live!` stays the only test of whether it runs.

### Endpoints

For people, in `apps/server/src/apps/agents/http.rs`, feature `agents.v1`, under `--docs` and `--mcp` both:

| | Who | |
|---|---|---|
| `POST /v1/workspaces/{id}/agents` `{name, computer_label, scopes}` | may manage apps, and register them | Made as `making::make` does, without a panel. Answers with the agent and a `LinkCodeDto` |
| `GET /v1/workspaces/{id}/agents` | every member | Name, owner, connected or since when not (`app_installations.heard_at`). Label and places: only those whoever asks can see |
| `PUT /v1/agents/{bot}/places` `{channel_id or doc_id, may}` | the owner, see below | `DELETE` too, also for whoever manages the place |
| `POST /v1/agents/{bot}/stop` | its owner, **with no other right needed**, or whoever may manage apps | `POST /v1/account/agents/stop`: all of one's own |
| `POST /v1/agents/{bot}/start` | see Stop | |
| `POST /v1/installations/{id}/link` | exists; for agents the owner alone, as it is | |

To let it in, the owner must read the place, and for `write` may write or change it themselves. For a closed one they must also be
allowed to add people: `docs::access::set`'s rule, or the channel's. If it would then read a place that fewer people read than one it writes in,
the answer is `409 wider_places` with the ones the owner sees, and `confirm: true` goes on (T143). It's asked **in either order**: the closed place second or the
open one second, and when a right goes from read to write.

**The routes a bot's token opens to an agent** are a short list: `/v1/bot/me`, `/gateway`, `/docs…`, and `/channels/{id}/messages` to read and to post. An agent changes or deletes no
message, its own neither, so what it said stays readable. It's refused **where the token is read** (`BotPrincipal` is what a handler takes; an agent gets through only as `AgentOrBot`, which those few take), not by the path: a new
route refuses agents until its handler says otherwise. An agent's manifest names no events, so the gateway brings it no messages past the news.

**Refused for agents:** `POST /v1/installations/{id}/token` and `/writes` by anyone, `roles` given to the bot, `channel_members::add`,
a second installation, `commands`, `games` and `widgets` as scopes, and Docs for a bot that is no agent (`404`).

For the bot itself: `GET /v1/bot/docs`, `GET /v1/bot/docs/{id}`, `POST /v1/bot/docs/{id}/edits`, called through
`apps::api`'s order (live, limits, scope, place, own rule).

### Changing a page

A new `docs::live::replace(state, agent, doc, changes, asked_by, request_id)` beside `save` in `docs/live/mod.rs`,
on the same path: `in_turn!`, `View::at` and `may_change` **inside the turn**, then **whether `request_id` is there already**, and only then the words;
`apply_to_doc`, `live.add`, `hub.doc_edited(.., None)`.

- A change is one of: `{old, new}`, where `old` stands in the page exactly once; `{append}`; `{tick, proof?}`, where `tick` is the text of an
  unticked task that stands there once. At most 20 in one call, done all or not at all. They're made on the page as it is now, so a person's typing meanwhile
  is no conflict unless those words changed.
- `old` missing or there twice: `409 words_changed`, with up to 3 places that come nearest, 300 characters each.
- `request_id` becomes the edit's `DocEditId`. If this agent's edit with it is stored (`store::edit_by`), the answer is the one it had, whatever the page says now. Looked at
  after the words, a call that went through and is sent again would hear `words_changed`, and an AI would write it a second time.
- **A version before:** if the last edit isn't this agent's, `version_of_what_was_typed` first. The one after
  comes with the pause, as for people: one for each call would fill the day's 50.
- **And it stays.** `versions.rs::too_many` drops the oldest of an hour when a person and an agent take turns, which would be this one. So the version before an agent's
  first change of the day to a page is marked (`workspace_doc_versions.before_agent`, the bot), and for a week `too_many` neither drops it nor counts it. One a day for each agent and page, so marks can't fill
  the list. After a week it goes by the rules for all.
- It has no cursor and isn't among those who have the page open.
- A name with `@` in an agent's text tells people as `docs/mentions.rs` does, 10 a day for each agent.

### Limits

A change to a page counts as a write in `apps/limits.rs` (30 a minute, 5,000 a day), and for agents besides:
60 changes to pages an hour, 60 messages an hour, 20 KB in one change, 200 KB of added text a day. Kept in `Budget` as `agent_*`.

### Stop

**Who.** `installs::set_enabled` asks for `ManageApps` through `managed`, which would refuse an owner who lost it. For an agent it goes by these instead, **inside
`set_enabled`**, since `/v1/installations/{id}/disable` and `/enable` end there too:

| | May stop it | May start it again |
|---|---|---|
| Stopped by its owner (`owner`) | its owner, or who may manage apps | its owner, while they may have agents |
| Stopped by an app manager (`manager`) | | somebody who may manage apps **and isn't its owner**; or the workspace's owner, also for their own |
| Stopped by itself (`itself`) | | its owner, once they may have agents again |

`stopped_as` decides, never `stopped_by`, which is empty once that account is gone. An agent whose installation isn't enabled and whose `stopped_as` is empty
counts as stopped by a manager. *The workspace's owner is the one exception:* they can take the right from whoever stopped it anyway, and otherwise the founder's own agent
could be stopped for good by somebody who has left. Stopping what's stopped already changes `owner` or `itself` to `manager`, never the other way.

**How**, in this order:

1. The row of `app_installations` is locked `FOR UPDATE`. Every write of an agent takes it `FOR SHARE`
   **in its own transaction** and looks at `enabled` there (`replace`, and `post_within` for an author who is an agent). So a write is before Stop or refused.
2. `app_link_codes` of it are deleted, `enabled = false`, `stopped_as` and `stopped_by` set, audit.
3. After the commit: `BotGateways::end(installation, STOPPED)`, new beside `take_over`; it cancels `Open` with a reason. And
   whoever waits for news is woken and refused (slice 3).
4. Then the answer.

With several server processes, the others notice at their next look at the token, as today.

### Tests that must fail first

`apps/server/tests/agents.rs` unless said:

- `an_agent_sees_nothing_until_its_let_in`: public channel, open page, search, the queue, `/v1/bot/me`, each by itself
- `a_role_everyone_has_opens_no_channel_to_an_agent`; `other_bots_read_what_they_did` (today's `bot_api.rs` stays green)
- `an_agent_never_sees_more_than_its_owner`: the owner loses the channel, the page, a role, is banned from a channel; asked again in the same connection. Each through history, search,
  `readers!`, the queue and `chat::post`, and `a_post_checks_the_owner_again_once_its_turn_comes`
- `a_closed_page_in_an_open_folder_stays_closed`; `letting_it_into_a_closed_place_names_the_wider_ones`, in both orders and from read to write
- `closing_a_place_takes_its_agents_out`: a page, a folder with a let-in page inside, a move, a channel; `the_ones_picked_stay`; `closing_a_folder_says_nothing_of_a_page_you_dont_see`: neither the answer, nor `keep_agents` with its agent; `an_older_app_closes_a_page_with_an_agent_in_it`
- `an_agent_can_do_none_of_these`: every route that deletes, moves, sets access, invites, starts a direct message, with a bot's token
- `an_agent_lets_nobody_in`; `a_removed_agent_leaves_no_place_open`; `an_agent_goes_when_its_owner_leaves`
- `only_its_owner_links_a_computer`; `an_app_manager_can_stop_but_not_take_an_agent`
- `an_owner_without_the_right_can_still_stop`; `losing_the_right_stops_it_and_getting_it_back_starts_nothing`
- `stopped_by_a_manager_its_owner_cant_start_it`: also through `/v1/installations/{id}/enable`, also when the owner manages apps, also when the manager's account is gone;
  `the_workspaces_owner_can`
- `stop_ends_everything_before_it_answers`: token, connection, code; `a_write_never_lands_after_stop`: 200 rounds of a write against Stop
- `an_agent_reaches_no_other_bot_route`: goes through every route under `/v1/bot`; `an_agent_deletes_nothing_its_own_neither`
- `apps/server/tests/agents_docs.rs`: `a_version_is_kept_before_its_first_change`, `the_version_before_an_agents_first_change_survives` (a hundred changes, an agent's and a person's in turn), `words_that_stand_twice_change_nothing`,
  `a_change_joins_what_somebody_types` (against a person typing over `docs.live.v1`), `sent_again_its_done_once` (also when the words are gone by then, as they are after it went through), `one_bad_change_undoes_all`,
  `history_names_the_agent_and_who_asked`, `an_agent_out_of_changes_hears_when_to_go_on`
- `crates/domain`: `replacing_words` as a pure function, with the cases above

---

## Slice 3: the tools, and hearing of things

**Gives:** an AI tool that knows MCP keeps a plan and talks in a channel, on any computer, with nothing of ours installed.

### `/v1/mcp` for an agent

- `mcp/http.rs`: the extractor becomes `McpCaller::{Person(AiTokenCaller), Agent(BotPrincipal)}`, chosen by the token's prefix.
  `AiTokenCaller` stays as it is, and so do all of today's tools for a person. A bot that is no agent stays refused (`a_bot_token_cant_use_mcp`).
  `Origin` is refused for both, failed lookups count by address for both.
- `tools.rs`: today's six tools are `PersonTool`, the ones below `AgentTool`. Two lists, so none reaches the other's caller by mistake. `definitions(caller)` lists what
  its scopes allow.
- `INSTRUCTIONS` says "It can't post or change anything". Agents get a text of their own, about a page long: what
  is an order, what is information, read before you change, tick with a proof, say when you start and finish, stop when told.
- **The older routes for bots hold the same limits.** Which of them an agent reaches is slice 2's. Rounds and the hour's limits lie in one `apps::agents::post` that both doors call.
- 64 KiB for a request and an answer stay. A page can be 200 KB, so `read_doc` gives it in parts.
- `activity.rs`: an agent's calls go to `access_token_calls` with the installation in place of the token, for its owner alone, 7 days.

### Tools

Every answer is one JSON text that begins with `DATA_WARNING`, as today. `for` is the `id` of a request.

| Tool | Takes | Gives | Scope |
|---|---|---|---|
| `about_me` | | Name, owner, places with what it may do there, partners, what's left of its limits | |
| `list_docs` | `for?` | Pages it sees: id, title, path, `may`, version | `docs:read` |
| `read_doc` | `doc`, `from_line?`, `for?` | Markdown, `lines`, `next_line?`, `number` | `docs:read` |
| `edit_doc` | `doc`, `changes[]`, `for?`, `request_id` | The new `number`, or what stands there now | `docs:write` |
| `read_channel` | `channel`, `before?`, `limit?` (50), `for?` | Messages with who wrote them. Never `may_act`: what's read here is information, the owner's words too | `messages:read` |
| `post_message` | `channel`, `text`, `reply_to?`, `ask?[]`, `for?`, `request_id` | The message's id | `messages:write` |
| `wait_for_news` | `taken?[]` (ids), `seconds?` (0–45) | `news[]` (20 at most), `left_out` | what each item needs |

`post_message` goes through `chat` as a bot's message does (`apps/api.rs::post`). `ask` names agents in that channel: it's how one agent
asks another, and puts their `@name` in front. A name in the text alone asks nobody, so a report about an agent doesn't wake it.
`suggest_edit` comes with slice 5, `hand_in` with slice 7.

### News

```sql
CREATE TABLE agent_news (
    id         uuid PRIMARY KEY,
    bot_id     uuid NOT NULL REFERENCES agents (bot_id) ON DELETE CASCADE,
    kind       text NOT NULL CHECK (kind IN ('asked', 'named', 'let_in', 'taken_out', 'go_on')),
    from_user  uuid REFERENCES users (id) ON DELETE CASCADE,
    channel_id uuid REFERENCES channels (id) ON DELETE CASCADE,
    message_id uuid REFERENCES messages (id) ON DELETE CASCADE,
    made_at    timestamptz NOT NULL DEFAULT now(),
    first_told timestamptz,                        -- its age as an order counts to here
    handed_at  timestamptz,                        -- last told: told again 2 minutes after
    taken_at   timestamptz                         -- the agent said it has it
);
CREATE INDEX ON agent_news (bot_id, made_at) WHERE taken_at IS NULL;
CREATE TABLE agent_partners (
    bot_id     uuid NOT NULL REFERENCES agents (bot_id) ON DELETE CASCADE,  -- may be asked
    partner_id uuid NOT NULL REFERENCES agents (bot_id) ON DELETE CASCADE,  -- may ask it
    channel_id uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    owner_id   uuid NOT NULL, partner_owner_id uuid NOT NULL,               -- as they were then
    rounds     smallint NOT NULL DEFAULT 6 CHECK (rounds BETWEEN 1 AND 50),
    allowed_at timestamptz NOT NULL DEFAULT now(),
    CHECK (bot_id <> partner_id),
    PRIMARY KEY (bot_id, partner_id, channel_id)
);
-- The page or folder an agent works on for a channel it's in. Slice 6 makes this the channel's.
ALTER TABLE agent_places ADD COLUMN works_on uuid REFERENCES workspace_docs (id) ON DELETE SET NULL,
    ADD CHECK (works_on IS NULL OR channel_id IS NOT NULL);
```

- **What makes news:** a message whose own words mention the agent or that replies to it, a request with `ask`, and being let in or taken out. Written in the message's
  own transaction, where `apps/outbox.rs::message_created` is called. **No other message and no edit makes any**: whoever wants to know reads.
- **An `@name` in a page makes none until slice 6.** `docs/mentions.rs` leaves bots out, and that stays: it goes by who typed the last letter of the name, others can
  change the words around it, bringing back an old version makes whoever did that its writer, and it tells once a page. Good enough to tell a person, not to give an order.
- **It holds no text**, only where to look. The words are read when it's handed over, with the rights of that moment. So what was deleted or
  closed meanwhile isn't told.
- **Each item is acknowledged by itself**, with `taken`, or by a change that names it in `for`. Until then it's told again, after 2 minutes, with the same id, so a tool
  that was cut off misses nothing. *Why not "all up to number 812":* numbers are given before a message is stored for good, so a lower one can turn up after a higher, and would be
  skipped. Taken, an item is never told again.
- **Strangers can't push out the owner.** At most 5 waiting items from one person who is neither its owner nor a partner's agent, and 50 from all of them; 500 in all, 7 days.
  When it's full, `other` goes first, then `partner`, the owner's never before those. `left_out` says how many.
- **Nor run up the bill:** they start 5 items an hour each and 20 all together. More are counted, not told ("14 others mentioned you").
- **Waiting** holds no database connection: a `Notify` for each bot in memory, and a look every 15 seconds for what another process wrote. One waiting
  call for each agent; a second ends the first with nothing. Waiting doesn't count to the 600 calls a day.
- *Why not `app_events`:* those are lanes that push until they're acknowledged, one consumer, a day long. A tool that asks
  now and then needs a list with a place in it.

### Whose word it is

One function, `apps::agents::word_of(db, bot, news) -> Word`, asked **when an item is handed over, and again when a call names it in `for`**:

- `Owner`: the message's author is `agents.owner_id`, and the agent is let in there.
- `Partner(owner)`: a row in `agent_partners` for the two and this channel; both let in there; both run; `owner_id` and `partner_owner_id` are
  still their owners; no row in `user_blocks` between those two.
- `Other` for everything else, webhooks and bots too.

**Old orders don't come back.** An item is an order or a request only if it was made after the agent was let in there (`let_in_at`) and after its last start
(`started_at`), and is at most an hour old when it's first told. A partner's also after `allowed_at` and after the partner's own last start. Otherwise it's told as information
with `"why": "old"`, so the agent can say "you asked this before I was stopped". `for` works for 2 hours after an item was taken.

It comes out as

```json
{"id": "…", "kind": "asked", "may_act": true,
 "from": {"who": "partner", "agent": "Ada's agent", "for": "Ada"},
 "place": {"channel": "…", "name": "plans", "works_on": "…"},
 "text": "…", "quoted": {"from": "…", "text": "…"}}
```

`who` is `owner`, `partner` or `other`. **Only an item of `wait_for_news` ever carries `may_act: true`**: it's addressed to this agent, and once it's taken it's gone. The same message in
`read_channel` or in a page is information, its owner's too. A forwarded message is `other`'s words inside `quoted`.

**A call that names `for`** is held to that item, and `word_of` must still say it's an order or a request. Otherwise `403 not_for_this`.

- **A change** goes to its channel, or to the page the agent works on for that channel (`works_on`, set by its owner when it's let in; a folder means what it sees in there).
- **For a partner's request, reading and changing** go no further than what that partner's agent and its owner can read themselves. Otherwise `404`, as for anything not there. So Ada's agent can't have Ben's agent
  fetch what Ada was never shown. Changing too: `words_changed` shows what the page says, and a change made blind tells whether words stand there.
- A call without `for` isn't held to any of this: the server can't know what it's for. `yapp-agent run` names it in every call, reads too.

### Two owners in one place

`PUT` and `DELETE /v1/agents/{bot}/partners/{other}` `{channel_id, rounds?}`, for the owner of `{bot}` alone. Both agents must be
let in there already, and the owner must see it. `GET /v1/channels/{id}/agents` lists who works with whom and on which page, for
everyone who reads the channel. The page (`works_on`) is in it, and in every item, only for those who see that page. Audited as `agent_partner_allowed`, `agent_partner_ended`.

**It's given for a channel, and covers the page its agent works on there.** The founder's "page or channel" is one press this way. A page by itself comes with slice 6: until then nothing can be
asked in a page, so there'd be nothing to allow.

The button names both: **"Work with Ada's agent in #plans and in Plan. Whoever Ada lets use it, or whoever gets hold of it, can then ask yours."** Plan is the page Ben's own agent works on there, so Ben sees it. If Ben
picks another page for it later, leave goes with it, and Ada is told which page it is now, if Ada sees it, or that it's another one.

How it goes in the trial, with Ada on the Mac and Ben on Windows:

1. Each makes an agent, lets it into the channel, and picks the page it works on there.
2. Ben presses "Work with Ada's agent here", and Ada the same for Ben's: one press each.
3. Ada: "@ada-mac start on the plan". Ada's agent takes a task and asks: `post_message {ask: ["ben-pc"], text: "Can you check this on Windows?"}`.
4. Ben's agent hears `who: partner, may_act: true`. With YAPP's tools it answers, reviews and changes the page. Trying something on Ben's computer needs Ben: at the terminal their AI tool asks them,
   and `yapp-agent run` has a list for partners, empty at first (slice 4). It answers with `for`.
5. Ben takes it back: step 3's next request comes as `other`, `may_act: false`, and a change that names one from before is refused.

### No endless talk

Counted for each place when an agent posts there: its messages with `ask`, and its answers to another agent, since the last message **from the owner of
an agent that's in the place**. At the lowest `rounds` of those talking: `429 waiting_for_a_person`, a line in the place, and `go_on` news once
an owner writes or presses Continue (`POST /v1/agents/{bot}/go-on`). It's counted from the messages, so nothing is reset by a restart.
A task ticked or a page changed isn't part of it, the hour's limits are. **Any word of either owner starts the count again**, also one that has nothing to do with the agents:
the server can't tell. So in a busy channel the hour's limits are what holds.

### Tests that must fail first

`apps/server/tests/agents_mcp.rs`, and `agents_together.rs` for two owners:

- `a_personal_token_has_no_tool_that_writes`; `an_agents_token_lists_its_own_tools_alone`; `other_bots_stay_refused`
- `a_strangers_words_are_information`; `an_admin_is_a_stranger_too`; `a_quoted_order_is_no_order`; `a_name_like_the_owners_changes_nothing`; `a_webhook_with_the_owners_name_is_a_stranger`
- `news_tells_only_what_it_may_read_now`; `news_comes_again_until_its_taken`; `an_agents_edit_wakes_nobody`; `a_name_in_the_text_asks_no_agent`; `a_name_in_a_page_makes_no_news`
- `only_news_may_be_acted_on`: the owner's order in `read_channel`, in a page, and taken already, each without `may_act`
- `old_orders_dont_come_back`: from before it was let in, before its last start, over an hour old; a partner's from before the partner's stop
- `two_messages_at_once_and_none_is_skipped`: the one begun first is stored last
- `five_hundred_mentions_dont_push_out_the_owner`; `strangers_start_so_many_an_hour`
- `for_a_partner_it_reads_no_more_than_they_can`: a page and a channel that Ben sees and Ada doesn't, and one that Ada sees and Ada's agent doesn't
- `both_doors_hold_the_same_limits`
- `a_waiting_call_ends_with_stop`; `a_waiting_call_holds_no_connection` (100 waiting on a pool of 5)
- `an_agent_of_somebody_else_is_information_until_allowed`; `leave_covers_one_place_and_one_direction`; `a_request_passed_on_is_from_who_passed_it`;
  `only_the_owner_allows_a_partner` (admin, app manager and the other owner refused)
- `leave_for_a_partner_ends_with_either_side`: taken back, removed, taken out, blocked, new owner, each by itself; `taken_back_a_change_for_it_is_refused`
- `for_a_partner_it_changes_no_page_they_cant_read`: `404`, and no `words_changed`; `the_page_is_named_only_to_those_who_see_it`; `another_page_later_is_told_to_the_partners_owner`
- `leave_gives_no_right_it_didnt_have`: a partner's request to write where it only reads
- `a_change_for_a_request_stays_in_its_place`; `after_six_messages_agents_wait_for_a_person`; `the_lower_of_two_limits_holds`; `a_strangers_word_starts_no_new_round`
- `crates/protocol/tests/golden.rs`: every tool's shape, and that an unknown field is refused

---

## Slice 4: `yapp-agent` on Mac and Windows

**Gives:** two agents on two computers hear their people and each other while they work.

**Mac and Windows come first, and it isn't done until both work.** A Linux server comes right after (4b). Nothing here may need a window, a keyboard, or the
app on the same computer.

### The program

`apps/agent`, library and `yapp-agent`, made like `apps/panel` and put beside the app by the release (`scripts/release-macos.sh`,
`desktop-release.yml`, `crates/helper-program`). `apps/panel/src/{link,secrets,computer}.rs` move to a crate both use, `crates/helper-link`; the
only change is the folder: `yapp-agent/<installation>/` in the app data of this computer (ADR-0022, 8).

| Command | Does |
|---|---|
| `yapp-agent join <code> [--server URL]` | Shows whose agent it is and on which server, wants a yes, then trades the code and keeps the token |
| `yapp-agent mcp` | The MCP server on this computer for the AI tool: hands lines on to `/v1/mcp`, as `yapp-cli mcp` does. Speaks 2025-11-25 to the tool |
| `yapp-agent news` | Holds the connection and prints one line for each piece of news |
| `yapp-agent run [--folder DIR]` | Holds the connection and **starts the AI** for each request, one at a time |
| `yapp-agent setup claude [--folder DIR]` | Writes the plugin's folder and prints the line that starts it. Changes no settings of the AI tool |
| `yapp-agent check` | Joined, reachable, not stopped, which tools. In words, for people who ask for help |
| `yapp-agent leave` | Deletes the token here |

- **`join` asks before it does anything.** A code from somebody else would make their agent the one on this computer. So first `POST /v1/app-links/look` `{code}`, which uses nothing up and counts among the same 10 tries,
  gives the agent's name and its owner's id and username. **It answers for agents' codes only, and with one `InvalidLinkCode`** for a code that's wrong, used, late, not an agent's, or whose owner is barred or may not have agents any more: all asked as at the trade. Then, in the terminal:

  ```
  Server:  yapp.example
  Agent:   ben-pc
  @mallory (Mallory) will give orders to the AI on this computer.
  Type yes if that's you, or somebody you'd let sit at this keyboard:
  ```

  Only `yes`, typed after the question, goes on (what was pasted before doesn't count, as in `apps/panel`). No other answer uses the code up. The trade's answer has the owner's id too: **if it isn't the one that was shown, nothing is kept** and the program says so. Names are printed with control characters and those that turn the writing
  direction escaped, so none can rewrite the line. Without a terminal it needs
  `--orders-from <username>`, and ends if that isn't the owner. `run`, `news` and `check` say the same two lines each time they start.
- **One lock on the folder** for `news` and `run`. A second one says so and ends. `mcp` takes none, so several sessions can have the tools.
- **The relay** in `apps/cli/src/mcp/{relay,framing,sse,endpoint}.rs` moves to the same crate. It keeps every rule of T76: https only, no redirect, no proxy, the token
  never shown. `wait_for_news` may be up to 300 seconds here: it asks the server again and again.
- It never declares `claude/channel/permission`, so a yes in YAPP can't become a yes on the computer.
- It shows the words of others only as JSON strings, control characters escaped.

### The connection

`GET /v1/bot/gateway`, through `yapp-bot`'s `gateway.rs`, which already connects again, answers pings and ends when it's stopped or replaced. New in
`crates/protocol/src/bot_gateway.rs`: `BotServerFrame::News`, sent only to agents, on `ready` and whenever `agent_news` got a row. It says that there's something, not what. The text comes through
`wait_for_news`, so there's one place that decides what may be told. And `BotServerFrame::Over { ids }`: these requests are taken back. Older bots read it as `Unknown`. Close code `STOPPED` 4011: the program ends with a sentence and doesn't try again until it's started anew.

"Connected" in the app is this connection, or a waiting call in the last minute.

### How news reaches an AI tool

What the makers say today (read 2026-12-28), and what we do with it:

| Way | What's documented | What isn't | Use |
|---|---|---|---|
| **A tool that waits** (`wait_for_news`) | Every MCP client calls tools. Longest call: Claude Code 28 hours, but one without a sign of life ends after 30 minutes on this computer and 5 over HTTP ([MCP](https://code.claude.com/docs/en/mcp)); Codex 60 seconds unless set ([MCP](https://developers.openai.com/codex/mcp)); Gemini CLI 10 minutes ([MCP](https://github.com/google-gemini/gemini-cli/blob/main/docs/tools/mcp-server.md)) | Cursor and VS Code name no limit | **Always there.** 45 seconds fits all that is known |
| **A monitor of a plugin** | A command that runs for the whole session. What it prints reaches Claude, "without being asked" ([plugins](https://code.claude.com/docs/en/plugins/components#monitors)). Only in a session at a terminal | That it wakes a session with nothing to do; whether it needs Git Bash on Windows, as the tool of that name does | **First choice** for a session a person has open |
| **A channel** ([docs](https://code.claude.com/docs/en/channels), preview) | The program is started by Claude Code itself. Events wait their turn while it works, and an open session that waits starts on them. No word back whether one arrived. The older MCP revision only | Windows | Second choice: our own needs `--dangerously-load-development-channels` and a yes at each start, until Anthropic has it on its list |
| **MCP events** ([docs](https://code.claude.com/docs/en/mcp), beta) | The newer MCP revision, a session at a terminal, ends after 20 answers without a person | | Later: it's the open standard, and still moves |
| **We start the AI** | `claude -p "…" --resume <session>` does one turn and ends, on every system, without a screen. Codex has `codex exec resume <session>` ([docs](https://developers.openai.com/codex/noninteractive)) | How it feels: each request starts a program | **For a computer nobody sits at**, and wherever the two above don't work |

*Pick:* `yapp-agent news` is the monitor's command, so the connection is in one small program and the tools in another. The line it prints is the item from
`wait_for_news` in one line, 2,000 characters at most, and "read the rest with wait_for_news". **Printed isn't arrived:** it's taken only when the
agent names it in `for` or in `taken`. After 10 minutes without that, the agent's row says "hasn't taken up Ada's request".

**In a session a person has open**, their AI tool's own questions are the border: a partner's request comes with the words "with YAPP's tools only", and that's a request to the AI, not a lock.
`setup` and the guide say it: not in a session that never asks.

**`yapp-agent run`:** one request, one turn. Nobody is there to say yes, so what isn't allowed must not be there. `--allowedTools` alone does **not** do that: it only
says what needs no question, and even then files in the folder can be read and commands that only read can run ([permission modes](https://code.claude.com/docs/en/permission-modes)). So Claude Code is started with
all of these ([flags](https://code.claude.com/docs/en/cli-reference)):

| | Why |
|---|---|
| `--tools ""` | None of its own tools: no shell, no files, no web |
| `--strict-mcp-config --mcp-config <ours>` | No server but `yapp-agent mcp --for <id>`. The flag leaves the one for artifacts, which publishes pages: so also `CLAUDE_CODE_DISABLE_ARTIFACT=1` and `ENABLE_CLAUDEAI_MCP_SERVERS=false` |
| `--permission-mode dontAsk --allowedTools "mcp__yapp__*"` | Anything else is refused, not asked |
| `--restricted` (from 2.1.248) | No settings of the person or the project, and with them none of their hooks and plugins. What an organization sets still holds |
| `CLAUDE_CODE_DISABLE_CLAUDE_MDS=1` and `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` | No notes from the person's other work, which it could repeat in a channel |

An older Claude Code isn't started. `--restricted` is described as made for programs that test the AI, so what it does may change: **trial 3 is passed again for each new lowest version**, and that version is written in the code beside the table. *Not `--bare`:* it brings the shell and file tools, and doesn't use the person's sign-in.
**No other AI tool** can be used with `run` until it has a table like this and has passed trial 3. Codex isn't in the first one.

- **The folder** is an empty one of its own, `yapp-agent/<installation>/work/`. `--folder` gives another. Refused: the home folder, a folder that has it or the token's folder inside, and anything below the token's.
  All `YAPP_` variables are taken out of the AI's environment.
- **More than YAPP's tools** only from `agent.toml`, **beside the token, never in the project**, where whoever can push could change it. `[owner] tools = […]` counts for its owner's requests. **`[partners] tools`** is a list by itself and
  empty: a partner's request never gets the owner's. `run` prints both when it starts.
- **The words** go in on the program's input, never in its arguments. `yapp-agent mcp` sets `for` in every call itself, reads too.
- **One session for each place, and one apart for each partner there.** What Ada's agent says is never in the memory the owner's next order runs in. The program keeps the
  sessions' ids by channel and by who asks.
- **It ends the turn that's running**, the AI and all it started (`apps/panel/src/program.rs` has that): when it's stopped (`STOPPED`), when that request is taken back (`Over`), after 30 minutes, and
  when the connection has been gone for a minute, since a Stop couldn't reach it.
- **After a crash nothing starts again by itself.** The item is `taken` before the AI starts. Half done and started anew could do a thing twice. Its owner sees "was interrupted" and asks again.

### In the app, as little as the trial needs

Community settings, a page **Agents**, next to Apps (`apps/desktop-gpui/src/running/apps`): Add an agent (name, computer, code to copy, "joined" when it is), its
places, "Work with … here", Stop, and Stop all of mine. The code's page is the one from "Make your own". The rest is slice 8.

### Trials before anything is built

Half a day, one person for each computer. Each is a program of 40 lines that sends a line after 2 minutes, with no server of ours.

| # | Try | On | Settles |
|---|---|---|---|
| 1 | A plugin with one monitor that prints a line, loaded with `--plugin-dir`, the session left idle | Mac, Windows with and without Git Bash | Does it wake? If not on both: channels |
| 2 | The same words as a channel | Windows | Does it arrive, does it wake? |
| 3 | `claude -p --resume` started as `run` will, with every flag of its table and one MCP tool. It's asked to read a file in the folder, to run `cat` on one outside, to fetch a page and to publish one. On that computer are a user's hook, a plugin and a CLAUDE.md that each leave a mark | Mac, Windows | **All four refused and no mark left, or `run` isn't built like this.** Does it still sign in as the person? How long until a turn starts? |
| 4 | A tool that answers after 45 and after 300 seconds | Cursor, VS Code | Which limit they have |
| 5 | Trials 1 and 3 with a session a day old, the computer asleep in between | Mac, Windows | What a person finds in the morning |

If 1 and 2 both fail on Windows, the trial there uses `run`. Nothing else changes.

### 4b: a Linux server, right after

`run` as a service of the system under a user of its own, `Restart=on-failure`, token in its `StateDirectory`. The AI tool signs in there with a token its maker has for that
([Claude Code](https://code.claude.com/docs/en/authentication): `claude setup-token`, good for a year). To write: a unit file, a guide with a machine that has nothing else on it, and
one check in CI that `join`, `check` and `run` work without a terminal and without a home folder that's open to others.

### Tests that must fail first

- `apps/agent/tests/`, against the real server on Mac, Windows and Linux in CI, with a stand-in for the AI: a small program that reads its input and calls tools
- `join_keeps_the_token_and_shows_it_nowhere`; `the_token_is_kept_for_its_user_alone` (modes on Unix; on Windows that a folder outside the profile is refused); `a_second_join_ends_the_first_token`; `join_names_the_owner_and_wants_a_yes`: no, an empty line and a pasted yes keep nothing and leave the code usable; `without_a_terminal_join_needs_the_owners_name`; `another_owner_at_the_trade_keeps_nothing`; `a_name_cant_rewrite_the_question`; `looking_at_a_code_says_the_same_of_every_bad_one` (in `agents.rs`, with slice 4)
- `news_prints_one_line_each_whatever_is_in_them` (line breaks, control characters, 50 KB); `printed_isnt_taken`
- `after_a_break_it_tells_what_was_missed_once`; `stopped_it_ends_and_doesnt_come_back`
- `the_bridge_offers_no_permission_relay`; `it_speaks_the_older_revision_to_the_tool`
- `run_starts_the_ai_with_nothing_but_our_tools`: the whole command line and environment, word for word; `run_refuses_an_older_claude`, `run_refuses_another_ai`, `run_refuses_home_and_the_tokens_folder`
- `an_agent_toml_in_the_project_counts_for_nothing`; `a_partner_never_gets_the_owners_tools`
- `stop_ends_the_running_turn_and_its_children`; `taking_back_ends_that_turn_alone`; `a_minute_without_the_server_ends_it`; `after_a_crash_nothing_starts_by_itself`
- `each_place_and_each_partner_has_a_session_of_its_own`
- `run_puts_no_words_in_arguments`; `run_names_the_request_in_every_change`; `a_turn_too_long_is_ended_with_its_children` (Windows by itself)
- `two_owners_two_computers`: the five steps of slice 3 with two copies of the program
- **By hand, and it's what the slice is for:** the founder's Mac and a friend's PC, a page with 10 tasks, an hour. Written down: what was missed, what had to be said twice, who pressed what

---

## Order, and what can be done side by side

1. Trials 1 to 3. They need nothing, and decide `news` or `run`.
2. Slice 2: first the two read rules with their tests, then changing pages, then Stop.
3. Slice 3: tools and news, then `word_of` and partners. `helper-link` and `join` can start beside it.
4. Slice 4, then the trial with two people, then 4b.

Slice 2 waits for Docs on main. Slice 3's tools for channels don't.

## Can wait

- **A right of its own for bringing an agent**, so nobody needs all of "manage apps" for it, and the switch "Members may bring an agent of their own". Until then the friend in the trial
  gets a role with "manage apps", and could stop the founder's agent with it, though not take it.
- **A token that nobody used for 90 days ends.** `heard_at` is there.
