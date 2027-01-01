-- The picture of a video (#597), as YouTube has it, without its hidden notes. With the
-- answer it's from, and gone with it. A new look at a video gives it a new id, so an id
-- always means the same picture.
ALTER TABLE site_items ADD COLUMN picture_id uuid;
ALTER TABLE site_items ADD COLUMN picture bytea CHECK (octet_length(picture) <= 262144);
ALTER TABLE site_items ADD CONSTRAINT site_items_whole_picture
    CHECK ((picture IS NULL) = (picture_id IS NULL) AND (picture IS NULL OR card IS NOT NULL));
