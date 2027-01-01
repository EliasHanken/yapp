-- A switch of its own for cards for links to YouTube (#597): on where GitHub's are on, so
-- nobody who turned cards off gets some all the same.
ALTER TABLE workspaces ADD COLUMN youtube_cards boolean NOT NULL DEFAULT true;
UPDATE workspaces SET youtube_cards = false WHERE NOT link_cards;

-- It's turned on or off: two more than whatever the log takes by now. Written out, the list would
-- leave out what another migration before this one added.
DO $$
DECLARE
    so_far text;
BEGIN
    SELECT pg_get_expr(conbin, conrelid) INTO STRICT so_far FROM pg_constraint
        WHERE conrelid = 'audit_log'::regclass AND conname = 'audit_log_action_check';
    EXECUTE format(
        'ALTER TABLE audit_log DROP CONSTRAINT audit_log_action_check, '
        'ADD CONSTRAINT audit_log_action_check CHECK (action = %L OR action = %L OR %s)',
        'youtube_cards_enabled', 'youtube_cards_disabled', so_far);
END $$;
