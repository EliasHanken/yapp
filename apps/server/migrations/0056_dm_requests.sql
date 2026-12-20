-- DM safety (docs/plans/2026-12-20-dm-safety.md): who can message me, and message
-- requests.

-- Who may start a new conversation with this person: anyone they share a workspace
-- with (today's behaviour, the default), anyone but as a request they accept first, or
-- only people they already talk to. Later values (friends) add to the list.
ALTER TABLE users ADD COLUMN dm_from text NOT NULL DEFAULT 'workspaces'
    CHECK (dm_from IN ('workspaces', 'requests', 'existing'));

-- A conversation waiting on this member: `pending` until they accept or ignore it,
-- `ignored` after ignoring. NULL means accepted, as every membership was before. Only
-- direct conversations set it.
ALTER TABLE channel_members ADD COLUMN request text
    CHECK (request IN ('pending', 'ignored'));

-- Posting in a conversation tells whoever it waits on that their requests changed.
CREATE INDEX channel_members_pending ON channel_members (channel_id)
    WHERE request = 'pending';
