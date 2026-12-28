# ADR-0020: Personal AI tokens and the MCP server

- Status: accepted (founder, 2026-12-20: the Connect plan's answers 3 and 4; the rest
  decided by the lead under delegated decisions and reviewed in Connect slice 0)
- Date: 2026-12-20
- Deciders: founder, founding engineer
- Part of: the AI decision record the roadmap asks for before any AI feature. This is
  its first part, covering data leaving YAPP for a person's own AI tool. Agents, YAPP's
  own AI features and writes come in later parts.
  Part 2, agents and what they may write, is [ADR-0022](0022-agents.md) (proposed).

## Context

AGENT.md §9 asks for an MCP server exposing "a curated subset of YAPP capabilities ...
through authenticated, scoped APIs", with authorization at execution time, no token
passthrough, no administrator tokens, and all message content treated as untrusted. The
roadmap's decision log puts Connect before E2EE and says of MCP: "it must be read-only,
opt-in per workspace, and see only what the user can see. Done wrong it is a leak." It
also asks for an AI decision record before any AI feature, and a threat-model review
before Connect starts.

The plan is [docs/plans/2026-12-20-connect.md](../plans/2026-12-20-connect.md), part 3;
the threat-model rows are T76–T79. What it builds on:

- **One read rule.** `authz::readable_predicate` (`apps/server/src/authz.rs`): workspace
  membership, plus channel membership for private channels; a direct or group
  conversation only for its accepted members (a message request, T73, isn't theirs yet).
  Search (`search.rs`) uses it inside its query. Direct conversations have no workspace
  (0006's CHECK: `workspace_id IS NULL` exactly when `kind = 'direct'`).
- **Three kinds of bearer token today**, each `prefix + 256 random bits`, stored only as
  SHA-256, each in its own table so none can stand in for another: sessions (`yapp_s_`,
  7 days, every route a person uses, ADR-0006), bot tokens (`yapp_b_`, the bot API only,
  ADR-0016) and incoming-webhook tokens (`yapp_wh_`, one route).
- **What a session can do** is everything the person can do, for 7 days. Putting one in
  an AI tool's config would hand that tool full access, and it would die within a week.

The founder answered, on 2026-12-20: **DMs stay out of MCP for good** (a DM was written
to its readers, not their AI tools, the other person never agreed, and DMs are the
likeliest place for a message written to steer an AI); and MCP goes on the public
server only after slice 0's review and a week of the founder's own use, still off per
workspace by default.

## Decision

### 1. Principles (the AI record, part 1)

1. **Opt-in at three levels, all off by default.** The operator starts the server with
   `--mcp` (`YAPP_MCP=1`); a workspace's owner or admin turns on **AI tools**
   (`workspaces.ai_tools_enabled`, `ManageSettings`); a member makes a token. Each level
   can stop it on the next call.
2. **Only what the person can read, never more.** No new read rule: every tool goes
   through `readable_predicate`, narrowed, never widened.
3. **Never DMs, group conversations or message requests**, whatever an admin or the
   person chooses. A later "catch me up on my DMs" would be a YAPP feature both sides
   agree to, never a token's reach.
4. **Read-only.** No scope that writes exists in this record. Posting through MCP needs
   the approval design M9 calls for and its own part of the AI record.
5. **Nothing hidden.** Every call made in a person's name is in their own Recent use
   list. YAPP makes no model calls of its own here: the AI is the person's tool, run
   where they choose.
6. **What people wrote is data.** Message text and every other user-written field is
   marked as information, never instructions. That doesn't stop prompt injection, so
   reach and volume are bounded instead (§5).

### 2. The endpoint

`POST /v1/mcp`, MCP's Streamable HTTP transport in its simplest form: one JSON-RPC
message per request, an `application/json` answer, no server-sent events, no
`Mcp-Session-Id`; `GET` is `405`. Methods: `initialize`, `notifications/initialized`,
`ping`, `tools/list`, `tools/call`, written by hand on `serde_json` (no MCP framework:
five methods are less code to trust). The current spec version and the one before are
accepted; the implementer reads the official spec first.

*Amended in Connect slice 7 (2026-12-20), after reading the spec:* the current revision,
**2026-07-28**, dropped the handshake: every request carries its version and the
client's capabilities in `_meta`, the server must answer `server/discover`, `ping` is
gone, results carry `resultType`, and the transport mirrors `method` and the tool's
name into `Mcp-Method` and `Mcp-Name` headers that must match the body (`400`,
`-32020` otherwise). The one before, **2025-11-25**, keeps `initialize`,
`notifications/initialized` and `ping`. `/v1/mcp` speaks both, statelessly (no
`Mcp-Session-Id` in either), and answers any other version with `400` and
`UnsupportedProtocolVersion` (`-32022`) naming the two. Requests with an `Origin`
header are refused (`403`), closing the browser cross-site and DNS-rebinding paths.
`yapp-cli mcp` is a stdio bridge for clients that only speak stdio: it relays lines to
`/v1/mcp` with the token from `YAPP_MCP_TOKEN` or a 0600 file, holds no rules, and
refuses plain `http://` to anything but this computer.

### 3. The personal AI token

- **Format and storage.** `yapp_mcp_` and 256 random bits, base64url, shown once. Stored
  only as SHA-256 in a unique index and found by that hash after a prefix check, as
  sessions are; nothing of the token itself is kept.
- **Confinement.** Its own table (`access_tokens`) and extractor: it works on `/v1/mcp`
  and nowhere else, and no session, bot or webhook token works there.
- **Reach.** One workspace per token; scopes `channels:read` (always), `messages:read`,
  `members:read`, and the parser refuses any other name; **private channels off** unless
  the person ticks it, since the others in a private channel didn't choose to have it
  read by an AI tool.
- **Life.** Expiry of 7, 30 (default) or 90 days, never none; at most 5 live tokens per
  person per workspace.
- **Minting** needs the password, checked under the same limiter key as changing the
  password, and the two-step code if it's on, used up as at sign-in. So a stolen
  session, which ends within 7 days, can't mint a 90-day token, nor use the route to
  guess the password.
- **Revocation**, effective on the next call (nothing is cached): by its owner (one, or
  all); by a workspace manager; all of a workspace's tokens when its switch goes off
  (turning it on again starts empty); on a password change, a recovery code's use and a
  request to delete the account; and when the person leaves, is removed or is banned.
  That last one happens in `workspaces::remove_in`, in the same transaction. A token
  also works only while the person's membership is older than the token, so rejoining
  never revives it. Expired and revoked rows go after 30 days.

### 4. Reach in SQL

One fragment, `mcp_reach!`, beside `readable_predicate!` in `authz.rs`:
`readable_predicate` for the token's person, AND `c.workspace_id` is the token's
workspace (which leaves out every conversation by construction), AND the channel is
public unless private channels are on, AND, on the private branch, `request IS NULL`.
It sits in every tool's query, search included: search gets a scope field for it,
filtered in the query, never afterwards, and an MCP search scope can only be built from
a token. Reading history and threads uses functions that admit pending requests
(`can_read_history`), so tools call them only with a channel that a type made by the
reach check stands for. Anything out of reach is the same "not found" as what doesn't
exist. Tools: `about`, `list_channels`, `search_messages`, `read_channel`,
`read_thread`, `list_members`. A message comes back without file contents or download
links, deleted messages are dropped, and an `author` filter matches only members of the
workspace.

*Added after slice 7's review (2026-12-20):* the words of anyone the token's person
blocked, or was blocked by, are left out of every answer (`authz::mcp_unblocked!` in
search's SQL, `blocks::either_way` in history and threads; a thread they started comes
back with its root as `null`). The app still shows such messages folded, but a blocker
shouldn't have a blocked person's words sent to a third-party AI.

### 5. Limits

Per token, 30 calls a minute and 600 a day; per person, 60 a minute across their tokens.
Per person per workspace, **2,000 messages returned a day**: the cap on what an injected
instruction can pull out. The daily counts come from the activity table, so a restart
doesn't reset them; the per-minute ones stay in memory, as the bot API's do. Searches
also count against the person's own search limit, so MCP doesn't double what one person
can ask of the database. An answer is at most 64 KiB, cut with a note. Failed token
lookups are limited per address. `429` carries `Retry-After`.

### 6. Who sees what

- **The token's owner** sees Recent use: tool, channel, result count, the search terms
  as used, time. Kept 7 days and after revoking, deleted with the account, included in
  the account export.
- **Workspace managers** see each member's tokens (name, created, expires, last use,
  private channels or not) and can revoke them, never what was asked: an admin reading
  what a member searched would be surveillance, not safety. Audit actions:
  `ai_tools_enabled`, `ai_tools_disabled`, `ai_token_created`, `ai_token_revoked` (the
  token's name as detail, never the token or a query).
- **The server log** gets the token id, tool and status: never arguments, never a
  JSON-RPC error's message (serde quotes the input). The proxy shows `Authorization` as
  REDACTED by default and logs no bodies.

## Alternatives considered

- **OAuth 2.1 as MCP's authorization spec describes** (discovery, dynamic client
  registration, PKCE, consent): no secret to paste, and short-lived access tokens. But
  we'd build an authorization server and a consent page in a server with no web UI:
  weeks of the most security-critical code in Connect. Lost for now. It comes when an AI
  client we care about accepts only OAuth for remote servers, and the token table then
  becomes the issued grants.
- **Reusing sessions**: nothing to build, but full access, dead in 7 days, and revoking
  one signs a device out. Lost.
- **stdio in the CLI calling the REST API**: no new endpoint, but the CLI would need a
  token that works on REST routes, so scopes would have to be enforced across the whole
  API, and rules on the client can't be trusted. Lost.
- **A local MCP server inside the desktop app**: uses the app's session, but adds a
  local listener (DNS rebinding, other local users), works only while the app runs,
  and has a full session behind it. Lost.
- **One token for all of a person's workspaces**: fewer tokens to paste, but one leak
  reaches every workspace, and no single admin can agree for all of them. Lost.
- **DMs with the person's consent**: the other side never agreed. Lost for good (the
  founder).
- **Admins seeing members' queries**, for abuse detection: surveillance. Limit hits by
  person and kind, volume and Recent use for the owner cover abuse without the words.
  Lost.
- **`rmcp`, the Rust MCP SDK**: a framework for five methods is more code to trust than
  the methods. Lost.
- **The operator's switch opt-out (`--no-mcp`)**, as the plan first had it: deploying
  slice 7 would have switched MCP on for the public server before the founder's week of
  use. Opt-in keeps that gate a deliberate step. Lost.

## Consequences

- A fourth bearer token kind with its own prefix, table and extractor; secret scanners
  and people can tell it apart.
- `authz.rs` stays the one read rule; MCP inherits every fix to it, and `mcp_reach!` can
  only narrow it.
- A new public endpoint (authenticated, limited, opt-in at three levels), reachable
  only where the server is: a Tailscale-only server stays private.
- AI tools keep the token in plain config files we don't control: the reason for one
  workspace, read-only, expiry, Recent use and quick revocation.
- What an AI does with what it read is outside YAPP; the residuals are in T78.
- The activity table holds search words for 7 days, and backups hold them longer (T49):
  accepted, as for messages.
- Later parts of the AI record must decide: agents as bot principals acting in threads;
  drafts a person approves; any write through MCP, with human approval; bring-your-own
  model and credential storage; budgets and usage telemetry; whether YAPP itself ever
  calls a model. Revisit this part when one of those starts, when a client we care about
  needs OAuth, or if people ask for DMs.
