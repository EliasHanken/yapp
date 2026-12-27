-- A game's own program (docs/plans/2026-12-25-networked-games.md, slice 2). It's an app like
-- any bot; which one, whoever runs the server says as they approve the game.
ALTER TABLE games ADD COLUMN app_id uuid REFERENCES apps (id) ON DELETE SET NULL;
CREATE INDEX games_by_app ON games (app_id) WHERE app_id IS NOT NULL;

-- Who said yes to being known to a community's app, by a number that is random for each person,
-- app and community. Never from UUIDv7: those say when they were made, so two apps could tell
-- who said yes to both at once. Uninstalled, the app's numbers go with it.
CREATE TABLE game_players (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    installation_id uuid NOT NULL REFERENCES app_installations (id) ON DELETE CASCADE,
    user_id         uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- The program may have heard of it: forgotten, it has to be told so.
    told            boolean NOT NULL DEFAULT false,
    since           timestamptz NOT NULL DEFAULT now(),
    UNIQUE (installation_id, user_id)
);
CREATE INDEX game_players_by_user ON game_players (user_id);

-- Numbers their people took back, until the program says it has let go of them. Whose they
-- were isn't kept.
CREATE TABLE game_players_to_forget (
    player_id       uuid PRIMARY KEY,
    installation_id uuid NOT NULL REFERENCES app_installations (id) ON DELETE CASCADE,
    -- The program is told from then on. A deleted account's numbers have a moment each: told in
    -- one, two apps could tell that they knew the same person.
    tell_at         timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX game_players_to_forget_by_installation
    ON game_players_to_forget (installation_id, tell_at);
