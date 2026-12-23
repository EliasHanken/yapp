-- People kept out of one channel (docs/plans/2026-12-22-roles-and-permissions.md, slice 5).
-- It outlives their membership, so leaving and rejoining the workspace changes nothing.
-- A direct conversation never has one.
CREATE TABLE channel_bans (
    channel_id uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    banned_by  uuid REFERENCES users (id) ON DELETE SET NULL,
    reason     text NOT NULL DEFAULT '' CHECK (char_length(reason) <= 200),
    created_at timestamptz NOT NULL DEFAULT now(),
    -- When it ends by itself; none if it lasts until lifted.
    until      timestamptz,
    PRIMARY KEY (channel_id, user_id)
);
CREATE INDEX channel_bans_user ON channel_bans (user_id);
CREATE INDEX channel_bans_until ON channel_bans (until) WHERE until IS NOT NULL;

-- What a bot reads, someone gets: whoever was handed its token, and its app's developer,
-- whose server is told of what happens. A webhook speaks for whoever was handed its
-- address. So a bot is kept out of what any of them is kept out of (`bot_keepers`), also
-- when that comes later. Handed over since they were made: the audit log knows. Nobody
-- holds an official app's token, so nobody's ban is its bot's.
ALTER TABLE app_installations
    ADD COLUMN token_holder uuid REFERENCES users (id) ON DELETE SET NULL;
ALTER TABLE webhooks
    ADD COLUMN secrets_holder uuid REFERENCES users (id) ON DELETE SET NULL;
UPDATE app_installations i SET token_holder = COALESCE(
    (SELECT l.actor_id FROM audit_log l
     WHERE l.action = 'app_token_rotated' AND l.target_user_id = i.bot_id
     ORDER BY l.id DESC LIMIT 1),
    i.installed_by)
WHERE NOT EXISTS (SELECT 1 FROM apps a WHERE a.id = i.app_id AND a.official);
UPDATE webhooks w SET secrets_holder = COALESCE(
    (SELECT l.actor_id FROM audit_log l
     WHERE l.action = 'webhook_regenerated' AND l.target_user_id = w.bot_id
     ORDER BY l.id DESC LIMIT 1),
    w.created_by);
CREATE VIEW bot_keepers AS
    SELECT i.bot_id, i.token_holder AS user_id FROM app_installations i
    UNION ALL
    SELECT i.bot_id, a.developer_id FROM app_installations i JOIN apps a ON a.id = i.app_id
    UNION ALL
    SELECT w.bot_id, w.secrets_holder FROM webhooks w;

-- Both changes are audited: the list from 0070_link_cards.sql, plus two.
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
    'channel_ban_added', 'channel_ban_lifted'));
