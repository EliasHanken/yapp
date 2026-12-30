-- Every member may write in a workspace's docs (docs/plans/2026-12-27-docs.md): what stands at the
-- top and says nothing itself is changed by everyone who sees it, from now on.
ALTER TABLE workspace_docs
    -- Who made it. Only they and those who manage the workspace delete it, and one person makes
    -- only so many. NULL: not known.
    ADD COLUMN made_by uuid REFERENCES users (id) ON DELETE SET NULL;
CREATE INDEX workspace_docs_made_by ON workspace_docs (made_by) WHERE made_by IS NOT NULL;

-- What's there stays with those who change it now: those who manage the workspace. Also in the bin,
-- as it comes back from there. What stands in it goes by this. Another version of its access: a
-- dialog that was open meanwhile would save what "as above" meant before.
UPDATE workspace_docs SET changers = 'managers', access_version = access_version + 1
WHERE parent_id IS NULL AND changers IS NULL;

-- Whoever wrote its first version made it. If that's gone by now, the log may know.
UPDATE workspace_docs d SET made_by = coalesce(
    (SELECT v.changed_by FROM workspace_doc_versions v WHERE v.doc_id = d.id AND v.version = 1),
    (SELECT l.actor_id FROM audit_log l
     WHERE l.doc_id = d.id AND l.action = 'doc_added' ORDER BY l.created_at LIMIT 1));
