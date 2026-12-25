-- Videos that play in a message (docs/plans/2026-12-24-videos-in-chat.md): how long one is,
-- its size as it's shown and its codec, as the server read them from the file. All NULL on
-- every other file, and on videos sent before this, which stay files to save.
ALTER TABLE attachments
    ADD COLUMN video_ms integer CHECK (video_ms BETWEEN 1 AND 600000),
    ADD COLUMN video_width integer CHECK (video_width BETWEEN 1 AND 4096),
    ADD COLUMN video_height integer CHECK (video_height BETWEEN 1 AND 4096),
    ADD COLUMN video_codec text CHECK (video_codec IN ('h264', 'hevc', 'av1')),
    ADD CONSTRAINT attachments_video_whole
        CHECK (num_nulls(video_ms, video_width, video_height, video_codec) IN (0, 4)),
    ADD CONSTRAINT attachments_video_only
        CHECK (video_ms IS NULL OR (width IS NULL AND voice_ms IS NULL AND NOT sticker));
