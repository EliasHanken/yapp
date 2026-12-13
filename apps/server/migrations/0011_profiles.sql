-- Profiles (M1 slice 7b): a short bio, and a picture and banner. Their bytes are in
-- object storage under the image id; the type was decided from the bytes on upload.
CREATE TABLE profile_images (
    id           uuid PRIMARY KEY,
    user_id      uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    content_type text NOT NULL,
    size         bigint NOT NULL CHECK (size >= 0),
    created_at   timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX profile_images_user ON profile_images (user_id);

ALTER TABLE users
    ADD COLUMN bio text NOT NULL DEFAULT '' CHECK (octet_length(bio) <= 4096),
    ADD COLUMN avatar_id uuid UNIQUE REFERENCES profile_images (id) ON DELETE SET NULL,
    ADD COLUMN banner_id uuid UNIQUE REFERENCES profile_images (id) ON DELETE SET NULL;
