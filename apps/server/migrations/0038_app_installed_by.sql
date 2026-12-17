-- Who installed each app, for the card every member sees (M3). Kept while their account
-- exists. Installs made before this column are filled in from the audit log, which
-- names the installer of each bot.
ALTER TABLE app_installations
    ADD COLUMN installed_by uuid REFERENCES users (id) ON DELETE SET NULL;

UPDATE app_installations i SET installed_by = l.actor_id
FROM (
    SELECT DISTINCT ON (target_user_id) target_user_id, actor_id
    FROM audit_log WHERE action = 'app_installed'
    ORDER BY target_user_id, id
) l
WHERE l.target_user_id = i.bot_id;
