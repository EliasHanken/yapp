-- #161: native polls. A poll belongs to a message, whose body is its question (so search
-- finds it, and apps from before polls show it as text). Closing a poll early sets
-- ends_at to the moment it closed. Deleting the message (the tombstone) deletes its
-- poll, and with it the options and votes.
CREATE TABLE polls (
    message_id uuid PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
    choice     text NOT NULL CHECK (choice IN ('one', 'many')),
    ends_at    timestamptz
);

-- Options get new ids when the author edits them, which is only allowed before the
-- first vote.
CREATE TABLE poll_options (
    id         uuid PRIMARY KEY,
    message_id uuid NOT NULL REFERENCES polls (message_id) ON DELETE CASCADE,
    position   smallint NOT NULL CHECK (position BETWEEN 0 AND 9),
    text       text NOT NULL CHECK (char_length(text) BETWEEN 1 AND 80),
    UNIQUE (message_id, position)
);

-- One vote per person per option.
CREATE TABLE poll_votes (
    option_id  uuid NOT NULL REFERENCES poll_options (id) ON DELETE CASCADE,
    message_id uuid NOT NULL REFERENCES polls (message_id) ON DELETE CASCADE,
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (option_id, user_id)
);
CREATE INDEX poll_votes_by_message ON poll_votes (message_id, user_id);
