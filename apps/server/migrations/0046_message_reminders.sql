-- Remind me (beta slice 9): a reminder about a message, for one person. It waits until
-- `remind_at`; then the sender (the scheduled messages' loop) either marks it due
-- (`due_since`) or, if its owner can't read the message any more, the message is
-- deleted, or "only if nobody replies" found a reply, removes it. A due one stays
-- until its owner clears it. One per person and message: setting it again moves it.
CREATE TABLE message_reminders (
    user_id          uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    message_id       uuid NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    remind_at        timestamptz NOT NULL,
    only_if_no_reply boolean NOT NULL DEFAULT false,
    due_since        timestamptz,
    created_at       timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, message_id)
);
CREATE INDEX message_reminders_waiting ON message_reminders (remind_at)
    WHERE due_since IS NULL;
