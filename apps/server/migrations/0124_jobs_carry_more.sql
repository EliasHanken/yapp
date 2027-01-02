-- What's told of an agent's job beside its page (ADR-0022, 14), so that an app can draw it better. It
-- goes with the tab. NULL: a panel of an app, or a tab from before this, for which nothing is made up.
ALTER TABLE app_panels
    ADD COLUMN job jsonb
        CONSTRAINT app_panels_job_size CHECK (octet_length(job::text) <= 16384);
