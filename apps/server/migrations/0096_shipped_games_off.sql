-- Games that come with the server (docs/adr/0021-web-games.md, point 2) and that whoever runs it
-- took away, by the id of their bot: the server doesn't bring them back at its next start.
CREATE TABLE shipped_games_off (
    app   text PRIMARY KEY,
    since timestamptz NOT NULL DEFAULT now()
);
