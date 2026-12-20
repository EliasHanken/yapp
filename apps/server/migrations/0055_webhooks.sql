-- Incoming webhooks (docs/plans/2026-12-19-webhooks.md): a secret URL that posts into
-- one channel as the webhook's own bot.

CREATE TABLE webhooks (
    id            uuid PRIMARY KEY,
    workspace_id  uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    -- Where it posts. A channel that goes takes its webhooks with it.
    channel_id    uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    -- Its bot, whose display name is the webhook's name. The user stays when the webhook
    -- is deleted, so its messages keep an author.
    bot_id        uuid NOT NULL UNIQUE REFERENCES users (id),
    -- The URL's token, only as its SHA-256 (like sessions and bot tokens).
    token_hash    bytea NOT NULL UNIQUE,
    -- The GitHub secret, sealed under the server's key file (`webhook:<id>` as associated
    -- data): checking GitHub's signature needs the secret itself.
    secret_ct     bytea NOT NULL,
    secret_nonce  bytea NOT NULL,
    created_by    uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at    timestamptz NOT NULL DEFAULT now(),
    last_used_at  timestamptz
);
CREATE INDEX webhooks_by_workspace ON webhooks (workspace_id, created_at);
CREATE INDEX webhooks_by_channel ON webhooks (channel_id);

-- Making, renewing and deleting one is audited: the list from 0052_welcome.sql, plus
-- the three webhook actions.
ALTER TABLE audit_log DROP CONSTRAINT audit_log_action_check;
ALTER TABLE audit_log ADD CONSTRAINT audit_log_action_check CHECK (action IN (
    'member_removed', 'member_banned', 'member_unbanned', 'role_changed', 'message_deleted',
    'invite_created', 'invite_revoked', 'emoji_added', 'emoji_removed', 'sticker_added',
    'sticker_removed', 'app_installed', 'app_upgraded', 'app_upgrade_requested',
    'app_upgrade_approved', 'app_disabled', 'app_enabled', 'app_token_rotated',
    'app_uninstalled', 'app_killed', 'app_unkilled', 'report_resolved',
    'timed_out', 'timeout_lifted', 'slow_mode_changed', 'lockdown_started',
    'lockdown_lifted', 'word_filter_changed', 'message_held', 'message_released',
    'welcome_changed', 'webhook_created', 'webhook_regenerated', 'webhook_deleted'));
