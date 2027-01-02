-- Whether they were told, as they said yes, that the app's panels may name them
-- (docs/plans/2026-12-25-networked-games.md, "Who is who"). Who said yes before wasn't.
ALTER TABLE game_players ADD COLUMN named boolean NOT NULL DEFAULT false;
