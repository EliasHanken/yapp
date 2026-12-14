-- Saved messages: each person's own list. `id` orders it (newest saved first).
CREATE TABLE saved_messages (
    id         bigserial PRIMARY KEY,
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    message_id uuid NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    UNIQUE (user_id, message_id)
);
CREATE INDEX saved_messages_message ON saved_messages (message_id);
