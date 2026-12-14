-- Deleting messages (only by cascade, with their channel or author) sets replies'
-- reply_to to NULL; without this each deleted row would scan every message.
CREATE INDEX messages_reply_to ON messages (reply_to) WHERE reply_to IS NOT NULL;
