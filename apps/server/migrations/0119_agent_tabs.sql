-- Tabs that agents make for their jobs (`agents.tab.v1`, ADR-0022, 14). A tab is a panel, so it's in
-- app_panels, with what it's called and the message that began its job.

-- Where somebody who manages the channel said that an agent may. Taking it back takes the row, and its
-- tabs with it.
CREATE TABLE agent_tab_channels (
    installation_id uuid NOT NULL REFERENCES agents (installation_id) ON DELETE CASCADE,
    channel_id      uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    -- For people to read. It decides nothing: the account may be gone.
    allowed_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    allowed_at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (installation_id, channel_id)
);
CREATE INDEX agent_tab_channels_channel ON agent_tab_channels (channel_id);
CREATE INDEX agent_tab_channels_allowed_by ON agent_tab_channels (allowed_by)
    WHERE allowed_by IS NOT NULL;

-- The orders that had a tab, so that one that was taken out doesn't come back. It goes once such an
-- order is too old to get one.
CREATE TABLE agent_tab_orders (
    installation_id uuid NOT NULL REFERENCES agents (installation_id) ON DELETE CASCADE,
    -- The message. Without a reference: it may be deleted, and doesn't count anew then.
    order_id        uuid NOT NULL,
    made_at         timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (installation_id, order_id)
);
CREATE INDEX agent_tab_orders_made_at ON agent_tab_orders (made_at);

ALTER TABLE app_panels
    -- What the job is called. NULL: a panel of an app's manifest, which has its title there.
    ADD COLUMN job_title text,
    -- The message that began the job. Without a reference: the tab outlives it.
    ADD COLUMN job_order uuid,
    -- Since when nothing on it changes any more.
    ADD COLUMN job_ended_at timestamptz,
    -- Somebody said that it stays, however long ago it ended.
    ADD COLUMN job_kept boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT app_panels_job CHECK ((job_title IS NULL) = (job_order IS NULL));
-- For those that go by themselves.
CREATE INDEX app_panels_jobs ON app_panels (sent_at) WHERE job_order IS NOT NULL AND NOT job_kept;
