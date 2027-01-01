-- A bot asks, a person says yes (`asks.v1`, ADR-0016's amendment of 2026-12-28).

-- Since when somebody has their role: an admin may answer a day after they became one. The
-- database sets it, so that no path that changes a role can forget to. A workspace's first member
-- made it, and never waits.
ALTER TABLE memberships ADD COLUMN role_since timestamptz NOT NULL DEFAULT now();
UPDATE memberships SET role_since = '-infinity' WHERE role = 'owner';

CREATE FUNCTION set_role_since() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' AND NEW.role = OLD.role THEN
        NEW.role_since := OLD.role_since;
    ELSIF TG_OP = 'INSERT' AND NEW.role = 'owner' AND NOT EXISTS
        (SELECT 1 FROM memberships m WHERE m.workspace_id = NEW.workspace_id) THEN
        NEW.role_since := '-infinity';
    ELSE
        NEW.role_since := clock_timestamp();
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER memberships_role_since BEFORE INSERT OR UPDATE OF role ON memberships
    FOR EACH ROW EXECUTE FUNCTION set_role_since();

-- One ask, on one message. `state` is what was written down: whether its time is over is asked of
-- the clock, wherever it matters. An ask outlives its installation, as the message does, so there's
-- no foreign key to that.
CREATE TABLE app_asks (
    id              uuid PRIMARY KEY,
    message_id      uuid NOT NULL UNIQUE REFERENCES messages (id) ON DELETE CASCADE,
    channel_id      uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    workspace_id    uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    app_id          uuid NOT NULL,
    installation_id uuid NOT NULL,
    client_ask_id   uuid NOT NULL,
    -- One of the approved manifest's actions, as an admin approved it.
    action          text NOT NULL,
    action_title    text NOT NULL,
    -- SHA-256 of all the bot sent, to know the same ask again; the card as it was frozen; and its
    -- fingerprint. NULL, all three, once the message is deleted.
    asked           bytea,
    card            jsonb,
    fingerprint     bytea,
    -- The use of the bot that it asks after: each counts for one ask.
    interaction_id  uuid UNIQUE,
    state           text NOT NULL DEFAULT 'open' CHECK (state IN
        ('open', 'yes', 'begun', 'done', 'failed', 'no', 'ran_out', 'taken_back', 'stopped', 'void')),
    created_at      timestamptz NOT NULL DEFAULT clock_timestamp(),
    until           timestamptz NOT NULL,
    answer          text CHECK (answer IN ('yes', 'no')),
    answered_by     uuid REFERENCES users (id),
    answered_at     timestamptz,
    answer_says     text,
    -- Who took the yes: only this try of the bot gets it again.
    run             uuid,
    taken_at        timestamptz,
    over_at         timestamptz,
    bot_says        text,
    -- It ended where its channel couldn't be held: people and the bot are still to be told.
    untold          boolean NOT NULL DEFAULT false,
    UNIQUE (installation_id, client_ask_id),
    CHECK ((answer IS NULL) = (answered_by IS NULL) AND (answer IS NULL) = (answered_at IS NULL)),
    CHECK (state NOT IN ('yes', 'begun', 'done', 'failed', 'void') OR answer = 'yes'),
    CHECK ((state IN ('begun', 'done', 'failed')) = (run IS NOT NULL AND taken_at IS NOT NULL))
);
CREATE INDEX app_asks_counted ON app_asks (app_id, workspace_id, created_at);
CREATE INDEX app_asks_waiting ON app_asks (installation_id) WHERE state IN ('open', 'yes');
CREATE INDEX app_asks_untold ON app_asks (id) WHERE untold;
CREATE INDEX app_asks_by_answerer ON app_asks (answered_by) WHERE answered_by IS NOT NULL;
CREATE INDEX app_asks_by_channel ON app_asks (channel_id);

-- What a card says of the use it came after, and when that was.
ALTER TABLE app_interactions
    ADD COLUMN command text,
    ADD COLUMN used_at timestamptz NOT NULL DEFAULT clock_timestamp();

-- News of an ask doesn't wait behind its channel's other events (`queue::lane`).
CREATE INDEX app_events_heads_2 ON app_events (
    installation_id,
    coalesce(CASE WHEN type IN ('interaction', 'ask.answered', 'ask.over') THEN id ELSE channel_id END,
             '00000000-0000-0000-0000-000000000000'::uuid),
    ord
) WHERE dead_at IS NULL;
DROP INDEX app_events_heads;
ALTER INDEX app_events_heads_2 RENAME TO app_events_heads;

-- Who answered. The list from 0117_bots_that_speak.sql, plus one.
ALTER TABLE audit_log DROP CONSTRAINT audit_log_action_check;
ALTER TABLE audit_log ADD CONSTRAINT audit_log_action_check CHECK (action IN (
    'member_removed', 'member_banned', 'member_unbanned', 'role_changed', 'message_deleted',
    'invite_created', 'invite_revoked', 'emoji_added', 'emoji_removed', 'sticker_added',
    'sticker_removed', 'app_installed', 'app_upgraded', 'app_upgrade_requested',
    'app_upgrade_approved', 'app_disabled', 'app_enabled', 'app_token_rotated', 'app_linked',
    'app_uninstalled', 'app_killed', 'app_unkilled', 'report_resolved',
    'timed_out', 'timeout_lifted', 'slow_mode_changed', 'lockdown_started',
    'lockdown_lifted', 'word_filter_changed', 'message_held', 'message_released',
    'welcome_changed', 'webhook_created', 'webhook_regenerated', 'webhook_deleted',
    'app_paused', 'app_resumed',
    'ai_tools_enabled', 'ai_tools_disabled', 'ai_token_created', 'ai_token_revoked',
    'voice_moved', 'voice_disconnected', 'voice_muted', 'voice_unmuted',
    'voice_settings_changed',
    'room_settings_changed', 'room_ended',
    'link_cards_enabled', 'link_cards_disabled', 'link_cards_hidden',
    'channel_ban_added', 'channel_ban_lifted',
    'role_created', 'role_edited', 'role_deleted', 'role_given', 'role_taken',
    'event_settings_changed', 'event_changed', 'event_cancelled',
    'channel_access_changed', 'channel_closed',
    'section_created', 'section_renamed', 'section_deleted', 'channel_moved',
    'look_changed', 'look_removed', 'look_allowed', 'workspace_renamed', 'name_removed',
    'sound_added', 'sound_renamed', 'sound_removed', 'soundboard_changed',
    'panel_added', 'panel_shown', 'panel_removed',
    'games_enabled', 'games_disabled',
    'panel_lines_opened', 'panel_lines_closed',
    'doc_added', 'doc_changed', 'doc_deleted', 'doc_moved',
    'doc_access_changed', 'doc_restored',
    'agent_added', 'agent_let_in', 'agent_taken_out',
    'channel_repository_changed',
    'doc_comment_deleted',
    'app_voice_allowed', 'app_voice_stopped',
    'ask_answered'));
