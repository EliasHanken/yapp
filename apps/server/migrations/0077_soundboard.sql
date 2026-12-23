-- The soundboard (docs/plans/2026-12-22-soundboard.md, slice 1): short sounds that belong
-- to a workspace and that anyone who may speak in one of its voice rooms can play there.
--
-- Before merging: whatever is in first (roles, passkeys) may take this number, and audit
-- actions of its own. The list below must then hold those too, or they can't be recorded
-- any more.

-- Whether sounds can be played in a workspace's voice rooms; its owner or an admin changes
-- it. Off, except in new workspaces from the templates that say otherwise.
ALTER TABLE workspaces ADD COLUMN soundboard boolean NOT NULL DEFAULT false;

-- The bytes are in object storage under the sound's id: one mono Ogg Opus stream, whose
-- length the server read from it. Who played what is never stored.
CREATE TABLE sounds (
    id           uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    name         text NOT NULL,
    -- One standard emoji, if it has one.
    emoji        text,
    size         bigint NOT NULL CHECK (size > 0),
    duration_ms  integer NOT NULL CHECK (duration_ms BETWEEN 1 AND 5000),
    created_by   uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX sounds_by_workspace ON sounds (workspace_id, created_at);

-- Adding, renaming and removing one and the switch are audited: the list from
-- 0075_channel_bans.sql, plus four.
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
    'sound_added', 'sound_renamed', 'sound_removed', 'soundboard_changed'));
