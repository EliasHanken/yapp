-- A warmer welcome (docs/plans/2026-12-23-community-look.md, slice 5).

-- What to do first in each suggested channel: one line, plain text. `yapp_domain::ToDo`
-- bounds it; this is the backstop.
ALTER TABLE welcome_channels ADD COLUMN to_do text NOT NULL DEFAULT ''
    CHECK (char_length(to_do) <= 60);

-- Someone new, who hasn't seen the welcome page yet. Set as they join a workspace that has
-- something written there; everyone here before this has none waiting.
ALTER TABLE memberships ADD COLUMN welcome_waits boolean NOT NULL DEFAULT false;
