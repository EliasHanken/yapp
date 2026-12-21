-- Direct connections (docs/plans/2026-12-20-fast-voice.md, "Direct 1:1 calls"): with
-- whom this person's one-to-one calls may leave the relay and connect the two devices
-- straight to each other, which shows each side the other's network addresses. Friends
-- and people they talk to (the default), friends only, or never. Who "talks", and the
-- rest of the rule, is in the query (`direct_calls::eligible`).
ALTER TABLE users ADD COLUMN direct_connections text NOT NULL DEFAULT 'talk'
    CHECK (direct_connections IN ('talk', 'friends', 'never'));
