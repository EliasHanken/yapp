-- Pinned messages: each channel's shared list. `id` orders it (newest pinned first).
CREATE TABLE pins (
    id         bigserial PRIMARY KEY,
    channel_id uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    message_id uuid NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    pinned_by  uuid REFERENCES users (id) ON DELETE SET NULL,
    UNIQUE (channel_id, message_id)
);
CREATE INDEX pins_message ON pins (message_id);
