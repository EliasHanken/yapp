-- Agents that make pages (docs/plans/2026-12-29-agents-server.md, "Making a page"): the request that
-- made it. Sent again, as after a lost answer, it finds the page it made and doesn't make another.
ALTER TABLE workspace_docs ADD COLUMN made_by_request uuid;
