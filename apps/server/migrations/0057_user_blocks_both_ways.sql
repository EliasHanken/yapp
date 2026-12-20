-- Presence watchers (Friends slice 1a) ask, for every person sharing something with
-- someone, whether a block lies between them either way: (blocker, blocked) is the
-- primary key, and this covers (blocked, blocker), replacing the index on blocked_id
-- alone.

CREATE INDEX user_blocks_blocked_blocker ON user_blocks (blocked_id, blocker_id);
DROP INDEX user_blocks_blocked;
