-- Muting for a while (right-click menus, slice 1): when a mute ends by itself. NULL is a
-- mute until the person unmutes, as every mute was before. A mute whose time has passed
-- is read as no mute; the row stays until the next mute or unmute replaces it.
ALTER TABLE channel_mutes ADD COLUMN until timestamptz;
