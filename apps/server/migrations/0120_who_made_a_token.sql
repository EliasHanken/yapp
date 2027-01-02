-- Who made a bot's token, on the token itself: a recovery code and the operator's reset end what
-- somebody made, and nobody else's.
ALTER TABLE bot_tokens
    ADD COLUMN made_by uuid REFERENCES users (id) ON DELETE SET NULL;
CREATE INDEX bot_tokens_made_by ON bot_tokens (made_by) WHERE made_by IS NOT NULL;
-- For tokens there are: whoever holds it, or replaced it last as the audit log has it, or installed
-- the app. With none of them it stays unknown, and nothing ends it but a new one. No person made
-- an official app's.
UPDATE bot_tokens t SET made_by = COALESCE(
    i.token_holder,
    (SELECT l.actor_id FROM audit_log l
     WHERE l.action IN ('app_token_rotated', 'app_linked') AND l.target_user_id = i.bot_id
       AND l.workspace_id = i.workspace_id
     ORDER BY l.id DESC LIMIT 1),
    i.installed_by)
FROM app_installations i JOIN apps a ON a.id = i.app_id
WHERE i.id = t.installation_id AND NOT a.official;

-- A webhook whose address was ended has none until it gets a new one. Since when it has this one,
-- and whose it is, are filled in as above.
ALTER TABLE webhooks ALTER COLUMN token_hash DROP NOT NULL;
ALTER TABLE webhooks ADD COLUMN address_at timestamptz;
UPDATE webhooks w SET address_at = COALESCE(
    (SELECT max(l.created_at) FROM audit_log l
     WHERE l.action = 'webhook_regenerated' AND l.target_user_id = w.bot_id
       AND l.workspace_id = w.workspace_id),
    w.created_at);
ALTER TABLE webhooks ALTER COLUMN address_at SET DEFAULT now(),
    ALTER COLUMN address_at SET NOT NULL;
UPDATE webhooks w SET secrets_holder = COALESCE(
    (SELECT l.actor_id FROM audit_log l
     WHERE l.action = 'webhook_regenerated' AND l.target_user_id = w.bot_id
       AND l.workspace_id = w.workspace_id
     ORDER BY l.id DESC LIMIT 1),
    w.created_by)
WHERE w.secrets_holder IS NULL;
CREATE INDEX webhooks_secrets_holder ON webhooks (secrets_holder) WHERE secrets_holder IS NOT NULL;

-- The list from 0117_bots_that_speak.sql, plus two.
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
    'panel_added', 'panel_shown', 'panel_removed',
    'games_enabled', 'games_disabled',
    'panel_lines_opened', 'panel_lines_closed',
    'doc_added', 'doc_changed', 'doc_deleted', 'doc_moved',
    'doc_access_changed', 'doc_restored',
    'agent_added', 'agent_let_in', 'agent_taken_out',
    'channel_repository_changed', 'doc_comment_deleted',
    'app_voice_allowed', 'app_voice_stopped',
    'app_token_ended', 'webhook_ended'));
