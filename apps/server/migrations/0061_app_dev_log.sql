-- The Developer page's server side (Connect slice 2, docs/plans/2026-12-20-connect.md,
-- threats T74 and T75): webhook secrets sealed at rest and rotated with an overlap, and
-- an app's delivery log for its developer.

-- Webhook secrets, sealed with XChaCha20-Poly1305 under the server's key file, with
-- `app-webhook:<app id>` as associated data (`apps::secrets`). `webhook_secret` keeps a
-- secret only until the server's next start seals it: nothing writes it any more.
ALTER TABLE apps ALTER COLUMN webhook_secret DROP NOT NULL;
ALTER TABLE apps
    ADD COLUMN webhook_secret_ct      bytea,
    ADD COLUMN webhook_secret_nonce   bytea,
    -- The secret before the last rotation: it signs too, after the new one, until then.
    ADD COLUMN webhook_previous_ct    bytea,
    ADD COLUMN webhook_previous_nonce bytea,
    ADD COLUMN webhook_previous_until timestamptz,
    ADD CONSTRAINT apps_webhook_secret_kept CHECK (
        webhook_secret IS NOT NULL
        OR (webhook_secret_ct IS NOT NULL AND webhook_secret_nonce IS NOT NULL)),
    ADD CONSTRAINT apps_webhook_previous_whole CHECK (
        (webhook_previous_ct IS NULL) = (webhook_previous_nonce IS NULL)
        AND (webhook_previous_ct IS NULL) = (webhook_previous_until IS NULL));

-- What happened to an app's events, and which of its bot's requests the bot API refused:
-- metadata only, for its developer. Kept three days and 500 rows an app (`app_log::prune`).
-- The checks hold every text column to a few words the server writes, so a body, a URL,
-- a message or a secret can't land here by mistake.
CREATE TABLE app_log (
    id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    app_id          uuid NOT NULL REFERENCES apps (id) ON DELETE CASCADE,
    -- No foreign key: the log outlives an uninstall, as `app_events` does.
    installation_id uuid NOT NULL,
    workspace_id    uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    kind            text NOT NULL CHECK (kind IN ('delivery', 'api')),
    -- The event's type, or the request's method and route template (no ids, no query).
    what            text NOT NULL CHECK (
        what ~ '^([a-z][a-z_.]{0,63}|(GET|HEAD|POST|PUT|PATCH|DELETE) /v1/bot/[a-z0-9_/{}-]{1,120})$'),
    outcome         text NOT NULL CHECK (
        outcome IN ('delivered', 'failed', 'dropped', 'dead_letter', 'refused')),
    -- What the webhook or the API answered.
    status          smallint,
    -- Why, in a coarse word (`timeout`, `http_5xx`, `missing_scope`).
    error           text CHECK (error ~ '^[a-z0-9_]{1,40}$'),
    -- The missing scope or the limit hit.
    detail          text CHECK (detail ~ '^[a-z0-9_:. ]{1,40}$'),
    latency_ms      integer,
    attempt         integer,
    at              timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX app_log_by_app ON app_log (app_id, id DESC);
CREATE INDEX app_log_by_time ON app_log (at);
