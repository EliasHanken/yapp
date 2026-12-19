-- Two-step sign-in (docs/plans/2026-12-19-two-factor.md): one TOTP secret per account,
-- sealed with XChaCha20-Poly1305 under the server's key file (never in the database), the
-- account's id as associated data. A row without `enabled_at` is a setup not finished:
-- signing in ignores it.
CREATE TABLE two_factor (
    user_id    uuid PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    secret_ct  bytea NOT NULL,
    nonce      bytea NOT NULL CHECK (octet_length(nonce) = 24),
    enabled_at timestamptz,
    -- The last 30-second step a code was accepted for: no step at or before it works
    -- again, so a code someone saw can't be used twice.
    last_step  bigint,
    created_at timestamptz NOT NULL DEFAULT now()
);
