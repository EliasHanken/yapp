-- Direct messages (M1 slice 4b): channels outside any workspace whose members are
-- listed in channel_members. direct_key is the sorted member ids, so a set of people has
-- exactly one conversation.
ALTER TABLE channels ALTER COLUMN workspace_id DROP NOT NULL;
ALTER TABLE channels DROP CONSTRAINT channels_kind_check;
ALTER TABLE channels ADD CONSTRAINT channels_kind_check
    CHECK (kind IN ('public', 'private', 'direct'));
ALTER TABLE channels ADD COLUMN direct_key text UNIQUE;
ALTER TABLE channels ADD CONSTRAINT channels_direct_shape CHECK (
    (kind = 'direct') = (workspace_id IS NULL)
    AND (kind = 'direct') = (direct_key IS NOT NULL)
);
CREATE INDEX channel_members_user ON channel_members (user_id);
