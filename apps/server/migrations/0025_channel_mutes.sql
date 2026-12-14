-- Channels and conversations a person muted: their own setting, shown on all their
-- devices. It changes nothing for anyone else.
CREATE TABLE channel_mutes (
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    channel_id uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    PRIMARY KEY (user_id, channel_id)
);
