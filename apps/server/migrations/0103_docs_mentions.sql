-- Who was mentioned in a doc or a comment on it (docs/plans/2026-12-27-docs.md, slice 16): each
-- told once. Whether they see the doc is asked whenever this is read.
CREATE TABLE doc_mentions (
    id         uuid PRIMARY KEY,
    doc_id     uuid NOT NULL REFERENCES workspace_docs (id) ON DELETE CASCADE,
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- In this comment, or else in the page itself.
    comment_id uuid REFERENCES doc_comments (id) ON DELETE CASCADE,
    by_id      uuid REFERENCES users (id) ON DELETE SET NULL,
    -- The line it's in, as it was then.
    line       text NOT NULL CHECK (char_length(line) <= 200),
    at         timestamptz NOT NULL DEFAULT now(),
    done_at    timestamptz,
    UNIQUE NULLS NOT DISTINCT (doc_id, user_id, comment_id)
);
CREATE INDEX doc_mentions_user ON doc_mentions (user_id, at DESC);
CREATE INDEX doc_mentions_comment ON doc_mentions (comment_id) WHERE comment_id IS NOT NULL;
CREATE INDEX doc_mentions_by ON doc_mentions (by_id) WHERE by_id IS NOT NULL;
