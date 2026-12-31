-- Asking people in a channel to a game (docs/plans/2026-12-30-play-from-chat.md): a game on a
-- message. Nobody who plays is stored: who sits at a table is known while they sit there.
CREATE TABLE play_cards (
    message_id uuid PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
    -- As it was on the server's list then: the game may be gone from there since.
    game_id    uuid NOT NULL,
    game_name  text NOT NULL,
    places     smallint CHECK (places BETWEEN 1 AND 16),
    -- The table Play leads to. It lives in memory, and may be gone.
    table_id   uuid,
    until      timestamptz NOT NULL,
    -- A second person sat down at that table. Not when: nothing asks for it.
    began      boolean NOT NULL DEFAULT false
);
-- Whoever sits down at a table may be the second one there.
CREATE INDEX play_cards_waiting ON play_cards (table_id) WHERE NOT began;

-- How many can play at one table, if the game's note says.
ALTER TABLE games ADD COLUMN places smallint CHECK (places BETWEEN 1 AND 16);
