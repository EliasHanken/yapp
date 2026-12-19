-- Beta slice 8 (docs/plans/2026-12-18-beta-slice8.md): crash reports apps send after the
-- person agreed. Nothing here says who sent one: no user, session or address. Kept 90
-- days (`crash_reports::sweep`), read by the operator with `yapp-server admin crashes`.
CREATE TABLE crash_reports (
    id           bigserial PRIMARY KEY,
    received_at  timestamptz NOT NULL DEFAULT now(),
    app_version  text NOT NULL CHECK (char_length(app_version) <= 32),
    os           text NOT NULL CHECK (char_length(os) <= 64),
    arch         text NOT NULL CHECK (char_length(arch) <= 16),
    kind         text NOT NULL CHECK (kind IN ('panic', 'native')),
    -- The same bug across builds: grouped by it.
    fingerprint  text NOT NULL CHECK (fingerprint ~ '^[0-9a-f]{16}$'),
    -- The request as the server parsed and scrubbed it, never the bytes it received.
    body         jsonb NOT NULL,
    -- The same crash again from the same account within a day: counted here rather
    -- than kept again (which account is known only in memory, never stored).
    repeats      integer NOT NULL DEFAULT 0
);
CREATE INDEX crash_reports_fingerprint ON crash_reports (fingerprint, received_at);
CREATE INDEX crash_reports_received ON crash_reports (received_at);
