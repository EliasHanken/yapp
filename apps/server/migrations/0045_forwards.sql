-- Beta slice 9: forwarding. A forwarded copy is a message of its forwarder's, marked
-- with where it came from as far as its readers may know: `{"from": "general"}`, or `{}`
-- when the source can't be named to them. No link or id to the original is kept, so the
-- copy reveals nothing about it beyond that name. NULL on every message not forwarded.
ALTER TABLE messages ADD COLUMN forwarded jsonb;
