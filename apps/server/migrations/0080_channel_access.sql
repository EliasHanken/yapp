-- Who can see and use a channel, per role (docs/plans/2026-12-22-roles-and-permissions.md,
-- slice 7). Nothing changes for the channels there are: a public one is seen by everyone in
-- its workspace, a private one by those added to it, and nothing is limited.
ALTER TABLE channels
    ADD UNIQUE (workspace_id, id),
    -- The uses (yapp_domain::ChannelUse) only the roles listed below may make of it, the
    -- owner and admins aside. Apart from the roles, so that one whose last role is deleted
    -- stays limited instead of opening to everyone.
    ADD COLUMN limited text[] NOT NULL DEFAULT '{}',
    -- Goes up with every change here, so nobody saves over what they haven't seen.
    ADD COLUMN access_version integer NOT NULL DEFAULT 1,
    -- last_seq and last_rev when everyone stopped seeing it. While both are the same it may
    -- be opened again; what was written behind a closed door stays there.
    ADD COLUMN closed_at_seq bigint,
    ADD COLUMN closed_at_rev bigint;

-- A role that sees a private channel, or is listed for a use of it. Both keys carry the
-- workspace, so a role can't open a channel of another one.
CREATE TABLE channel_roles (
    workspace_id uuid NOT NULL,
    channel_id   uuid NOT NULL,
    role_id      uuid NOT NULL,
    use          text NOT NULL
        CHECK (use IN ('see', 'post', 'commands', 'join', 'speak', 'share', 'camera')),
    PRIMARY KEY (channel_id, use, role_id),
    FOREIGN KEY (workspace_id, channel_id)
        REFERENCES channels (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, role_id)
        REFERENCES workspace_roles (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX channel_roles_role ON channel_roles (role_id);

-- Changing it is audited, closing a channel under its own name: the list from
-- 0079_channel_sections.sql, plus two.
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
    'role_created', 'role_edited', 'role_deleted', 'role_given', 'role_taken',
    'section_created', 'section_renamed', 'section_deleted', 'channel_moved',
    'channel_access_changed', 'channel_closed'));
