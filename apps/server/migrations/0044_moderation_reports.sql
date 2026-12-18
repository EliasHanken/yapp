-- Beta slice 5a (docs/plans/2026-12-17-beta-slice5.md): the moderator role, reports
-- with what was reported as it was, and the audit log's filters.
ALTER TABLE memberships DROP CONSTRAINT memberships_role_check;
ALTER TABLE memberships ADD CONSTRAINT memberships_role_check
    CHECK (role IN ('owner', 'admin', 'moderator', 'member'));

-- A report of a message or a person. `workspace_id` is the workspace whose moderators
-- see it; NULL for reports to the server's admins (something illegal, about the server
-- itself, or in a direct conversation).
CREATE TABLE reports (
    id              uuid PRIMARY KEY,
    workspace_id    uuid REFERENCES workspaces (id) ON DELETE CASCADE,
    reporter_id     uuid REFERENCES users (id) ON DELETE SET NULL,
    target_user_id  uuid REFERENCES users (id) ON DELETE SET NULL,
    channel_id      uuid REFERENCES channels (id) ON DELETE SET NULL,
    -- No foreign key: the report and its snapshot outlive the message.
    message_id      uuid,
    -- What it's about, for grouping: the message, or the person. Set when the report is
    -- made and never cleared, so reports stay apart after an account is deleted.
    subject         uuid NOT NULL,
    reason          text NOT NULL CHECK (reason IN ('spam', 'harassment', 'hate',
                        'sexual', 'violence', 'self_harm', 'illegal', 'other')),
    note            text NOT NULL DEFAULT '' CHECK (char_length(note) <= 500),
    status          text NOT NULL DEFAULT 'open'
                        CHECK (status IN ('open', 'actioned', 'dismissed')),
    handled_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    handled_at      timestamptz,
    outcome         text NOT NULL DEFAULT '',
    -- A report is about a message or a person, checked when it's made: no CHECK here,
    -- so that the person's account can still be deleted (target_user_id goes NULL).
    created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX reports_open ON reports (workspace_id, created_at) WHERE status = 'open';
CREATE INDEX reports_by_message ON reports (message_id) WHERE message_id IS NOT NULL;
CREATE INDEX reports_by_target ON reports (target_user_id) WHERE message_id IS NULL;
-- One open report per person per message, and per person per person reported, in each
-- queue (a workspace's, or the server's admins').
CREATE UNIQUE INDEX reports_once_per_message ON reports (reporter_id, message_id,
    coalesce(workspace_id, '00000000-0000-0000-0000-000000000000'::uuid))
    WHERE status = 'open' AND message_id IS NOT NULL;
CREATE UNIQUE INDEX reports_once_per_person ON reports (reporter_id,
    coalesce(workspace_id, '00000000-0000-0000-0000-000000000000'::uuid), subject)
    WHERE status = 'open' AND message_id IS NULL;
CREATE INDEX reports_by_subject ON reports (workspace_id, subject);

-- What a reported message said when reported, for moderators only. Files by name and
-- size, never their bytes. Deleted 90 days after its report closes.
CREATE TABLE report_snapshots (
    report_id     uuid PRIMARY KEY REFERENCES reports (id) ON DELETE CASCADE,
    author_id     uuid REFERENCES users (id) ON DELETE SET NULL,
    body          text NOT NULL,
    attachments   jsonb NOT NULL DEFAULT '[]',
    sent_at       timestamptz NOT NULL,
    delete_after  timestamptz
);
CREATE INDEX report_snapshots_expiring ON report_snapshots (delete_after)
    WHERE delete_after IS NOT NULL;

ALTER TABLE audit_log DROP CONSTRAINT audit_log_action_check;
ALTER TABLE audit_log ADD CONSTRAINT audit_log_action_check CHECK (action IN (
    'member_removed', 'member_banned', 'member_unbanned', 'role_changed', 'message_deleted',
    'invite_created', 'invite_revoked', 'emoji_added', 'emoji_removed', 'sticker_added',
    'sticker_removed', 'app_installed', 'app_upgraded', 'app_upgrade_requested',
    'app_upgrade_approved', 'app_disabled', 'app_enabled', 'app_token_rotated',
    'app_uninstalled', 'app_killed', 'app_unkilled', 'report_resolved'));
-- The channel an entry happened in (a deleted message, a resolved message report), so
-- readers who can't manage channels see only entries from channels they can read. No
-- foreign key: an entry from a deleted channel stays hidden from them.
ALTER TABLE audit_log ADD COLUMN channel_id uuid;
CREATE INDEX audit_log_by_actor ON audit_log (workspace_id, actor_id, id DESC);
CREATE INDEX audit_log_by_target ON audit_log (workspace_id, target_user_id, id DESC);
