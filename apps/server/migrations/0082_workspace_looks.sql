-- How a workspace looks (docs/plans/2026-12-23-community-look.md): its icon and banner.
-- A picture someone sent for one. It's kept while a look below shows it, and for an hour
-- from when it was sent.
CREATE TABLE look_pictures (
    id           uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    place        text NOT NULL CHECK (place IN ('icon', 'banner')),
    content_type text NOT NULL,
    size         bigint NOT NULL CHECK (size > 0),
    sent_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX look_pictures_workspace ON look_pictures (workspace_id);

-- A workspace's look, and the one before it, which can be put back for a week. A workspace
-- without a row has the look an app makes up. A colour or a shape that is NULL is made up.
CREATE TABLE workspace_looks (
    workspace_id   uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    is_last        boolean NOT NULL,
    colour         text CHECK (colour IN ('amber', 'teal', 'blue', 'violet', 'rose', 'green',
                       'slate', 'coral')),
    shape          text CHECK (shape IN ('slope', 'moon', 'wave', 'band', 'arch', 'half',
                       'bow', 'sweep', 'steps', 'dots', 'peaks', 'stripe')),
    icon           text NOT NULL DEFAULT 'name'
                       CHECK (icon IN ('name', 'letters', 'emoji', 'picture')),
    icon_text      text CHECK (char_length(icon_text) BETWEEN 1 AND 32),
    icon_picture   uuid REFERENCES look_pictures (id),
    banner         text NOT NULL DEFAULT 'none' CHECK (banner IN ('none', 'drawn', 'picture')),
    banner_picture uuid REFERENCES look_pictures (id),
    changed_by     uuid REFERENCES users (id) ON DELETE SET NULL,
    changed_at     timestamptz NOT NULL DEFAULT now(),
    CHECK ((icon IN ('letters', 'emoji')) = (icon_text IS NOT NULL)),
    CHECK ((icon = 'picture') = (icon_picture IS NOT NULL)),
    CHECK ((banner = 'picture') = (banner_picture IS NOT NULL)),
    -- Checked once a statement is done, so that the two can change places in one.
    PRIMARY KEY (workspace_id, is_last) DEFERRABLE
);
CREATE INDEX workspace_looks_icon ON workspace_looks (icon_picture);
CREATE INDEX workspace_looks_banner ON workspace_looks (banner_picture);

ALTER TABLE workspaces
    -- Goes up with every change, so that nobody saves over one they haven't seen.
    ADD COLUMN look_version integer NOT NULL DEFAULT 0,
    -- The server's admins took its look away, and nobody there can change it.
    ADD COLUMN look_locked boolean NOT NULL DEFAULT false;

-- A report about a workspace's look, and which version of it was reported.
ALTER TABLE reports
    ADD COLUMN look_of uuid REFERENCES workspaces (id) ON DELETE CASCADE,
    ADD COLUMN look_version integer;
CREATE INDEX reports_look_of ON reports (look_of) WHERE look_of IS NOT NULL;

-- The list from 0081_channel_sections.sql, plus four.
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
    'channel_ban_added', 'channel_ban_lifted',
    'role_created', 'role_edited', 'role_deleted', 'role_given', 'role_taken',
    'event_settings_changed', 'event_changed', 'event_cancelled',
    'channel_access_changed', 'channel_closed',
    'section_created', 'section_renamed', 'section_deleted', 'channel_moved',
    'look_changed', 'look_removed', 'look_allowed', 'workspace_renamed'));
