-- The network a session signed in from (IPv4 address or IPv6 /64), so a network that
-- has signed in to an account is exempt from that account's failed-login delay.
ALTER TABLE sessions ADD COLUMN client_key text;
CREATE INDEX sessions_user_client ON sessions (user_id, client_key);
