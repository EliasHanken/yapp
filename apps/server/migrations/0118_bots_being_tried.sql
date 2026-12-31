-- A bot somebody made is theirs alone until they let everyone use it (#1079): while this is true,
-- only its maker (`apps.developer_id`) has its command, and it says nothing in a channel.
ALTER TABLE app_installations ADD COLUMN trying boolean NOT NULL DEFAULT false;
