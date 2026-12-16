-- Apps, their versions and installations (M3 slice 2, ADR-0016).

-- A bot is a user of kind 'bot': it has no usable password and never signs in.
ALTER TABLE users ADD COLUMN kind text NOT NULL DEFAULT 'person'
    CHECK (kind IN ('person', 'bot'));

-- An app registered on this instance by its developer.
CREATE TABLE apps (
    id             uuid PRIMARY KEY,
    -- The manifest's id (`com.example.poll`): the first to register it owns it.
    manifest_id    text NOT NULL UNIQUE,
    developer_id   uuid NOT NULL REFERENCES users (id),
    -- Kept as is: the server signs webhooks with it (ADR-0016 section 5).
    webhook_secret text NOT NULL,
    -- Set by an instance admin: every installation stops, new installs are refused.
    killed_at      timestamptz,
    created_at     timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX apps_by_developer ON apps (developer_id);

-- Every version ever uploaded, immutable. `ordinal` counts up: the highest is the latest.
CREATE TABLE app_versions (
    id         uuid PRIMARY KEY,
    app_id     uuid NOT NULL REFERENCES apps (id) ON DELETE CASCADE,
    ordinal    integer NOT NULL CHECK (ordinal > 0),
    version    text NOT NULL,
    -- Canonical JSON, kept as text so it stays byte for byte canonical.
    manifest   text NOT NULL,
    scopes     text[] NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (app_id, ordinal),
    UNIQUE (app_id, version)
);

-- One app in one workspace, running on the version an admin approved.
CREATE TABLE app_installations (
    id           uuid PRIMARY KEY,
    app_id       uuid NOT NULL REFERENCES apps (id),
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    -- Its bot. The user stays when the app is uninstalled, so its messages keep an author.
    bot_id       uuid NOT NULL UNIQUE REFERENCES users (id),
    version_id   uuid NOT NULL REFERENCES app_versions (id),
    enabled      boolean NOT NULL DEFAULT true,
    created_at   timestamptz NOT NULL DEFAULT now(),
    UNIQUE (app_id, workspace_id)
);
CREATE INDEX app_installations_by_workspace ON app_installations (workspace_id);

-- A bot's token, stored only as its SHA-256 (like sessions). One per installation.
CREATE TABLE bot_tokens (
    installation_id uuid PRIMARY KEY REFERENCES app_installations (id) ON DELETE CASCADE,
    token_hash      bytea NOT NULL UNIQUE,
    created_at      timestamptz NOT NULL DEFAULT now()
);

-- Every step of an app's life in a workspace is audited.
ALTER TABLE audit_log DROP CONSTRAINT audit_log_action_check;
ALTER TABLE audit_log ADD CONSTRAINT audit_log_action_check CHECK (action IN (
    'member_removed', 'member_banned', 'member_unbanned', 'role_changed', 'message_deleted',
    'invite_created', 'invite_revoked', 'emoji_added', 'emoji_removed', 'sticker_added',
    'sticker_removed', 'app_installed', 'app_upgraded', 'app_upgrade_requested',
    'app_upgrade_approved', 'app_disabled', 'app_enabled', 'app_token_rotated',
    'app_uninstalled', 'app_killed', 'app_unkilled'));
