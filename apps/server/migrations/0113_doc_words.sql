-- Search in the text of docs (docs/plans/2026-12-27-docs.md, slice 20): the words each page has now,
-- or had a few seconds ago while someone types. The server splits the text into them, so that they
-- are the same whatever this database's locale is; it also adds those of the pages there are, once
-- it has started (apps/server/src/docs/search.rs).
--
-- A table of its own: the text now is in `workspace_doc_texts` or in the newest version, and old
-- versions aren't searched. No index over the words: a search reads those of the docs its person
-- sees and no others, a thousand at the most, so that how long it takes says nothing of the rest.
CREATE TABLE workspace_doc_words (
    doc_id uuid PRIMARY KEY REFERENCES workspace_docs (id) ON DELETE CASCADE,
    words  tsvector NOT NULL
);
