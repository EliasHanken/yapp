-- A GIF sent from the server's GIF provider (M1.5 slice 6): the provider's id, title
-- and file addresses as the server looked them up when it was sent. Cleared on delete.
ALTER TABLE messages ADD COLUMN gif jsonb;
