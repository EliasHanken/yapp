-- Channels in sections (docs/plans/2026-12-22-channel-sections.md): a workspace's named
-- groups of channels, in an order its admins choose. A section's id is what later rules
-- about who sees its channels can hang on (roles, slice 7); it carries none yet.
CREATE TABLE channel_sections (
    id           uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    name         text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 40),
    position     integer NOT NULL,
    created_at   timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX channel_sections_workspace ON channel_sections (workspace_id, position);

-- Where a channel was put: its section (NULL: none) and its place there. A channel nobody
-- moved has no row: it's in no section, after those that have one, in the order they were
-- made. Apart from `channels`, whose rows every message writes to.
CREATE TABLE channel_places (
    channel_id uuid PRIMARY KEY REFERENCES channels (id) ON DELETE CASCADE,
    section_id uuid REFERENCES channel_sections (id) ON DELETE SET NULL,
    position   integer NOT NULL
);
CREATE INDEX channel_places_section ON channel_places (section_id);

-- Sections and moving a channel between them are audited: the list from
-- 0080_channel_access.sql, plus four.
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
    'event_settings_changed', 'event_changed', 'event_cancelled',
    'channel_access_changed', 'channel_closed',
    'section_created', 'section_renamed', 'section_deleted', 'channel_moved'));
