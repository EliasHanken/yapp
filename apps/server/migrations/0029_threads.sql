-- Threads (ADR-0015). A thread reply is a row in `messages` under its root, with its own
-- gap-free `thread_seq`. A reply only in the thread has no channel seq, so the channel's
-- seqs stay gap-free and every `seq > $n` filter skips it.
--
-- One ALTER TABLE, so `messages` is locked (ACCESS EXCLUSIVE) once and scanned once for
-- the new checks. The columns are nullable with no default, so adding them rewrites
-- nothing.
ALTER TABLE messages
    ALTER COLUMN seq DROP NOT NULL,
    ADD COLUMN thread_root uuid REFERENCES messages (id) ON DELETE CASCADE,
    ADD COLUMN thread_seq bigint CHECK (thread_seq > 0),
    ADD CONSTRAINT messages_seq_or_thread CHECK (seq IS NOT NULL OR thread_root IS NOT NULL),
    ADD CONSTRAINT messages_thread_seq_with_root
        CHECK ((thread_root IS NULL) = (thread_seq IS NULL));
-- A thread's seqs are unique. Partial: channel messages (nearly every row) aren't in it.
-- It also serves the thread page (`thread_root = $1 ORDER BY thread_seq`) and the
-- lookup behind `ON DELETE CASCADE` when a root goes.
CREATE UNIQUE INDEX messages_thread_seq_unique ON messages (thread_root, thread_seq)
    WHERE thread_root IS NOT NULL;

-- Each thread's summary, apart from its root's row: a reply then doesn't rewrite the
-- root (and every index on `messages`, the search one included). `reply_count` counts
-- replies not deleted; `last_seq` counts all, so it is the thread's resume cursor.
-- `rev` is the channel revision of its last change (ADR-0004), so a changed summary is
-- caught up on reconnect like an edit.
CREATE TABLE threads (
    root_id       uuid PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
    channel_id    uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    last_seq      bigint NOT NULL CHECK (last_seq > 0),
    reply_count   bigint NOT NULL CHECK (reply_count >= 0),
    last_reply_at timestamptz NOT NULL,
    -- The last three distinct people to reply, newest first.
    repliers      uuid[] NOT NULL,
    rev           bigint NOT NULL CHECK (rev >= 0)
);
CREATE INDEX threads_changed ON threads (channel_id, rev);
