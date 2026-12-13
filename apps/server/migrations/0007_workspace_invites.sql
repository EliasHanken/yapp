-- Workspace invite links (M1 slice 4c): owners and admins invite existing accounts to
-- their workspace. Only instance admins' invites create accounts.
ALTER TABLE invites ADD COLUMN creates_accounts boolean NOT NULL DEFAULT true;
ALTER TABLE invites ADD CONSTRAINT invites_join_needs_workspace
    CHECK (creates_accounts OR workspace_id IS NOT NULL);
CREATE INDEX invites_workspace ON invites (workspace_id) WHERE workspace_id IS NOT NULL;
