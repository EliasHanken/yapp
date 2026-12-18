-- Beta slice 4: recovery codes (decision 16, docs/plans/2026-12-17-beta-slice4.md).
-- Ten per account, 80 random bits each, stored only as SHA-256 like session tokens (the
-- roadmap's decision log says why not argon2), each usable once to set a new password.
-- A used code stays as the account's record of when and from where it was used.
--
-- New codes are made together as one batch that waits, until `pending_until`, for the app
-- to confirm the person saved them. Only then do they work, and the account's earlier
-- unused codes end: quitting before saving new codes never leaves an account with none.
CREATE TABLE recovery_codes (
    id            uuid PRIMARY KEY,
    user_id       uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    batch         uuid NOT NULL,
    code_hash     bytea NOT NULL UNIQUE,
    created_at    timestamptz NOT NULL DEFAULT now(),
    -- Set while the batch waits to be confirmed; NULL once it works.
    pending_until timestamptz,
    used_at       timestamptz,
    -- The network it was used from (as sessions record it).
    used_from     text,
    CONSTRAINT recovery_codes_used_from_needs_use CHECK (used_from IS NULL OR used_at IS NOT NULL),
    CONSTRAINT recovery_codes_used_once_confirmed CHECK (used_at IS NULL OR pending_until IS NULL)
);
CREATE INDEX recovery_codes_user ON recovery_codes (user_id) WHERE used_at IS NULL;
