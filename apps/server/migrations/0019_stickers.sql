-- Stickers (M1.5 slice 5): a workspace's (kept by its owner and admins) or someone's own.
-- The image's bytes are in object storage under the sticker's id. Sending one copies it
-- into an attachment, so a sent sticker follows the attachment rules and outlives the
-- sticker.
CREATE TABLE stickers (
    id           uuid PRIMARY KEY,
    workspace_id uuid REFERENCES workspaces (id) ON DELETE CASCADE,
    owner_id     uuid REFERENCES users (id) ON DELETE CASCADE,
    name         text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 32),
    content_type text NOT NULL,
    size         bigint NOT NULL CHECK (size >= 0),
    width        integer NOT NULL CHECK (width > 0),
    height       integer NOT NULL CHECK (height > 0),
    created_by   uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    CHECK ((workspace_id IS NULL) <> (owner_id IS NULL))
);
CREATE INDEX stickers_workspace ON stickers (workspace_id) WHERE workspace_id IS NOT NULL;
CREATE INDEX stickers_owner ON stickers (owner_id) WHERE owner_id IS NOT NULL;

ALTER TABLE attachments ADD COLUMN sticker boolean NOT NULL DEFAULT false;

-- Adding and removing a workspace's stickers is audited.
ALTER TABLE audit_log DROP CONSTRAINT audit_log_action_check;
ALTER TABLE audit_log ADD CONSTRAINT audit_log_action_check CHECK (action IN (
    'member_removed', 'member_banned', 'member_unbanned', 'role_changed', 'message_deleted',
    'invite_created', 'invite_revoked', 'emoji_added', 'emoji_removed', 'sticker_added',
    'sticker_removed'));
