-- Finding each lane's first event reads the queue lane by lane, skipping what waits
-- behind (`queue::heads`), so this orders it by lane: a channel's, the nil id for events
-- without one, or an interaction's own.
CREATE INDEX app_events_heads ON app_events (
    installation_id,
    coalesce(CASE WHEN type = 'interaction' THEN id ELSE channel_id END,
             '00000000-0000-0000-0000-000000000000'::uuid),
    ord
) WHERE dead_at IS NULL;
DROP INDEX app_events_lanes;
