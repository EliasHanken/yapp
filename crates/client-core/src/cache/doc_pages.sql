-- The pages opened last on this device, as the server had them (`doc_pages.rs`, #1249), to be
-- read without a connection. They go with their workspace.
CREATE TABLE IF NOT EXISTS doc_pages (
    doc_id       BLOB PRIMARY KEY,
    workspace_id BLOB NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    -- A DocSummaryDto, as JSON.
    doc          TEXT NOT NULL,
    text         TEXT NOT NULL,
    -- When the server had it so.
    seen_ms      INTEGER NOT NULL,
    -- When the server last gave or listed it to you, whether or not it still says this.
    sure_ms      INTEGER NOT NULL,
    -- Higher is opened later: the lowest go when there are too many.
    turn         INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS doc_pages_workspace ON doc_pages (workspace_id);
