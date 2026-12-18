-- Forum channels (docs/plans/2026-12-17-forum.md). A forum holds posts: each post is a
-- root message (with the channel's next seq, as any channel message) with a title,
-- and its replies are its thread (ADR-0015). Tags, guidelines and locks are used by
-- later forum slices; the tables come together so the schema changes once.
ALTER TABLE channels DROP CONSTRAINT channels_medium_check;
ALTER TABLE channels ADD CONSTRAINT channels_medium_check
    CHECK (medium IN ('text', 'voice', 'forum'));
-- A forum's guidelines, shown above its list and in the new-post form.
ALTER TABLE channels ADD COLUMN guidelines text NOT NULL DEFAULT ''
    CHECK (char_length(guidelines) <= 4000);

-- One row per post: the root's title, and when it last moved (the list's order).
CREATE TABLE forum_posts (
    root_id          uuid PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
    channel_id       uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    -- NULL only once the post is deleted: a title can be the offending part.
    title            text CHECK (title IS NULL OR char_length(title) BETWEEN 1 AND 100),
    -- Posted, or last replied to; edits don't count.
    last_activity_at timestamptz NOT NULL,
    -- No new replies (moderators, a later slice).
    locked_at        timestamptz,
    -- The channel revision of its last title, tag or lock change; 0 if never changed.
    rev              bigint NOT NULL DEFAULT 0 CHECK (rev >= 0),
    search           tsvector GENERATED ALWAYS AS (to_tsvector('simple', coalesce(title, ''))) STORED
);
CREATE INDEX forum_posts_activity ON forum_posts (channel_id, last_activity_at DESC, root_id DESC);
CREATE INDEX forum_posts_search ON forum_posts USING gin (search);

-- A forum's tags: at most 20, named, in an order; "moderated" tags only moderators apply.
CREATE TABLE forum_tags (
    id         uuid PRIMARY KEY,
    channel_id uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    name       text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 24),
    position   smallint NOT NULL,
    moderated  boolean NOT NULL DEFAULT false
);
CREATE UNIQUE INDEX forum_tags_name ON forum_tags (channel_id, lower(name));
CREATE TABLE forum_post_tags (
    root_id uuid NOT NULL REFERENCES forum_posts (root_id) ON DELETE CASCADE,
    tag_id  uuid NOT NULL REFERENCES forum_tags (id) ON DELETE CASCADE,
    PRIMARY KEY (root_id, tag_id)
);
CREATE INDEX forum_post_tags_tag ON forum_post_tags (tag_id);
