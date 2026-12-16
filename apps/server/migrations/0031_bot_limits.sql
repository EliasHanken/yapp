-- The bot API's limits (M3 slice 3, ADR-0016 section 6): the lower limits each app
-- version's manifest asks for, kept beside it so checking a request needn't read the
-- manifest. NULL means the instance's own.
ALTER TABLE app_versions
    ADD COLUMN writes_per_minute integer CHECK (writes_per_minute > 0),
    ADD COLUMN reads_per_minute  integer CHECK (reads_per_minute > 0),
    ADD COLUMN writes_per_day    integer CHECK (writes_per_day > 0);

UPDATE app_versions SET
    writes_per_minute = (manifest::jsonb -> 'limits' ->> 'writes_per_minute')::integer,
    reads_per_minute  = (manifest::jsonb -> 'limits' ->> 'reads_per_minute')::integer,
    writes_per_day    = (manifest::jsonb -> 'limits' ->> 'writes_per_day')::integer;
