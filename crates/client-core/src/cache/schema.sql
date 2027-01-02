-- Client cache schema v7 (ADR-0005). The cache is rebuildable from the server except
-- for unsent outbox rows.

CREATE TABLE users (
    id           BLOB PRIMARY KEY,
    username     TEXT NOT NULL,
    display_name TEXT NOT NULL,
    avatar_id    BLOB,
    bot          INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE workspaces (
    id       BLOB PRIMARY KEY,
    name     TEXT NOT NULL,
    role     TEXT NOT NULL,
    position INTEGER NOT NULL,
    -- What the server last said of your roles there, as JSON; NULL before roles.v1.
    standing TEXT
);

CREATE TABLE channels (
    id             BLOB PRIMARY KEY,
    -- NULL for a direct-message conversation (kind 'direct').
    workspace_id   BLOB REFERENCES workspaces (id) ON DELETE CASCADE,
    name           TEXT NOT NULL,
    kind           TEXT NOT NULL,
    -- 'text' or 'voice' (M2a).
    medium         TEXT NOT NULL DEFAULT 'text',
    -- One line under the name ('' for none).
    topic          TEXT NOT NULL DEFAULT '',
    -- 1 if you muted it (your own setting, from the server).
    muted          INTEGER NOT NULL DEFAULT 0,
    -- When that mute ends by itself, in Unix seconds; NULL until you unmute.
    muted_until    INTEGER,
    -- What you typed in its composer and haven't sent (this device only).
    draft          TEXT NOT NULL DEFAULT '',
    position       INTEGER NOT NULL,
    latest_seq     INTEGER NOT NULL DEFAULT 0,
    -- Seqs at or below base_seq are history (fetched on scroll), never auto-filled holes.
    base_seq       INTEGER NOT NULL DEFAULT 0,
    -- Highest n >= base_seq with every seq in (base_seq, n] present: the resume cursor.
    contiguous_seq INTEGER NOT NULL DEFAULT 0,
    -- Edits and deletes are caught up to this revision (set only by channel.revised).
    rev_cursor     INTEGER NOT NULL DEFAULT 0,
    -- You have read up to here (on any device); only moves forward.
    last_read_seq  INTEGER NOT NULL DEFAULT 0
);

-- Who is in each direct-message conversation (names come from users).
CREATE TABLE direct_members (
    channel_id BLOB NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    user_id    BLOB NOT NULL,
    position   INTEGER NOT NULL,
    PRIMARY KEY (channel_id, user_id)
);

CREATE TABLE messages (
    local_id          INTEGER PRIMARY KEY AUTOINCREMENT,
    id                BLOB UNIQUE,
    channel_id        BLOB NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    seq               INTEGER,
    author_id         BLOB NOT NULL,
    client_message_id BLOB NOT NULL,
    body              TEXT NOT NULL,
    created_at_ms     INTEGER NOT NULL,
    state             TEXT NOT NULL CHECK (state IN ('pending', 'sent', 'failed')),
    fail_reason       TEXT,
    edited_at_ms      INTEGER,
    -- A deleted message stays (empty body) so seqs keep no holes; views skip it.
    deleted           INTEGER NOT NULL DEFAULT 0,
    -- Revision of the state held; a change applies only if its rev is newer.
    rev               INTEGER NOT NULL DEFAULT 0,
    -- The message's files: a JSON array of the protocol's AttachmentDto.
    attachments       TEXT NOT NULL DEFAULT '[]',
    -- Reactions as you see them (JSON, M1.5), and the revision they're from: versioned
    -- apart from the text so late news of one can't shadow the other.
    reactions         TEXT NOT NULL DEFAULT '[]',
    reactions_rev     INTEGER NOT NULL DEFAULT 0,
    -- The message this one answers (its server id), and its seq when known.
    reply_to          BLOB,
    reply_to_seq      INTEGER,
    -- A GIF sent as the message (JSON, the protocol's GifDto), or NULL.
    gif               TEXT,
    -- The record of a conversation's call, as JSON (CallRecordDto); NULL otherwise.
    call              TEXT,
    -- A bot's buttons and select, as JSON (a list of ComponentDto); NULL for none.
    components        TEXT,
    -- A thread reply (ADR-0015): its root's server id, and its place in the thread once
    -- sent. One only in the thread has no seq, so "no seq" doesn't mean "not sent": a
    -- row is local (pending or failed) when state <> 'sent'.
    thread_root       BLOB,
    thread_seq        INTEGER,
    -- A reply in a thread also sent to the channel: shown in both while it's pending
    -- (once sent, its seq says so).
    also_in_channel   INTEGER NOT NULL DEFAULT 0,
    -- A poll (#161) as you see it (JSON, the protocol's PollDto with your picks), and
    -- the revision it's from: versioned apart from the text, as reactions are.
    poll              TEXT,
    poll_rev          INTEGER NOT NULL DEFAULT 0,
    -- Its event (`events.v1`) as you see it (JSON, the protocol's EventDto with what's
    -- yours), and the revision it's from, versioned as a poll is.
    event             TEXT,
    event_rev         INTEGER NOT NULL DEFAULT 0,
    -- The game it asks people to (`games.card.v1`; JSON, the protocol's PlayCardDto), and
    -- the revision it's from, versioned as a poll is.
    play              TEXT,
    play_rev          INTEGER NOT NULL DEFAULT 0,
    -- The cards of its links (JSON, a list of the protocol's LinkCardDto; NULL: none),
    -- and the revision they're from, versioned as a poll is.
    link_cards        TEXT,
    link_cards_rev    INTEGER NOT NULL DEFAULT 0,
    -- Sent without notifying (#165): no ping and no mention badge, still unread.
    silent            INTEGER NOT NULL DEFAULT 0,
    -- A forwarded copy's mark (JSON, the protocol's ForwardedDto), or NULL.
    forwarded         TEXT,
    -- A forum post not sent yet: its title (forum slice 1b). Once sent, `forum_posts`
    -- holds it.
    post_title        TEXT,
    -- A reply you wrote here in a thread: the last reply held there then, so how far you
    -- had read it (Activity). It goes with the reply, however late that's sent.
    thread_read_seq   INTEGER,
    -- An order you wrote here to an agent: what you chose for it (JSON, an AgentChoice), or
    -- NULL. It goes with the order, also if that's sent again after it failed.
    agent_choice      TEXT,
    UNIQUE (channel_id, seq),
    -- Idempotency keys are unique per author on the server, so only per author here:
    -- another member may reuse a key they saw on one of our messages.
    UNIQUE (author_id, client_message_id)
);
CREATE INDEX messages_local ON messages (channel_id, local_id) WHERE state <> 'sent';
-- A thread's replies in order. Partial: channel messages, nearly every row, have none.
CREATE UNIQUE INDEX messages_thread ON messages (thread_root, thread_seq)
    WHERE thread_root IS NOT NULL;
-- The rows a channel view lists. Counting and listing them reads only this index, not
-- the messages: a long channel's rows outgrow SQLite's page cache, and re-reading them
-- on every switch into it cost ~9 ms for 100k messages (docs/benchmarks/notes/switch-general.md).
CREATE INDEX messages_live ON messages (channel_id, seq) WHERE seq IS NOT NULL AND NOT deleted;
-- Your own newest message per channel (read position).
CREATE INDEX messages_author ON messages (channel_id, author_id, seq);
-- What was chosen for an agent with the answers to a message: asked for as a plan is drawn.
CREATE INDEX messages_choice ON messages (reply_to) WHERE agent_choice IS NOT NULL;

CREATE TABLE outbox (
    local_id        INTEGER PRIMARY KEY REFERENCES messages (local_id) ON DELETE CASCADE,
    channel_id      BLOB NOT NULL,
    -- Its thread, if it's a reply in one: the outbox is FIFO per channel and thread.
    thread_root     BLOB,
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_ms INTEGER NOT NULL,
    last_error      TEXT,
    -- Undo Send: not sent before this time. Set while it can be taken back; cleared
    -- once the outbox picks it to send (or a restart lets it go).
    held_until_ms   INTEGER
);

-- Each thread's summary as the server last sent it (ADR-0015), shown under its root.
CREATE TABLE threads (
    root_id          BLOB PRIMARY KEY,
    channel_id       BLOB NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    last_seq         INTEGER NOT NULL,
    reply_count      INTEGER NOT NULL,
    last_reply_at_ms INTEGER NOT NULL,
    -- The last repliers, newest first: a JSON array of the protocol's UserDto.
    repliers         TEXT NOT NULL,
    -- The channel revision it's from: only a newer one replaces it.
    rev              INTEGER NOT NULL,
    -- Highest n with every reply in (the newest page's start, n] held: the thread's
    -- resume cursor. Below last_seq, the thread has a hole to fill (ADR-0015).
    contiguous_seq   INTEGER NOT NULL DEFAULT 0
);

-- Threads with a hole, the one active last first: those you're in are caught up at once.
CREATE INDEX threads_behind ON threads (last_reply_at_ms) WHERE contiguous_seq < last_seq;
-- Who replied in each thread: whether you're in one, without reading its replies.
CREATE INDEX messages_thread_author ON messages (thread_root, author_id)
    WHERE thread_root IS NOT NULL;

-- Each forum post as the server last sent it (forum slice 1b): its title (NULL once
-- deleted) and when it last moved. A root's thread summary may say it moved later.
-- Keyed by the root's server id, which may come before the root itself is held.
CREATE TABLE forum_posts (
    root_id             BLOB PRIMARY KEY,
    channel_id          BLOB NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    title               TEXT,
    last_activity_at_ms INTEGER NOT NULL,
    -- The root's revision the title is from.
    rev                 INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX forum_posts_channel ON forum_posts (channel_id);

-- Which threads you follow and how far you've read each (a thread seq), as the server
-- last said or as read here (ADR-0015, threads slice 6).
CREATE TABLE thread_follows (
    root_id    BLOB PRIMARY KEY,
    channel_id BLOB NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    -- NULL until the server says (a read mark kept only here).
    following  INTEGER,
    read_seq   INTEGER NOT NULL DEFAULT 0
);

-- What you typed in a thread's composer and haven't sent (this device only), as
-- channels.draft is for a channel's.
CREATE TABLE thread_drafts (
    root_id    BLOB PRIMARY KEY,
    channel_id BLOB NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    text       TEXT NOT NULL
);

-- Trigram tokenizer: substring search that also works for CJK (queries >= 3 chars).
CREATE VIRTUAL TABLE messages_fts USING fts5 (
    body, content = 'messages', content_rowid = 'local_id', tokenize = 'trigram'
);
CREATE TRIGGER messages_ai AFTER INSERT ON messages BEGIN
    INSERT INTO messages_fts (rowid, body) VALUES (new.local_id, new.body);
END;
CREATE TRIGGER messages_ad AFTER DELETE ON messages BEGIN
    INSERT INTO messages_fts (messages_fts, rowid, body) VALUES ('delete', old.local_id, old.body);
END;
CREATE TRIGGER messages_au AFTER UPDATE OF body ON messages BEGIN
    INSERT INTO messages_fts (messages_fts, rowid, body) VALUES ('delete', old.local_id, old.body);
    INSERT INTO messages_fts (rowid, body) VALUES (new.local_id, new.body);
END;

-- Which due reminders this device has told of (Remind me, beta slice 9): each coming-due
-- (a message and its time, Unix ms) is told once per device. The list is the server's.
CREATE TABLE reminder_notices (
    message_id   BLOB NOT NULL,
    remind_at_ms INTEGER NOT NULL,
    PRIMARY KEY (message_id, remind_at_ms)
) STRICT;

-- The voice messages you've played on this device: nobody else is told.
CREATE TABLE voice_played (attachment_id BLOB PRIMARY KEY) STRICT;

-- This device's preferences for the account (M1.5), such as recently used emoji.
CREATE TABLE prefs (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;

-- Your friends and friend requests (Friends, slice 2): the server's whole answer to
-- GET /v1/friends, as JSON, in one row, so Direct messages draws them at once on launch.
CREATE TABLE friends (
    id    INTEGER PRIMARY KEY CHECK (id = 1),
    lists TEXT NOT NULL
) STRICT;

-- Activity (its slice 3): the mentions and replies the server last listed as needing you,
-- and those finished lately, to put back.
CREATE TABLE inbox_items (
    message_id  BLOB PRIMARY KEY,
    -- Its thread and place there, if it's a reply in one.
    thread_root BLOB,
    thread_seq  INTEGER,
    -- 1 if the server has it as needing you.
    open        INTEGER NOT NULL,
    -- New with every write: a list read before it doesn't undo it.
    stamp       INTEGER NOT NULL,
    -- The protocol's InboxItemDto, as JSON.
    item        TEXT NOT NULL
) STRICT;

-- What you finished (done 1) or put back (0) that the server hasn't taken yet: your last
-- word on each message, in the order you said them. A message written after it
-- (local_id > after_message) that answers what you put back finishes that after all, once
-- it's sent.
CREATE TABLE inbox_changes (
    turn       INTEGER PRIMARY KEY AUTOINCREMENT,
    message_id BLOB NOT NULL UNIQUE,
    done       INTEGER NOT NULL,
    after_message INTEGER NOT NULL
) STRICT;

-- Channels in sections, as the server last listed them; what's in none of them has no row
-- in section_channels.
CREATE TABLE channel_sections (
    id           BLOB PRIMARY KEY,
    workspace_id BLOB NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    position     INTEGER NOT NULL,
    -- 1 if you folded it on this device.
    folded       INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE TABLE section_channels (
    channel_id BLOB PRIMARY KEY REFERENCES channels (id) ON DELETE CASCADE,
    section_id BLOB NOT NULL REFERENCES channel_sections (id) ON DELETE CASCADE
) STRICT;

-- When you last opened each channel on this device, for Quiet; until you do, when the
-- device first heard of it.
CREATE TABLE channel_opened (
    channel_id BLOB PRIMARY KEY REFERENCES channels (id) ON DELETE CASCADE,
    at_ms      INTEGER NOT NULL
) STRICT;

-- What you wrote in docs and the server doesn't have yet (`docs.live.v1`): the doc's
-- DocSummaryDto, and live_docs' Unsent, as JSON.
CREATE TABLE doc_unsent (
    doc_id BLOB PRIMARY KEY,
    doc    TEXT NOT NULL,
    unsent TEXT NOT NULL
) STRICT;

-- "Your copy": a doc's text as you had it, when it couldn't be joined with the server's. It
-- stays until you say so.
CREATE TABLE doc_copies (
    id     INTEGER PRIMARY KEY AUTOINCREMENT,
    doc_id BLOB NOT NULL,
    title  TEXT NOT NULL,
    text   TEXT NOT NULL,
    why    TEXT NOT NULL,
    at_ms  INTEGER NOT NULL
) STRICT;
