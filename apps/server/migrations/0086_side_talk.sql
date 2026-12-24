-- Side talk (docs/plans/2026-12-22-side-talk.md): whether others in a call with this
-- person may talk to them aside, with the rest of the call not hearing. On from the start.
-- Turning it off holds on all their devices, and ends it for them at once.
ALTER TABLE users ADD COLUMN aside_reachable boolean NOT NULL DEFAULT true;
