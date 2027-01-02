-- "Also delete my messages" takes somebody's comments in docs along
-- (docs/plans/2026-12-27-docs.md, "With an account"): only if the box they ticked said so. Who
-- asked before, or with an app whose box doesn't, was told that they stay.
ALTER TABLE account_deletions ADD COLUMN delete_comments boolean NOT NULL DEFAULT false;
