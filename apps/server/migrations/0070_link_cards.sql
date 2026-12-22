-- Link cards (docs/plans/2026-12-22-github-cards.md, slices 1 and 2): what a public pull
-- request, issue or workflow run linked in a message says, asked of GitHub by the server.

-- Whether links in a workspace's channels get cards; its owner or an admin may turn it
-- off, and then nothing linked there is asked about.
ALTER TABLE workspaces ADD COLUMN link_cards boolean NOT NULL DEFAULT true;
-- They were turned on again, and not every channel's messages have their new revision yet.
ALTER TABLE workspaces ADD COLUMN link_cards_behind boolean NOT NULL DEFAULT false;

-- Each item once in a workspace, however many messages there link to it, and never shared
-- with another workspace. Only checked parts of an address are kept, never the address
-- itself.
CREATE TABLE github_items (
    id         uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    kind       text NOT NULL CHECK (kind IN ('pull', 'issue', 'run')),
    -- As GitHub compares them: in lower case.
    owner      text NOT NULL CHECK (owner ~ '^[a-z0-9-]{1,39}$'),
    repo       text NOT NULL CHECK (repo ~ '^[a-z0-9._-]{1,100}$'),
    number     bigint NOT NULL CHECK (number > 0),
    -- What's shown (the protocol's LinkCardDto); none before GitHub answered, and for an
    -- item it doesn't have or doesn't show everyone.
    card       jsonb,
    -- When GitHub last answered, whatever it said.
    looked_at  timestamptz,
    -- To be looked at from then on; none while nobody needs it.
    wanted_at  timestamptz,
    -- And whose link or visit to a channel asked for it: each look is counted against
    -- their share, links apart from visits. Gone with the answer.
    wanted_by  uuid,
    wanted_for text CHECK (wanted_for IN ('link', 'visit')),
    -- Looks in a row GitHub didn't answer.
    failures   smallint NOT NULL DEFAULT 0,
    UNIQUE (workspace_id, kind, owner, repo, number),
    CHECK (wanted_at IS NULL OR (wanted_by IS NOT NULL AND wanted_for IS NOT NULL))
);
CREATE INDEX github_items_wanted ON github_items (wanted_at) WHERE wanted_at IS NOT NULL;

-- The items a message links to, in the order they're written.
CREATE TABLE message_links (
    message_id uuid NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    item_id    uuid NOT NULL REFERENCES github_items (id),
    channel_id uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    position   smallint NOT NULL,
    -- Its sender or a moderator chose to show only the link.
    hidden     boolean NOT NULL DEFAULT false,
    PRIMARY KEY (message_id, item_id)
);
-- An item's messages, and a channel's newest linked ones (message ids are in time order).
CREATE INDEX message_links_by_item ON message_links (item_id, message_id DESC);
CREATE INDEX message_links_by_channel ON message_links (channel_id, message_id DESC);

-- The switch and hiding someone's cards are audited: the list from
-- 0068_temporary_rooms.sql,
-- plus three.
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
    'link_cards_enabled', 'link_cards_disabled', 'link_cards_hidden'));
