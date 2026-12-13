-- Presence (M1 slice 7b): a counter per change of the chosen status, so the gateway can
-- tell an older stored value from a newer one when a choice races a connecting device.
ALTER TABLE users ADD COLUMN presence_rev bigint NOT NULL DEFAULT 0;
