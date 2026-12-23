-- Custom roles (docs/plans/2026-12-22-roles-and-permissions.md, T105): a role is a name and
-- a list of switches (yapp_domain::Switch), and only ever turns things on.

-- What a membership's own role stays: owner, admin, moderator or member. The built-in
-- roles have rows here besides, so that what a moderator and everyone may do can be
-- changed, and so a channel can list them. The owner's needs none.
CREATE TABLE workspace_roles (
    id           uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    builtin      text CHECK (builtin IN ('everyone', 'moderator', 'admin')),
    name         text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 32),
    -- What it's mentioned as ("raid-team"), worked out by the domain from its name; none for
    -- a name without letters or digits. Mentioning itself comes later (roles slice 9c).
    handle       text CHECK (handle <> ''),
    -- Whether everyone may mention it, or only those who manage roles.
    mentionable  boolean NOT NULL DEFAULT false,
    -- Short names from lists the domain keeps (RoleIcon, ProfileColour).
    icon         text NOT NULL DEFAULT 'people',
    colour       text,
    -- One this build doesn't know turns nothing on. An admin's are fixed in the domain, so
    -- theirs stay empty here.
    switches     text[] NOT NULL DEFAULT '{}',
    -- Whether a switch makes its holders staff, worked out by the domain on every write.
    staff        boolean NOT NULL DEFAULT false,
    -- The membership roles that hold it without a row in member_roles: none for a custom
    -- role.
    held_by      text[] NOT NULL DEFAULT '{}',
    -- Goes up with every change, so nobody saves over what they haven't seen.
    version      integer NOT NULL DEFAULT 1,
    created_at   timestamptz NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, id),
    CHECK ((builtin IS NULL) = (held_by = '{}')),
    -- Were everyone staff, nobody could act on anybody.
    CHECK (builtin IS DISTINCT FROM 'everyone' OR NOT staff)
);
CREATE UNIQUE INDEX workspace_roles_name ON workspace_roles (workspace_id, lower(name));
CREATE UNIQUE INDEX workspace_roles_handle ON workspace_roles (workspace_id, handle);
CREATE UNIQUE INDEX workspace_roles_builtin ON workspace_roles (workspace_id, builtin)
    WHERE builtin IS NOT NULL;

-- Who holds a custom role. It goes with the membership, so leaving drops every role, and
-- both keys carry the workspace, so a role can't cross into another.
CREATE TABLE member_roles (
    workspace_id uuid NOT NULL,
    user_id      uuid NOT NULL,
    role_id      uuid NOT NULL,
    given_by     uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, role_id),
    FOREIGN KEY (workspace_id, user_id)
        REFERENCES memberships (workspace_id, user_id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, role_id)
        REFERENCES workspace_roles (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX member_roles_role ON member_roles (role_id);

-- Every workspace gets the built-in roles with what they do today, so nothing changes until
-- someone changes a role. "Everyone may move people" (0067) becomes a switch of Everyone.
INSERT INTO workspace_roles
    (id, workspace_id, builtin, name, handle, icon, switches, staff, held_by)
SELECT gen_random_uuid(), w.id, r.builtin, r.name, r.builtin, r.icon,
       CASE WHEN r.builtin = 'everyone' AND w.everyone_moves
            THEN '{move_people}'::text[] ELSE r.switches END,
       r.staff, r.held_by
FROM workspaces w CROSS JOIN (VALUES
    ('everyone', 'Everyone', 'people', '{}'::text[], false,
     '{member,moderator,admin,owner}'::text[]),
    ('moderator', 'Moderator', 'person_check',
     '{host_rooms,move_people,disconnect_people,mute_people,delete_messages,slow_down,'
     'handle_reports,read_audit_log,time_out,keep_out,remove_people}'::text[], true,
     '{moderator,admin,owner}'::text[]),
    ('admin', 'Admin', 'shield', '{}'::text[], true, '{admin,owner}'::text[])
) AS r (builtin, name, icon, switches, staff, held_by);

-- One place says it now: workspaces.everyone_moves isn't written any more. It stays for the
-- server from before this, which may still be running while this one takes over. That one
-- doesn't start again on a database with a migration it doesn't know: going back to it
-- means restoring the backup made before the update.

-- What's done with roles is audited: the list from 0075_channel_bans.sql, plus five.
ALTER TABLE audit_log DROP CONSTRAINT audit_log_action_check;
ALTER TABLE audit_log ADD CONSTRAINT audit_log_action_check CHECK (action IN (
    'member_removed', 'member_banned', 'member_unbanned', 'role_changed', 'message_deleted',
    'invite_created', 'invite_revoked', 'emoji_added', 'emoji_removed', 'sticker_added',
    'sticker_removed', 'app_installed', 'app_upgraded', 'app_upgrade_requested',
    'app_upgrade_approved', 'app_disabled', 'app_enabled', 'app_token_rotated',
    'app_uninstalled', 'app_killed', 'app_unkilled', 'report_resolved',
    'timed_out', 'timeout_lifted', 'slow_mode_changed', 'lockdown_started',
    'lockdown_lifted', 'word_filter_changed', 'message_held', 'message_released',
    'welcome_changed', 'webhook_created', 'webhook_regenerated', 'webhook_deleted',
    'app_paused', 'app_resumed',
    'ai_tools_enabled', 'ai_tools_disabled', 'ai_token_created', 'ai_token_revoked',
    'voice_moved', 'voice_disconnected', 'voice_muted', 'voice_unmuted',
    'voice_settings_changed',
    'room_settings_changed', 'room_ended',
    'link_cards_enabled', 'link_cards_disabled', 'link_cards_hidden',
    'channel_ban_added', 'channel_ban_lifted',
    'role_created', 'role_edited', 'role_deleted', 'role_given', 'role_taken'));
