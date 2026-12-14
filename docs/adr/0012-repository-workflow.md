# ADR-0012: Repository workflow, protection and conventions

- Status: accepted
- Date: 2026-12-14
- Deciders: founder

## Context

Until now one person (with an AI assistant) committed to milestone branches (`m0`, `m1`)
and `main` lagged behind: by 2026-12-14 it was 179 commits behind `m1`. A second
contributor is joining. The founder wants every outside change reviewed before it lands,
a history that's easy to read, no rewriting of shared history, and written standards for
code, tests and commits. CI covers Linux and Windows (macOS locally, ADR-0001's CI note in
`ci.yml`). The repository is private and owned by a personal account.

## Decision

**Trunk-based on `main`.** `main` is the only long-lived branch; work happens on
short-lived branches (`<name>/<topic>`) merged by pull request. Milestone branches retire:
`main` is fast-forwarded to `m1` (keeping its history), then `m1` is deleted. A milestone is
marked by a tag instead (below).

**`main` is protected by a repository ruleset:**

- changes only through a pull request; no direct pushes, force-pushes or deletion;
- one approving review, from a code owner (`.github/CODEOWNERS`: the founder); approvals
  are dismissed by new commits, the last push needs approval, and every review thread must
  be resolved;
- required checks: `Linux (fmt, clippy, deny, test)`, `Windows (clippy, test)` and
  `PR title`;
- squash merge only, so `main` is linear and each pull request is one commit.

**The founder's account bypasses the ruleset** (repository admin role). GitHub won't let an
author approve their own pull request, so the founder's own pull requests (and the AI
assistant's, which runs on the founder's account) are merged with the bypass after
`scripts/check.sh` passes locally; CI still runs them, and a red `main` is fixed before
anything else. Contributors get the Write role: they can push branches and open pull
requests, never merge without review.

**Repository settings:** squash merging only, with the pull request's title and description
as the commit; branches deleted after merging; "Update branch" offered on pull requests;
auto-merge allowed (a contributor's pull request merges itself once approved and green).

**Commit messages** follow Conventional Commits with our scopes (CONTRIBUTING.md). Because of
squash merging, the pull request title is the commit, and the `PR title` check enforces it.

**Tags:** `mN` (such as `m0`, `m1.5`) at the commit where the founder gives a milestone's
go, annotated with what it contains; `vX.Y.Z` (semantic versioning) once there are
releases. Tags are never moved or deleted once published. `m0` replaces the earlier
`m0-ui-tauri` (same commit: the end of M0, with both UI prototypes).

**Docs-only changes skip the build.** CI's `changes` job looks at a pull request's files;
for docs only, the build jobs report "skipped", which counts as passing. (A path filter on
the trigger would leave required checks waiting forever.)

## Alternatives considered

- **Keep milestone branches with `main` as a release branch.** Two long-lived branches
  drift (`main` had), contributors wouldn't know where to branch from, and squash-only
  merges would flatten a whole milestone into one commit.
- **Merge commits or rebase merging.** Merge commits make a tangled history for small
  pull requests; rebase merging lands every work-in-progress commit. Squash gives one
  reviewed commit per change, at the cost of a branch's inner history (still on the pull
  request).
- **No admin bypass: every change through an approved pull request.** Needs a second
  reviewer for the founder's own work, which a two-person team can't always supply. Revisit
  when the team grows.
- **Classic branch protection instead of a ruleset.** Rulesets do the same, can be read and
  exported as JSON, and allow the merge-method rule.

## Consequences

- Contributors' work is always reviewed and green before it lands; `main` is always the
  place to start from.
- The founder's direct merges rely on discipline (`scripts/check.sh` first). The bypass is
  logged by GitHub on each pull request.
- The AI assistant works on branches and opens pull requests instead of pushing to `m1`.
- Revisit when a third person joins (a second reviewer, no bypass), when releases start
  (release branches or tags, signed), and if CI minutes become a cost.
