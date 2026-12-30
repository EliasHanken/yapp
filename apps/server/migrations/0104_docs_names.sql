-- Whose names stand in a page who weren't told of it, with who wrote each (docs/plans/2026-12-27-docs.md,
-- slice 16). They may be told later, and the edits that say who wrote it go. As of the edit after
-- which the page was last looked at.
CREATE TABLE doc_names (
    doc_id  uuid NOT NULL REFERENCES workspace_docs (id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    by_id   uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- Where its last letter stands, in characters.
    at_char int NOT NULL CHECK (at_char >= 0),
    as_of   bigint NOT NULL,
    PRIMARY KEY (doc_id, user_id)
);
CREATE INDEX doc_names_user ON doc_names (user_id);
CREATE INDEX doc_names_by ON doc_names (by_id);
