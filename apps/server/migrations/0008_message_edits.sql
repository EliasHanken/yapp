-- Editing and deleting messages (M1 slice 5, ADR-0004 amendment). A message keeps its
-- seq; each edit or delete takes the channel's next revision, so a client that reconnects
-- asks for rows with rev above the revision it was last caught up to. Deleted messages
-- stay as tombstones (empty body) so seqs never gain holes.
ALTER TABLE channels ADD COLUMN last_rev bigint NOT NULL DEFAULT 0 CHECK (last_rev >= 0);
ALTER TABLE messages ADD COLUMN rev bigint NOT NULL DEFAULT 0 CHECK (rev >= 0);
ALTER TABLE messages ADD COLUMN edited_at timestamptz;
ALTER TABLE messages ADD COLUMN deleted_at timestamptz;
CREATE INDEX messages_changed ON messages (channel_id, rev) WHERE rev > 0;
