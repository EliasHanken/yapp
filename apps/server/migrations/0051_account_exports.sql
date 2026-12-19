-- Beta slice 7: an export of your data, a zip you download (docs/plans/2026-12-18-beta-
-- slice7.md). One row per person: asking again replaces it (with a new id, so a build of
-- the old one finishing late can't take its place). The zip is `<id>.zip` in the
-- server's exports folder once ready, and goes with its row 7 days later. The last one
-- asked for counts for the one-a-day limit, unless it failed.
-- 0051, not 0050: crash reports (#284) took 0050.
CREATE TABLE account_exports (
    id           uuid PRIMARY KEY,
    user_id      uuid NOT NULL UNIQUE REFERENCES users (id) ON DELETE CASCADE,
    requested_at timestamptz NOT NULL DEFAULT now(),
    state        text NOT NULL DEFAULT 'building'
        CHECK (state IN ('building', 'ready', 'failed')),
    size         bigint CHECK (size >= 0),
    ready_at     timestamptz,
    expires_at   timestamptz,
    CHECK ((state = 'ready') = (size IS NOT NULL AND ready_at IS NOT NULL
        AND expires_at IS NOT NULL))
);
CREATE INDEX account_exports_building ON account_exports (requested_at)
    WHERE state = 'building';
