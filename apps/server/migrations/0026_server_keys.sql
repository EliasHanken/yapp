-- Secret keys the server makes for itself on first use, by purpose (such as the
-- anonymous ids a GIF provider sees). Never sent anywhere.
CREATE TABLE server_keys (
    purpose text PRIMARY KEY,
    key bytea NOT NULL CHECK (length(key) = 32),
    created_at timestamptz NOT NULL DEFAULT now()
);
