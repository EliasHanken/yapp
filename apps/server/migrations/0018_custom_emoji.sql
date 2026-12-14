-- Workspace custom emoji (M1.5 slice 3). The image's bytes are in object storage under
-- the emoji's id; the type was decided from the bytes on upload. Messages and reactions
-- refer to one by `:name:`, so removing it leaves them as text.
CREATE TABLE custom_emoji (
    id           uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    name         text NOT NULL CHECK (name ~ '^[a-z0-9_]{2,32}$'),
    content_type text NOT NULL,
    size         bigint NOT NULL CHECK (size >= 0),
    created_by   uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, name)
);

-- Adding and removing one is audited.
ALTER TABLE audit_log DROP CONSTRAINT audit_log_action_check;
ALTER TABLE audit_log ADD CONSTRAINT audit_log_action_check CHECK (action IN (
    'member_removed', 'member_banned', 'member_unbanned', 'role_changed', 'message_deleted',
    'invite_created', 'invite_revoked', 'emoji_added', 'emoji_removed'));
