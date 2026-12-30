-- A recovery code made by whoever runs the server, for someone who has none left (#847,
-- `yapp-server admin recovery-code`). It is a recovery code like the others, kept as a hash
-- and usable once, but it ends by itself. An account has at most one that still works.
--
-- `works_until` is set for these only; the ones people make themselves have no end. The
-- command is another program than the server, so `untold` is its word to it: say in the log
-- for whom it was made, and tell that person's devices. One that ends unused (another was
-- made, the password changed, its owner got back in) is `ended` and keeps its row: the
-- server may not have told of it yet.
ALTER TABLE recovery_codes
    ADD COLUMN works_until timestamptz,
    ADD COLUMN untold boolean NOT NULL DEFAULT false,
    ADD COLUMN ended boolean NOT NULL DEFAULT false;
CREATE INDEX recovery_codes_by_operator ON recovery_codes (user_id, created_at)
    WHERE works_until IS NOT NULL;
CREATE INDEX recovery_codes_untold ON recovery_codes (id) WHERE untold;
