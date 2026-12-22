-- Passkeys (passkeys.v1, docs/plans/2026-12-22-passkeys.md, T97).

-- What a person's authenticators know them by: random, made with their first passkey, so
-- a passkey says nothing about whose it is.
ALTER TABLE users ADD COLUMN passkey_handle uuid UNIQUE;

CREATE TABLE passkeys (
    id            uuid PRIMARY KEY,
    user_id       uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- The authenticator's own name for it.
    credential_id bytea NOT NULL UNIQUE,
    -- What checks its answers: the public key and its counter, as webauthn-rs keeps them.
    -- Nothing here can sign in.
    credential    jsonb NOT NULL,
    -- The domain it was made for: it works with no other.
    domain        text NOT NULL,
    name          text NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now(),
    last_used_at  timestamptz
);
CREATE INDEX passkeys_user_idx ON passkeys (user_id);
