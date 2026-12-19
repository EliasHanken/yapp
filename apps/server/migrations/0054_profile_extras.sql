-- A profile's extras (profile_extras.v1): a status sentence that may end by itself,
-- local time (off unless turned on; the offset is forgotten when turned off), and a
-- colour from a fixed set. "Here since" is the existing `created_at`.
ALTER TABLE users
    ADD COLUMN status_text text CHECK (octet_length(status_text) <= 1024),
    ADD COLUMN status_clear_at timestamptz,
    ADD COLUMN local_time boolean NOT NULL DEFAULT false,
    ADD COLUMN utc_offset_minutes smallint
        CHECK (utc_offset_minutes BETWEEN -720 AND 840 AND utc_offset_minutes % 15 = 0),
    ADD COLUMN colour text
        CHECK (colour IN ('amber', 'teal', 'blue', 'violet', 'rose', 'green', 'slate', 'coral')),
    -- An end needs a sentence; an offset is kept only while local time is on.
    ADD CONSTRAINT users_status_clear_at_needs_text
        CHECK (status_clear_at IS NULL OR status_text IS NOT NULL),
    ADD CONSTRAINT users_offset_only_while_local_time
        CHECK (local_time = (utc_offset_minutes IS NOT NULL));

-- The sweep finds sentences whose end has passed.
CREATE INDEX users_status_clear_at ON users (status_clear_at)
    WHERE status_clear_at IS NOT NULL;
