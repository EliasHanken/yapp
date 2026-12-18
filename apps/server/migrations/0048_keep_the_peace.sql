-- Beta slice 5b (docs/plans/2026-12-17-beta-slice5.md): keep the peace. Slow mode,
-- time-outs, the word filter with messages held for review, and a raid lockdown.

-- Slow mode: seconds between one person's posts in a channel; 0 is off.
ALTER TABLE channels ADD COLUMN slow_mode_s integer NOT NULL DEFAULT 0
    CHECK (slow_mode_s = 0 OR slow_mode_s BETWEEN 5 AND 21600);
-- Each person's last post per channel, for slow mode: in the database so a restart
-- doesn't reset it. Rows older than the longest slow mode are swept.
CREATE TABLE slow_mode_posts (
    channel_id uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    posted_at  timestamptz NOT NULL,
    PRIMARY KEY (channel_id, user_id)
);
CREATE INDEX slow_mode_posts_by_time ON slow_mode_posts (posted_at);

-- Time-outs: 5 minutes to a week. A row past `until` is over (and swept).
CREATE TABLE member_timeouts (
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    user_id      uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    until        timestamptz NOT NULL,
    by_user      uuid REFERENCES users (id) ON DELETE SET NULL,
    reason       text NOT NULL DEFAULT '' CHECK (char_length(reason) <= 200),
    created_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, user_id)
);

-- The word filter: per workspace, at most 200 entries, kept as typed (lowercased) and
-- normalized when read, so a newer Unicode table never strands one.
CREATE TABLE word_filters (
    id           uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    pattern      text NOT NULL CHECK (char_length(pattern) BETWEEN 2 AND 64),
    action       text NOT NULL CHECK (action IN ('block', 'hold')),
    created_by   uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, pattern)
);
-- The note a blocked sender sees.
ALTER TABLE workspaces ADD COLUMN filter_note text NOT NULL DEFAULT ''
    CHECK (char_length(filter_note) <= 200);

-- Messages held for review: kept out of `messages` until released, so history, search,
-- threads, pins, unread counts and notifications never see them, with no filter in
-- every read path.
CREATE TABLE held_messages (
    id                uuid PRIMARY KEY,
    channel_id        uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    author_id         uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    client_message_id uuid NOT NULL,
    body              text NOT NULL,
    thread_root_id    uuid,
    reply_to          uuid,
    also_in_channel   boolean NOT NULL DEFAULT false,
    silent            boolean NOT NULL DEFAULT false,
    -- Which entry it matched, as typed, for moderators.
    matched           text NOT NULL,
    held_at           timestamptz NOT NULL DEFAULT now(),
    UNIQUE (author_id, client_message_id)
);
CREATE INDEX held_messages_by_channel ON held_messages (channel_id, held_at);

-- A raid lockdown: one row while it lasts.
CREATE TABLE workspace_lockdowns (
    workspace_id uuid PRIMARY KEY REFERENCES workspaces (id) ON DELETE CASCADE,
    started_by   uuid REFERENCES users (id) ON DELETE SET NULL,
    started_at   timestamptz NOT NULL DEFAULT now(),
    reason       text NOT NULL DEFAULT '' CHECK (char_length(reason) <= 200)
);

-- Joins over time, for the lockdown suggestion.
CREATE INDEX memberships_by_join ON memberships (workspace_id, created_at);

ALTER TABLE audit_log DROP CONSTRAINT audit_log_action_check;
ALTER TABLE audit_log ADD CONSTRAINT audit_log_action_check CHECK (action IN (
    'member_removed', 'member_banned', 'member_unbanned', 'role_changed', 'message_deleted',
    'invite_created', 'invite_revoked', 'emoji_added', 'emoji_removed', 'sticker_added',
    'sticker_removed', 'app_installed', 'app_upgraded', 'app_upgrade_requested',
    'app_upgrade_approved', 'app_disabled', 'app_enabled', 'app_token_rotated',
    'app_uninstalled', 'app_killed', 'app_unkilled', 'report_resolved',
    'timed_out', 'timeout_lifted', 'slow_mode_changed', 'lockdown_started',
    'lockdown_lifted', 'word_filter_changed', 'message_held', 'message_released'));
