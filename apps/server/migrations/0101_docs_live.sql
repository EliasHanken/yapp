-- Typing together in docs (docs/plans/2026-12-27-docs.md, slice 12).

-- Every edit of a doc in order, numbered from 1 without gaps. Kept for seven days, so that a
-- device that was away can join what it wrote meanwhile.
CREATE TABLE workspace_doc_edits (
    doc_id  uuid NOT NULL REFERENCES workspace_docs (id) ON DELETE CASCADE,
    number  bigint NOT NULL CHECK (number > 0),
    user_id uuid REFERENCES users (id) ON DELETE SET NULL,
    -- Made up by the device: an edit that's sent twice is done once.
    edit_id uuid NOT NULL,
    -- What `yapp_domain::DocEdit` writes, for the text the edit before it left.
    edit    jsonb NOT NULL,
    at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (doc_id, number),
    UNIQUE (doc_id, edit_id)
);
CREATE INDEX workspace_doc_edits_at ON workspace_doc_edits (at);
CREATE INDEX workspace_doc_edits_user ON workspace_doc_edits (user_id) WHERE user_id IS NOT NULL;

-- A doc's text now and then between its versions: with the edits after `number` it's what the
-- doc says. A doc that was never edited has none, and says what its newest version does.
CREATE TABLE workspace_doc_texts (
    doc_id     uuid PRIMARY KEY REFERENCES workspace_docs (id) ON DELETE CASCADE,
    number     bigint NOT NULL,
    body       text NOT NULL CHECK (char_length(body) <= 50000),
    -- The last edit in the newest version.
    in_version bigint NOT NULL,
    -- When the first edit was made that is in no version yet, and who made the last one.
    since      timestamptz,
    changed_at timestamptz NOT NULL DEFAULT now(),
    changed_by uuid REFERENCES users (id) ON DELETE SET NULL
);
CREATE INDEX workspace_doc_texts_since ON workspace_doc_texts (since) WHERE since IS NOT NULL;
CREATE INDEX workspace_doc_texts_changed_by ON workspace_doc_texts (changed_by)
    WHERE changed_by IS NOT NULL;

-- Everybody who wrote a version, not only who wrote in it last. Those of the version to come stand
-- under its number before it's made.
CREATE TABLE workspace_doc_authors (
    doc_id  uuid NOT NULL REFERENCES workspace_docs (id) ON DELETE CASCADE,
    version integer NOT NULL CHECK (version > 0),
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    at      timestamptz NOT NULL DEFAULT now(),
    -- They wrote an older version that was thinned out: this one names them, and isn't theirs.
    of_older boolean NOT NULL DEFAULT false,
    PRIMARY KEY (doc_id, version, user_id)
);
CREATE INDEX workspace_doc_authors_user ON workspace_doc_authors (user_id);
