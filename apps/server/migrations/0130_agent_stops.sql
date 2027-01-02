-- Stopping agents, all at once (`agents.stop.v1`, ADR-0022, 20).

-- With an id, no agent in the workspace begins anything or says anything new. Turning them on again
-- names it, so a stop that came meanwhile holds on.
ALTER TABLE workspaces
    ADD COLUMN agents_stop_id    uuid,
    ADD COLUMN agents_stopped_at timestamptz,
    -- None: their account was deleted.
    ADD COLUMN agents_stopped_by uuid REFERENCES users (id) ON DELETE SET NULL,
    ADD CONSTRAINT workspaces_agents_stop_check
        CHECK ((agents_stop_id IS NULL) = (agents_stopped_at IS NULL));
CREATE INDEX workspaces_agents_stopped_by ON workspaces (agents_stopped_by)
    WHERE agents_stopped_by IS NOT NULL;

CREATE SEQUENCE agent_stop_numbers;

-- The newest stop of each kind, as it stands for one agent.
CREATE TABLE agent_stops (
    bot_id      uuid NOT NULL REFERENCES agents (bot_id) ON DELETE CASCADE,
    -- Of all agents in the workspace. Otherwise its owner's, of all of theirs.
    here        boolean NOT NULL,
    -- One press: the same for all that it was for.
    stop_id     uuid NOT NULL,
    -- Its program gets the older one first.
    number      bigint NOT NULL DEFAULT nextval('agent_stop_numbers'),
    by_id       uuid REFERENCES users (id) ON DELETE SET NULL,
    asked_at    timestamptz NOT NULL DEFAULT now(),
    -- Its program got it.
    told_at     timestamptz,
    -- Its program said last that it heard this very one, and isn't through.
    heard_at    timestamptz,
    -- Its program said that everything ended, for this very one.
    answered_at timestamptz,
    -- A program that knows nothing of stops was started again since.
    passed_at   timestamptz,
    -- Its messages that it changed once more since.
    last_words  uuid[] NOT NULL DEFAULT '{}',
    PRIMARY KEY (bot_id, here),
    CHECK (answered_at IS NULL OR told_at IS NOT NULL)
);
ALTER SEQUENCE agent_stop_numbers OWNED BY agent_stops.number;
CREATE INDEX agent_stops_by ON agent_stops (by_id) WHERE by_id IS NOT NULL;

-- What was written in a channel up to here is no order to the agent any more: it came before a stop,
-- or while one held.
CREATE TABLE agent_reads_from (
    bot_id     uuid NOT NULL REFERENCES agents (bot_id) ON DELETE CASCADE,
    -- Without a foreign key: that would have a stop wait for whoever posts there, and they for it.
    channel_id uuid NOT NULL,
    up_to      bigint NOT NULL,
    PRIMARY KEY (bot_id, channel_id)
);

-- Two more for the log than whatever it takes by now, as in 0123.
DO $$
DECLARE
    so_far text;
BEGIN
    SELECT pg_get_expr(conbin, conrelid) INTO STRICT so_far FROM pg_constraint
        WHERE conrelid = 'audit_log'::regclass AND conname = 'audit_log_action_check';
    EXECUTE format(
        'ALTER TABLE audit_log DROP CONSTRAINT audit_log_action_check, '
        'ADD CONSTRAINT audit_log_action_check CHECK (%s OR action IN (%L, %L))',
        so_far, 'agents_stopped', 'agents_turned_on');
END $$;
