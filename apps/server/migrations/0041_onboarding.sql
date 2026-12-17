-- Beta slice 4: workspace sign-up links and landing channels
-- (docs/plans/2026-12-17-beta-slice4.md). Recovery codes come with their own migration.

-- Whose authority an invite carries: the instance's (instance admins' and the operator's
-- invites), or a workspace's (owners' and admins' links, checked against the maker's role
-- whenever one is used).
ALTER TABLE invites ADD COLUMN issued_as text NOT NULL DEFAULT 'instance'
    CHECK (issued_as IN ('instance', 'workspace'));
UPDATE invites SET issued_as = 'workspace' WHERE NOT creates_accounts;
ALTER TABLE invites ADD CONSTRAINT invites_workspace_issued_needs_workspace
    CHECK (issued_as = 'instance' OR workspace_id IS NOT NULL);
-- Only an instance invite may create accounts with no workspace to join.
ALTER TABLE invites ADD CONSTRAINT invites_join_links_are_workspace_issued
    CHECK (creates_accounts OR issued_as = 'workspace');

-- Where someone who used the invite lands: a public channel of the invite's workspace,
-- checked when the invite is made and again when it's used. If the channel goes, the
-- invite stays and lands on the app's default.
ALTER TABLE invites ADD COLUMN landing_channel_id uuid REFERENCES channels (id) ON DELETE SET NULL;
ALTER TABLE invites ADD CONSTRAINT invites_landing_needs_workspace
    CHECK (landing_channel_id IS NULL OR workspace_id IS NOT NULL);

-- Which workspaces may make sign-up links: set only by an instance admin through the
-- server's CLI (`yapp-server admin allow-sign-up`), since anyone with an account may make
-- a workspace and own it. Checked when a link is made and again whenever one is used.
ALTER TABLE workspaces ADD COLUMN sign_up_allowed boolean NOT NULL DEFAULT false;
