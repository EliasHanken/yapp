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
4. In a channel, each of six things (post, use app commands, join, speak, share, camera)
   is open to everyone who can see it, or only to the **roles listed** for it.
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
- Coloured names in chat, or a colour of one's own choosing for a role. A role has a
  colour from a short list, on its icon only (approved 2026-12-22).
- Buying or earning roles, and roles across workspaces.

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

They come in five categories (approved 2026-12-22, in place of three groups). **A category
is only where the app shows a switch.** Whether one makes its holder staff belongs to the
switch, and is marked here.

| Switch, in the app's words | Opens | Staff | Mod today |
|---|---|---|---|
| **Voice rooms** | | | |
| Host temporary rooms (start one even where only hosts may, and end anyone's) | `EndRooms` | | yes |
| Move people between rooms | `MovePeople` | | yes |
| Disconnect people | `DisconnectFromVoice` | | yes |
| Mute people for everyone | `MuteInVoice` | | yes |
| **Community** | | | |
| Invite people | `ManageInvites` | | no |
| Add emoji and stickers | `ManageEmoji` | | no |
| **Messages** | | | |
| Delete others' messages | `DeleteOthersMessages` | yes | yes |
| Slow mode and lockdown | `SetSlowMode`, `Lockdown` | yes | yes |
| Handle reports | `WorkReports` | yes | yes |
| Read the audit log | `ReadAudit` | yes | yes |
| **People** | | | |
| Time people out | `TimeOut` | yes | yes |
| Keep people out of a channel | new `BanFromChannel` | yes | **new, on** |
| Remove and ban people | `RemoveMember`, `BanMember` | yes | yes |
| Lift bans | `LiftBan` | yes | no |
| **Running the place** | | | |
| Manage channels and who may use them | `ManageChannels` | yes | no |
| Manage apps and webhooks | `ManageApps`, `ManageWebhooks` | yes | no |
| Manage the workspace (its tone too) | `ManageSettings`, `ManageWordFilter` | yes | no |
| Manage roles | `ManageRoles` | yes | no |

- **Moderators gain four things**, all weaker than removing someone, which they may do
  already. Nobody sees more than before.
- **The Owner has every switch, Admins all but one line**: only the owner makes or unmakes
  an admin. Whether admins get "Manage roles" at all is answer 3. Neither role is
  editable, so a workspace can't lock itself out.
- **Moderator is editable.** So is **Everyone** (what each member has), but only the six
  switches that don't make someone staff: if everyone were staff, nobody could moderate anybody. A friends'
  workspace can let everyone move everyone.
- **Mute people for everyone** (`mute_people`, `MuteInVoice`) also covers deafening them once
  that exists: one switch, whose words then become "Mute and deafen people for everyone".
  Turning someone down or muting them for yourself needs no permission, as it only changes
  what you hear.
- **Not switches**: signing up new accounts (the owner's, with the operator's leave,
  `invites.rs`), and anything in a conversation.

Two settings of today say the same thing as a switch, and become it rather than a second
place to look: "Everyone may move people" is Everyone's *Move people*, and "Moderators and
up" for starting rooms means whoever has *Host temporary rooms*.

And in one channel, six **uses**, set on the channel rather than on a role:

| Use | Applies to | Default |
|---|---|---|
| Post (messages, edits, replies in threads, files, polls; a bot's posts too) | every channel | everyone who sees it |
| Use app commands | every channel | everyone who may post |
| Join | voice rooms | everyone who sees it |
| Speak | voice rooms | everyone who may join |
| Share a screen or window | voice rooms | everyone who may join |
| Camera | voice rooms | everyone who may join |

Seeing is the channel's own list (below). Reacting, voting, pressing an app's button and
deleting your own message stay with seeing. Two short lists that never overlap: a switch is
never set per channel, a use never on a role.

## Starting points for a role

"New role" asks one thing first: what is it for? A starting point fills in a name and
switches, which you then change like any others. It's a list in the app: the server only
sees the role, and nothing ties the role to where it started.

| Starting point | What it says | Switches |
|---|---|---|
| **From scratch** | Nothing turned on. Name it and choose what it may do, or leave it as a name for people who belong together. | none |
| **Game host** | Starts and ends temporary rooms, and moves people between voice rooms. | Host rooms, Move |
| **Event host** | Invites people, and runs voice: moves, mutes and disconnects. | Invite, Host rooms, Move, Disconnect, Mute |
| **Helper** | Handles reports, deletes messages and gives time-outs. Can't remove or ban anyone. | Reports, Delete messages, Time out |
| **Bot manager** | Adds, sets up and removes apps and webhooks. | Apps and webhooks |
| **A copy of…** | The same switches as a role you have already. | that role's |

- Shown as tiles, each with an icon.
- "From scratch" comes first, called "New role" until you name it: a raid team or a class
  needs no powers, and it's the safest. (It was "Group" at first, and nobody saw that it
  was the way to make one yourself.)
- A copy takes the switches only, not the people or the channels, and says so. A copy of
  Admin leaves out what only the owner can do.
- One with a switch you don't have yourself isn't offered: you couldn't give it.
- Helper and Bot manager make people staff, and the page says so before you save.
- The four built-in roles stay as they are, first in the list, never in this one.

## Bots and commands

There are two questions, asked in two places. **The channel says who may start something
there. The app says who may use it at all.**

| | Everyone who sees the channel | Those who may post and "Use app commands" there | Limited app: its roles only |
|---|---|---|---|
| See a bot's messages and cards | yes | | |
| Press a button or choose on its card or widget | yes | | only if the admin says so |
| Type its command | | yes | yes, on top |

- **In a channel**, "Use app commands" is its own line. With #general closed for commands,
  people still press In on a "Who's in?" card there, since the card was made for its
  readers, as a poll is. So #announcements can hold a card everyone answers.
- **For one app**, Settings › Apps › *the app* gets "Who can use it": *Everyone*, or *only
  these roles*. Below it, "Everyone who sees its messages can press their buttons", on by
  default. Off is for an app whose buttons do something serious.
- A command you can't use isn't suggested. A button you can't press is drawn quietly, and
  says why: "Only Event hosts can use Poll." The server refuses it as well.
- **The owner and admins pass both**, as for every use.
- **Official bots get no exception, and need none.** "Who's in?" limited to Event hosts:
  they start games, everyone joins. Adding a bot takes *Manage apps*, so a Bot manager can.
- **A bot's own posts** follow "Post". Where only listed roles post, give the bot one of
  those roles. Its commands aren't offered where it can't answer.
- A person limited this way can still run their own app elsewhere; what a bot does with a
  press stays that bot's to decide, as today.

Buttons need posting today (`interactions.rs`), which is the same people until a channel
limits it, so nothing changes until someone does.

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
of your roles has a switch marked staff above. The app says so when you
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
makes `voice_mutes`, slice 5 `channel_bans`, slice 6 the roles, slice 7 the channel lists,
slice 7b the app lists and sections.

```sql
-- A workspace's roles. The built-in ones have rows so a channel can list them and the
-- Moderator and Everyone sets can be edited; Owner needs none.
CREATE TABLE workspace_roles (
    id           uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    builtin      text CHECK (builtin IN ('everyone', 'moderator', 'admin')),
    name         text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 32),
    handle       text,                           -- what it's mentioned as, unique (9c)
    mentionable  boolean NOT NULL DEFAULT false,
    icon         text NOT NULL DEFAULT 'people', -- short names from the domain's lists
    colour       text,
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
    use          text NOT NULL CHECK (use IN
                 ('see', 'post', 'commands', 'join', 'speak', 'share', 'camera')),
    PRIMARY KEY (channel_id, use, role_id),
    FOREIGN KEY (workspace_id, channel_id)
        REFERENCES channels (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, role_id)
        REFERENCES workspace_roles (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX channel_roles_role ON channel_roles (role_id);

-- Who may use an app (slice 7b), and whether that holds for its buttons too. The same shape
-- as a channel: whether it's limited is kept apart from the list.
ALTER TABLE app_installations
    ADD COLUMN limited boolean NOT NULL DEFAULT false,
    ADD COLUMN buttons_limited boolean NOT NULL DEFAULT false;
CREATE TABLE installation_roles (
    installation_id uuid NOT NULL,
    workspace_id    uuid NOT NULL,
    role_id         uuid NOT NULL,
    PRIMARY KEY (installation_id, role_id)
    -- both keys carry the workspace, as above
);

-- Named groups of channels in the sidebar (slice 7b). They hold no permission: see below.
CREATE TABLE channel_sections (
    id           uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    name         text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 32),
    position     integer NOT NULL,
    UNIQUE (workspace_id, id)
);
-- and channels.section_id, channels.position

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
- The menu of someone who is kept out of the open channel has "Let back into #general" and
  "Change how long…" where "Keep out of #general…" would be: on their name, on their card,
  and on their row on the People page. Undo keeps them out again for what was left, for the
  same reason, but in the name of who pressed it. What held is asked right before each
  change, since someone else may have changed it while the menu was open; if that can't be
  read there's no Undo, and what changes in the moment between the two is missed (the server
  could answer a change with what it replaced). Nobody is told when someone else is kept
  out, so a menu asks as it opens, and for a moment may still offer to keep them out (which
  then only replaces how long). Look again if an event for moderators is ever added.
- Someone kept out doesn't find it in the moderation log, then or later, and reads nothing
  there of that channel meanwhile; nor do they see reports from it.
- With custom roles it's a switch of its own, `keep_out`, which moderators have until the
  workspace takes it off their role. It reaches those below, as every such switch does. A
  ban asks nothing about roles, so whatever someone is given, they stay out, and can't lift
  it themselves.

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

### As settled for building it (slice 7, 2026-12-23)

**What an admin sees.** Edit channel gets a card, "Who can see and use it", for those with
"Manage channels" who can read the channel. It opens a page with one card per question:

- **Who can see it**: *Everyone in the workspace*, or *Only some*: the roles picked, and the
  people added by name.
- **Who can post** and **Who can use app commands**, each *Everyone who sees it* or *Only some
  roles*. A voice room has **Join, Speak, Share, Camera** too, folded until one is limited.

**The default** is what's there today: everyone in the workspace sees and uses a public
channel. Nothing changes until someone changes it, and no role takes anything away.

**Seeing is about knowing it exists.** Without it the channel isn't in any list, count,
search or notice, and every request about it is answered `404`. **Using** is for those who
see it: they read, react, vote, press an app's buttons and delete their own messages whatever
is limited, and are refused the limited thing with `403`. Speaking, sharing and the camera need
joining; app commands need posting. "Share" covers a terminal as well as a screen.

| Together with | What happens |
|---|---|
| **A private channel** | It *is* one: listing roles closes the channel, with the same lock. Whoever was added by name stays |
| **Kept out of the channel** | Beats every way in, a role too |
| **The owner and admins** | Pass every limit in a channel they see. They don't see one they aren't in, unless "Admin" is listed: only someone inside can do that |
| **Giving a role** | One that opens a private channel is given only by someone who can read that channel. Making someone a moderator is the same if "Moderator" is listed |
| **Bots** | Seen and limited by their roles as people are. A webhook always posts in its own channel. An app that can't post there isn't offered there |
| **AI tools** | A token that may read private channels reads those a role opens to its person |
| **Guests** (slice 10) | See only what lists them or a role of theirs: one more condition in the same rule |
| **Try it out** | Shows the private channels the tried role opens, of those you can see, and its limits |

**Losing it while they're there** counts from the commit. Their open apps lose the channel
without reconnecting, their seat in its call ends and the media server puts them out, with a
share or a terminal they watched or showed. If only speaking, sharing or the camera went, they
stay and just that stops. A saved copy goes when the app hears of it; what they read, they read.

**Closing and opening.** Closing a public channel keeps you, its webhooks and whoever you add
in the same step. A private one is opened to everyone only to take a closing back: while
nothing was written, edited or reacted to since. Otherwise people's words from a closed room
would be shown to all.

| Fork | Chosen | Why | Weak side | Look again |
|---|---|---|---|---|
| Where limits are decided | The rule reads the tables on every request | Losing a role is a commit, with no copy to go stale | More to look up for a private channel; measured below | `readable_channels` over 5 ms |
| People and roles on one page, saved how? | Roles and limits together, with Save; people one at a time, at once, as now | Anyone inside may add people meanwhile, and a saved list would undo it | Two habits on one page | People ask why a person was added before Save |
| Two admins at once | A change names the version it was made on | Neither undoes the other unseen | One of them has to look again | |
| "Everyone" on a closed channel's list | Refused | It would be a public channel with a lock on it | | |
| A temporary room | Has no such page | It's its maker's, and ends when empty | A host can't limit who speaks there | Someone asks |
| Shutting out the owner or an admin | Refused to someone below them, with their names | It showed nowhere, and nobody above could take it back | Closing a channel takes adding them first | People close channels often and always add the same |
| Locking yourself out | Refused: add yourself by name first | Somebody can always change it back | Leaving still can leave a channel without anyone, as today | |
| Its own capability, `channel.access.v1` | Yes | Apps from 0.0.4 know `roles.v1` and not this | One more name | |
| "Why can or can't they?" | Not in this slice | The page and the line in the composer say who may | Asking about someone else waits | After guests |

## The app (desktop)

Today's look: the same rows, cards, pills and segmented choices. No permission matrix with
40 rows of ticks and crosses.

**Someone who never makes a role notices nothing.** Until a workspace has a custom role,
nobody has a role pill, the person menu keeps Make moderator, and no channel says who sees
it. New are one line in the workspace's menu, for staff, and one in Edit channel.

### Running the place (UX idea 16)

Workspace menu › **Run Board game club…** opens a page with a list on the left, as Settings
has. It replaces the Members panel's long box, and lists only what your switches open. A
Game host never sees it; a Helper sees Reports, Held and People.

```
 Run Board game club            People
 ───────────────────            Search people…              Role: Any ▾
  Reports            1
  Held                          (A) Ada          Owner
  People            14          (K) Kim          Moderator · Raid team     ⋯
  Roles              3          (P) Per          Game host                 ⋯
  Channels                      (T) Tom          joined today              ⋯
  Invites
  Apps
  Welcome · Emoji · Bans · Log
```

Slice 9 built Roles, in Settings; 9b builds the page, moves everything out of the Members
panel and Roles out of Settings, and brings the calmer report card from idea 16. Every page
and setting is findable by typing (idea 14), also in ⌘K: "who can post", "moderator", "raid
team".

### Roles

Approved 2026-12-22, from a mock-up ("Cards that fold"). It's built like Settings: a list
with icons, a preview on top, named cards, and the bar with Undo and Save.

```
 Roles          [ + New role ]    (☺)  ( Helper                )
 ─────────────────────────────         4 people · on #reports      ⛨ Makes people staff
  Built in
   ⚿ Owner                1       ┌ Preview: what a Helper can do with someone ───────┐
   ⛨ Admin                2       │  (T) Tom                  And also                │
   ✓ Moderator            3       │  Message                  Delete others' messages │
   ⚉ Everyone            14       │  Time out…                Handle reports          │
  Your own                        └───────────────────────────────────────────────────┘
   ♪ Game host            2       ( ⌕ Find a permission                               )
   ☺ Helper               4       ┌ ♪ Voice rooms   Hosting games and calls     Off  ⌄┐
   ⚉ Raid team            9       ┌ ⊕ Community     Getting people in …         Off  ⌄┐
                                  ┌ ▤ Messages      Keeping channels readable  2 of 4 ⌃┐
                                  │   Delete others' messages                  ( on  ) │
                                  │   Slow mode and lockdown                   ( off ) │
                                  │   …                                                │
                                  ┌ ⚉ People        Time people out            1 of 4 ⌄┐
                                  ┌ ⚙ Running the place                         Off  ⌄┐
                                  ┌ Who has it   (K) (P) (I) (O)        [ Add people ] ┐

                 You changed 2 things, for 4 people              [ Undo ]   [ Save ]
```

1. **The five categories are cards that fold.** A closed one names what's on inside and
   says "2 of 4", or "Off" with a sentence about it. A role opens with the cards folded out
   that have something on, two at most.
2. **Find a permission** filters all of them as you type, by name, sentence or category.
   Every category and switch has an icon from the app's own set.
3. **The preview** is the menu this role gets for another person, and "And also" for what
   isn't in that menu. It changes as you turn things on; what's new in it is marked, in
   words for a screen reader too.
4. **"Makes people staff"** is said once, beside the name, when any switch does. Its tip:
   "Only admins and the owner can act on them."
5. **Changes gather in the bar** and are saved together: one entry in the log, and people's
   apps change once. A switch you don't have yourself is shown as it is, and can't be
   turned.
6. **New role** asks what it's for: tiles with an icon, a name and a sentence, the last one
   a copy of the role you were on. Enter takes one, and you're in its name field.
7. **How it looks**: an icon from sixteen, and a colour from the eight people choose from for
   themselves, or none. The colour is on the icon only: on the profile card, in People and
   in the lists of roles. Names in chat are never coloured, and nothing is told by colour
   alone.
8. **"Everyone can mention it"** is a switch under the look, on for your own roles and off
   for the built-in ones. It does nothing until slice 9c, and isn't shown before.
9. **Try it out, Make a copy, Delete** are below. Delete says what goes: "9 people lose it,
   and 7 of them lose #raid-plans with it."
10. **Admin and Owner** are shown, not editable: "These can't be changed, so nobody can lock
    themselves out."
11. **Everyone can read a role's name**, and the name field says so, as for a channel nobody
    should name after its secret.
12. By keyboard: ↑ ↓ through the roles, → into one, Space turns a switch or folds a card,
    ⌘S saves.

**Try it out** shows the app as someone with only this role would have it. A bar over the
window says "You're seeing this as a Helper. Nothing you press does anything. [Stop]". The
app works it out from what you can see yourself: it asks the server for nothing, and says
"Channels you aren't in aren't shown", as it can't know more. Escape stops it.

### Giving a role

From a person's menu, their card, or Add people on the role. Always the same list:

```
 Kim ›  Message                      Roles for Kim
        Mention                      [✓] Raid team      sees #raid-plans
        Roles…            ────────▸  [ ] Game host      starts rooms, moves people
        Time out…                    [ ] Helper         makes Kim staff
        Remove…                      ─────
                                     What can Kim do?
```

- Space gives or takes at once, and the toast has Undo. It asks first only when the role
  opens a private channel, since what was read can't be unread: "Kim will see #raid-plans
  and everything written there. [Give Raid team]".
- It lists what you can give or take. A role they have that you can't touch is there with
  its reason ("Only an admin can take this"). The built-in roles are at the top for those
  who may set them.
- **On the card**, custom roles are pills under the name with their icon in the role's
  colour, three and "+2". Pressing one
  shows what it means. People see each other's roles; what a role may do, only staff.

### Mentioning a role (slice 9c)

`@raid-team` in a message. Everyone who has the role **and can read the channel** is
notified, once, also if they're named as well or have two of the roles.

- **What it's written as**: the name's letters and digits in lower case, with `-` between
  words. The server keeps it with the role, and no two roles of a workspace share one
  ("Raid team" and "raid-team" can't both exist). A name of only signs or emoji has none.
- **A person comes first.** If a member's username is the same, `@name` is them, as today,
  and the role's page says that it can't be mentioned while that's so.
- **Who may**: everyone if the role says so, else those who manage roles. For others it
  stays plain text, and the composer says so before sending.
- **Everyone** (`@everyone`) is a role like the others here: off for members until an admin
  turns it on.
- **It holds to what any mention does**: someone who blocked the author, muted the channel
  or is on Do not disturb hears nothing. It's a mention in Activity.
- **Apps' bots** can't mention a role: they hold no switches, and a list of who has a role
  isn't theirs to reach. An app that needs it can ask for a scope later.

What it costs, and what must be settled when it's built:

| Cost | How it's met |
|---|---|
| Finding who to notify | One query from `member_roles` and the read rule, in the message's transaction. A role held by built-in role (Moderator, Everyone) is read from `memberships` instead |
| Very large roles | At most 50 people are named by a message today (`MAX_MENTIONED`). A role reaches everyone who has it, so rows in Activity are written **after** the message, in batches, by a job that can start over; the message never waits. In a workspace of 1,000, `@everyone` writes 1,000 rows |
| Too many of them | A limit of its own: 5 a minute per person and 20 a minute per workspace *(proposed)*. A message past it is refused with the reason, not sent without the mention |
| Editing one in | Adds rows only for those not notified by this message yet; editing one out takes back open items, as for people. An edit counts against the same limit |
| Who has the role changes | The mention goes to those who have it when the message is posted. Later holders aren't told, and those who lose it keep the item |
| Phones and apps from before | They see `@raid-team` as text and aren't notified by their own matching, but the item is in Activity |
| Text in every script | The app finds `@names` by ASCII letters today (`mention.rs`). Roles need letters of any script, without changing what a username is |

### Who can see and use a channel

A page in Edit channel, in sentences, each a choice between everyone and a list:

```
 #raid-plans                            Who can see and use this channel
 Who can see it     ( Everyone )( Only some )    [Raid team ×] [Ada ×]  + Add
 Who can post       ( Everyone who sees it )( Only some )
 Who can use app commands
                    ( Everyone who can post )( Only some )

 Ada, Kim and Per can give out Raid team, so they can let people in.
                                                    [ Cancel ]   [ Save ]
```

Voice rooms show join, speak, share and camera as well, folded until one is limited. Save
asks only when someone loses something: "23 people can't open #plans any more. They keep
what they've already seen."

**In the details panel** (idea 17) a limited channel gets one line, "Raid team and Ada see
this · Only Announcers post", which opens this page for those who may change it. A channel
that's open to everyone says nothing.

### Sections (UX idea 8)

A section is a name and an order. **It holds no permission**, or a channel would have two
places that say who sees it, and dragging one would change who can read it. Instead:

- "New channel here" starts with what the section's channels have in common, shown in the
  dialog, where you can change it.
- "Who can see and use these…" on a section opens the page above for all its channels that
  you may change, and saves to each. After that each is its own.
- You only get sections with a channel you can see: a name like "Lay-offs" says too much.
  Whoever arranges them sees the empty ones too, but not that a hidden channel is there.
- Folding, and "Quiet" for channels you haven't opened for a while, stay on your device.

### Why can or can't they?

"What can Kim do?" on the person's menu, or "Why?" beside a refusal:

```
 What can Kim do?                       in  #raid-plans ▾
 ✓ See it              Kim has Raid team
 ✓ Post                everyone here can
 ✗ Use app commands    only Event hosts can
 ✓ Delete messages     Kim is a Moderator
 ✗ Ban people          no role of Kim's has it.     [ Roles for Kim ]
```

Signs and words, never colour alone. It asks the server, which answers from the function
that decides. Without a connection it says so rather than guess.

### Under it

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
- **Going back to an older server binary** means restoring the backup made before the
  update: an older one doesn't start on a database with a migration it doesn't know
  (docs/self-hosting.md). What was done since, channel bans and roles among it, is gone.
- **Templates** (`crates/domain/src/template.rs`) make public channels and no roles. They
  may gain roles in slice 11: *Game host* for gaming, a group *Announcers* and a limited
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
| Role names | 1–32 characters, one line, no hidden characters (`has_hidden_characters`), unique, also as mentioned |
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

T84 was built with slice 3, and T105 with slices 6 and 7: the threat model has both as built.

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
| ✅ 6 | `feat(server): custom roles` (first commit: every check asks for its own power through `Standing`, no behaviour change; then tables, giving, levels, limits, `roles.v1`) | L |
| ✅ 7 | `feat: who can see and use a channel` (`channel_roles`, `limited`, closing a channel, what isn't posting, `mcp_reach!`, its threat row; with the app's page, which was to be part of 9). "Why" waits | M |
| 7b | `feat(server): who can use an app, and channel sections` (`installation_roles`, commands and buttons, `channel_sections` and order) | M |
| 8 | `feat(client-core): standing and roles`, and moving the app's checks to it | S–M |
| 9 | `feat(desktop): the Roles page` (with the Run page around it, People, starting points, giving), then `feat(desktop): who can see and use this channel, and why`, then `feat(desktop): sections`, walked on screen | M + M + M |
| ✅ 9b | `feat(desktop): the rest of the Members panel moves to the Run page`, with the calmer report | M |
| 9c | `feat: mention a role` (server, core and app: who's notified, its own limit, large roles after the message, edits, Activity, the composer's list, the switch on the role's page), with a threat row | M |
| 10 | `feat: guests` (fork 7) | S–M |
| 11 | `feat: templates bring roles` | S |

**As built, slice 7** (server, client-core and app together):

- The rule is one more half in `belongs_predicate!`; `readers!` is now made from the generic
  `those_who!`, which also answers "would they, if they weren't kept out" for a forward's name.
- **One table for both**: `channel_roles` has a row per role and use, "see" among them, so a
  deleted role leaves every list by its key, and `channels.limited` keeps the limit standing.
- **Nobody shuts out someone above them.** A change that would take the channel from the
  owner or an admin is refused to someone who only manages channels, and says who to add or
  which kind of role to list. Taking them out by name afterwards is refused too, or it would
  be the same in two steps. Admins may do it to each other, not to the owner.
- **The owner and admins read that a channel closed** ("Kim closed #plans: seen by …"), if
  they were in the workspace then. What's changed in it afterwards they don't.
- **Being in by a role and by name** are kept apart: you don't add yourself by name, and
  taking someone out by name counts also while a role still lets them in.
- **Disconnecting someone** takes seeing the room, not being let into its calls. Moving takes
  joining both, as before.
- **Where you can't post** (a limit or a time-out) the app offers no edit, takes no dropped
  files, and says why in place of the composer, in a thread too.
- **A closed channel opens again** only while its last message, edit, reaction and answer to an
  event are those it was closed with. Otherwise it stays private. That an event's card counts
  without those who lost the channel is nothing anyone did there.
- **Those who stay in a channel** hear that someone came or went (`directory.changed`, a few
  people at a time), so lists of its people are asked for again. Someone who joins or leaves the
  whole workspace isn't told of this way.
- **The app** keeps what's limited in memory only, so nothing is held back before the first
  connection: the server refuses it then.
- **"Why can or can't they?"** waits until after guests.
- **A renamed or deleted role** keeps its old name on a channel in others' apps until their
  list is next fetched. What it lets someone do counts at once.

**As built, slice 6** (server only; the app doesn't name `roles.v1` until slice 8):

- `tests/roles_matrix.rs` was written first, on the code before: every power behind at least
  one of 45 requests, as each of the four roles, timed out or not, and as an outsider. It
  passed unchanged before and after every check moved to `Standing`. Custom roles then
  changed one answer in it, on purpose: an admin sets the built-in roles below their own.
- **Bots**: the short list is empty, so a role gives a bot nothing yet. No scope an app can
  ask for covers what a switch does.
- **A built-in role** is given by admins and up. "Manage roles" alone gives custom ones only.
- **What Moderator and Everyone turn on** is for admins and up; what Admin does never
  changes. Everyone only takes switches that don't make someone staff.
- **Changing or deleting a role** needs everyone else who holds it to be below you, or to
  have it from you and be no higher than you. Admins and the owner don't count for a change
  of its switches, which changes nothing for them.
- **Turning more on in a role you have from someone else** is an admin's. It would be giving
  yourself more than they did, and it would stay when "Manage roles" is taken from you, since
  only what you gave yourself goes then.
- **An edit names the version it was made on** and is refused with `conflict` when the role
  is another by now. The list of switches is sent whole, so an older one would undo what
  someone else did.
- **Taking**: also what you gave yourself, from someone level with you. Otherwise a role that
  makes its holder staff couldn't be taken back by who gave it.
- **What everyone may do** is refused to newcomers in a lockdown and before the rules are
  agreed to, as posting is. The same switch from a role isn't.
- **"Everyone may move people"** is a switch of Everyone now. The old request changes it,
  under its old audit entry. `workspaces.everyone_moves` stays until a later migration
  drops it, for a server from before this that's still running while the new one takes over.
  Such a server can't be started again on this database: going back means the backup.
- **A role's switches and others' levels** are sent to staff only, by the server.
- **The audit log** names private channels to admins and the owner, and to those who can
  read them; managing channels through a role isn't enough.
- **Losing**: being given a lower built-in role takes every custom role that turns something
  on; groups stay. Losing "Manage roles" takes every role you gave yourself. The answer to
  whoever did it names what went, so the app can say it and offer to give one back. While
  they still manage roles they keep what they gave themselves, so taking a role from them
  names those that still do the same.
- **A role's name and look** need what changing its switches needs: everyone else who holds
  it is below you, admins too. How the built-in ones look is for admins and up.
- **Names that look like a built-in role's** are refused, not only the same name.
- **Join links** are ended by their maker or someone above them, and **a held message** is
  decided on by someone above its author.
- **Handing on "Manage roles"** is for admins and the owner: given to a friend by someone
  below them, it would outlast being taken from the one who gave it. Giving it to yourself
  changes nothing, and goes when you may no longer manage roles.
- **Emoji and stickers** are removed by whoever added them, by someone above that person, and
  by whoever manages the workspace: "Add emoji and stickers" may be everyone's.
- **A mute** is lifted by whoever made it, someone level with them or above. Nobody below
  puts a shorter one in its place either.
- **Webhooks in the audit log** are entries of their channel, so a private one's name shows
  as for any entry made there. Entries from before that don't say which channel and many of
  their webhooks are gone, so they're shown to admins and the owner only, not filled in.
- **"Lift bans" lifts any ban**, the owner's too: it's what the switch says, and a ban keeps
  out someone who has no place here to be above or below.
- **100 join links a workspace** stay the limit, also when everyone may invite. Whoever
  reaches it is told; moderators and up end links of people below them.
- **A held message costs a look at its author's level** for each one listed. Not measured
  yet with a full list and 10,000 members: to do before many people
  have "Handle reports".
- **Export**: your workspaces, your role in each and your custom roles, by name.
- **A role's icon, colour and "everyone may mention it"** are kept and checked against the
  server's lists; mentioning is slice 9c. So is what a role is mentioned as, which no two
  roles in a workspace share.

**As built, slice 8** (`crates/client-core`): the app names `roles.v1` and keeps what the
server says of your standing in each workspace, also offline. Everything the app offers asks
`Standing`, as the server does; on a server from before roles it's worked out from the four
built-in ones. Changing someone's role answers which others went with it.

**As built, slice 9, the first part** (the Roles page, giving, icon and colour in the lists):

- **One role at a time**: the Settings window is too narrow for the two side by side. The
  header says where you are ("[‹] Roles / Moderator") and leads back to the list, and so do
  ⌘[ (⌘Ø on a Norwegian Mac; Alt+← on Windows and Linux), a mouse's back button and the
  page's tab. The starting points are a page like that too. ↑ ↓ go through the list, →
  opens a role and ← goes back to it; ⌘S (Ctrl+S) saves, here and on the Profile page. A
  new role's name has the keys.
- **What you changed is kept** for each role while Settings is open, not after it's closed.
  Only the differences are kept: when someone else changes the role meanwhile, yours are on
  top of theirs, and what you change while Save is under way stays to be saved.
- **New role** makes the role at once under a free name ("Helper 2"), and its name field is
  next. A starting point with more than you have yourself isn't offered.
- **Giving counts at once**, from the role ("Add people") and from Roles… in someone's menu
  in the Members panel. The same switch takes it back; there's no toast with Undo. The
  server tells those who manage roles which ones they gave (`MemberDto.given_by_you`), so a
  helper can take one back later too, from someone it made level with them. The built-in
  roles are still given from that menu, not on the page.
- **What the app offers** is decided in `yapp_client_core::role_rules`. A test lets people
  with random roles try 1,500 things and compares its answers with the server's.
- **Nobody is told when someone else's roles or a role's look change**: that would be a
  message to everyone in the workspace. The app asks again about a person when their card or
  menu opens, and about all when the Members panel or the Roles page does.
- **What went along** is said where it happened: "Kim is a member now, and no longer has
  Helper", with their roles open under it to give one back.
- **In lists** a row shows three roles and counts the rest; the profile card shows six.
  There, pressing one says what it lets them do. The server tells only staff what a role
  turns on, so others read that only staff see it. **Roles…** on the card has the same
  switches as in the Members panel, and is there for whoever may use them.
- **Try it out** shows the app as someone with only the open role, as it is on the page,
  and what everyone may. The app works it out by itself
  (`client-core/src/trying_out.rs`): your own list of workspaces with that standing and
  without private channels, which no role opens. Every request that would change
  something is refused in one place before it leaves, except reading, leaving or muting
  a call you're really in, declining one, and signing out, so something added later is
  refused too. What starts on this computer asks the same place first, before anything
  is captured, recorded or put aside: sharing your screen or a terminal, opening someone
  else's terminal (they see who watches), your camera, joining a room, a voice message,
  quick capture, sending a picture, adding a passkey, and Done in Activity. What you
  really share in a call goes on and can be stopped, but a terminal that only asks to be
  shared is turned away. Messages aren't kept to send afterwards; one you sent just
  before, still held for Undo, waits and goes when you stop. Settings step aside with
  what isn't saved (the first ones, if you try out another role from within), a line
  under the header says what's going on, and Stop or Escape brings everything back. It
  doesn't show a channel they're in and you aren't: you can't see those either.
- **Nothing waits for something else** on the page or on someone's card: each save, delete,
  give and take goes at once and has an answer of its own, said on the role it's about (and
  on the list, when it failed). The same thing pressed twice is done once. A role opened
  since stays open. When where you stand changes, the page, the card and the Members panel
  follow, and keep what isn't saved.
- **Not yet**: what a role opens (there's nothing to open before slice 7), and "why can or
  can't they?".

**As built, slice 9b** (the Run page):

- **The window is Settings' own**: a list, a field that finds things by typing, a page with a
  title, and ⌘S and ⌘F. Both windows are drawn by one piece of code (`paged.rs`), so they
  can't drift apart. Neither is ever larger than the app's window.
- **Each entry asks for what's behind it** (`running/pages.rs`), and the page before it draws
  a card. Someone with no switches has People, and Invites if everyone may invite; for them
  the page is called by the workspace's name, since there's nothing to run.
- **It begins on the page**, so Tab goes to the first thing on it and Shift+Tab to the list.
- **Where you stand can change while it's open**: the entries follow at once, a page that's
  still yours keeps what isn't saved, and one that isn't gives way to People.
- **A page inside a page** says so in the header, in both windows: "[‹] Roles / Moderator"
  here, "[‹] Developer / Dice" in Settings. The window has the header, the back keys and a
  place to scroll of its own for it; the page only says what's open and how to leave it.
- **The workspace's pages left Settings** (Roles, Apps, Webhooks, AI tools, GitHub), so
  Settings is about you, this device and the server.

- **A report is one card**: who and what, where and when, the message as a quote, then who
  reported it and why. Dismiss and Delete message are quiet buttons; Remove and Ban are
  links at the other end of the row, still one press (or Tab) away, and still ask first.
- **Finding someone**: past 8 people, People has a field for a name and a choice of role.
- **A webhook whose maker couldn't make it now**, or has left, says so, with what to do.

What the Members panel and those pages in Settings could do, and where it is now:

| Before | Now |
|---|---|
| Reports: dismiss, delete the message, remove, ban | **Reports** |
| Held for review: release, delete; the word filter | **Held** |
| Keep the peace: lockdown, who's timed out, lift | **People**, the first card |
| Time someone out: how long and why, at the top of the panel | **People**, under their row |
| A private channel's people: add, remove, leave | **People**, when opened from that channel |
| Someone's menu: message, mention, friends, roles, time out, remove, ban, block, report | **People**, on their row or its ⋯ |
| Roles for someone | **People**, under their row |
| The apps' bots | **People**, after the people |
| Leave workspace | **People**, and the workspace's menu |
| Invites: may people sign up, where it opens, copy a link, revoke | **Invites** |
| Everyone can move people; who may start temporary rooms | **Channels** |
| (new) every channel you see, each with its editor, and New channel | **Channels** |
| Custom emoji: add, delete | **Emoji** |
| Show the welcome page, for everyone | the workspace's menu and ⌘K, as before |
| Edit the welcome page | **Welcome** |
| Tone here | **Welcome** |
| Bans: lift | **Bans** |
| The log, by kind | **Log** |
| Settings › Roles, Apps, Webhooks, AI tools, GitHub | **Roles**, **Apps**, **Webhooks**, **AI tools**, **GitHub** |

And what opened the Members panel:

| From | Opens |
|---|---|
| Members over the channel, and in ⌘K | **Reports** while some wait (the red count is theirs), else **People** |
| Members in the workspace's menu | **People** |
| (new) Run … in the workspace's menu, for those who run something | the first page you have |
| Invite people: workspace menu, channel menu, ⌘K, a new message to nobody, first moves | **Invites**, or **People** for a private channel, where they're added |
| Reports in Activity | **Reports** |
| Manage app on an app's card (was "Manage in Settings") | **Apps**, on that app |
| ⌘K, by the name of a page or of what's on it | that page, with it marked |

Choices made on the way:

| What | Why | What's weak about it | Look again |
|---|---|---|---|
| Webhooks, AI tools and GitHub are entries of their own, beside those in the sketch | They were pages already, and are looked for by name | An owner has 14 entries | when one more is wanted |
| Entries come in three groups without titles | Order says enough: people, what's connected, the place itself | a title would help a screen reader | with the next walk by ear |
| Held is there for those who only edit the word filter too | the words are what holds messages | they see a page named for messages they can't review | if someone asks |
| Bans needs "Remove people", as the server's list of them does | nobody sees an entry they can't use | someone with only "Lift bans" has no list to lift them from | when the server lets them read it |
| Temporary rooms aren't on Channels | their maker runs them, and they end by themselves | someone looks for one there | if someone asks |

Slices 1–5 give moving, channel bans and mutes to every workspace. 6–9 are one feature and
should land close together: 6 and 7 without 9 can be used only through the API.

**Measured with 10,000 members** (2026-12-23, over HTTP on an Apple M5 Pro with 24 GB, a
debug build of the server, Postgres in a local container, other builds running beside it,
nobody connected; five tries each, three for the links):

| What | Median | Slowest |
|---|---|---|
| A colour, or a switch, of a role 5 people have | 26 and 40 ms | 76 and 71 ms |
| A colour, or a switch, of a role 5,000 people have | 129 and 30 ms | 377 and 36 ms |
| A colour, or a switch, of Everyone | 19 and 35 ms | 29 and 81 ms |
| "Invite people" off for Everyone, with a link each by 10,000 people | 469 ms | 515 ms |
| The whole list of members, and five of them | 281 and 8 ms | 294 and 11 ms |

A release build does better. What telling 10,000 connected apps costs isn't in here.

**What came in beside it** (23 December), held against these rules:

| Route | Asks for |
|---|---|
| `PUT …/channels/{id}/bans/{user}`, `DELETE`, `GET …/bans` | "Keep people out of a channel", on someone below; looking stays open while timed out |
| `PUT …/workspaces/{id}/tone` | "Manage the workspace": it changes how things look for everyone, as link cards do, so it needs no switch of its own |
| `GET …/channels/{id}/files-and-links` | reading the channel, no more |
| `POST …/friends/{user}/wave` | being friends; no workspace is in it |
| installing, enabling and removing official apps | "Manage apps and webhooks", as for any app |
| `POST /v1/bot/channels/{id}/readers` | a bot's approved scope and reading the channel; no role gives a bot more |

The first two are in `roles_matrix.rs` with every built-in role. Someone's menu in a text
channel asks how high they stand as it opens, if you may keep people out: a role with only
that switch had nothing to go by.

### Open: what someone set up outlives their role

**Today.** A webhook and an installed app go on when whoever made or installed them loses
the role that let them, or leaves. Both act as a bot of their own, a plain member that gets
no switch from any role, so they never do more than post, or what an admin approved. But a
webhook's address keeps working for whoever has it, and an app's token for whoever copied it.
Those who manage webhooks or apps see who made each, and can renew, disable or delete it.
Join links are different: they end with their maker's right to invite.

**Proposed**; 1 isn't built, as the server has to count. Ending them too would break things
others rely on (build results, an app everyone uses) because one person changed jobs, so
they stay, and it's said instead:

1. The answer to whoever takes the role, or removes the person, counts what they set up that
   goes on ("Kim made 2 webhooks and installed 1 app, and they still work"), with a link to
   the pages where each can be given a new address or token.
2. Those pages mark what was made by someone who couldn't make it now. ✅ for webhooks, with
   9b. An installation doesn't say who added it, so apps wait for a field from the server.

No new permission and no new table: both rows already name who made them and, since channel
bans, who was last handed the token or address (`bot_keepers`), which is whom to count. It
fits with slice 9b, which has the pages.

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
approved the same day, are designed above and built with slices 7b, 9 and 9b.

## Forks taken with the screens (2026-12-22)

| Chosen | Why | Weak spot | Look again |
|---|---|---|---|
| Buttons on a card stay with everyone who sees it; a limited app may close them too | The card was made for its readers, and #announcements needs it | An admin may expect "only Event hosts" to cover buttons without reading the line under it | An app whose buttons moderate becomes common |
| "Use app commands" needs posting too | One less surprise: closing a channel closes it for commands | A channel for commands only can't be said | Someone asks for one |
| A section holds no permission | One place says who sees a channel, and dragging is safe | Twenty channels are changed by an action, not by a rule they keep following | A community keeps repeating that action |
| Role edits are saved together, giving a role is at once | An edit can change what hundreds may do; giving is one person, with Undo | Two habits | People lose edits by leaving the page |
| Try it out works only from what you can see | It can't become a way to look into a channel | It can't show the hidden half | |
| Members see each other's roles, only staff see a role's switches | You should know who to ask; how the place is guarded is its own business | "Why can't I?" still names the role that may | |
| Starting points live in the app, not on the server | No rows to keep, and a better list needs only an app update | Two app versions may offer different ones | |

## Forks taken with the approved screens (2026-12-22)

| Chosen | Why | Weak spot | Look again |
|---|---|---|---|
| A role's colours are the eight people choose from for themselves | They're made to read well in light and dark, and have names already | A person's and a role's colour can look related | Someone mistakes one for the other |
| Icon, colour and "may be mentioned" are kept from slice 6 | One migration | The server keeps a setting that does nothing until 9c | |
| No two roles are mentioned the same way, from slice 6 | Adding the rule later would mean renaming roles people have made | "Raid team" and "Raid-team!" can't both exist, before mentions do either | |
| In `@name` a person comes before a role | Usernames were there first, and nobody should lose their mentions to a role | A role called as a member is can't be mentioned | Someone runs into it |
| Admin can't be changed at all, its look and mentions included | The page says one plain thing | Members can't be allowed to mention @admin | Asked for |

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
