-- Hosting voice (voice.host.v1, T84): who may move people between voice rooms, and
-- people muted for everyone.

-- Every member may move people, not only moderators and up. Off, also for workspaces
-- made before this; the Friends and Gaming templates turn it on.
ALTER TABLE workspaces ADD COLUMN everyone_moves boolean NOT NULL DEFAULT false;

-- Someone whose microphone stays off in the workspace's voice rooms until then. Not tied
-- to the membership: leaving and coming back doesn't lift it. The sweeper removes those
-- that ended.
CREATE TABLE voice_mutes (
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    user_id      uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    until        timestamptz NOT NULL,
    by_user      uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, user_id)
);

-- A move is about two rooms: channel_id is the one they left, this the one they went to.
-- Shown only to those who can read both.
ALTER TABLE audit_log ADD COLUMN to_channel_id uuid;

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
    'voice_settings_changed'));
