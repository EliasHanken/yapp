-- Files sent with messages (M1 slice 7). The bytes live in object storage under the
-- attachment's id (ADR-0011); this row is the metadata and the access path.
CREATE TABLE attachments (
    id           uuid        PRIMARY KEY,
    channel_id   uuid        NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    uploader_id  uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- NULL until sent with a message; unsent uploads are swept after a day.
    message_id   uuid        REFERENCES messages (id) ON DELETE CASCADE,
    position     integer,
    name         text        NOT NULL CHECK (octet_length(name) BETWEEN 1 AND 255),
    size         bigint      NOT NULL CHECK (size >= 0),
    -- Decided from the bytes: an image type only when previewable, else
    -- application/octet-stream.
    content_type text        NOT NULL,
    width        integer,
    height       integer,
    created_at   timestamptz NOT NULL DEFAULT now(),
    CHECK ((width IS NULL) = (height IS NULL)),
    CHECK ((message_id IS NULL) = (position IS NULL))
);
CREATE INDEX attachments_message ON attachments (message_id, position) WHERE message_id IS NOT NULL;
CREATE INDEX attachments_unsent ON attachments (created_at) WHERE message_id IS NULL;
