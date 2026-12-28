-- Who sees and who changes a doc (docs/plans/2026-12-27-docs.md, slice 3). Nothing changes for
-- the docs there are: everyone in the workspace sees them, and those who may change its
-- settings change them.
ALTER TABLE workspace_docs
    -- Only those named below see it, of those who see what it's in; the owner and admins
    -- always do. Apart from the names, so that one whose last role is deleted stays closed.
    ADD COLUMN seen_by_some boolean NOT NULL DEFAULT false,
    -- Who changes it, of those who see it (yapp_domain::DocChangers). NULL: as what it's in.
    ADD COLUMN changers text CHECK (changers IN ('managers', 'everyone', 'some')),
    -- Goes up with every change here, so nobody saves over what they haven't seen.
    ADD COLUMN access_version integer NOT NULL DEFAULT 1;

-- A role or a person named on a doc. The keys carry the workspace, so neither can come from
-- another one, and whoever leaves is named nowhere any more.
CREATE TABLE workspace_doc_access (
    workspace_id uuid NOT NULL,
    doc_id       uuid NOT NULL,
    what         text NOT NULL CHECK (what IN ('see', 'change')),
    role_id      uuid,
    user_id      uuid,
    CHECK (num_nonnulls(role_id, user_id) = 1),
    UNIQUE NULLS NOT DISTINCT (doc_id, what, role_id, user_id),
    FOREIGN KEY (workspace_id, doc_id)
        REFERENCES workspace_docs (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, role_id)
        REFERENCES workspace_roles (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, user_id)
        REFERENCES memberships (workspace_id, user_id) ON DELETE CASCADE
);
CREATE INDEX workspace_doc_access_workspace ON workspace_doc_access (workspace_id);
CREATE INDEX workspace_doc_access_role ON workspace_doc_access (role_id) WHERE role_id IS NOT NULL;
CREATE INDEX workspace_doc_access_user ON workspace_doc_access (user_id) WHERE user_id IS NOT NULL;

-- The doc an entry is about: whoever doesn't see the doc doesn't read the entry, admins and the
-- owner aside. Taken off when a doc that everyone saw is deleted for good, so its entries stay for
-- all who read the log.
ALTER TABLE audit_log ADD COLUMN doc_id uuid;
CREATE INDEX audit_log_doc ON audit_log (doc_id) WHERE doc_id IS NOT NULL;

-- The list from 0098_docs_tree.sql, plus two.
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
    'doc_access_changed', 'doc_restored'));
