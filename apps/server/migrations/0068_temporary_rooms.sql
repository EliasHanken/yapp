-- Temporary voice rooms (docs/plans/2026-12-22-temporary-rooms.md): a voice channel with a
-- row here ends once nobody has been in it for a few minutes. Ending it deletes the
-- channel, and this row and everything written there with it.
CREATE TABLE temporary_rooms (
    channel_id   uuid PRIMARY KEY REFERENCES channels (id) ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    made_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    made_at      timestamptz NOT NULL DEFAULT now()
);
-- One at a time each, in a workspace.
CREATE UNIQUE INDEX temporary_rooms_one_each ON temporary_rooms (workspace_id, made_by);

-- Any member names a room, so a name that's refused would tell them what private channels
-- and rooms there are: rooms may be called anything, and only channels that stay have
-- their name to themselves.
ALTER TABLE channels
    ADD COLUMN is_room boolean NOT NULL DEFAULT false,
    DROP CONSTRAINT channels_workspace_id_name_key;
CREATE UNIQUE INDEX channels_name ON channels (workspace_id, name) WHERE NOT is_room;
-- What the constraint's index did besides: finding a workspace's channels, rooms too.
CREATE INDEX channels_workspace ON channels (workspace_id, name);

-- Who may make one, and how many may be open at once.
ALTER TABLE workspaces
    ADD COLUMN room_makers text NOT NULL DEFAULT 'everyone'
        CHECK (room_makers IN ('everyone', 'moderators', 'nobody')),
    ADD COLUMN max_open_rooms integer NOT NULL DEFAULT 10
        CHECK (max_open_rooms BETWEEN 1 AND 50);

-- The choice, and ending someone else's room, are audited: the list from
-- 0067_voice_host.sql, plus two.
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
    'room_settings_changed', 'room_ended'));

-- Ending a room deletes its messages, files and events for apps. Without these, each
-- message would read every reminder there is, and the room every file and event.
CREATE INDEX message_reminders_message ON message_reminders (message_id);
CREATE INDEX attachments_channel ON attachments (channel_id);
CREATE INDEX app_events_channel ON app_events (channel_id) WHERE channel_id IS NOT NULL;

-- Stored files whose rows are deleted, until they are too (`attachments::delete_unlisted`):
-- written with the rows' end, so a restart in between leaves none behind.
CREATE TABLE unlisted_files (
    id uuid PRIMARY KEY
);
