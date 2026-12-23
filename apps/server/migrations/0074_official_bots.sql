-- The bots of YAPP's own apps in each workspace, those since removed too: their messages
-- stay, and are still from an official bot. Written by the server as it installs one.
CREATE TABLE official_bots (
    bot_id       uuid PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE
);
CREATE INDEX official_bots_by_workspace ON official_bots (workspace_id, bot_id);

INSERT INTO official_bots (bot_id, workspace_id)
SELECT i.bot_id, i.workspace_id FROM app_installations i JOIN apps a ON a.id = i.app_id
WHERE a.official;
