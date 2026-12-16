-- Commands, buttons and a select (M3 slice 5, ADR-0016 section 7).

-- A bot's message may carry buttons and a select, checked when it's posted. Cleared when
-- the message is deleted.
ALTER TABLE messages ADD COLUMN components jsonb;

-- One person's use of an app's command or button. Its id is also its event's delivery
-- id. Only that installation's bot may answer it, once, before it expires; rows are swept
-- a while after.
CREATE TABLE app_interactions (
    id              uuid PRIMARY KEY,
    installation_id uuid NOT NULL REFERENCES app_installations (id) ON DELETE CASCADE,
    user_id         uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    channel_id      uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    -- The scope that lets the bot get and answer it: `commands` (commands and buttons
    -- on its messages) or `widgets` (buttons in its widgets).
    scope           text NOT NULL CHECK (scope IN ('commands', 'widgets')),
    expires_at      timestamptz NOT NULL,
    answered_at     timestamptz
);
CREATE INDEX app_interactions_by_expiry ON app_interactions (expires_at);
