-- Voice messages (docs/plans/2026-12-22-voice-messages.md): an attachment that is a
-- recording. Its length as the server read it from the bytes, and its sender's drawing of
-- how loud it is: 64 levels, one digit each. Both NULL on every other file.
ALTER TABLE attachments
    ADD COLUMN voice_ms integer CHECK (voice_ms BETWEEN 1 AND 300000),
    ADD COLUMN voice_waveform text CHECK (voice_waveform ~ '^[0-9a-f]{64}$'),
    ADD CONSTRAINT attachments_voice_whole CHECK ((voice_ms IS NULL) = (voice_waveform IS NULL)),
    ADD CONSTRAINT attachments_voice_only CHECK (voice_ms IS NULL OR (width IS NULL AND NOT sticker));
