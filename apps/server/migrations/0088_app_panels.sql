-- App panels (`panels.v1`, docs/plans/2026-12-23-app-panels.md): a page a bot keeps in a
-- channel, where a person put it.

CREATE TABLE app_panels (
    installation_id uuid NOT NULL REFERENCES app_installations (id) ON DELETE CASCADE,
    -- The panel's id in the app's manifest.
    panel_id        text NOT NULL,
    channel_id      uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    -- NULL: their account is gone.
    added_by        uuid REFERENCES users (id) ON DELETE SET NULL,
    added_at        timestamptz NOT NULL DEFAULT now(),
    -- Only `added_by` sees its page.
    trying          boolean NOT NULL DEFAULT false,
    -- NULL: the bot has sent nothing yet, or took it back.
    content         jsonb,
    -- SHA-256 of the content as it was sent, to know the same page again.
    content_hash    bytea,
    -- The time in milliseconds, or one more than before: none comes back when the panel is
    -- cleared or added again, and it says nothing of other panels.
    rev             bigint NOT NULL
        DEFAULT (extract(epoch FROM clock_timestamp()) * 1000)::bigint,
    -- For how many seconds the bot says its page holds.
    fresh_for_s     integer,
    changed_at      timestamptz,
    -- When the bot last sent it, changed or not, to ten seconds.
    sent_at         timestamptz,
    PRIMARY KEY (installation_id, panel_id, channel_id)
);
CREATE INDEX app_panels_by_channel ON app_panels (channel_id, added_at);
-- Asked when an account is deleted.
CREATE INDEX app_panels_by_added_by ON app_panels (added_by);

-- When the server last heard from the installation's bot, to a minute.
ALTER TABLE app_installations ADD COLUMN heard_at timestamptz;

-- The press was on a panel: its answer may take the person to a message.
ALTER TABLE app_interactions ADD COLUMN from_panel boolean NOT NULL DEFAULT false;
-- Someone was trying that panel: its answer is for them alone.
ALTER TABLE app_interactions ADD COLUMN from_trial boolean NOT NULL DEFAULT false;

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
    'section_created', 'section_renamed', 'section_deleted', 'channel_moved',
    'look_changed', 'look_removed', 'look_allowed', 'workspace_renamed', 'name_removed',
    'sound_added', 'sound_renamed', 'sound_removed', 'soundboard_changed',
    'panel_added', 'panel_shown', 'panel_removed'));
