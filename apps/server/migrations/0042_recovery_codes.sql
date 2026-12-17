-- Beta slice 4: recovery codes (decision 16, docs/plans/2026-12-17-beta-slice4.md).
-- Ten per account, 80 random bits each, stored only as SHA-256 like session tokens (the
-- roadmap's decision log says why not argon2), each usable once to set a new password.
-- A used code stays as the account's record of when and from where it was used.
CREATE TABLE recovery_codes (
    id         uuid PRIMARY KEY,
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    code_hash  bytea NOT NULL UNIQUE,
    created_at timestamptz NOT NULL DEFAULT now(),
    used_at    timestamptz,
    -- The network it was used from (as sessions record it).
    used_from  text,
    CONSTRAINT recovery_codes_used_from_needs_use CHECK (used_from IS NULL OR used_at IS NOT NULL)
);
CREATE INDEX recovery_codes_user ON recovery_codes (user_id) WHERE used_at IS NULL;
