-- Agents (docs/plans/2026-12-29-agents-server.md): a bot of somebody's own that their AI tool
-- speaks through. The server makes its app, as it does for a panel of one's own (0085), and says
-- here whose it is.
ALTER TABLE apps ADD COLUMN agent boolean NOT NULL DEFAULT false CHECK (NOT agent OR made);

-- True for agents: "everyone" doesn't mean this member, and neither does a role. It sees the pages
-- its owner let it into, and those only while its owner does (yapp-server's docs/tree.rs). Channels
-- don't go by this yet.
ALTER TABLE memberships ADD COLUMN only_let_in boolean NOT NULL DEFAULT false;

-- One for each installation that is an agent. An app marked as one without this row is refused.
CREATE TABLE agents (
    installation_id uuid PRIMARY KEY REFERENCES app_installations (id) ON DELETE CASCADE,
    bot_id          uuid NOT NULL UNIQUE REFERENCES users (id) ON DELETE CASCADE,
    owner_id        uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- What its owner calls its computer.
    computer_label  text CHECK (char_length(computer_label) BETWEEN 1 AND 40),
    -- Whether somebody opened its AI in a console, or a program of ours starts it. It decides
    -- nothing.
    runs            text NOT NULL DEFAULT 'console' CHECK (runs IN ('console', 'started')),
    -- By whom it was stopped, which says who may start it. Null while it runs; null for one that
    -- isn't enabled counts as 'manager'.
    stopped_as      text CHECK (stopped_as IN ('owner', 'manager', 'itself')),
    -- For people to read. It decides nothing: the account may be gone.
    stopped_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    started_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX agents_owner ON agents (owner_id);
CREATE INDEX agents_stopped_by ON agents (stopped_by) WHERE stopped_by IS NOT NULL;

-- Where agents were let in. Not in channel_members, which counts only in private channels, nor in
-- workspace_doc_access, where a name closes the doc to everybody else.
CREATE TABLE agent_places (
    bot_id     uuid NOT NULL REFERENCES agents (bot_id) ON DELETE CASCADE,
    channel_id uuid REFERENCES channels (id) ON DELETE CASCADE,
    doc_id     uuid REFERENCES workspace_docs (id) ON DELETE CASCADE,
    may        text NOT NULL CHECK (may IN ('read', 'suggest', 'write')),
    let_in_by  uuid REFERENCES users (id) ON DELETE SET NULL,
    let_in_at  timestamptz NOT NULL DEFAULT now(),
    CHECK (num_nonnulls(channel_id, doc_id) = 1),
    CHECK (channel_id IS NULL OR may <> 'suggest'),
    UNIQUE NULLS NOT DISTINCT (bot_id, channel_id, doc_id)
);
CREATE INDEX agent_places_channel ON agent_places (channel_id) WHERE channel_id IS NOT NULL;
CREATE INDEX agent_places_doc ON agent_places (doc_id) WHERE doc_id IS NOT NULL;
CREATE INDEX agent_places_let_in_by ON agent_places (let_in_by) WHERE let_in_by IS NOT NULL;

-- The list from 0099_docs_access.sql, plus three.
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
    'agent_added', 'agent_let_in', 'agent_taken_out'));
