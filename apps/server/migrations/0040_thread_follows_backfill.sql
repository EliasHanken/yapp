-- Threads from before following (ADR-0015, threads slice 6): the author of each root and
-- everyone who replied follow it, read up to where it stands, so nothing old shows as
-- unread after the deploy. Rows already there are kept.
INSERT INTO thread_follows (user_id, root_id, channel_id, following, read_seq)
SELECT DISTINCT p.user_id, t.root_id, t.channel_id, true, t.last_seq
FROM threads t
CROSS JOIN LATERAL (
    SELECT m.author_id AS user_id FROM messages m WHERE m.id = t.root_id
    UNION
    SELECT m.author_id FROM messages m WHERE m.thread_root = t.root_id
) p
ON CONFLICT (user_id, root_id) DO NOTHING;
