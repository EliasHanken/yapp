-- Activity (docs/plans/2026-12-22-activity-inbox.md): the messages that need someone, one
-- row a person and message. Only a pointer: the text stays in the message, and whether
-- they may see it is asked each time the list is read. Written in the message's own
-- transaction; nothing from before this table is brought in.
CREATE TABLE inbox_items (
    -- Points at `users`, without a foreign key: checking one waits for any change
    -- holding that person's row, while the message being sent holds its channel's, so
    -- one busy person would hold up everyone writing there. A `users` row is never
    -- deleted, and deleting an account empties this table of theirs.
    user_id    uuid NOT NULL,
    message_id uuid NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    -- `reaction` isn't written yet (slice 7).
    kind       text NOT NULL CHECK (kind IN ('mention', 'reply', 'reaction')),
    -- When it came to need them.
    since      timestamptz NOT NULL DEFAULT now(),
    -- When they finished it; NULL while it's open.
    done_at    timestamptz,
    -- The thread its message is in and where in it, if any: a message never moves, and an
    -- answer in a thread finds what it finishes without reading the thread.
    thread_root uuid,
    thread_seq  bigint,
    PRIMARY KEY (user_id, message_id)
);
-- What an answer in a thread finishes, the latest first.
CREATE INDEX inbox_items_thread ON inbox_items (user_id, thread_root, thread_seq)
    WHERE done_at IS NULL AND thread_root IS NOT NULL;
-- A deleted or edited message's rows.
CREATE INDEX inbox_items_message ON inbox_items (message_id);
