-- What signed in, shown in the user's session list (from the client's User-Agent).
ALTER TABLE sessions ADD COLUMN label text;
