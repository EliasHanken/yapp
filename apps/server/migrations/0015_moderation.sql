-- Moderation (M1 slice 9): bans, and an audit log of what moderators did.

CREATE TABLE workspace_bans (
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    user_id      uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    banned_by    uuid REFERENCES users (id) ON DELETE SET NULL,
    reason       text NOT NULL DEFAULT '' CHECK (char_length(reason) <= 200),
    created_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, user_id)
);

-- Never holds message text: a deleted message is recorded by where it was.
CREATE TABLE audit_log (
    id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    workspace_id   uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    actor_id       uuid REFERENCES users (id) ON DELETE SET NULL,
    action         text NOT NULL CHECK (action IN ('member_removed', 'member_banned',
                       'member_unbanned', 'role_changed', 'message_deleted',
                       'invite_created', 'invite_revoked')),
    target_user_id uuid REFERENCES users (id) ON DELETE SET NULL,
    detail         text NOT NULL DEFAULT '',
    created_at     timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX audit_log_by_workspace ON audit_log (workspace_id, id DESC);

-- Someone you block can't message you in a one-to-one conversation (nor you them), and
-- neither of you can start one. Only the blocker sees the block.
CREATE TABLE user_blocks (
    blocker_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    blocked_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (blocker_id, blocked_id),
    CHECK (blocker_id <> blocked_id)
);
CREATE INDEX user_blocks_blocked ON user_blocks (blocked_id);
