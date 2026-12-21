-- Open app registration (Connect slice 1, docs/plans/2026-12-20-connect.md, ADR-0016's
-- 2026-12-20 amendment): every account may register apps, private until shared, which
-- their developer can pause; the operator can bar a developer.

-- Shared: admins of any workspace may find and install it. Private (the default): only
-- its developer, into workspaces they own or run, and instance admins. Apps registered
-- before this were visible to every workspace's managers, so they stay shared (added
-- with `true`, then the default flipped, so no row is rewritten twice).
ALTER TABLE apps ADD COLUMN shared boolean NOT NULL DEFAULT true;
ALTER TABLE apps ALTER COLUMN shared SET DEFAULT false;

-- Set by the developer: every installation behaves as disabled until they resume it.
-- Apart from `killed_at`, which only an instance admin sets and lifts.
ALTER TABLE apps ADD COLUMN paused_at timestamptz;

-- `yapp-server admin bar-developer`: this account's apps were killed, and it can't
-- register more.
ALTER TABLE users ADD COLUMN apps_barred_at timestamptz;

-- What a developer did that counts against a limit over a rolling window: registering
-- (a day), uploading a version (a day) and pausing or resuming an app (an hour, per
-- app). Kept apart from `apps` and `app_versions`, so deleting an app doesn't give its
-- registration or uploads back. Rows older than the longest window are deleted as new
-- ones come in. `app_id` isn't a foreign key for the same reason.
CREATE TABLE app_developer_actions (
    developer_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    action       text NOT NULL CHECK (action IN ('register', 'upload', 'pause')),
    app_id       uuid,
    at           timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX app_developer_actions_by_developer
    ON app_developer_actions (developer_id, action, at);

-- Pausing and resuming are audited in every workspace that has the app: the list from
-- 0055_webhooks.sql, plus the two.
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
    'app_paused', 'app_resumed'));
