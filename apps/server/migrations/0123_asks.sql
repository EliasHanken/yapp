-- A bot asks, a person says yes (`asks.v1`, ADR-0016's amendment of 2026-12-28).

-- Since when somebody has their role: an admin may answer a day after they became one. The
-- database sets it, so that no path that changes a role can forget to. A workspace's first member
-- made it, and never waits.
ALTER TABLE memberships ADD COLUMN role_since timestamptz NOT NULL DEFAULT now();
UPDATE memberships SET role_since = '-infinity' WHERE role = 'owner';

CREATE FUNCTION set_role_since() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' AND NEW.role = OLD.role THEN
        NEW.role_since := OLD.role_since;
    ELSIF TG_OP = 'INSERT' AND NEW.role = 'owner' AND NOT EXISTS
        (SELECT 1 FROM memberships m WHERE m.workspace_id = NEW.workspace_id) THEN
        NEW.role_since := '-infinity';
    ELSE
        NEW.role_since := clock_timestamp();
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER memberships_role_since BEFORE INSERT OR UPDATE OF role ON memberships
    FOR EACH ROW EXECUTE FUNCTION set_role_since();

-- One ask, on one message. `state` is what was written down: whether its time is over is asked of
-- the clock, wherever it matters. An ask outlives its installation, as the message does, so there's
-- no foreign key to that.
CREATE TABLE app_asks (
    id              uuid PRIMARY KEY,
    message_id      uuid NOT NULL UNIQUE REFERENCES messages (id) ON DELETE CASCADE,
    channel_id      uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    workspace_id    uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    app_id          uuid NOT NULL,
    installation_id uuid NOT NULL,
    client_ask_id   uuid NOT NULL,
    -- One of the approved manifest's actions, as an admin approved it.
    action          text NOT NULL,
    action_title    text NOT NULL,
    -- SHA-256 of all the bot sent, to know the same ask again; the card as it was frozen; and its
    -- fingerprint. NULL, all three, once the message is deleted.
    asked           bytea,
    card            jsonb,
    fingerprint     bytea,
    -- The use of the bot that it asks after: each counts for one ask.
    interaction_id  uuid UNIQUE,
    state           text NOT NULL DEFAULT 'open' CHECK (state IN
        ('open', 'yes', 'begun', 'done', 'failed', 'no', 'ran_out', 'taken_back', 'stopped', 'void')),
    created_at      timestamptz NOT NULL DEFAULT clock_timestamp(),
    until           timestamptz NOT NULL,
    answer          text CHECK (answer IN ('yes', 'no')),
    answered_by     uuid REFERENCES users (id),
    answered_at     timestamptz,
    answer_says     text,
    -- Who took the yes: only this try of the bot gets it again.
    run             uuid,
    taken_at        timestamptz,
    over_at         timestamptz,
    bot_says        text,
    -- It ended where its channel couldn't be held: people and the bot are still to be told.
    untold          boolean NOT NULL DEFAULT false,
    UNIQUE (installation_id, client_ask_id),
    CHECK ((answer IS NULL) = (answered_by IS NULL) AND (answer IS NULL) = (answered_at IS NULL)),
    CHECK (state NOT IN ('yes', 'begun', 'done', 'failed', 'void') OR answer = 'yes'),
    CHECK ((state IN ('begun', 'done', 'failed')) = (run IS NOT NULL AND taken_at IS NOT NULL))
);
CREATE INDEX app_asks_counted ON app_asks (app_id, workspace_id, created_at);
CREATE INDEX app_asks_waiting ON app_asks (installation_id) WHERE state IN ('open', 'yes');
CREATE INDEX app_asks_untold ON app_asks (id) WHERE untold;
CREATE INDEX app_asks_by_answerer ON app_asks (answered_by) WHERE answered_by IS NOT NULL;
CREATE INDEX app_asks_by_channel ON app_asks (channel_id);

-- What a card says of the use it came after, and when that was.
ALTER TABLE app_interactions
    ADD COLUMN command text,
    ADD COLUMN used_at timestamptz NOT NULL DEFAULT clock_timestamp();

-- News of an ask doesn't wait behind its channel's other events (`queue::lane`).
CREATE INDEX app_events_heads_2 ON app_events (
    installation_id,
    coalesce(CASE WHEN type IN ('interaction', 'ask.answered', 'ask.over') THEN id ELSE channel_id END,
             '00000000-0000-0000-0000-000000000000'::uuid),
    ord
) WHERE dead_at IS NULL;
DROP INDEX app_events_heads;
ALTER INDEX app_events_heads_2 RENAME TO app_events_heads;

-- Who answered: one more than whatever the log takes by now. Written out, the list would leave out
-- what another migration before this one added.
DO $$
DECLARE
    so_far text;
BEGIN
    SELECT pg_get_expr(conbin, conrelid) INTO STRICT so_far FROM pg_constraint
        WHERE conrelid = 'audit_log'::regclass AND conname = 'audit_log_action_check';
    EXECUTE format(
        'ALTER TABLE audit_log DROP CONSTRAINT audit_log_action_check, '
        'ADD CONSTRAINT audit_log_action_check CHECK (action = %L OR %s)',
        'ask_answered', so_far);
END $$;
