# Contributing to YAPP

Thank you for looking at how to help. First how to start, then how we work: branches, pull
requests, tests and review. Code style is in
[docs/conventions.md](docs/conventions.md); the reasoning behind this setup is in
[ADR-0012](docs/adr/0012-repository-workflow.md). Read [AGENT.md](AGENT.md) once for what
YAPP is and the rules no change may break.

## Outside contributions

YAPP is open source under AGPL-3.0, and you're welcome to read, run, fork and open issues.
Pull requests are welcome too. **Before we merge your first one, we ask you to agree to our
[contributor licence agreement](CLA.md)**, with one comment. In short: you keep your copyright,
YAPP may also offer your work under other licences, commercial ones included, and it stays
available under its open licence. Everyone who contributes agrees once, the core team too.
Issues, ideas and trying things out need no agreement. Found a vulnerability? See
[SECURITY.md](SECURITY.md).

## Your first change

1. **Set up.** [docs/development.md](docs/development.md) goes from an empty computer to the
   app open on your screen, on macOS, Windows and Linux.
2. **Pick something.** Look for
   [good first issue](https://github.com/EliasHanken/yapp/labels/good%20first%20issue) or
   [help wanted](https://github.com/EliasHanken/yapp/labels/help%20wanted). Say in the issue
   that you take it, so nobody does it twice.
3. **Find the place.** The issue names the files.
   [Where to look](docs/architecture.md#where-to-look) is the map for everything else.
4. **Make it, look at it, test it.** Then follow [the flow](#the-flow).

Is it your first pull request? Agree to the [agreement](CLA.md#how-to-agree) in a comment on it.

You can help without writing code, too: try YAPP on your computer and tell us what felt wrong.
Windows and Linux need it most.

### Ask first

Open an issue, or ask in the one you took, before you spend time on:

- a new feature, or a change to how one works or looks;
- a new dependency;
- a change to what the app and server say to each other, or to the database;
- anything about sign-in, permissions, encryption or the licence;
- something the [roadmap](docs/roadmap.md) lists as being built, or under "Not now".

Fixing a bug, a text or a document needs no asking.

### What your code is licensed under

The app and the server are under AGPL-3.0. What others build on (the protocol, the client core,
the bot kit and a few more) is under Apache-2.0 or MIT, whichever the user prefers. The
`license` line in each crate's `Cargo.toml` says which; `license.workspace = true` means AGPL.
The [contributor licence agreement](CLA.md) lets the project offer other licences as well;
[ADR-0001](docs/adr/0001-licensing.md) says why.

## Where work comes from

The [roadmap](docs/roadmap.md) says what comes and why. Each piece of work is one
[GitHub issue](https://github.com/EliasHanken/yapp/issues), which says who is on it. How a
feature should work is in its plan in [docs/plans/](docs/plans/); the issue links the plan
instead of repeating it. Found a bug or have an idea? Open an issue.

## The flow

1. **Start from `main`**, on a short-lived branch: `git switch -c <you>/<topic>`, such as
   `robin/channel-rename`. One topic per branch; a few days at most.
2. **Write the test first**, watch it fail, then make it pass (see [Tests](#tests)).
3. **Run `scripts/check.sh`**: formatting, clippy with warnings as errors, `cargo deny`, and
   every test. CI runs the same on Linux and Windows; macOS is checked locally. If a step
   can't run on your computer, say which in the pull request.
4. **Push and open a draft pull request** into `main` (`gh pr create --draft`). Drafts run
   no CI, and `scripts/check.sh` already ran. When it's done, fill in the template (what
   changed, why, how you tested it, a screenshot for anything you can see) and mark it
   **Ready for review**: that runs the Linux and Windows checks. Have at most three open at
   a time, so that reviews keep up.
5. **Review.** Every pull request is reviewed by someone who didn't write it, and needs green
   CI and an approval from the founder's account (`.github/CODEOWNERS`). Who decides depends
   on [what it changes](#who-decides). New commits after an approval ask for it again.
   Resolve every conversation.
6. **Squash merge.** The pull request lands on `main` as one commit, titled by the pull
   request, and its branch is deleted.

`main` takes no direct pushes, force-pushes or deletion. Keep your branch current with
**Update branch** on the pull request (or `git merge origin/main`); don't rebase a branch
someone has already reviewed.

## Who decides

- **Fixes, tests and docs:** the review. Whoever leads the work then merges it.
- **A new feature, or a new look:** the founder agrees to the idea or the drawing *before*
  it's built. After that it goes the same way as a fix.
- **Signing in, permissions, updates, people's data, or money:** a security review as well,
  and the founder's yes before it's merged.
- **Anything else under [Ask first](#ask-first)**, such as a new dependency, a change to what the
  app and server say to each other or to the database, encryption or the licence: agreed with the
  founder before you start.

## Mac, Windows and Linux

Some features need code of their own on each system. Such a feature isn't finished until the
others have it too, or have an issue in
[the list of what's missing where](https://github.com/EliasHanken/yapp/issues/876). Say under
**Works on** in the pull request where you tried it by hand. Mac and Windows come first.

## Pull requests

- **Small.** Aim for under ~400 changed lines besides tests. A feature can land in several
  pull requests, each working and tested on its own.
- **Titled as a commit message** (below), because the title becomes the commit on `main`.
  CI checks the format.
- **Described for a reader who wasn't there**: the problem, the fix, and anything you
  decided along the way. Link the plan slice or ADR it belongs to, and the issue it closes
  (`Closes #12`), so merging closes it and moves it on the board.

## Commit messages

[Conventional Commits](https://www.conventionalcommits.org), with our areas as scopes and a
plain-English summary. This applies to pull request titles (which become the commits on
`main`) and is the habit for commits on your branch too.

```
type(scope): what changes, in plain words

Why, for a reader who wasn't there: the problem, the cause, what you decided.
Wrap at 72 columns.
```

- **type:** `feat` (something new for users), `fix` (a bug), `perf`, `refactor` (no change
  in behavior), `test`, `docs`, `build` (dependencies, toolchain), `ci`, `chore`, `revert`.
- **scope** (optional, one): `server`, `client` (client-core), `desktop`, `cli`,
  `protocol`, `domain`, `voice`, `bench`, `deps`, `repo`.
- **summary:** lower case after the colon, present tense, no full stop, under ~70
  characters. Say what a user or developer gets, not which function changed:
  `fix(desktop): jumping to an older message stays there`, not `fix: call
  pause_following_tail`.
- **breaking changes** get a `!` and a `BREAKING CHANGE:` line in the body:
  `feat(protocol)!: remove the v0 gateway frames`.
- Reference work in the body or footer: `Plan: docs/plans/2026-12-14-m2a.md, slice 3`,
  `Refs: #12`.

## Tests

- **Test first.** A bug fix starts with a test that reproduces it; a feature starts with a
  test of the behavior you want. Check that the test fails without your change.
- **Name tests as sentences** that say what should happen:
  `a_device_knows_when_your_seat_moves_to_another`, not `test_seat_2`.
- **Real dependencies over mocks.** Server tests run against a real Postgres
  (`DATABASE_URL`, see [docs/development.md](docs/development.md#run-one-test)); client tests drive a real server. Fake only what's
  outside our control (a GIF provider, LiveKit) behind its port.
- **A server under test gets a pool of its own:** start it on
  `yapp_server::testing::server_pool(&pool)`, not on the pool `#[sqlx::test]` hands the
  test. Those pools share 20 connections a test binary and a server takes its whole
  share, which once made tests finish in 30-second waves (`.cargo/config.toml` has the
  arithmetic).
- **No sleeps.** Wait for a condition with the `eventually` helper; a fixed sleep is slow on
  fast machines and flaky on slow ones.
- **Where they live:** unit tests in the module (`#[cfg(test)] mod tests`), integration tests
  in the crate's `tests/` folder, one file per feature. The server's, client-core's and
  most of the call engine's are one program each, as linking one per file took CI
  minutes: list a new file in the crate's `tests/all.rs` (a test fails if it's missing
  there), and run one file's tests with `cargo test -p yapp-server --test server gateway::`,
  `-p yapp-client-core --test client_core <file>::` or
  `-p yapp-media-livekit --test media_livekit <file>::`. While you work on one file,
  `scripts/one-test.sh server gateway` answers much sooner.
- **A pull request runs the tests its changes can break** (`scripts/affected-tests.sh`):
  those of the crates it touches and of every crate that uses them. Anything outside a
  crate, such as `Cargo.lock` or a workflow, runs them all, and so does the nightly run.
  Every crate's unit tests run in any case, but for the call engine's.
  They run in parts beside each other ([which](docs/running.md#quality-gate)); a new crate's
  are in the part `app` by themselves.
- **Desktop UI:** logic gets unit tests (GPUI's `TestAppContext` for views); visible changes
  also get a pass on screen and a screenshot in the pull request. `scripts/sandbox.sh` gives
  you a throwaway copy to click through, by hand or with Claude
  ([docs/testing-on-screen.md](docs/testing-on-screen.md)).
- **Flaky is broken.** A test that fails sometimes is fixed or removed in its own pull
  request, never retried until green.
  `scripts/try-changed-tests.py` runs those a branch adds or changes 30 times: do it before
  the pull request.

## Rules that are never relaxed

- No secrets in the repository, logs, UI state or test fixtures. Real API keys live outside
  the repo (for example `~/.config/yapp/`).
- No new dependency without checking its license and need; `cargo deny` enforces the
  license policy ([ADR-0001](docs/adr/0001-licensing.md)). When `Cargo.lock` changes, run
  `scripts/licences.py` and commit what it writes: people get to read the licence of
  everything that's built in. A font, a sound, a picture or code from elsewhere goes into
  `crates/licences/by-hand.toml`, with its licence.
- No claims without evidence: benchmark numbers, security properties and platform support
  come with how they were measured or tested.
- Decisions that change the architecture, the protocol or a dependency get an ADR in
  [docs/adr/](docs/adr/).
- Older apps read what newer servers send ([ADR-0007](docs/adr/0007-wire-protocol.md),
  "Unknown values"). A new enum or tagged union that the server sends gets an `Unknown`
  catch-all and a test in `crates/protocol/tests/newer_values.rs`. Every place that
  reads it handles `Unknown` (hide it, show it plainly, or skip it). An enum field in a
  request uses `yapp_protocol::strict::known`, so the server still refuses values it
  doesn't know.

## Working with an AI assistant

Welcome, with the same bar as hand-written code: you have read and understood every line you
submit, the tests are real, and the pull request says what was generated.
