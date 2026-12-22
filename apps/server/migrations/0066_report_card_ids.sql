-- Who and what a reported message's card named, by id as the bot gave them: its words
-- alone (kept in body) don't say. Goes with the snapshot.
ALTER TABLE report_snapshots
    ADD COLUMN people   uuid[] NOT NULL DEFAULT '{}',
    ADD COLUMN channels uuid[] NOT NULL DEFAULT '{}';
