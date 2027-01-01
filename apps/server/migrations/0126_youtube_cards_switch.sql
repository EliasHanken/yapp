-- A switch of its own for cards for links to YouTube (#597): on where GitHub's are on, so
-- nobody who turned cards off gets some all the same.
ALTER TABLE workspaces ADD COLUMN youtube_cards boolean NOT NULL DEFAULT true;
UPDATE workspaces SET youtube_cards = false WHERE NOT link_cards;

-- It's turned on or off. The list from 0117_bots_that_speak.sql, plus two, and the one that
-- 0123_asks.sql (#1190) adds, so that it isn't lost here.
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
    'youtube_cards_enabled', 'youtube_cards_disabled',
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
    'channel_repository_changed',
    'doc_comment_deleted',
    'app_voice_allowed', 'app_voice_stopped',
    'ask_answered'));
