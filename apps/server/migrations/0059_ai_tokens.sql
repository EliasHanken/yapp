-- Personal AI tokens and a workspace's AI tools switch (ADR-0020, Connect slice 6,
-- docs/plans/2026-12-20-connect.md part 3).

-- Whether members may let their own AI tools read this workspace. Off until an owner or
-- admin turns it on; turning it off revokes every token for it.
ALTER TABLE workspaces ADD COLUMN ai_tools_enabled boolean NOT NULL DEFAULT false;

-- A token one person made for their AI tool: one workspace, read-only, ending within
-- 90 days. Only its SHA-256 is kept (like sessions and bot tokens), and it's found by it.
CREATE TABLE access_tokens (
    id                uuid PRIMARY KEY,
    user_id           uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    workspace_id      uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    -- The display-name rule, at most 40 characters (checked by the server too).
    name              text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 40),
    -- Read scopes only: no other name can be stored. `channels:read` always.
    scopes            text[] NOT NULL CHECK (
        scopes <@ ARRAY['channels:read', 'messages:read', 'members:read']::text[]
        AND 'channels:read' = ANY (scopes)
    ),
    -- Private channels the person is in are read only when they ticked it.
    private_channels  boolean NOT NULL DEFAULT false,
    token_hash        bytea NOT NULL UNIQUE,
    created_at        timestamptz NOT NULL DEFAULT now(),
    -- There's no token that never ends.
    expires_at        timestamptz NOT NULL,
    last_used_at      timestamptz,
    revoked_at        timestamptz,
    CHECK (expires_at > created_at AND expires_at <= created_at + interval '90 days')
);
-- A person's live tokens (the list, the five-per-workspace cap, revoking them all).
CREATE INDEX access_tokens_live_by_user ON access_tokens (user_id, workspace_id)
    WHERE revoked_at IS NULL;
-- A workspace's live tokens (the managers' list, the switch going off).
CREATE INDEX access_tokens_live_by_workspace ON access_tokens (workspace_id)
    WHERE revoked_at IS NULL;

-- The switch and tokens are audited: the list from 0055_webhooks.sql, plus four.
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
    'ai_tools_enabled', 'ai_tools_disabled', 'ai_token_created', 'ai_token_revoked'));
