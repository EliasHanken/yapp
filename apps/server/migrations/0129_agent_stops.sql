-- "Stop all my agents" (`agents.stop.v1`, ADR-0022, 6): the last Stop of an agent's owner, and what
-- the agent said of it. It stays as it is until the next one.
ALTER TABLE agents
    ADD COLUMN stop_id       uuid,
    -- What was asked of the agent until then doesn't begin.
    ADD COLUMN stop_asked_at timestamptz,
    ADD COLUMN stop_heard_at timestamptz,
    -- It said that nothing it began runs any more.
    ADD COLUMN stop_over_at  timestamptz,
    ADD CONSTRAINT agents_stop CHECK (
        (stop_id IS NULL) = (stop_asked_at IS NULL)
        AND (stop_id IS NOT NULL OR (stop_heard_at IS NULL AND stop_over_at IS NULL))
        AND (stop_over_at IS NULL OR stop_heard_at IS NOT NULL)
    );
