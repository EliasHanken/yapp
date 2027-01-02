-- What you changed and the server hasn't taken yet (#1249): your last word on each thing, in
-- the order you said them.
CREATE TABLE waiting_changes (
    turn            INTEGER PRIMARY KEY AUTOINCREMENT,
    channel_id      BLOB NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    -- The thing, and cache/waiting.rs's Wanted for it, as JSON.
    about           TEXT NOT NULL UNIQUE,
    wanted          TEXT NOT NULL,
    since_ms        INTEGER NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_ms INTEGER NOT NULL,
    -- 1 if the server said when to try again: a new connection doesn't make it sooner.
    told_to_wait    INTEGER NOT NULL DEFAULT 0
) STRICT;
