-- Cards for commits, releases and lines of a file (docs/plans/2026-12-22-github-cards.md,
-- "More kinds"): what goes by a name on GitHub, not by a number.
ALTER TABLE github_items DROP CONSTRAINT github_items_kind_check;
ALTER TABLE github_items ADD CONSTRAINT github_items_kind_check
    CHECK (kind IN ('pull', 'issue', 'run', 'commit', 'release', 'file'));

-- A commit's id, a release's tag, or a file as `branch/path#L3-L4`: the checked parts of an
-- address, as with the others. Empty for what has a number.
ALTER TABLE github_items ADD COLUMN name text NOT NULL DEFAULT ''
    CHECK (name ~ '^[A-Za-z0-9._+@/#-]{0,240}$');
ALTER TABLE github_items DROP CONSTRAINT github_items_number_check;
ALTER TABLE github_items ADD CONSTRAINT github_items_number_check
    CHECK (number >= 0 AND (number > 0) = (name = ''));

ALTER TABLE github_items DROP CONSTRAINT github_items_workspace_id_kind_owner_repo_number_key;
ALTER TABLE github_items ADD CONSTRAINT github_items_once
    UNIQUE (workspace_id, kind, owner, repo, number, name);
