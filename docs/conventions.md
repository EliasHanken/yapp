# Code conventions

What the code in this repository looks like, so a change reads like the code around it. The
workflow (branches, pull requests, tests) is in [CONTRIBUTING.md](../CONTRIBUTING.md).

## Shape

- **Ports and adapters.** Anything outside our control (database, GIF provider, LiveKit,
  object storage, the OS keychain) sits behind a trait in our code (the port), with the
  outside service in its own adapter module. Domain and protocol code never import an
  adapter.
- **Layers point one way.** `crates/domain` (types and rules, no I/O) ← `crates/protocol`
  (wire types) ← `crates/client-core` and `apps/server` ← `apps/desktop-gpui` and
  `apps/cli`. The UI uses client-core's typed state and commands, never HTTP or SQL.
- **The server exposes behavior, not tables.** Handlers call module functions that check
  permissions; no route builds its own query against another module's tables.
- **Small modules with one job.** A file that grows past a few hundred lines of logic
  usually holds two ideas; split it along them.
- **No speculative abstraction.** Write the second implementation before the trait, except
  for ports (above).

## Rust

- **Toolchain and lints are pinned**: `rust-toolchain.toml`, edition 2024, `cargo fmt`,
  and clippy with warnings as errors (`scripts/check.sh`). Workspace lints deny `unsafe` and
  warn on `unwrap`, `dbg!` and `todo!` outside tests.
- **Errors**: `thiserror` enums in libraries, with variants a caller can act on; `anyhow`
  only at the top of binaries and in tools. Never `unwrap()` on input from the network, the
  disk or the user; `expect("why this can't fail")` only for real invariants.
- **Identifiers are typed** (`UserId`, `ChannelId`, …, see ADR-0003); don't pass raw
  integers or strings across modules.
- **Async**: tokio. Hold no lock across an `.await`. Background tasks are owned (kept,
  or detached on purpose with a comment saying why).
- **Allowing a lint** needs a comment with the reason, next to the `#[allow]`.

## Naming

- Names say what something is in the product's words: `reveal_row`, `writing_target`,
  `left_channel`, not `handle_data` or `process2`.
- Types are nouns, functions are verbs or questions (`is_following_tail`, `may_pin`).
  Booleans read as yes/no questions.
- Test names are sentences (see CONTRIBUTING.md).

## Comments and docs

- Doc comments (`///`) on every public item, saying what it is for and anything surprising.
  One plain sentence beats a paragraph.
- Comments explain **why**, not what: the constraint, the bug it prevents, the platform
  quirk. If you had to investigate something to write the code, the finding goes in a
  comment.
- Plain English, short sentences, no jargon a newcomer would need to look up. User-facing
  text follows the same rule, and stays calm and specific ("Couldn't load that message: the
  server didn't answer", not "Error 500").

## Desktop UI

- Colors, spacing, sizes and radii come from the theme (`theme.rs`, `docs/design/`), never
  literal values in a view.
- Icons come from `src/icons.rs` (Lucide; see `assets/icons/README.md`).
- What scrolls up and down has our scrollbar: `.scrolls(&t)`, `.scrolls_with(&handle, &t)`, or
  `.scrollbar(…)` on a list, and never `overflow_y_scroll` (`docs/design/README.md`, "Scrolling").
- Every setting is listed in `settings/find.rs`, with the words people would look for it by,
  and marked `.findable("Its name")` where it's drawn; a test fails until it is.
- Every control has an accessible label and works from the keyboard; every list has its
  empty, loading, error and offline states.
- Our own look: never copy another product's layout, artwork or wording.

## Server and protocol

- Database changes are new migration files; a merged migration is never edited.
- Wire types are versioned (ADR-0007). Adding an optional field is fine; renaming or
  removing one is a new version.
- Every endpoint checks access for the exact object it touches, and its tests include
  someone who must be refused.
