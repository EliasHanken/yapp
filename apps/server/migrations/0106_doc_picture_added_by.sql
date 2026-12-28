-- Who added a picture to a doc (docs/plans/2026-12-27-docs.md, "With an account"): it's in the export
-- of their account, as a file they sent with a message is. Nobody is shown it, and it's forgotten
-- when their account is deleted. Of the pictures there are it isn't known.
ALTER TABLE workspace_doc_pictures
    ADD COLUMN added_by uuid REFERENCES users (id) ON DELETE SET NULL;
CREATE INDEX workspace_doc_pictures_added_by ON workspace_doc_pictures (added_by)
    WHERE added_by IS NOT NULL;
