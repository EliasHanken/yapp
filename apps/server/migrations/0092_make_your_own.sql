-- Make your own (docs/plans/2026-12-23-app-panels.md, section 7): apps the server makes for
-- someone, and the codes that link the computers running them.

-- The server wrote its manifest, for its developer.
ALTER TABLE apps ADD COLUMN made boolean NOT NULL DEFAULT false;

-- A code that waits to be used: one for each installation, gone once it is.
CREATE TABLE app_link_codes (
    installation_id uuid PRIMARY KEY REFERENCES app_installations (id) ON DELETE CASCADE,
    -- Keyed, as the code is short: a copy of the database can't be tried against them all.
    code_hash       bytea NOT NULL UNIQUE,
    runs_out_at     timestamptz NOT NULL
);

-- The computer that has the bot's token by such a code, until someone gets another token.
CREATE TABLE app_linked_computers (
    installation_id uuid PRIMARY KEY REFERENCES app_installations (id) ON DELETE CASCADE,
    -- What it calls itself, for the app's maker alone: it often holds a person's name.
    computer        text NOT NULL CHECK (char_length(computer) BETWEEN 1 AND 40),
    linked_at       timestamptz NOT NULL
);

ALTER TABLE app_developer_actions DROP CONSTRAINT app_developer_actions_action_check;
ALTER TABLE app_developer_actions ADD CONSTRAINT app_developer_actions_action_check
    CHECK (action IN ('register', 'upload', 'pause', 'link_code'));

ALTER TABLE audit_log DROP CONSTRAINT audit_log_action_check;
ALTER TABLE audit_log ADD CONSTRAINT audit_log_action_check CHECK (action IN (
    'member_removed', 'member_banned', 'member_unbanned', 'role_changed', 'message_deleted',
    'invite_created', 'invite_revoked', 'emoji_added', 'emoji_removed', 'sticker_added',
    'sticker_removed', 'app_installed', 'app_upgraded', 'app_upgrade_requested',
    'app_upgrade_approved', 'app_disabled', 'app_enabled', 'app_token_rotated', 'app_linked',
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
    'section_created', 'section_renamed', 'section_deleted', 'channel_moved',
    'look_changed', 'look_removed', 'look_allowed', 'workspace_renamed', 'name_removed',
    'sound_added', 'sound_renamed', 'sound_removed', 'soundboard_changed',
    'panel_added', 'panel_shown', 'panel_removed'));
