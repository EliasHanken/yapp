# Roles and permissions, 2026-12-22

The founder's request (2026-12-22): "a permission system with server/community access and
permissions can be all from allowed to move people between channels, ban from certain
channels, only allow to join/see some channels (we should add drag and drop moving too)".

It changes who can see what, so every server slice that touches the read rule gets the
two-step sign-in level of audit (T70). Features: `voice.host.v1` (move, disconnect,
mute) and `roles.v1` (roles, channel access, channel bans).

This is a design only. Claims about today's code were read on main at bdc21dc9. Anything
marked *(unverified)* was read from code or remembered from a library's docs, not run.

## Why

Four fixed roles are enough for a team that trusts each other. They aren't once a
workspace has a game-night host who should move people but not ban them, a helper who
handles reports, or a room only the raid team may enter. The usual answer, Discord's allow
and deny overrides per role per channel, does everything and is hard to reason about:
people routinely can't say why someone can see a channel. YAPP's version must cover the
request and stay small enough that the app can always **say why**.

## The model in six sentences

1. Everyone keeps one of the four **built-in roles** (Owner, Admin, Moderator, Member), and
   may also hold **custom roles**.
2. A role is a name and a list of **switches** it turns on across the workspace; your
   switches are all of your roles' switches added together, and **no role ever takes
   anything away**.
3. A channel is open to everyone, or only to the **people and roles listed** on it.
4. In a channel, each of five things (post, join, speak, share, camera) is open to
   everyone who can see it, or only to the **roles listed** for it.
5. The only things that say no to a person are personal and named: **kept out of this
   channel**, **timed out**, **muted in voice**, and a lockdown or unread rules.
6. **You can't act on someone above you, or give what you don't have yourself.**

## Goals

- **Custom roles**: made, named and given out by those trusted to.
- **Move people between voice rooms**, by dragging, from a menu, or by keyboard. Also
  disconnect someone from voice, and mute them for everyone.
- **Keep someone out of one channel** without removing them from the workspace.
- **Rooms and channels only some may see**, and channels where only some may post, join,
  speak, share or show a camera.
- **"Why can or can't they?"** answered by the same code that decides.
- **Revocation that bites at once**: connected, in voice, mid-search, in an app's queue.
- **Nothing changes for existing workspaces** until someone changes a role or a channel.

## Non-goals

- Deny rules on roles, per-channel overrides of switches, or role order. See fork 2.
- A moderator of one channel only. The model has room for it (a switch held in one
  channel); nobody has asked.
- Categories with inherited permissions. YAPP has no channel categories.
- Transferring ownership, and deleting channels. Neither exists today; temporary rooms
  need the second and bring it themselves.
- Permissions in direct and group conversations. No role reaches into them, ever.
- Role colours, `@role` mentions, buying or earning roles, and roles across workspaces.

## Anti-goals (never)

- **Nobody opens a microphone, camera or share for someone else.** Not by moving them, not
  by lifting a mute, not from any role.
- **No quiet way into a private channel.** Today not even the owner can enter one uninvited
  (`channel_members.rs` `private_channel` needs `can_read`). Roles must not become a side
  door.
- **No pulling people out of private calls**, or learning that they're in one.
- **No permission that only the app enforces.**

## Today: how access is really decided

| What | Where | Rule today |
|---|---|---|
| Roles | `crates/domain/src/model.rs:128` `Role`; `memberships.role`, `CHECK` in `0044` | One of four per person. `Unknown` (`serde(other)`) lets old apps read a new role as a member |
| What a role may do | `crates/domain/src/power.rs` `Power` (17), `Role::may`, `outranks`, `may_on` | One table. Only the owner has `ManageRoles`. Powers used on a person need a strictly higher rank |
| Reading | `apps/server/src/authz.rs:17` `readable_predicate!` | Workspace member, and the channel is public or lists you in `channel_members`. Conversations: accepted members |
| Who uses that rule | `can_read`, `can_read_history`, `can_post`, `readable_channels`, search, saved, reminders, forwards, held messages, reports, the audit log, attachments, thread follows, webhooks, app events (`apps/outbox.rs`, `apps/queue.rs`), commands, the account export | One macro in SQL. An app's event is checked when queued **and** when sent |
| Posting | `authz.rs:135` `can_post` | The same as reading |
| Acting now | `apps/server/src/peace/mod.rs` `Gate` | Time-out, a lockdown's read-only hour, rules not agreed to, slow mode. Asked by posts, edits, reactions, votes, app commands and voice rights |
| Voice | `authz.rs:162` `media_rights` → `media/mod.rs` `SOURCES` → the pass | Join = read (and no block, one to one); speak, share and camera = join and the gate |
| Losing access in voice | `voice.rs:244` `recheck`, called by `app.rs` `access_changed`; `media::spawn_revoker`, `reconcile` every 15 s | The seat ends and the media server evicts. It asks **only** `can_read` |
| Live fan-out | `hub.rs` `by_channel`, filled from `readable_channels` at connect; `access_grew` adds; `access_changed` closes the connections | A connection that lost access is closed and comes back with a fresh list |
| The app's copy | `engine.rs:741` (`channel.unavailable` on resume), `cache/mod.rs:2185` `delete_missing` | A channel you lost is deleted from the cache, its messages by cascade, at the next connection |
| Apps | ADR-0016 §3; `apps/api.rs` `may_read`, `may_post` | A bot is a member who gets no role. Scopes only narrow |
| AI tools | `authz.rs` `mcp_reach!`, `mcp/reach.rs` | The person's own reach, narrowed to one workspace, private channels only if the token says so **and** they're listed in `channel_members` |

What the design has to deal with, found while reading:

1. **`ManageChannels` stands in for other powers.** `ManageInvites`, `ManageApps` and
   `ManageEmoji` exist but no server code asks for them: invites (`http.rs:373`, `414`,
   `430`), apps (`installs.rs:93`, `317`, `474`, `640`), emoji and stickers all call
   `ensure_manager`, which asks `manages_channels()` (`workspaces.rs:224`). Harmless with
   four roles. With custom roles, "Manage channels" would hand out all three.
2. **Roles are written into SQL** in places the power table can't reach:
   `invites.rs:57` (a link works while its maker is owner or admin), `apps/registry.rs:326`
   (who sees shared apps), `reports/store.rs:274` and `305` (reports about members, and
   whether any moderator can read the channel).
3. **"Who can read this channel" is written by hand four times**, apart from the macro:
   `channel_members.rs:29`, `channel_settings.rs:76` `audience`, `forwards.rs:122` and
   `workspaces.rs:143` `create_channel`. Each says "public means every member", which a
   channel ban makes false.
4. **A narrowed right doesn't reach a call already going.** `recheck` never asks
   `media_rights`, and timing someone out calls nothing in voice (`peace/http.rs:35`), so
   they keep speaking until they rejoin. T66 records this as a residual. Muting for
   everyone can't be built on that.
5. **`can_post` is asked for things that aren't posting.** `messaging::lock_for_change`
   (`messaging.rs:861`) asks it for edits, deletes, reactions and votes. If posting were
   simply limited there, nobody but the listed roles could react in #announcements, and a
   moderator who isn't listed couldn't delete a message.
6. **Someone who may read but not post hears "not found"**: from `authz::refusal`
   (`authz.rs:122`) and from callers that answer it themselves (`attachments.rs:111`,
   `interactions.rs:70`, `http.rs:1886`). Right today, wrong once posting can be limited:
   they'd be told the channel in front of them doesn't exist.
7. **A timed-out moderator could still remove people**: fixed, see "Existing bugs", below.

## The switches

What a role can turn on, workspace-wide. Each switch opens one or more of today's
`Power`s, so nothing that checks a power changes meaning. Powers that every built-in role
holds together today share a switch, which keeps the list at 18.

| Switch, in the app's words | Opens | Mod today |
|---|---|---|
| **Everyday** | | |
| Invite people | `ManageInvites` | no |
| Add emoji and stickers | `ManageEmoji` | no |
| Create temporary rooms *(with that feature)* | new `CreateRooms` | no |
| Move people between voice rooms | new `MovePeople` | **new, on** |
| Disconnect people from voice | new `DisconnectFromVoice` | **new, on** |
| Mute people for everyone | new `MuteInVoice` | **new, on** |
| **Keeping the peace** (makes you staff) | | |
| Delete others' messages | `DeleteOthersMessages` | yes |
| Keep people out of a channel | new `BanFromChannel` | **new, on** |
| Time people out | `TimeOut` | yes |
| Remove and ban people | `RemoveMember`, `BanMember` | yes |
| Lift bans | `LiftBan` | no |
| Slow mode and lockdown | `SetSlowMode`, `Lockdown` | yes |
| Handle reports | `WorkReports` | yes |
| Read the audit log | `ReadAudit` | yes |
| **Running the place** (makes you staff) | | |
| Manage channels and who may use them | `ManageChannels` | no |
| Manage apps and webhooks | `ManageApps`, `ManageWebhooks` | no |
| Manage the workspace | `ManageSettings`, `ManageWordFilter` | no |
| Manage roles | `ManageRoles` | no |

- **Moderators gain four things**, all weaker than removing someone, which they may do
  already. Nobody sees more than before.
- **The Owner has every switch, Admins all but one line**: only the owner makes or unmakes
  an admin. Whether admins get "Manage roles" at all is answer 3. Neither role is
  editable, so a workspace can't lock itself out.
- **Moderator is editable.** So is **Everyone** (what each member has), but only its
  everyday switches: if everyone were staff, nobody could moderate anybody. A friends'
  workspace can let everyone move everyone.
- **Not switches**: signing up new accounts (the owner's, with the operator's leave,
  `invites.rs`), and anything in a conversation.

And in one channel, five **uses**, set on the channel rather than on a role:

| Use | Applies to | Default |
|---|---|---|
| Post (messages, edits, replies in threads, files, polls, slash commands; a bot's posts too) | every channel | everyone who sees it |
| Join | voice rooms | everyone who sees it |
| Speak | voice rooms | everyone who may join |
| Share a screen or window | voice rooms | everyone who may join |
| Camera | voice rooms | everyone who may join |

Seeing is the channel's own list (below). Reacting, voting, pressing an app's button and
deleting your own message stay with seeing. Two short lists that never overlap: a switch is
never set per channel, a use never on a role.

## How a permission is worked out

`crates/domain` gets the one function that decides, with no I/O, used by the server and
by the app's buttons:

```rust
/// Where someone stands in a workspace: how high, and what their roles turn on.
pub struct Standing { pub level: Level, pub switches: Switches, pub roles: Vec<RoleId> }

pub struct Decision { pub allowed: bool, pub because: Vec<Because> }

pub fn may(who: &Standing, power: Power) -> Decision;
pub fn may_on(who: &Standing, power: Power, target: Option<Level>) -> Decision;
pub fn may_use(who: &Standing, channel: &ChannelFacts, now: &Gate, what: Use) -> Decision;
```

- **Switches** = Owner: all. Admin: the fixed admin set. Anyone else: Everyone ∪ Moderator
  (if they are one) ∪ each custom role.
- **Using a channel** = you can see it, **and** nothing personal stops you (`Gate`, a voice
  mute), **and** the use is open or you hold a listed role. The owner and admins pass the
  last part in channels they can see; they don't pass the first.
- **An unknown switch or use** in the database (written by a newer server) counts for
  nothing, or as limited. It fails closed.

### The hierarchy, without an order to maintain

Four levels: **Owner > Admin > Staff > Member**. You're Staff if you're a Moderator or any
of your roles has a switch from the second or third group above. The app says so when you
turn one on: "People with this role become staff: only admins and the owner can act on
them." Three rules:

1. **Acting on someone** (time out, remove, ban, keep out, delete their message) needs
   someone strictly below you. Exactly today's rule for the four roles.
2. **In voice** (move, disconnect, mute) someone level with you is fine, someone above
   isn't. Otherwise a room of hosts couldn't sort themselves out.
3. **Giving and editing roles**: only on yourself or people below you; only a role whose
   switches you all hold; and only a role that opens no private channel you can't read
   yourself. The same holds for changing a role, before and after the change. "Manage
   roles" can be put on a role only by the owner or an admin.

The last part of rule 3 is what keeps the owner's word about private channels true.
Otherwise anyone with "Manage roles" could give themselves *Leads* and read #leads. The
refusal reads "This role opens a private channel you aren't in. Someone in it has to give
it", which tells them that one exists and not which.

A channel's list has the same shape: someone **in** the channel with "Manage channels" may
add a role to it. The confirm says who can then let people in: "Ada, Kim and Per can give
out Leads." Adding single people stays open to anyone in the channel, as today.

### "Why can or can't they?"

`GET /v1/workspaces/{id}/members/{user}/access[?channel=…]` returns each decision with its
`Because` list, from the function above. For a channel the asker can't read: `404`.

- You may always ask about yourself. "Manage roles" and "Manage channels" may ask about
  others, for channels they can read.
- It reads as sentences: "Kim can see #raid-plans: they're in **Raid team**." · "Kim can't
  speak in Stage: only **Speakers** may, and Kim isn't one." · "You can't post here until
  15:40: you're timed out."
- To the person themselves, a channel ban says "A moderator is keeping you out of
  #general", without a name. Those who may lift it see who and why.

## Approaches for the main forks

**Fork 1: replace the four roles, or build on them.**
- *A. Build on them (recommended).* `memberships.role` stays; custom roles add. Old apps,
  the one-owner index, reports and invites keep working. Cost: two kinds of role to
  explain, and Admin can't be trimmed.
- *B. Everything is a custom, ordered role.* Purer, but it needs an order to maintain, a
  migration that rewrites every check at once, and a made-up answer for old apps.
- *C. One role per person, from a longer list.* Simplest of all, but "raid team" and
  "helper" are different things and one person is often both.

**Fork 2: what a channel can say.**
- *A. Lists that only allow, plus a personal ban (recommended).* Every answer is one
  sentence, and adding a role to someone can never take something away. Cost: "everyone
  but the Newcomers role" can't be said; you list who may instead.
- *B. Discord's allow, deny and inherit, by role and person.* Says anything, and nobody can
  predict it. It also makes our SQL rule an ordered fold rather than an `EXISTS`.
- *C. Only public or private, as now.* No announcement channels, no stage.

**Fork 3: where the read rule is worked out.**
- *A. In the predicate, from the tables (recommended).* No copy that can be stale, so
  revocation is a commit. Cost: up to three more index lookups for a private channel, one
  for a public one. Not measured; slice 5 and 7 measure (below).
- *B. A `channel_readers` table kept up to date by triggers.* The fastest read, but a
  missed update is a leak nobody sees, and one role change writes thousands of rows. Kept
  as the way out if A misses its target.
- *C. In Rust after the query.* Breaks paging and counts, and one forgotten filter leaks.

**Fork 4: does a moved person need access to the target room?**
- *A. Yes, they must be allowed to join it (recommended).* Moving never grants access.
  Where the mover could add them anyway, the app offers "Let Kim in and move", which is
  two separate requests, each checked and audited.
- *B. No, moving is an invitation.* What Discord does. It turns "Move people" into a way
  round every private room, and leaves someone in a room whose chat they can't read.

**Fork 5: consent to being moved.**
- *A. Move at once, say who did it, offer the way back (recommended).* What people expect
  from a host. The guard rails are below.
- *B. Ask each time.* Safe and slow: dragging eight people starts eight questions. Better
  as a personal setting later, for those who want it.
- *C. A personal "don't move me" switch.* Also later; a host can still disconnect.

**Fork 6: is Staff worked out or set?**
- *A. Worked out from the switches (recommended).* Nothing to order or get wrong.
- *B. An order people drag roles into.* Finer (a senior helper over a helper), but it's the
  part of Discord's roles that surprises people most. Add only if asked for.

**Fork 7: "this person sees only these channels".** Someone's cousin, a client, a class
visitor. In an allow-only model, public means every member, so it can't be said with roles
alone.
- *A. A fifth built-in role, **Guest** (recommended, last slice).* A guest sees only
  channels that list them or a role of theirs. One condition in the predicate; old apps
  read `guest` as `Unknown` and show a member without powers.
- *B. Ban them from every other channel.* Fails open for each new channel.
- *C. Make every channel private.* Works today, and punishes everyone else.

## Storage

Migrations take the next free numbers when built (`0063` is the last on main). Slice 3
makes `voice_mutes`, slice 5 `channel_bans`, slice 6 the roles, slice 7 the channel lists.

```sql
-- A workspace's roles. The built-in ones have rows so a channel can list them and the
-- Moderator and Everyone sets can be edited; Owner needs none.
CREATE TABLE workspace_roles (
    id           uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    builtin      text CHECK (builtin IN ('everyone', 'moderator', 'admin')),
    name         text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 32),
    switches     text[] NOT NULL DEFAULT '{}',   -- unknown names count for nothing
    staff        boolean NOT NULL DEFAULT false, -- worked out by the domain on every write
    -- The membership roles that hold it without a member_roles row: {moderator, admin,
    -- owner} for Moderator, {admin, owner} for Admin, none for custom roles.
    held_by      text[] NOT NULL DEFAULT '{}',
    created_at   timestamptz NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, id)
);
CREATE UNIQUE INDEX workspace_roles_name ON workspace_roles (workspace_id, lower(name));
CREATE UNIQUE INDEX workspace_roles_builtin ON workspace_roles (workspace_id, builtin)
    WHERE builtin IS NOT NULL;

-- Who holds a custom role. Goes with the membership, so leaving drops every role, and
-- both keys carry the workspace, so a role can't cross into another.
CREATE TABLE member_roles (
    workspace_id uuid NOT NULL,
    user_id      uuid NOT NULL,
    role_id      uuid NOT NULL,
    given_by     uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, role_id),
    FOREIGN KEY (workspace_id, user_id) REFERENCES memberships ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, role_id)
        REFERENCES workspace_roles (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX member_roles_role ON member_roles (role_id);

ALTER TABLE channels
    ADD CONSTRAINT channels_in_workspace UNIQUE (workspace_id, id),
    -- The uses only listed roles have here. Kept apart from the list on purpose: if it
    -- were "limited when anyone is listed", deleting the last role would open the channel.
    ADD COLUMN limited text[] NOT NULL DEFAULT '{}',
    ADD COLUMN private_since timestamptz;        -- set when a public channel was closed

-- The roles listed on a channel: `use` is 'see' (private channels), or a limited use.
CREATE TABLE channel_roles (
    workspace_id uuid NOT NULL,
    channel_id   uuid NOT NULL,
    role_id      uuid NOT NULL,
    use          text NOT NULL
                 CHECK (use IN ('see', 'post', 'join', 'speak', 'share', 'camera')),
    PRIMARY KEY (channel_id, use, role_id),
    FOREIGN KEY (workspace_id, channel_id)
        REFERENCES channels (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, role_id)
        REFERENCES workspace_roles (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX channel_roles_role ON channel_roles (role_id);

-- Kept out of one channel. No key to the membership on purpose: leaving and coming back
-- must not lift it.
CREATE TABLE channel_bans (
    channel_id uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    banned_by  uuid REFERENCES users (id) ON DELETE SET NULL,
    reason     text NOT NULL DEFAULT '' CHECK (char_length(reason) <= 200),
    created_at timestamptz NOT NULL DEFAULT now(),
    until      timestamptz,          -- added when built: none, until it's lifted
    PRIMARY KEY (channel_id, user_id)
);
CREATE INDEX channel_bans_user ON channel_bans (user_id);

-- Muted for everyone, in every voice room of the workspace, until then.
CREATE TABLE voice_mutes (
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    user_id      uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    until        timestamptz NOT NULL,
    by_user      uuid REFERENCES users (id) ON DELETE SET NULL,
    PRIMARY KEY (workspace_id, user_id)
);
```

Each migration that audits something new also restates `audit_log_action_check`, as every
one so far. New actions: `voice_moved`, `voice_disconnected`, `voice_muted`,
`voice_unmuted`, `channel_ban_added`, `channel_ban_lifted`, `role_created`, `role_edited`,
`role_deleted`, `role_given`, `role_taken`, `channel_access_changed`. `AuditAction` already
has `Unknown` for old apps.

## One read rule

`readable_predicate!` stays the only place. Its workspace half becomes:

```sql
c.kind <> 'direct'
AND EXISTS (SELECT 1 FROM memberships m
  WHERE m.workspace_id = c.workspace_id AND m.user_id = $u
  AND (c.kind = 'public'                              -- slice 10: AND m.role <> 'guest'
    OR EXISTS (SELECT 1 FROM channel_members cm
               WHERE cm.channel_id = c.id AND cm.user_id = $u)
    OR EXISTS (SELECT 1 FROM channel_roles cr JOIN workspace_roles r ON r.id = cr.role_id
               WHERE cr.channel_id = c.id AND cr.use = 'see'
               AND (m.role = ANY (r.held_by)
                 OR EXISTS (SELECT 1 FROM member_roles mr
                            WHERE mr.role_id = r.id AND mr.user_id = $u)))))
AND EXISTS (SELECT 1 FROM channel_bans b WHERE b.channel_id = c.id
            AND (b.until IS NULL OR b.until > now())
            AND (b.user_id = $u OR …one of $u's bot_keepers…)) IS NOT TRUE
```

The conversation half doesn't change. Everything in the "Who uses that rule" row above
follows without being touched. What does need work:

- **A second macro, `readers!`**: everyone who may read a channel, made *from* the
  predicate, replacing the four hand-written audiences in finding 3. (The predicate names
  its memberships `m`, so the outer query must not, as `thread_follows.rs` notes.)
- **`mcp_reach!`** asks for a `channel_members` row on top. A channel opened by a role is
  therefore out of an AI tool's reach at first, which is the safe way to be wrong; slice 7
  adds the role half, still only for tokens that include private channels.
- **`can_post`** = `can_read`, and the channel's "post" isn't limited or you hold a listed
  role. Posts, threads, files, forwards, stickers, scheduled messages, typing, commands,
  app replies and the bot API ask it already. `lock_for_change` moves to `can_read`, with
  editing asking `can_post` as well (finding 5), and the bot API's `may_post` splits the
  same way. Every refusal says `forbidden` to someone who can read (finding 6). A
  webhook's bot always may post in the one channel it was made for.
- **`media_rights`** reads the limited uses and the voice mute.
- **Invite landing channels and welcome suggestions** already check `kind = 'public'` when
  read, so a channel made private drops out of both.

**How fast.** Worst case by our own caps: 500 channels (`workspaces.rs:28`), 50 roles, a
person with 20 of them. Targets, not results: `readable_channels` within 5 ms at p95, and
search and history no more than 10 % slower than before. Slices 5 and 7 record
`EXPLAIN (ANALYZE, BUFFERS)` for `readable_channels`, search, history and an app's
`SENDABLE` on that fixture, plus the `reconnect_burst` load scenario, in docs/benchmarks.

### Taking access away while someone is there

Every change that can narrow someone takes the workspace's row lock and works out, in its
own transaction, who could read before and who can after. After the commit:

| They are | What happens |
|---|---|
| Connected | `access_changed(lost)`: connections close, reconnect with a fresh list, and `channel.unavailable` removes the cached channel. As for a private channel today. Those who gained get `access_grew` |
| In that voice room | `recheck` ends the seat; the media server evicts and voids the pass. 15 s `reconcile` retries |
| In voice, right narrowed (mute, time-out, limited use) | Their pass narrows now, not at the next join: see the next section |
| Searching, paging, opening a file | The next request is `404`; the rule is in the query |
| Watching through an app or an AI tool | A queued event is checked again when sent; a tool call is checked on every call |
| Holding a scheduled message or reminder there | It fails or stays silent when due, through `can_post` and `can_read`, as now |
| Offline | Their copy goes when they next connect. Until then it's on their disk |

**Copied content can't be recalled** (AGENT.md §6). The dialogs say so: "They keep
whatever they've already seen or saved."

A role taken from many people at once closes many connections. Apps spread their return
(full jitter, `engine.rs:314`), but the first step is only 250 ms (`RECONNECT_BASE_MS`),
so 1,000 people come back within moments. The load scenario decides whether losing one
channel needs its own path (unsubscribe and send `channel.unavailable` without closing).
Not built up front: closing is the path that's known to be right.

## Voice: moving, disconnecting, muting

### A right that narrows mid-call (slice 2)

`recheck` asks `media_rights` instead of `can_read`, and is also called by a time-out, a
lockdown and, later, a mute or a limited use:

- **May no longer join**: the seat ends, as today.
- **May join but not speak, share or show a camera**: the hub ends their share and camera
  for others, and a new port method `MediaBackend::restrict(who, sources)` narrows what
  they may publish. For LiveKit that's `UpdateParticipant` with
  `can_publish_sources`, which should also take down tracks already published
  *(unverified; our notes only ask about it for the warm room, fast-voice plan row 2)*. If
  LiveKit 1.14 doesn't, the way out works with every app there is: evict them from the
  media room and keep their seat. The app reconnects by itself and gets a narrower pass.
- **The app is told** with `voice.rights { sources, reason }` (`voice.host.v1`), so its
  button says "Muted by a moderator until 15:40" rather than showing an open microphone
  nobody hears.
- **When a right comes back, nothing opens by itself.** The person unmutes.

This closes T66's residual about time-outs, and is worth having on its own.

### Moving

`POST /v1/channels/{from}/voice/move` `{ "to": "…", "user_ids": ["…"] }`, up to 25 people
(a full room), one outcome for each: `moved`, `not_there`, `cannot_join`, `room_full`,
`above_you`, `reconnecting`, `app_too_old`, `too_often`.

The server checks, in this order: the mover isn't timed out and has the switch; can see and
join **both** rooms (else `404`); both are voice channels of one workspace; each person is
in `from` **now**, so a slow drag can't catch someone who has left; isn't above the mover;
and may join `to` (their own `media_rights`).

`Hub::move_seat` then does, under one lock, what `take_seat` does for a join: keeps the
device and the mute and deafen flags, clears the share and camera, checks the room's 25
places, and queues `voice.left`, `voice.joined` and `voice.seat`. Each room's readers hear
only about their own room, as now. It **never makes a seat**: someone not in voice, or in a
call in a conversation, can't be moved, and the answer for both is `not_there`.

**What the moved person's app does.** `voice.seat` already drives the call: the driver
hangs up when the seat's room changes and connects to the new one with a fresh pass
(`call/driver.rs` `follow_seat_call`). So:

| They were | In the new room |
|---|---|
| Muted or deafened | The same. The flags travel with the seat, and the app's own choice isn't touched |
| Push-to-talk, key held | Let go: a held key ends with the seat (`client-core/src/voice.rs` `set_here`). Press again |
| Open microphone | Opens again **one second after** the toast and sound say where they are (new; answer 1) |
| Sharing or camera on | Off, and stays off. The room changed; they decide again |
| On two devices | Only the device in the call moves |
| Losing connection just then | `reconnecting`: not moved |

The toast is "Kim moved you to **Studio**" with **Go back** (an ordinary join; nobody can
switch that off) and **Leave voice**. It comes with `voice.moved { by, from, to }`. An app
without `voice.host.v1` would follow the seat silently with an open microphone, so the
server doesn't move it: `app_too_old`, "Kim's app needs an update before you can move them."

**Against pestering:** 30 moves a minute for each mover; one person at most 3 times a
minute, whoever does it. **Block** changes nothing here, as it doesn't in a voice room
today.

**Audit:** two entries per move, "moved out of Lounge" recorded in Lounge and "moved into
Studio" in Studio, each through `record_in_channel`. One entry naming both would tell a
moderator the name of a room they can't see. Moving yourself is a join and isn't recorded.

### Disconnect and mute for everyone

- **Disconnect**: `DELETE /v1/channels/{id}/voice/{user}`. Ends the seat. They may come
  straight back; the dialog says so and offers Time out and Keep out of this channel.
- **Mute for everyone**: `PUT` and `DELETE /v1/workspaces/{id}/voice-mutes/{user}`, for 15
  minutes, an hour or a day. Always with an end, since a forgotten mute is the usual
  complaint. It stops the microphone only: listening, sharing and typing go on. Leaving
  and coming back doesn't lift it. `VoiceStateDto` gains `muted_by_staff` so others see
  why someone is silent; the name behind it is in the audit log.

### Dragging, and not dragging

- **Drag** a person in a voice room's list in the sidebar onto another room. Rooms they
  can go to light up; the others say why on hover. Drop on the room's row or its list.
  Several people picked, or the whole room from its menu ("Move everyone to…"), go as one
  request. Dragging yourself joins. Escape or dropping elsewhere does nothing. GPUI's
  `on_drag` and `on_drop` are both in use already (`stage.rs:245`, `shell.rs:2727`).
- **The same without a mouse**: the rows in a voice list (`voice.rs` `render_voice_person`,
  list items with labels but no focus or menu today) become focusable with the person menu:
  **Move to…** opens the rooms, with the ones that won't work and why, then **Disconnect**
  and **Mute for everyone…**. In ⌘J: "Move Kim to Studio".
- **Screen readers**: the result is a toast with the `Status` role ("Kim is in Studio
  now"), which `ui/toast.rs` has today. The moved person hears theirs the same way.
- Without the switch nothing is draggable but yourself. No greyed-out promises.

## Keeping someone out of a channel

`PUT` and `DELETE /v1/channels/{id}/bans/{user}` `{ "reason": "" }`, and `GET …/bans`, for
"Keep people out of a channel", on someone below you, in a channel you can read.

**As built (slice 5)**, where it differs from what was planned here:

- It may end by itself: 5 minutes to 30 days, or until it's lifted (`until`).
- In a private channel their `channel_members` row stays, and counts again once the ban
  ends: deleting it would make every timed ban there last for ever. Adding them meanwhile is
  refused.
- Its own capability, `channel.bans.v1`, since `roles.v1` comes with slice 6. The list of
  workspaces says which channels you're kept out of and until when (`kept_out`), so an app
  that was offline learns it too.
- Connections stay open: the hub takes just the channel out of them (`channel_lost`).
- Refused on someone's own temporary room, which can be ended instead.
- Changes count towards the limit on small changes (60 a minute) that is there already.
- It covers the bots that act for them: whose token they hold, of an app they develop, or a
  webhook whose address they were handed (the `bot_keepers` view). Another admin making a
  new token or address gives the bot the channel back, if they belong wherever the bot does.
  Official apps have no such holder.
- Anyone with the power lifts it, on someone below them: a moderator may also lift what an
  admin set. The log says who did.
- Someone kept out doesn't find it in the moderation log, then or later, and reads nothing
  there of that channel meanwhile; nor do they see reports from it.

What holds:

- It beats every way in: public, listed by name, or through a role.
- They lose it at once (table above) and get one notice: "A moderator is keeping you out of
  #general." In the app the channel then just isn't there.
- It outlives leaving and rejoining. Deleting an account clears it explicitly, since a
  deleted account keeps its `users` row (`account/deletion.rs`).
- **It works on bots**, which is new and useful: today an installed app reads every public
  channel, and this is how an admin says "not this one". A webhook's bot can't be kept out
  of its own channel; delete the webhook.
- Their messages stay. Their own export leaves out what they wrote there, as it already
  does for a private channel they left (`account/export/build.rs` `conversations`).

## Channels only some may see or use

`GET` and `PUT /v1/channels/{id}/access`:
`{ "see": "everyone" | { "people": […], "roles": […] }, "limited": { "post": ["role"] } }`.
Needs "Manage channels" and being able to read the channel.

- **A channel with roles listed is a private channel** (`kind = 'private'`), so every app
  there is shows it right: a lock, and only to those who can read it.
- **Closing a public channel** is new (nothing changes a channel's `kind` today). The
  confirm says how many people lose it, that they keep what they've seen, and which apps
  stop reading it. You stay in it, and so do its own webhooks' bots.
- **Opening a private one to everyone is refused**, because people wrote there trusting
  that it was private. Except to undo a mistake: a channel closed since `private_since`
  with nothing written or edited after that may be opened again.
- **Limits** read as sentences on the channel's page: "Who can post: *Everyone here* ·
  *Only Moderators, Announcers*". When you can't post, the composer becomes one calm line:
  "Only Announcers post here. You can react and read."

## The app (desktop)

Today's look. No permission matrix with 40 rows of ticks and crosses.

- **Workspace settings › Roles**: the roles on the left (built-in first), one role on the
  right: name, its switches in the three groups above with a sentence each, who holds it,
  which channels list it. Admin is shown read-only.
- **Members**: a person's roles as quiet pills; the person menu gets **Roles…** beside
  today's Make moderator.
- **Channel editor**: a "Who can see and use this" page.
- **"Why?"**: from a member's menu ("What can Kim do?") and beside anything you're refused.
- **Client-core** keeps your `Standing` for each workspace and answers `may(...)` for every
  button. About 35 places in the app call `Role::may`, `may_on` or `manages_channels`; they
  move to it one for one. The server still checks everything.
- **Offline**: roles and your switches are cached with the directory; changing them needs a
  connection.

## Old apps, new servers, and existing workspaces

- **Existing workspaces**: the migration adds the three built-in roles with today's sets
  and nothing else. No channel gets a list, a limit or a ban, so **the readers of every
  channel are the same set before and after**; a migration test compares them for every
  person and channel of a mixed fixture.
- **An old app on a new server**: `role` stays one of the four, so custom roles don't show.
  Its buttons follow the built-in role, so some will be refused and some missing; the
  server decides. A limited channel refuses its post with `forbidden`. It can't be moved.
  `PUT …/members/{user}/role` keeps working.
- **A new app on an old server**: without `roles.v1` it hides the pages and uses
  `Role::may`; without `voice.host.v1` nothing can be dragged.
- **New fields**, only for apps with the feature: `WorkspaceDto.standing`,
  `MemberDto.roles` and `level`, `ChannelDto.limited` and `you_cant`.
- **Going back to an older server binary** after slice 5 means restoring the backup from
  before it (docs/self-hosting.md §8), so channel bans made since are lost with the rest.
- **Templates** (`crates/domain/src/template.rs`) make public channels and no roles. They
  may gain roles in slice 11: a *Host* for gaming, *Announcers* and a limited
  #announcements for communities. Only for new workspaces.
- **Export**: your own roles, by name. There's no workspace export today; when there is
  one, roles and channel lists belong in it.
- **Apps**: a bot may be given a custom role **to let it into channels**. Its switches count
  for nothing on a bot unless the switch is on a short list for bots *and* the app has the
  matching scope. So ADR-0016's rule stands: scopes only narrow. `set_role` keeps refusing
  the built-in ones. This amends ADR-0016 §1.6.

## Limits

| Limit | Value |
|---|---|
| Custom roles in a workspace | 50 |
| Roles on one person | 20 |
| Roles listed on one channel, per use | 20 |
| Role names | 1–32 characters, one line, no hidden characters (`has_hidden_characters`), unique |
| Changing roles, lists and channel bans | 30 a minute per person (new `RateLimitKind::Roles`); channel bans came first and count as small changes, 60 a minute |
| Moves | 30 a minute per mover; 3 a minute per person moved |
| Disconnects and mutes | 30 a minute per person, with moves (`RateLimitKind::VoiceHost`) |

## What plugs in later

| Feature | What it uses |
|---|---|
| **Temporary rooms** | "Create temporary rooms". The room is a voice channel, private or public, that ends when empty. Its maker may invite, disconnect and rename **there** because they made it, not through a role. Needs channel deletion |
| **Side talk** | The "speak" use: if you may not speak in the room, you may not whisper in it. A mute, time-out or move ends it |
| **Soundboard** | Playing needs "speak". Adding sounds goes with "Add emoji and stickers" |
| **Terminal sharing with typing** | Showing it needs "share". **Typing in it is never a role's to give**: only the sharer, to one person at a time, for that share. Moving either of them ends it |
| **Bots that create a room** | A new scope `rooms:create` and "Create temporary rooms", both. The bot can't move people into it; it posts a Join button |
| **Channel bridge** | A bridge's bot is a bot: channel lists and bans hold it |
| **Stage** | "Speak" limited to Speakers. Raising a hand is a feature on top |

## Test plan: the permission matrix

1. **Domain, exhaustive**: every built-in role × each switch × each level of target; adding
   any role to anyone never turns an allowed decision into a refused one (a property test:
   it is the promise of the whole model).
2. **SQL and Rust agree**: for generated workspaces (kinds, lists, roles, bans, bots), the
   predicate, `readers!`, `decide` and the "why" view give the same answer for every person
   and channel. This is the test that lets us trust "why".
3. **Every door**: a table of all entry points (list, history, threads, forums, search,
   files, pins, saved, reminders, forwards, scheduled, reactions, polls, typing, webhooks,
   bot API, app events, commands, MCP tools, export, voice join and pass) run as five
   people: a stranger, a member not listed, one listed by role, one listed by role **and**
   banned, and one who just lost the role. A new route that isn't in the table fails it.
4. **While it happens**: losing access while connected, in voice, mid-search, connecting,
   with an event queued. A mute reaches a call within one second *(target)*, checked against
   a real LiveKit in `media_livekit.rs`.
5. **Moving**: each row of the table above, against the fake call engine: a muted seat never
   opens; a person not in voice never gets a seat; a conversation's call is untouchable.
6. **Migration**: the readers of every channel are the same before and after.
7. **Old and new**: goldens with and without each feature.

## Security: threat-model row drafts

T84 is being built with slice 3. The other row takes the next free number when slice 6 is.

| next | Roles and channel access (`roles.v1`): someone giving themselves or a friend more than they have; a role used to enter a private channel unseen; acting on someone above; a path that doesn't know the new rule (search, a file, an app's queue, an AI tool, a list of readers written by hand); access kept after it was taken (an open connection, a voice seat, a queued event, a cache); a deleted role opening a channel; a channel ban dodged by rejoining or a role; the "why" view telling about channels or bans |
|---|---|
| **Planned** | One predicate and `readers!` made from it; no hand-written audience. Roles only add; unknown switches count for nothing; a limit stays when its last role goes. You can't give a switch you lack or a role that opens a private channel you can't read, the owner included; "Manage roles" only from the owner or an admin; Everyone never gets staff switches. Tenant keys on every table. Every change works out who lost access in its transaction and rechecks connections, seats and passes. Bans have no key to the membership. "Why" answers `404` for a channel the asker can't read, and doesn't name who banned you. All changes audited, channel ones only to those who can read it. |
| **Residual** | What was seen or saved can't be recalled, and an offline device keeps its copy until it connects. Anyone in a private channel who can give out a listed role can let people in (the app says who). The refusal to give a role tells you a private channel exists. Two people with "Manage roles" can give each other what each has. |
| **Tests (to write)** | `apps/server/tests/roles_matrix.rs` (`every_door_asks_the_same_rule`, `a_role_never_takes_anything_away`, `nobody_gives_what_they_dont_have`, `the_owner_cant_enter_a_private_channel_through_a_role`, `deleting_the_last_listed_role_keeps_it_limited`), `migration_readers.rs`; channel bans have theirs (T97) |

| T84 | Hosting voice (`voice.host.v1`): someone moved to where they're heard by people they didn't choose; a microphone, camera or share opened by someone else; being thrown between rooms; a move used to get into a room, or to find who is in a private call; a mute that a changed app ignores |
|---|---|
| **Planned** | Only a seat that exists moves, between two voice channels of one workspace that both the mover and the person may join. Mute and deafen travel with it; share and camera end; an open microphone waits a second behind a toast that names the mover and offers the way back. Apps that can't say it aren't moved. A call in a conversation and "not in voice" get one answer. Limits per mover and per person moved; each move audited in each room. Mutes and time-outs change what the media server accepts, not only what the app sends. |
| **Residual** | A person can be moved, up to the limit, by someone with the switch before they react; what they said in that second is heard by the new room if they speak through the toast. A disconnected person can come back at once. If `UpdateParticipant` doesn't do what we need, a mute costs its target a short reconnect. |
| **Tests (to write)** | `apps/server/tests/voice_host.rs` (`a_move_keeps_mute_and_ends_share_and_camera`, `nobody_is_moved_where_they_cant_join`, `a_private_call_looks_like_no_call`, `a_mute_survives_rejoining`, `an_old_app_isnt_moved`), `media_livekit.rs` (`a_time_out_silences_someone_already_speaking`), client-core `voice.rs` (`a_moved_seat_opens_no_muted_microphone`) |

## Slices

Each a squash PR that ships alone. Moving people comes first: it's what was asked for most
concretely, and it needs only today's four roles. The audit runs after 2, 5, 6 and 7.

| # | PR | Size |
|---|---|---|
| ✅ 1 | Every management call asks about a time-out too, and `set_role` is one transaction (#373) | S |
| 2 | `feat(server): a time-out reaches a call already going` (`recheck` on `media_rights`, `MediaBackend::restrict`, `voice.rights`; T66's residual closed) | M |
| 3 | `feat(server): move, disconnect and mute people in voice` (three powers for moderators up, `voice_mutes`, `Hub::move_seat`, limits, audit, `voice.host.v1`, T84) | M |
| 4 | `feat(desktop): drag people between voice rooms` (client-core, the toast and the one-second wait, dragging, person menu, ⌘J, screen readers), walked with two accounts | M |
| ✅ 5 | `feat(server): keep someone out of a channel` (`channel_bans` in the predicate, `readers!` replacing the hand-written audiences, measurements). With `feat(desktop)`: menu, dialog, list | M + S |
| 6 | `feat(server): custom roles` (first commit: every check asks for its own power through `Standing`, no behaviour change; then tables, giving, levels, limits, `roles.v1`) | L |
| 7 | `feat(server): who can see and use a channel` (`channel_roles`, `limited`, closing a channel, `can_post` and what isn't posting, `mcp_reach!`, "why", measurements, its threat row) | M |
| 8 | `feat(client-core): standing and roles`, and moving the app's checks to it | S–M |
| 9 | `feat(desktop): the Roles page`, then `feat(desktop): who can see and use this channel, and why`, walked on screen | M + M |
| 10 | `feat: guests` (fork 7) | S–M |
| 11 | `feat: templates bring roles` | S |

Slices 1–5 give moving, channel bans and mutes to every workspace. 6–9 are one feature and
should land close together: 6 and 7 without 9 can be used only through the API.

## Existing bugs found on the way

Fixed in #373, and on our server since 0.0.3:

1. **A timed-out moderator could still remove members**, and a timed-out admin could still
   manage channels, invites, apps and the like. Every such check now goes through
   `standing.rs`, which asks about the time-out too. Leaving by yourself stays possible.
2. **`set_role` wasn't one transaction**, so a failure halfway could leave a change that the
   audit log didn't show. It is now.

Known, and still open: a time-out doesn't silence someone already in a call (T66's
residual). Slice 2.

## The founder's answers (2026-12-22)

1. **A moved person's open microphone** opens again after a one-second heads-up ("Moved to
   Gaming by Mira", with Go back). Muted people stay muted.
2. **Who may move people in new workspaces:** moderators and up. Workspaces made from the
   Friends or Gaming template let everyone, and one switch changes it.

Decided by the lead on the founder's delegation, open to a veto:

3. **Admins may manage roles**, except making admins. An admin can already remove anyone
   they could appoint; What's new says it.
4. **The owner still can't enter every private channel.** It's a promise few chat apps
   make. The cost: if everyone in a private channel leaves, nobody can open it again.
5. **Guests** come as the last slice of this, once the rest is in.

Folding channel sections (UX idea 8) and the moderators' own page (UX idea 16), both
approved the same day, are designed with slices 7 and 9: a section is a natural place to
say who sees its channels.

## Biggest risks

- **The read rule is everything.** A mistake in one macro shows every private channel. It
  gets the agreement test, the migration test and the audit, and changes in two small
  steps (5, then 7).
- **LiveKit's live narrowing is unproven here.** If neither `UpdateParticipant` nor evict
  and rejoin works well, mute-for-everyone is slower than people expect. Slice 2 finds out
  before anything is built on it.
- **Checks that name the wrong power** (finding 1) are invisible until a custom role
  exists. Slice 6's first commit is dull and is the one to review hardest.
- **Allow-only may be asked to deny.** The first "everyone except…" request will come. The
  answer is a list of who may, or a channel ban, and it should hold unless several real
  communities can't live with it.
- **Moving people with open microphones** is the one place here that can embarrass someone.
  Hence the wait, the name and the way back; if testers dislike it, arriving muted is a
  one-line change.
