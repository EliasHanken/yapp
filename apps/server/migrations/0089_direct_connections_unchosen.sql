-- Whether someone chose who their calls may connect to directly, or not yet: what then counts
-- is in one place, `DirectConnections::DEFAULT`, and can change without a migration. No app
-- has offered the choice so far, so every 'talk' there is was the column's default.
ALTER TABLE users
    ALTER COLUMN direct_connections DROP DEFAULT,
    ALTER COLUMN direct_connections DROP NOT NULL;
UPDATE users SET direct_connections = NULL WHERE direct_connections = 'talk';
