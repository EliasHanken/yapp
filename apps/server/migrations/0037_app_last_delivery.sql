-- How the last try at sending each installation's bot an event went (M3 slice 8), for
-- the workspace's owner and admins: when, and why it failed (none when it got there).
ALTER TABLE app_installations
    ADD COLUMN last_delivery_at timestamptz,
    ADD COLUMN last_delivery_error text;
