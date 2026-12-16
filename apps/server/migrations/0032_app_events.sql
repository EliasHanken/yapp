-- Events for bots (M3 slice 4, ADR-0016 sections 4 and 6).

-- Where the developer wants webhooks sent; none means the app uses the bot gateway.
-- Set by the developer, never in the manifest.
ALTER TABLE apps ADD COLUMN webhook_url text;

-- The events each version subscribes to, beside it, so choosing who gets an event
-- needn't read manifests.
ALTER TABLE app_versions ADD COLUMN events text[] NOT NULL DEFAULT '{}';
UPDATE app_versions SET events = ARRAY(
    SELECT jsonb_array_elements_text(coalesce(manifest::jsonb -> 'events', '[]'::jsonb))
);

-- The outbox: one row per event per installation that may receive it, written in the
-- same transaction as the change. A row is deleted once delivered or dropped (the bot
-- may no longer see it); a dead letter keeps its row, with `dead_at` and its `data`
-- emptied (no message text outlives delivery), for 7 days. Deleting a message deletes
-- its queued and dead `message.created` and `message.updated` rows too.
CREATE TABLE app_events (
    id               uuid PRIMARY KEY,                     -- the delivery id
    ord              bigint GENERATED ALWAYS AS IDENTITY,  -- order within a lane
    -- No foreign key: `app.uninstalled` outlives its installation.
    installation_id  uuid NOT NULL,
    app_id           uuid NOT NULL REFERENCES apps (id) ON DELETE CASCADE,
    workspace_id     uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    channel_id       uuid,                                 -- the lane; none for workspace and app events
    -- The message it's about, so deleting or editing the message reaches its events.
    message_id       uuid,
    type             text NOT NULL,
    data             jsonb NOT NULL,
    occurred_at      timestamptz NOT NULL DEFAULT now(),
    attempts         integer NOT NULL DEFAULT 0,
    first_attempt_at timestamptz,
    next_attempt_at  timestamptz NOT NULL DEFAULT now(),
    last_error       text,
    dead_at          timestamptz
);
CREATE INDEX app_events_lanes ON app_events (installation_id, channel_id, ord)
    WHERE dead_at IS NULL;
CREATE INDEX app_events_dead ON app_events (dead_at) WHERE dead_at IS NOT NULL;
CREATE INDEX app_events_by_message ON app_events (message_id) WHERE message_id IS NOT NULL;
