-- Accounts by invite (M1 slice 3). Invite codes are stored only as SHA-256 hashes.
ALTER TABLE users ADD COLUMN instance_admin boolean NOT NULL DEFAULT false;

CREATE TABLE invites (
    id           uuid PRIMARY KEY,
    token_hash   bytea NOT NULL UNIQUE,
    workspace_id uuid REFERENCES workspaces (id) ON DELETE CASCADE,
    created_by   uuid REFERENCES users (id) ON DELETE SET NULL,
    max_uses     integer NOT NULL CHECK (max_uses >= 1),
    uses         integer NOT NULL DEFAULT 0 CHECK (uses >= 0 AND uses <= max_uses),
    created_at   timestamptz NOT NULL DEFAULT now(),
    expires_at   timestamptz NOT NULL,
    revoked_at   timestamptz
);
