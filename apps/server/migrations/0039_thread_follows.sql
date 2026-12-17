-- Who follows which thread, and how far they have read it (ADR-0015, threads slice 6).
-- One row per person and thread: starting a thread, replying in it or being mentioned
-- in it sets `following`; unfollowing clears it until they reply or are mentioned again.
-- `unfollowed` says they chose to: then a reply under their own message doesn't follow
-- them again (a row can also be not following because they only read the thread).
-- `read_seq` is a thread_seq: it moves forward only and never past the thread's last.
-- A row outlives a person's access to the channel; every read checks access again.
CREATE TABLE thread_follows (
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    root_id    uuid NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    channel_id uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    following  boolean NOT NULL,
    unfollowed boolean NOT NULL DEFAULT false,
    read_seq   bigint NOT NULL DEFAULT 0 CHECK (read_seq >= 0),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, root_id)
);

-- The threads a person follows, for their list.
CREATE INDEX thread_follows_followed ON thread_follows (user_id) WHERE following;
-- Cascades from a deleted root or channel.
CREATE INDEX thread_follows_root ON thread_follows (root_id);
CREATE INDEX thread_follows_channel ON thread_follows (channel_id);
