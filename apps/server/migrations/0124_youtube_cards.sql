-- Cards for links to YouTube (#597): what this server was told about a video, for each
-- workspace by itself, as with GitHub's items. Only a video's checked id is kept of a link.
CREATE TABLE site_items (
    id         uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    site       text NOT NULL CHECK (site IN ('youtube')),
    key        text NOT NULL CHECK (key ~ '^[A-Za-z0-9_-]{11}$'),
    -- What's shown (the protocol's LinkCardDto); none before the site answered, for what it
    -- doesn't show everyone, and once the answer is 30 days old.
    card       jsonb,
    -- The rest as in github_items: when the site last answered, from when it's to be asked
    -- again, for whom and why, and the tries without an answer.
    looked_at  timestamptz,
    wanted_at  timestamptz,
    wanted_by  uuid,
    wanted_for text CHECK (wanted_for IN ('link', 'visit')),
    failures   smallint NOT NULL DEFAULT 0,
    UNIQUE (workspace_id, site, key),
    CHECK (wanted_at IS NULL OR (wanted_by IS NOT NULL AND wanted_for IS NOT NULL))
);
CREATE INDEX site_items_wanted ON site_items (wanted_at) WHERE wanted_at IS NOT NULL;

-- A message links to either: one of GitHub's items or one of these.
ALTER TABLE message_links DROP CONSTRAINT message_links_pkey;
ALTER TABLE message_links ALTER COLUMN item_id DROP NOT NULL;
ALTER TABLE message_links ADD COLUMN site_item_id uuid REFERENCES site_items (id);
ALTER TABLE message_links ADD CONSTRAINT message_links_to_one
    CHECK (num_nonnulls(item_id, site_item_id) = 1);
CREATE UNIQUE INDEX message_links_once ON message_links (message_id, item_id);
CREATE UNIQUE INDEX message_links_once_to_site ON message_links (message_id, site_item_id);
CREATE INDEX message_links_by_site_item ON message_links (site_item_id, message_id DESC)
    WHERE site_item_id IS NOT NULL;

-- Who wanted an item of GitHub's looked at was kept after the look was given up. Not any more.
UPDATE github_items SET wanted_by = NULL, wanted_for = NULL WHERE wanted_at IS NULL;
