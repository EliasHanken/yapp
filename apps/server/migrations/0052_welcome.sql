-- Beta slice 6: templates and the welcome page (docs/plans/2026-12-18-beta-slice6.md).

-- What the workspace is, in a few lines, and its rules: plain text, never formatted.
-- `yapp_domain::welcome` bounds both and refuses hidden characters; these are the
-- backstop.
ALTER TABLE workspaces ADD COLUMN description text NOT NULL DEFAULT ''
    CHECK (char_length(description) <= 500);
ALTER TABLE workspaces ADD COLUMN rules text NOT NULL DEFAULT ''
    CHECK (char_length(rules) <= 4000);
-- Each change to the rules is a new version; 0 is "never had rules".
ALTER TABLE workspaces ADD COLUMN rules_version integer NOT NULL DEFAULT 0
    CHECK (rules_version >= 0);
ALTER TABLE workspaces ADD COLUMN rules_changed_at timestamptz;

-- The version of the rules each member agreed to; 0 is none. Leaving deletes the
-- membership, so someone who comes back agrees again.
ALTER TABLE memberships ADD COLUMN rules_accepted_version integer NOT NULL DEFAULT 0
    CHECK (rules_accepted_version >= 0);

-- Up to five channels the welcome page suggests, in order. Only public channels are
-- shown (checked on save and again on read), so a private channel's name never reaches
-- a newcomer.
CREATE TABLE welcome_channels (
    channel_id   uuid PRIMARY KEY REFERENCES channels (id) ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    position     smallint NOT NULL CHECK (position BETWEEN 0 AND 4),
    UNIQUE (workspace_id, position)
);

-- The audit log records changes to the welcome page: the list from
-- 0048_keep_the_peace.sql, plus 'welcome_changed'.
ALTER TABLE audit_log DROP CONSTRAINT audit_log_action_check;
ALTER TABLE audit_log ADD CONSTRAINT audit_log_action_check CHECK (action IN (
    'member_removed', 'member_banned', 'member_unbanned', 'role_changed', 'message_deleted',
    'invite_created', 'invite_revoked', 'emoji_added', 'emoji_removed', 'sticker_added',
    'sticker_removed', 'app_installed', 'app_upgraded', 'app_upgrade_requested',
    'app_upgrade_approved', 'app_disabled', 'app_enabled', 'app_token_rotated',
    'app_uninstalled', 'app_killed', 'app_unkilled', 'report_resolved',
    'timed_out', 'timeout_lifted', 'slow_mode_changed', 'lockdown_started',
    'lockdown_lifted', 'word_filter_changed', 'message_held', 'message_released',
    'welcome_changed'));
