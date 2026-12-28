-- Comments on docs (docs/plans/2026-12-27-docs.md, slice 15). Who sees the doc sees them.
CREATE TABLE doc_comments (
    id         uuid PRIMARY KEY,
    doc_id     uuid NOT NULL REFERENCES workspace_docs (id) ON DELETE CASCADE,
    -- The comment this one answers; the first of a thread names none.
    thread     uuid REFERENCES doc_comments (id) ON DELETE CASCADE,
    author_id  uuid REFERENCES users (id) ON DELETE SET NULL,
    text       text NOT NULL CHECK (char_length(text) BETWEEN 1 AND 2000),
    -- A thread's words, as they were when it began, and where they stand in the text after the
    -- edit `as_of`. No place: it's about the page, or its words are gone.
    words      text NOT NULL DEFAULT '' CHECK (char_length(words) <= 200),
    from_char  integer,
    to_char    integer,
    as_of      bigint NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    done_at    timestamptz,
    done_by    uuid REFERENCES users (id) ON DELETE SET NULL,
    CHECK ((from_char IS NULL) = (to_char IS NULL) AND from_char < to_char),
    CHECK (thread IS NULL OR (from_char IS NULL AND done_at IS NULL AND words = ''))
);
CREATE INDEX doc_comments_doc ON doc_comments (doc_id, created_at, id);
CREATE INDEX doc_comments_thread ON doc_comments (thread) WHERE thread IS NOT NULL;
CREATE INDEX doc_comments_author ON doc_comments (author_id) WHERE author_id IS NOT NULL;
CREATE INDEX doc_comments_done_by ON doc_comments (done_by) WHERE done_by IS NOT NULL;
