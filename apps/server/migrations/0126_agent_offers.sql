-- What an agent's program says that its owner may choose from with an order (`agents.ways.v1`,
-- ADR-0022, 18). One for each agent, so for each community.
CREATE TABLE agent_offers (
    installation_id uuid PRIMARY KEY REFERENCES agents (installation_id) ON DELETE CASCADE,
    -- Of the token it was said with. It counts only while the agent still has that one: linked anew,
    -- it's another computer, which has said nothing yet.
    token_hash      bytea NOT NULL,
    channel_id      uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    -- The ways, the models and the computer's name.
    offer           jsonb NOT NULL
        CONSTRAINT agent_offers_size CHECK (octet_length(offer::text) <= 16384)
);
CREATE INDEX agent_offers_channel ON agent_offers (channel_id);
