-- Deleting your account (beta slice 7, docs/plans/2026-12-18-beta-slice7.md).
--
-- A deleted account keeps its `users` row as a tombstone, emptied, so the messages,
-- reactions and audit rows that name it still have someone to point at.
ALTER TABLE users ADD COLUMN deleted_at timestamptz;

-- A deletion asked for and waiting out its grace period (signing in cancels it), then,
-- with "delete my messages", kept until the person's messages are all deleted.
CREATE TABLE account_deletions (
    user_id         uuid PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    requested_at    timestamptz NOT NULL DEFAULT now(),
    delete_messages boolean NOT NULL DEFAULT false,
    -- When the account was emptied; NULL while the grace period runs.
    purged_at       timestamptz
);
CREATE INDEX account_deletions_waiting ON account_deletions (requested_at)
    WHERE purged_at IS NULL;

-- Usernames of deleted accounts, held so nobody can take one to pose as the person who
-- left. Lower case, as usernames compare.
CREATE TABLE held_usernames (
    username_lower text PRIMARY KEY,
    held_until     timestamptz NOT NULL
);

-- A person's own messages: deleted with "delete my messages", and read for an export.
CREATE INDEX messages_by_author ON messages (author_id);
