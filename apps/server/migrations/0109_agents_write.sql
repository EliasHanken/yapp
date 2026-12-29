-- Agents that change pages (docs/plans/2026-12-29-agents-server.md, "Changing a page"). The version from
-- before an agent's first change of a day to a page stays for a week, however often the page is
-- saved after it: which agent it was, and when.
ALTER TABLE workspace_doc_versions
    ADD COLUMN before_agent    uuid REFERENCES users (id) ON DELETE SET NULL,
    ADD COLUMN before_agent_at timestamptz;
CREATE INDEX workspace_doc_versions_before_agent ON workspace_doc_versions (before_agent)
    WHERE before_agent IS NOT NULL;
