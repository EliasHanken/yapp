-- Search in the text of docs (docs/plans/2026-12-27-docs.md, slice 20): the words each doc has
-- now, or had a few seconds ago while someone types. As for messages (0014_search.sql), 'simple'
-- works the same for every language.
--
-- A table of its own: the text now is in `workspace_doc_texts` or in the newest version, and old
-- versions aren't searched. No index over the words: a search reads those of the docs its person
-- sees and no others, a thousand at the most, so that how long it takes says nothing of the rest.
CREATE TABLE workspace_doc_words (
    doc_id uuid PRIMARY KEY REFERENCES workspace_docs (id) ON DELETE CASCADE,
    words  tsvector NOT NULL
);

-- Those there are, the deleted ones too, as they may come back.
INSERT INTO workspace_doc_words (doc_id, words)
SELECT d.id, to_tsvector('simple', coalesce(t.body, v.body))
FROM workspace_docs d
JOIN workspace_doc_versions v ON v.doc_id = d.id AND v.version = d.version
LEFT JOIN workspace_doc_texts t ON t.doc_id = d.id;
