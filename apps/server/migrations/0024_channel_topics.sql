-- Channel topics: one short line under a channel's name ('' for none).
ALTER TABLE channels ADD COLUMN topic text NOT NULL DEFAULT ''
    CHECK (char_length(topic) <= 250);
