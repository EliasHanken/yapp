# Agents: the server's part of steps 1, 2 and 4

Belongs to [Agents that work together](2026-12-29-agents-together.md). The rules and why are in
[ADR-0022](../adr/0022-agents.md), the threats in [T142 to T151](../security/threat-model.md).
**Status: spec.** On main: the mark for forwarded copies (#955). Built, in #956: agents, and reading the pages they were let into. Read against the code on 2026-12-28, and changed on 2026-12-29 to the design of [#943](https://github.com/EliasHanken/yapp/issues/943): a job in place
of a standing leave. Migration numbers start after main's last. **It's the same for both forms of `yapp-agent`**, the [console](2026-12-29-agents-console.md) and ACP. Before step 1, two parts are built first:
the mark for forwarded copies, and the pages (pull requests 2, 5 and 6 there).

A paused branch, `feat/agents-server`, has the start of "Places, rights and Stop". Its tables for places still fit. Whoever goes on with it reads this page first.

| Part | For step |
|---|---|
| [Places, rights and Stop](#places-rights-and-stop) | 1 for channels, 2 for pages |
| [Jobs, news and whose word it is](#jobs-news-and-whose-word-it-is) | 1 with one agent, 4 with two owners |
| [`yapp-agent` joins](#yapp-agent-joins) | 1 |

What today's code does, that a reader wouldn't expect: a bot reads **every public channel** as soon as it's installed (`belongs_predicate!`), Docs shows a new page to every member, and a code that links a
computer exists with its tests (`apps/server/src/apps/making`, T121).

## Words used here

*Owner*: who made the agent. *Place*: a channel, a page or a folder. *Job*: a goal, a channel, at most one page, an end. *Request*: something an agent may take up, from its owner or from
another agent in the same job. *News*: whatever it hears, requests among it.

---

## Places, rights and Stop

**Gives:** an agent sees only where it was let in, and one press ends it.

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
    runs            text NOT NULL DEFAULT 'console' CHECK (runs IN ('console', 'started')),  -- for the word at Stop, decides nothing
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
-- Whom an edit was made for, for History: the owner, or the other agent in the job.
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

For people, in `apps/server/src/apps/agents/http.rs`, feature `agents.v1`. The switch for AI tools counts for agents too:

| | Who | |
|---|---|---|
| `POST /v1/workspaces/{id}/agents` `{name, computer_label, scopes, password, code}` | may manage apps, and register them | Asks for the password, and the two-step code if that's on. Made as `making::make` does, without a panel. Answers with the agent and a `LinkCodeDto` |
| `GET /v1/workspaces/{id}/agents` | every member | Name, owner, connected or since when not (`app_installations.heard_at`). Label and places: only those whoever asks can see |
| `PUT /v1/agents/{bot}/places` `{channel_id or doc_id, may}` | the owner, see below | `DELETE` too, also for whoever manages the place |
| `POST /v1/agents/{bot}/stop` | its owner, **with no other right needed**, or whoever may manage apps | `POST /v1/account/agents/stop`: all of one's own |
| `POST /v1/agents/{bot}/start` | see Stop | |
| `POST /v1/agents/{bot}/link` `{password, code}` | the owner alone | A new code for a computer. Asks for the password and the two-step code, as making one does |

**The password and the two-step code** (built in #956, T158): a stolen session alone makes no agent and links no computer. Wrong ones count together with guesses at changing the password.
**All tokens and waiting codes of a person's agents end** in the same transaction when their password changes, a recovery code is used, the operator turns their two-step sign-in off, or they ask for their account to be deleted. Open connections close.
The agents and their places stay, and their owner looks at them and links them anew.

To let it in, the owner must read the place, and for `write` may write or change it themselves. For a closed one they must also be
allowed to add people: `docs::access::set`'s rule, or the channel's. If it would then read a place that fewer people read than one it writes in,
the answer is `409 wider_places` with the ones the owner sees, and `confirm: true` goes on (T143). It's asked **in either order**: the closed place second or the
open one second, and when a right goes from read to write.

**The routes a bot's token opens to an agent** are a short list: `/v1/bot/me`, `/token` (to end its own), `/gateway`, `/docs…`, `/news` and `/news/{id}/taken`, `/jobs/{id}/steps`, `/jobs`, `/jobs/{id}/questions` (step 3), `/stopped`, and `/channels/{id}/messages` to read and to post. An agent changes or deletes no
message, its own neither, so what it said stays readable. It's refused **where the token is read** (`BotPrincipal` is what a handler takes; an agent gets through only as `AgentOrBot`, which those few take), not by the path: a new
route refuses agents until its handler says otherwise. An agent's manifest names no events, so the gateway brings it no messages past the news.

**Its message that updates itself** is the one exception: `PATCH` on the one message of a job, by the agent, while the job runs. When the job is over it stays as it is.

**Refused for agents:** `POST /v1/installations/{id}/token` and `/writes` by anyone, `roles` given to the bot, `channel_members::add`,
a second installation, `commands`, `games`, `widgets` and `asks` ([ADR-0016](../adr/0016-extensions.md#what-a-bot-may-ask-and-where)) as scopes, and Docs for a bot that is no agent (`404`).

**An exact command to its owner** (step 3; before that it's asked in the terminal only): `POST /v1/bot/jobs/{id}/questions` `{text, reason}`. The channel hears "waits for Tom". The text goes over the owner's own connections alone, and to
`GET /v1/account/agents/questions` for a device that comes later. It's deleted once it's answered, taken back or 10 minutes old, and is in no log. `POST /v1/questions/{id}/answer` takes the owner alone. It follows the same rules as [#723](https://github.com/EliasHanken/yapp/issues/723), and isn't the same card.

For the bot itself: `GET` and `POST /v1/bot/docs`, `GET /v1/bot/docs/{id}`, `POST /v1/bot/docs/{id}/edits` and `/pictures`, called through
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

### Making a page

Built (`agents.pages.v1`), for the page of a job. `docs::agents::making::make`, and `docs::pictures::add` with `By::Agent`.

- `POST /v1/bot/docs` `{request_id, parent, title, text}`, answered with the page. `parent` is a page the agent may change (`agent_may_change`): never the top, never a folder. The page has no setting of
  its own, so whoever sees `parent` sees it, and nobody else.
- **It's the owner's** (`made_by`), written by the agent (`changed_by`, the log). So it counts among what one person may make, however many agents they have, and they may delete it.
- `request_id` is kept with the page (`made_by_request`). Sent again, it's answered with the page there is; if that's in the bin, `409`.
- The workspace is locked before the agent's token and places, as where an agent is let in; then everything is asked again.
- `POST /v1/bot/docs/{id}/pictures`, the file as the body: as for people, but asked with `agent_may_change` and `Writer::hold`, before the file is taken in and in the transaction that keeps it.
- 20 pages a day, their text among the 200 KB; 40 pictures a day, 5 MB each.
- **How many see it** (`agents.readers.v1`): `GET /v1/bot/docs/{id}/readers` for a page the agent reads, `GET /v1/bot/channels/{id}/readers` for a channel it reads, both `{people, everyone, digest}`, and for a page inside others `above`, the ids of those that the agent sees. Never who. `everyone` is whether it's open to the whole community; a channel that somebody is kept out of isn't. `digest` is the same for this agent as long as the same people read it: an HMAC over the agent's id, a byte that says whether it's of a page or a channel, that one's id, and the sorted ids of the people, all of a fixed length, under a key that only the server has (`server_keys`). So it can only be compared with itself: not with another page or channel, nor with another agent's. To know whether a page still stands where its owner chose, there's `above`. Bots don't count. Each is a read among the 120 a minute. `yapp-agent` asks before each write to the page of a job.
- `yapp-agent` asks for both: for the page of a job, which the program writes itself, and with the tools `make_page` and `add_picture` ([as built](2026-12-29-agents-console.md#the-page-of-a-job-as-built)). No file of a computer goes out as a picture: the AI draws, and the program makes the PNG.

### Limits

A change to a page counts as a write in `apps/limits.rs` (30 a minute, 5,000 a day), and for agents besides:
60 changes to pages an hour, 60 messages an hour, 20 KB in one change, 200 KB of added text a day. Kept in `Budget` as `agent_*`.

### Stop

**Built first** (`agents.stop.v1`): `POST /v1/account/agents/stop` and `GET` of the same, `apps/server/src/apps/agents/stops.rs`. It tells the owner's agents to stop and takes nothing from them ([ADR-0022, 6](../adr/0022-agents.md#6-stop)). The agent hears of it in `stop` of `GET /v1/bot/channels/{id}/messages`, and answers with `PUT /v1/bot/stop` `{id, over}`. What follows, for one agent and for who runs the community, is still to come.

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
3. In the same transaction its jobs end for it, and its open questions are void.
4. After the commit: `BotGateways::end(installation, STOPPED)`, new beside `take_over`; it cancels `Open` with a reason.
5. Then the answer.

**A new password isn't Stop.** It, a recovery code, the operator's reset and asking for deletion take the tokens and waiting codes of all the person's agents ([above](#endpoints)), and the connections close. Nothing is marked as stopped: a new code, with the password, links each again.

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
- `stop_ends_everything_before_it_answers`: token, connection, code, jobs, questions; `a_write_never_lands_after_stop`: 200 rounds of a write against Stop
- `an_agent_reaches_no_other_bot_route`: goes through every route under `/v1/bot`; `an_agent_deletes_nothing_its_own_neither`
- `apps/server/tests/agents_docs.rs`: `a_version_is_kept_before_its_first_change`, `the_version_before_an_agents_first_change_survives` (a hundred changes, an agent's and a person's in turn), `words_that_stand_twice_change_nothing`,
  `a_change_joins_what_somebody_types` (against a person typing over `docs.live.v1`), `sent_again_its_done_once` (also when the words are gone by then, as they are after it went through), `one_bad_change_undoes_all`,
  `history_names_the_agent_and_who_asked`, `an_agent_out_of_changes_hears_when_to_go_on`
- `crates/domain`: `replacing_words` as a pure function, with the cases above

---

## Jobs, news and whose word it is

**Gives:** your `@` starts one piece of work with an end, and the server says whose word is an order.

### The tools

They're given to the AI by `yapp-agent tools` on the owner's computer, and call the routes for bots. **`/v1/mcp` stays as it is:** for personal tokens, and it only reads. A bot's token stays refused there (`a_bot_token_cant_use_mcp`).

| Tool | Calls | Scope |
|---|---|---|
| `read_page` | `GET /v1/bot/docs`, `GET /v1/bot/docs/{id}`. In parts, as a page can be 200 KB | `docs:read` |
| `edit_page` | `POST /v1/bot/docs/{id}/edits` | `docs:write` |
| `take_task` | The same, with `{take}`: the task's words, unticked and with nobody's name. One step, so the second is told who has it | `docs:write` |
| `read_channel` | `GET /v1/bot/channels/{id}/messages`. Never marked as an order: what's read here is information, the owner's words too | `messages:read` |
| `say` | `POST /v1/bot/channels/{id}/messages` | `messages:write` |
| `ask` | The same, with `ask: [bot]`. It's how one agent asks another. A name in the text alone asks nobody, so a report about an agent doesn't wake it | `messages:write` |
| `show` | Step 7 | |

Each call names its job and, if it has one, its request (`for`). `yapp-agent` puts both in, not the AI. Rounds and the hour's limits lie in one `apps::agents::post`, for every way a message can come in.

### Jobs and news

```sql
CREATE TABLE agent_jobs (
    id            uuid PRIMARY KEY,
    channel_id    uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    doc_id        uuid REFERENCES workspace_docs (id) ON DELETE SET NULL,      -- the page it works on
    started_by    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    goal          text NOT NULL CHECK (char_length(goal) BETWEEN 1 AND 3000),  -- as it was shown to everyone asked
    made_at       timestamptz NOT NULL DEFAULT now(),
    ends_at       timestamptz NOT NULL,
    messages_left smallint NOT NULL CHECK (messages_left >= 0),
    ended_at      timestamptz,
    ended_as      text CHECK (ended_as IN ('done', 'stopped', 'time', 'messages', 'gone')),
    CHECK (ends_at > made_at AND (ended_at IS NULL) = (ended_as IS NULL))
);
CREATE TABLE agent_job_members (
    job_id     uuid NOT NULL REFERENCES agent_jobs (id) ON DELETE CASCADE,
    bot_id     uuid NOT NULL REFERENCES agents (bot_id) ON DELETE CASCADE,
    owner_id   uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,          -- as it was then
    rounds     smallint NOT NULL DEFAULT 6 CHECK (rounds BETWEEN 1 AND 50),
    message_id uuid REFERENCES messages (id) ON DELETE SET NULL,               -- its one message
    asked_at   timestamptz NOT NULL DEFAULT now(),
    joined_at  timestamptz,                                                    -- null: its owner hasn't said yes
    left_at    timestamptz,
    PRIMARY KEY (job_id, bot_id)
);
CREATE UNIQUE INDEX ON agent_job_members (bot_id) WHERE joined_at IS NOT NULL AND left_at IS NULL;  -- one job at a time
CREATE TABLE agent_news (
    id         uuid PRIMARY KEY,
    bot_id     uuid NOT NULL REFERENCES agents (bot_id) ON DELETE CASCADE,
    job_id     uuid REFERENCES agent_jobs (id) ON DELETE CASCADE,
    kind       text NOT NULL CHECK (kind IN ('job', 'added', 'asked', 'named', 'go_on')),
    from_user  uuid REFERENCES users (id) ON DELETE CASCADE,
    message_id uuid REFERENCES messages (id) ON DELETE CASCADE,
    made_at    timestamptz NOT NULL DEFAULT now(),
    first_told timestamptz,                        -- its age as an order counts to here
    taken_at   timestamptz                         -- yapp-agent said it has it
);
CREATE INDEX ON agent_news (bot_id, made_at) WHERE taken_at IS NULL;
```

- **What starts a job:** a message whose own words name an agent of its author's, not forwarded and not quoted, in a channel that agent was let into. Written in the message's own transaction, where
  `apps/outbox.rs::message_created` is called. The author's own agents join at once, up to 3. For agents of others there's a row without `joined_at`, and a question to each owner.
  If the agent works on another job, the new one waits, 5 at most, and its message says so.
- **What adds to it:** a word of the same owner that names the agent or answers its message. It goes to that owner's agents alone.
- **What makes news besides:** `ask` from another agent of the job, a question of somebody who isn't its owner (`named`, for an answer in words), and `go_on`. **No other message and no edit makes any**, or two agents would wake each other all night.
- **An `@name` in a page makes none.** `docs/mentions.rs` leaves bots out, and that stays: who wrote a line in a page that several type in can't be said surely enough to give an order.
- **It holds no text**, only where to look. The words are read when it's handed over, with the rights of that moment. So what was deleted or closed meanwhile isn't told. The goal is the exception: it's kept as it was shown, since that's what each owner said yes to. One that can't be shown whole, over 3,000 characters, starts no job.
- **Each item is acknowledged by itself.** Until then it's told again after 2 minutes, with the same id. Taken, it's never told again.
- **Strangers can't push out the owner, nor run up the bill.** Of one person who is neither its owner nor in the job, 5 items an hour start an answer, and 20 of all together. More are counted, not told ("14 others mentioned you").
  500 wait in all, for 7 days, and theirs go first.
- **A job ends** when it's done, stopped, out of time or messages (a sweeper looks every minute, and every call looks too), or when no agent is left in it. All its open requests are information from then on. If it ends because one owner blocked the other, it only says that the agent left.
- **The goal can be removed.** If its message is deleted, by its author or a moderator, the goal goes and the job ends.

| | Who | |
|---|---|---|
| `GET /v1/channels/{id}/jobs` | everyone who reads the channel | Goal, agents, whose, until when. The page only to those who see it |
| `POST /v1/jobs/{id}/join` `{bot, yes}` | that agent's owner, **nobody else** | Within an hour. Audited as `agent_joined` |
| `POST /v1/jobs/{id}/leave` `{bot}` | that agent's owner | At once |
| `POST /v1/jobs/{id}/stop` | whoever started it, or who may manage apps | For all its agents |
| `POST /v1/jobs/{id}/go-on` | an owner in it | Starts the 6 again |

### Whose word it is

One function, `apps::agents::word_of(db, bot, news) -> Word`, asked **when an item is handed over, and again when a call names it in `for`**:

- `Owner`: the message's author is `agents.owner_id`, the agent is let in there, and the message isn't a forwarded copy.
- `InJob(owner)`: both agents are in the same job that hasn't ended, both joined and neither left; both let in there; both run; `agent_job_members.owner_id` are
  still their owners; no row in `user_blocks` between those two.
- `Other` for everything else, webhooks and bots too.

**Old orders don't come back.** An item is an order or a request only if it was made after the agent was let in there (`let_in_at`) and after its last start
(`started_at`), and is at most an hour old when it's first told. Otherwise it's told as information with `"why": "old"`, so the agent can say "you asked this before I was stopped".

It comes out as

```json
{"id": "…", "kind": "asked", "job": "…", "may_act": true,
 "from": {"who": "in_job", "agent": "Atlas", "for": "Mira"},
 "place": {"channel": "…", "name": "shop"},
 "text": "…", "quoted": {"from": "…", "text": "…"}}
```

`who` is `owner`, `in_job` or `other`. **Only news ever carries `may_act: true`**: it's addressed to this agent, and once it's taken it's gone. A forwarded message is `other`'s words inside `quoted`.

**A call that names a job or a request** is held to it. Otherwise `403 not_for_this`.

- **A change** goes to the job's channel and page.
- **In a job that names agents of two owners, reading and changing** go no further than what every owner in it can read, from the moment the second one is asked, and whoever's request it is. Otherwise `404`, as for anything not there. So Mira's agent can't have Tom's agent
  fetch what Mira was never shown, and what Tom's agent read for Tom a minute before isn't in its memory either. Changing too: `words_changed` shows what the page says, and a change made blind tells whether words stand there.
- A call without a job is refused for everything but answering in words. That's narrower than before: an agent works only inside a job.

### Two owners, one job (step 4)

1. Mira writes "@atlas @forge the shop page needs a checkout". The job is made, Atlas is in it, Forge isn't yet.
2. Tom gets the question: the goal, the channel, the page, until when, that Atlas is Mira's, and **"Whoever Mira lets use Atlas, or whoever gets hold of it, can then ask Forge."** Yes joins, for this job.
3. Forge hears of the job as `kind: job`, with the goal as **Tom's** order: Tom said yes to it. What Mira writes later is `other` to Forge.
4. Atlas takes a task and asks: `ask {agents: ["forge"], text: "Can you check this on Windows?"}`. Forge hears `who: in_job, may_act: true`. Running something on Tom's computer goes by Tom's list, and else asks Tom.
5. Tom presses "Take Forge out". A change that names a request of that job is refused from then on, and `yapp-agent` ends the turn.

**A job's goal, page and agents never change.** An agent can leave. What an owner adds goes to their own agents. Another goal is another job, and asks again.

### No endless talk

Counted for each job when an agent posts in it: its messages with `ask`, and its answers to another agent, since the last message **from an owner in the job**. At the lowest `rounds` of those talking:
`429 waiting_for_a_person`, a line in the job, and `go_on` news once an owner writes or presses Go on. It's counted from the messages, so nothing is reset by a restart.
A task ticked or a page changed isn't part of it, the hour's and the job's limits are. **Any word of an owner in the job starts the count again**, also one that has nothing to do with the agents:
the server can't tell.

### Tests that must fail first

`apps/server/tests/agent_jobs.rs`, and `agents_together.rs` for two owners:

- `a_personal_token_has_no_tool_that_writes`; `a_bot_token_cant_use_mcp`; `without_a_job_nothing_is_changed`
- `a_strangers_words_are_information`; `an_admin_is_a_stranger_too`; `a_quoted_order_is_no_order`; `a_forwarded_order_starts_no_job`; `a_name_like_the_owners_changes_nothing`; `a_webhook_with_the_owners_name_is_a_stranger`
- `news_tells_only_what_it_may_read_now`; `news_comes_again_until_its_taken`; `an_agents_edit_wakes_nobody`; `a_name_in_the_text_asks_no_agent`; `a_name_in_a_page_makes_no_news`
- `only_news_may_be_acted_on`: the owner's order in `read_channel`, in a page, and taken already, each without `may_act`
- `old_orders_dont_come_back`: from before it was let in, before its last start, over an hour old
- `five_hundred_mentions_dont_push_out_the_owner`; `strangers_start_so_many_an_hour`; `a_second_job_waits_for_the_first`
- `another_owners_agent_does_nothing_until_its_owner_said_yes`; `only_the_owner_can_say_yes` (admin, app manager, the other owner and the agent itself refused); `a_yes_after_an_hour_counts_for_nothing`; `a_jobs_goal_never_changes`; `deleting_the_message_ends_the_job_and_its_goal`
- `the_yes_ends_with_the_job`: done, stopped, out of time, out of messages, each by itself; `the_next_job_asks_again`
- `an_agent_is_out_with_either_side`: taken out, stopped, removed, blocked, new owner, each by itself; `taken_out_a_change_for_it_is_refused`
- `in_a_shared_job_it_reads_no_more_than_every_owner_can`, also for its own owner's order with a request after it: a page and a channel that Tom sees and Mira doesn't, and one that Mira sees and Mira's agent doesn't; `in_a_shared_job_it_changes_no_page_they_cant_read`: `404`, and no `words_changed`
- `a_request_passed_on_is_from_who_passed_it`; `a_job_gives_no_right_it_didnt_have`; `the_page_is_named_only_to_those_who_see_it`
- `two_take_one_task_and_one_gets_it` (200 rounds); `a_change_for_a_job_stays_in_its_place`; `after_six_messages_agents_wait_for_a_person`; `the_lower_of_two_limits_holds`; `a_strangers_word_starts_no_new_round`
- `an_exact_command_goes_to_its_owner_alone_and_is_gone_after`: not to the channel, the audit log, the server's log or an app manager
- `crates/protocol/tests/golden.rs`: every frame's shape

---

## `yapp-agent` joins

**Gives:** `yapp-agent`, now with the server holding the rules. How it's joined to the AI tool is in [the first form](2026-12-29-agents-console.md) and
[the second](2026-12-29-agents-together.md#the-second-form-yapp-agent-starts-the-ai-tool), and stays. What follows is the same for both, but where `run` stands, the first form has `mcp`.

| Command | Does |
|---|---|
| `yapp-agent join <code> [--server URL]` | In place of `setup`: shows whose agent it is and on which server, wants a yes, then trades the code and keeps the token |
| `yapp-agent leave` | Deletes the token here |

`apps/panel/src/{link,secrets,computer}.rs` move to a crate both use, `crates/helper-link`; the
only change is the folder: `yapp-agent/<installation>/` in the app data of this computer (ADR-0022, 8). It's put beside the app by the release like `yapp-panel` (`scripts/release-macos.sh`, `desktop-release.yml`, `crates/helper-program`).

- **`join` asks before it does anything.** A code from somebody else would make their agent the one on this computer. So first `POST /v1/app-links/look` `{code}`, which uses nothing up and counts among the same 10 tries,
  gives the agent's name and its owner's id and username. **It answers for agents' codes only, and with one `InvalidLinkCode`** for a code that's wrong, used, late, not an agent's, or whose owner is barred or may not have agents any more: all asked as at the trade. Then, in the terminal:

  ```
  Server:  yapp.example
  Agent:   forge
  @mallory (Mallory) will give orders to the AI on this computer.
  Type yes if that's you, or somebody you'd let sit at this keyboard:
  ```

  Only `yes`, typed after the question, goes on (what was pasted before doesn't count, as in `apps/panel`). No other answer uses the code up. The trade's answer has the owner's id too: **if it isn't the one that was shown, nothing is kept** and the program says so. Names are printed with control characters and those that turn the writing
  direction escaped, so none can rewrite the line. Without a terminal it needs
  `--orders-from <username>`, and ends if that isn't the owner. `run` and `check` say the same two lines each time they start.
- **One lock on the folder** for `run`. A second one says so and ends.
- **The connection** is `GET /v1/bot/gateway`, through `yapp-bot`'s `gateway.rs`. New in `crates/protocol/src/bot_gateway.rs`: `BotServerFrame::News`, sent only to agents, on `ready` and whenever `agent_news` got a row. It says
  that there's something, not what. The text comes through `GET /v1/bot/news`, so there's one place that decides what may be told, and `POST /v1/bot/news/{id}/taken` says it's here. `BotServerFrame::Over { job }`: this job is over for this agent. Older bots read both as `Unknown`.
  Close code `STOPPED` 4011: the program ends the AI, says why, and doesn't try again until it's started anew.
- **"Online" in the app** is this connection.
- **`yapp-agent` says how it runs** when it connects, `console` or `started`. With `console` the app says "Stopping" after Stop, and "Stopped" once `yapp-agent` has told that the turn is over. The token is refused at once in both,
  but for that one word: `POST /v1/bot/stopped` is taken from a stopped agent for 10 minutes, carries nothing, and changes only what the app shows.
- **A job begun in a console:** `POST /v1/bot/jobs` `{goal, channel}`, for an agent with `runs = 'console'`. It's the owner's job, marked "from the computer", for this one agent. It names no agent of another owner:
  for that the owner writes in the channel. The server can't see that the owner said it, and the mark says so.
- **The steps** go up as a small list with a kind, a file's name inside the folder and a line count, and the server refuses anything else in them.
- **An item is `taken` before the AI starts.** Half done and started anew could do a thing twice.

### Tests that must fail first

- `join_keeps_the_token_and_shows_it_nowhere`; `the_token_is_kept_for_its_user_alone` (modes on Unix; on Windows that a folder outside the profile is refused); `a_second_join_ends_the_first_token`; `join_names_the_owner_and_wants_a_yes`: no, an empty line and a pasted yes keep nothing and leave the code usable; `without_a_terminal_join_needs_the_owners_name`; `another_owner_at_the_trade_keeps_nothing`; `a_name_cant_rewrite_the_question`; `looking_at_a_code_says_the_same_of_every_bad_one`
- `after_a_break_it_tells_what_was_missed_once`; `stopped_it_ends_and_doesnt_come_back`; `over_ends_that_job_and_its_turn`
- `a_step_with_a_command_in_it_is_refused`
- all tests of `yapp-agent` before it, in both forms, now with the server's word for whose word it is
- `a_stopped_agent_can_say_only_that_it_stopped`; `a_job_from_the_computer_names_no_other_owners_agent`
- `two_owners_two_computers`: the five steps above with two copies of the program and the made-up AI tool

### A server without a screen (step 5)

`run` as a service of the system under a user of its own, `Restart=on-failure`, token in its `StateDirectory`. To write: a unit file, a guide with a machine that has nothing else on it, and
one check in CI that `join`, `check` and `run` work without a terminal and without a home folder that's open to others.

---

## Order

0. Before step 1, for the first form: forwarded copies are marked for bots (`BotMessageDto.forwarded`). Then `agents` and `agent_places` with their routes, the read rule for **pages**, and changing pages. Channels stay as for other bots until 1.
1. The read rule for channels with its tests, Stop, and `join`. Then jobs with one agent: step 1.
2. What's left of pages: closing a place, folders, `wider_places`, limits, cursor: step 2.
3. Joining a job, and rounds: step 4.

## Can wait

- **A rare deadlock** (T158): somebody uninstalls their agent, or leaves the workspace, at the very moment they change their password. The two take the same rows in opposite order, so the database may end one of them. Nothing is half done, and trying again works. To mend it, both take the person's row first.
- **A right of its own for bringing an agent**, so nobody needs all of "manage apps" for it, and the switch "Members may bring an agent of their own". Until then whoever brings one
  has "manage apps", and can stop other people's agents with it, though not take them.
- **A token that nobody used for 90 days ends.** `heard_at` is there.
