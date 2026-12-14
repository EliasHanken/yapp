-- Replies: the earlier message in the same channel a message answers. Messages are
-- deleted softly, so the reference stays; it goes only with the channel.
ALTER TABLE messages ADD COLUMN reply_to uuid REFERENCES messages (id) ON DELETE SET NULL;
