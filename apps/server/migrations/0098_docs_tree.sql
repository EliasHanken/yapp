-- Docs in a tree (docs/plans/2026-12-27-docs.md, slice 2): a page may hold others, and so does
-- a folder, which has no text. The docs there are stand at the top, as pages.
ALTER TABLE workspace_docs
    ADD UNIQUE (workspace_id, id),
    ADD COLUMN kind text NOT NULL DEFAULT 'page' CHECK (kind IN ('page', 'folder')),
    ADD COLUMN parent_id uuid CHECK (parent_id <> id),
    -- With the workspace, so nothing stands in another one's doc. Without a cascade: what's in
    -- a doc that is deleted is deleted by name, or moved.
    ADD FOREIGN KEY (workspace_id, parent_id) REFERENCES workspace_docs (workspace_id, id);
CREATE INDEX workspace_docs_parent ON workspace_docs (parent_id) WHERE parent_id IS NOT NULL;

-- The bin. A deleted doc is kept for 30 days, and nobody sees it anywhere but there. It keeps its
-- place and its access.
ALTER TABLE workspace_docs
    ADD COLUMN deleted_at timestamptz,
    ADD COLUMN deleted_by uuid REFERENCES users (id) ON DELETE SET NULL,
    -- What's deleted in one go is restored in one go: the outermost of it, or itself.
    ADD COLUMN deleted_with uuid,
    ADD CHECK ((deleted_at IS NULL) = (deleted_with IS NULL));
CREATE INDEX workspace_docs_deleted ON workspace_docs (deleted_at) WHERE deleted_at IS NOT NULL;
CREATE INDEX workspace_docs_deleted_by ON workspace_docs (deleted_by)
    WHERE deleted_by IS NOT NULL;

-- The list from 0097_workspace_docs.sql, plus one.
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
    'doc_added', 'doc_changed', 'doc_deleted', 'doc_moved'));
