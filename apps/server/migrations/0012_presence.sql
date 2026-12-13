-- Presence (M1 slice 7b): the status a person chose. Being connected is not stored; the
-- gateway knows it (presence is ephemeral, AGENT.md).
ALTER TABLE users
    ADD COLUMN presence text NOT NULL DEFAULT 'online'
        CHECK (presence IN ('online', 'idle', 'do_not_disturb', 'invisible'));
