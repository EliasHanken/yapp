-- Server-side search (M1 slice 8). The 'simple' configuration lowercases and splits
-- words without stemming or stop words, so it works the same for every language.
ALTER TABLE messages
    ADD COLUMN search tsvector GENERATED ALWAYS AS (to_tsvector('simple', body)) STORED;
CREATE INDEX messages_search ON messages USING gin (search);
