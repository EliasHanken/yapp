-- M2a slice 1: voice channels. A voice channel is a workspace channel that also has a
-- voice room; it keeps its text chat, so everything else about channels applies to it.
-- Who is in a voice room is not stored: it lives in the gateway while people are there.
ALTER TABLE channels
    ADD COLUMN medium text NOT NULL DEFAULT 'text'
    CHECK (medium IN ('text', 'voice'));
ALTER TABLE channels
    ADD CONSTRAINT channels_direct_is_text CHECK (kind <> 'direct' OR medium = 'text');
