-- Events in channels (docs/plans/2026-12-22-events.md). An event belongs to the message
-- it was posted with: that message's author made it, whoever reads the channel sees it,
-- and it goes when the message does.
CREATE TABLE channel_events (
    id               uuid PRIMARY KEY,
    workspace_id     uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    channel_id       uuid NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    message_id       uuid NOT NULL UNIQUE REFERENCES messages (id) ON DELETE CASCADE,
    name             text NOT NULL,
    text             text NOT NULL DEFAULT '',
    -- When it starts, as written. The real moments, in channel_event_dates, are worked out
    -- from these, and again when a zone's rules change.
    day              date NOT NULL,
    clock            time NOT NULL,
    zone             text NOT NULL,
    minutes          integer NOT NULL CHECK (minutes > 0),
    voice_channel_id uuid REFERENCES channels (id) ON DELETE SET NULL,
    cancelled_at     timestamptz,
    -- Goes up with every change to it, so nobody saves over what they haven't seen.
    version          integer NOT NULL DEFAULT 1,
    created_at       timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX channel_events_workspace ON channel_events (workspace_id);
CREATE INDEX channel_events_channel ON channel_events (channel_id);
CREATE INDEX channel_events_voice ON channel_events (voice_channel_id)
    WHERE voice_channel_id IS NOT NULL;

-- Each date of an event, by the day it was written for.
CREATE TABLE channel_event_dates (
    event_id  uuid NOT NULL REFERENCES channel_events (id) ON DELETE CASCADE,
    day       date NOT NULL,
    starts_at timestamptz NOT NULL,
    ends_at   timestamptz NOT NULL,
    PRIMARY KEY (event_id, day)
);
CREATE INDEX channel_event_dates_ends ON channel_event_dates (ends_at);

-- What someone said about an event. It goes with their membership, and what hangs on it
-- goes with it.
CREATE TABLE channel_event_people (
    event_id     uuid NOT NULL REFERENCES channel_events (id) ON DELETE CASCADE,
    user_id      uuid NOT NULL,
    workspace_id uuid NOT NULL,
    interested   boolean NOT NULL DEFAULT false,
    -- How long before it they're reminded, if they're interested or going.
    remind       text NOT NULL DEFAULT 'ten_minutes'
        CHECK (remind IN ('ten_minutes', 'hour', 'day', 'never')),
    PRIMARY KEY (event_id, user_id),
    FOREIGN KEY (workspace_id, user_id)
        REFERENCES memberships (workspace_id, user_id) ON DELETE CASCADE
);
CREATE INDEX channel_event_people_person ON channel_event_people (user_id, workspace_id);

-- Who said they're going, and on which date. When a date moves they're asked again: until
-- they answer they don't count as going, but what becomes of it is still news to them.
CREATE TABLE channel_event_going (
    event_id uuid NOT NULL,
    day      date NOT NULL,
    user_id  uuid NOT NULL,
    said_at  timestamptz NOT NULL DEFAULT now(),
    asked_again boolean NOT NULL DEFAULT false,
    PRIMARY KEY (event_id, day, user_id),
    FOREIGN KEY (event_id, day) REFERENCES channel_event_dates (event_id, day)
        ON DELETE CASCADE ON UPDATE CASCADE,
    FOREIGN KEY (event_id, user_id) REFERENCES channel_event_people (event_id, user_id)
        ON DELETE CASCADE
);
CREATE INDEX channel_event_going_person ON channel_event_going (event_id, user_id);

-- One reminder a person for each moment an event starts. The scheduled messages' loop
-- marks it told in the transaction that decides it, so it's told once, also across a
-- restart. A told one stays, so answering again doesn't tell it again.
CREATE TABLE channel_event_reminders (
    event_id    uuid NOT NULL,
    user_id     uuid NOT NULL,
    starts_at   timestamptz NOT NULL,
    remind_at   timestamptz NOT NULL,
    told_at     timestamptz,
    put_away_at timestamptz,
    PRIMARY KEY (event_id, user_id, starts_at),
    FOREIGN KEY (event_id, user_id) REFERENCES channel_event_people (event_id, user_id)
        ON DELETE CASCADE
);
CREATE INDEX channel_event_reminders_waiting ON channel_event_reminders (remind_at)
    WHERE told_at IS NULL;

-- Who may make one, of those who may write in the channel.
ALTER TABLE workspaces
    ADD COLUMN event_makers text NOT NULL DEFAULT 'everyone'
        CHECK (event_makers IN ('everyone', 'moderators'));

-- Changing and cancelling others' events is a switch of its own; moderators start with it,
-- as they do in a new workspace, at its place in the domain's order. Where moderators no
-- longer delete others' messages, someone chose that, and they don't get this either.
UPDATE workspace_roles SET version = version + 1, switches = ARRAY(
    SELECT s FROM unnest(array_append(switches, 'manage_events')) WITH ORDINALITY AS t (s, n)
    ORDER BY s NOT IN ('host_rooms', 'move_people', 'disconnect_people', 'mute_people',
                       'invite_people', 'add_emoji'),
             s <> 'manage_events', n)
WHERE builtin = 'moderator' AND 'delete_messages' = ANY (switches)
  AND NOT 'manage_events' = ANY (switches);

-- What became of an event someone had answered. `event_at` is when it starts now, or
-- would have, and only those kinds have it.
ALTER TABLE inbox_items
    ADD COLUMN event_at timestamptz,
    DROP CONSTRAINT inbox_items_kind_check,
    ADD CONSTRAINT inbox_items_kind_check CHECK (kind IN
        ('mention', 'reply', 'reaction', 'event_moved', 'event_cancelled', 'event_removed')),
    ADD CONSTRAINT inbox_items_event_at_check CHECK
        ((event_at IS NOT NULL)
         = (kind IN ('event_moved', 'event_cancelled', 'event_removed')));

-- The list from 0078_custom_roles.sql, plus three.
ALTER TABLE audit_log DROP CONSTRAINT audit_log_action_check;
ALTER TABLE audit_log ADD CONSTRAINT audit_log_action_check CHECK (action IN (
    'member_removed', 'member_banned', 'member_unbanned', 'role_changed', 'message_deleted',
    'invite_created', 'invite_revoked', 'emoji_added', 'emoji_removed', 'sticker_added',
    'sticker_removed', 'app_installed', 'app_upgraded', 'app_upgrade_requested',
    'app_upgrade_approved', 'app_disabled', 'app_enabled', 'app_token_rotated',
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
    'event_settings_changed', 'event_changed', 'event_cancelled'));
