-- #165: send later and send silently.
--
-- A scheduled message is its author's alone until it's due: nobody else can see or
-- learn of it. At its time the sender posts it through the normal path, checking the
-- read and post rules again. If they no longer allow it, the row stays with `failed`
-- saying why, so the author is told, until they remove it. The client_message_id
-- becomes the message's, so a send interrupted by a crash or restart posts it once.
CREATE TABLE scheduled_messages (
    id                uuid PRIMARY KEY,
    author_id         uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    channel_id        uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    client_message_id uuid NOT NULL,
    body              text NOT NULL,
    reply_to          uuid,
    thread_root       uuid,
    silent            boolean NOT NULL DEFAULT false,
    send_at           timestamptz NOT NULL,
    failed            text,
    created_at        timestamptz NOT NULL DEFAULT now(),
    UNIQUE (author_id, client_message_id)
);
CREATE INDEX scheduled_messages_due ON scheduled_messages (send_at) WHERE failed IS NULL;
CREATE INDEX scheduled_messages_by_author ON scheduled_messages (author_id, send_at);

-- Sent without notifying: no ping and no mention badge, still unread.
ALTER TABLE messages ADD COLUMN silent boolean NOT NULL DEFAULT false;
