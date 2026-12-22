-- YAPP's official apps (docs/plans/2026-12-22-official-bots.md): written by the server's
-- own program at its start (`apps/official`), by no route. Nobody developed them here,
-- so nothing a developer may do reaches them, and their bots only ever use the bot
-- gateway, so they have no webhook and no webhook secret.
ALTER TABLE apps
    ADD COLUMN official boolean NOT NULL DEFAULT false,
    ALTER COLUMN developer_id DROP NOT NULL,
    DROP CONSTRAINT apps_webhook_secret_kept,
    ADD CONSTRAINT apps_webhook_secret_kept CHECK (
        official
        OR webhook_secret IS NOT NULL
        OR (webhook_secret_ct IS NOT NULL AND webhook_secret_nonce IS NOT NULL)),
    ADD CONSTRAINT apps_official_whole CHECK (
        official = (developer_id IS NULL)
        AND (NOT official OR (manifest_id LIKE 'yapp.%' AND webhook_url IS NULL)));
