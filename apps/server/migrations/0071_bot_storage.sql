-- What a bot keeps between its runs (docs/plans/2026-12-22-official-bots.md, ADR-0016
-- section 9): small JSON values by key, one installation's its own, gone with it. How
-- many and how much is checked under the installation's row lock (`apps/storage.rs`).
CREATE TABLE bot_storage (
    installation_id uuid NOT NULL REFERENCES app_installations (id) ON DELETE CASCADE,
    key             text NOT NULL,
    -- JSON kept as text: `jsonb` refuses some strings that JSON allows (`\u0000`).
    value           text NOT NULL CHECK (octet_length(value) <= 16384),
    -- What this row counts against the installation's total, without reading the value.
    bytes           integer NOT NULL
        GENERATED ALWAYS AS (octet_length(key) + octet_length(value)) STORED,
    updated_at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (installation_id, key)
);
