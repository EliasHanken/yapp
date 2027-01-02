-- What an agent's owner chose with an order (`agents.ways.v1`, ADR-0022, 18). Written once, with the
-- message: an edit doesn't reach it, and a forwarded copy has none.
CREATE TABLE agent_orders (
    message_id uuid PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
    -- The agent it's for. No other program is told of it.
    bot_id     uuid NOT NULL REFERENCES agents (bot_id) ON DELETE CASCADE,
    way        text CHECK (way IN ('ask', 'plan', 'build')),
    model      text CHECK (char_length(model) BETWEEN 1 AND 100),
    effort     text CHECK (char_length(effort) BETWEEN 1 AND 100),
    CHECK (way IS NOT NULL OR model IS NOT NULL OR effort IS NOT NULL)
);
CREATE INDEX agent_orders_bot ON agent_orders (bot_id);
