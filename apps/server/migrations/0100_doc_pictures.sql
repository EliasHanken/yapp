-- Pictures in docs (docs/plans/2026-12-27-docs.md, slice 8). The file is in the object store
-- under the same id. Whoever sees the doc sees them. A row goes when no kept version of the doc
-- names it any more, or with the doc, and says in unlisted_files that its file is to go too.
CREATE TABLE workspace_doc_pictures (
    id           uuid PRIMARY KEY,
    doc_id       uuid NOT NULL REFERENCES workspace_docs (id) ON DELETE CASCADE,
    size         bigint NOT NULL CHECK (size > 0),
    content_type text NOT NULL,
    width        integer NOT NULL CHECK (width > 0),
    height       integer NOT NULL CHECK (height > 0),
    created_at   timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX workspace_doc_pictures_doc ON workspace_doc_pictures (doc_id);
CREATE INDEX workspace_doc_pictures_created_at ON workspace_doc_pictures (created_at);
