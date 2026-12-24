-- Calls in conversations that were going when the server stopped (voice.reclaim.v1,
-- ADR-0013): their people may go on with them after the restart. A row goes when its call
-- is recorded.
CREATE TABLE calls_kept (
    channel_id uuid PRIMARY KEY REFERENCES channels (id) ON DELETE CASCADE,
    caller_id  uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    started_at timestamptz NOT NULL,
    -- When it ended, if nobody comes back to it.
    stopped_at timestamptz NOT NULL
);
