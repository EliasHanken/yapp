-- What was last seen of things the app asks for when they're opened (`remembered.rs`,
-- #835), to draw at once: never what someone may do, and nothing secret.
CREATE TABLE IF NOT EXISTS remembered (
    kind  TEXT NOT NULL,
    -- The workspace or channel it's in, and whom it's about; empty for none.
    place BLOB NOT NULL,
    id    BLOB NOT NULL,
    -- JSON.
    said  TEXT NOT NULL,
    -- Higher is seen later: the lowest go when there are too many.
    turn  INTEGER NOT NULL,
    PRIMARY KEY (kind, place, id)
) STRICT;
CREATE INDEX IF NOT EXISTS remembered_turn ON remembered (turn);
CREATE INDEX IF NOT EXISTS remembered_whose ON remembered (id);
CREATE INDEX IF NOT EXISTS remembered_place ON remembered (place);
-- What you can't see any more goes. Leaving a workspace or a conversation may end that you
-- can see someone, and which people that is only the server knows.
CREATE TRIGGER IF NOT EXISTS remembered_workspace AFTER DELETE ON workspaces BEGIN
    DELETE FROM remembered WHERE place = old.id OR kind IN ('profile', 'in_common');
END;
CREATE TRIGGER IF NOT EXISTS remembered_channel AFTER DELETE ON channels BEGIN
    DELETE FROM remembered WHERE place = old.id
        OR (old.workspace_id IS NULL AND kind IN ('profile', 'in_common'));
END;
-- An account's username only changes as it's deleted.
CREATE TRIGGER IF NOT EXISTS remembered_person AFTER UPDATE OF username ON users
    WHEN old.username <> new.username BEGIN
    DELETE FROM remembered WHERE id = old.id;
END;
