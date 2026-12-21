-- Friends (docs/plans/2026-12-20-friends.md): friendships and friend requests (slice
-- 1b), and "Who can message me: only friends and people I already talk to" (slice 1c).
-- What friendship grants (profiles, presence, conversations) is in the queries.

-- One row per friendship, the pair in a fixed order, so half a friendship can't exist.
CREATE TABLE friendships (
    user_lo    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    user_hi    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_lo, user_hi),
    CHECK (user_lo < user_hi)
);
CREATE INDEX friendships_hi ON friendships (user_hi);

-- A request from one person to another. `state` is what the recipient sees: `pending`
-- (listed), `declined` (they said no), `hidden` (never delivered: a block, a cool-down,
-- or a full list). To the sender all three look the same, "sent", until `sent_at` is 30
-- days old. A cancelled request is kept, `withdrawn`, until it would have expired (a
-- declined one until its cool-down, 90 days from `declined_at`, ends), so asking again
-- neither notifies twice in a week nor skips a cool-down.
CREATE TABLE friend_requests (
    -- What its sender cancels it by: they may not know the recipient's id.
    id          uuid NOT NULL UNIQUE,
    from_id     uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    to_id       uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    state       text NOT NULL DEFAULT 'pending'
                CHECK (state IN ('pending', 'declined', 'hidden')),
    sent_at     timestamptz NOT NULL DEFAULT now(),
    -- The last time the recipient was told of it: at most once a week per sender.
    notified_at timestamptz,
    -- Drives the cool-down; kept past withdrawal and past a resend.
    declined_at timestamptz,
    withdrawn   boolean NOT NULL DEFAULT false,
    -- The name the sender asked for: their list shows it, not the recipient's current
    -- username, so renaming isn't followed by whoever asked.
    asked_as    text NOT NULL,
    PRIMARY KEY (from_id, to_id),
    CHECK (from_id <> to_id),
    CHECK (state <> 'declined' OR declined_at IS NOT NULL)
);
-- Someone's incoming list, and the cap on it.
CREATE INDEX friend_requests_incoming ON friend_requests (to_id, sent_at DESC)
    WHERE state = 'pending' AND NOT withdrawn;
-- The sweep: rows past their 30 days (declined ones past their 90).
CREATE INDEX friend_requests_sent ON friend_requests (sent_at);
-- Every request to someone, whatever its state: the export and account deletion.
CREATE INDEX friend_requests_to ON friend_requests (to_id);

-- Who may send this person a friend request: anyone who knows their username (the
-- default), people they share a workspace with, or nobody.
ALTER TABLE users ADD COLUMN friend_requests_from text NOT NULL DEFAULT 'everyone'
    CHECK (friend_requests_from IN ('everyone', 'workspaces', 'nobody'));

-- Reporting a friend request (to the server's admins) records when it was sent: there's
-- no content to keep, only who and when.
ALTER TABLE reports ADD COLUMN friend_request_sent_at timestamptz;

-- Who can message me gains `friends`: only friends and people they already talk to.
ALTER TABLE users DROP CONSTRAINT users_dm_from_check;
ALTER TABLE users ADD CONSTRAINT users_dm_from_check
    CHECK (dm_from IN ('workspaces', 'requests', 'existing', 'friends'));
