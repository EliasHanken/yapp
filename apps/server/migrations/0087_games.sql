-- Games the server offers (docs/plans/2026-12-24-web-games.md, slice 1): each approved by
-- whoever runs the server, with `yapp-server admin games add`. Who plays what isn't stored.
CREATE TABLE games (
    -- The same in every version of the game: what it keeps for people is filed under it.
    id          uuid PRIMARY KEY,
    name        text NOT NULL,
    maker       text NOT NULL,
    version     text NOT NULL,
    licence     text NOT NULL,
    kind        text NOT NULL CHECK (kind IN ('web')),
    by_keyboard boolean NOT NULL,
    -- The package is in object storage under this id, a new one for each version.
    package     uuid NOT NULL UNIQUE,
    size        bigint NOT NULL CHECK (size > 0),
    -- The package's SHA-256, in hex.
    digest      text NOT NULL,
    approved_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX games_by_name ON games (lower(name));
