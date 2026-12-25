# ADR-0018: The auto-updater

- Status: accepted (2026-12-17, on the beta slice 3 spike; the founder delegated forks like this one, roadmap decision log).
- Date: 2026-12-17
- Deciders: founder, founding engineer

## Context

The beta ships weekly to strangers (beta plan, slice 3). Beta plan decision 12 requires,
whatever tool installs the update:
- an ed25519-signed channel manifest checked against a key compiled into the app;
- a SHA-256 for each download;
- never an older version;
- notarized macOS bundles;
- a "next key" slot for rotation;
- stable and beta channels;
- per-user installs;
- an update check that sends no identifier.

The spike, [`docs/research/auto-updater.md`](../research/auto-updater.md), compared
Velopack, Sparkle with WinSparkle, and an updater of our own against those requirements,
citing vendor docs. The key findings:
- As documented, Velopack checks packages only against hashes from an unsigned feed, and
  needs a .NET 8 toolchain for `vpk`.
- Sparkle has no Linux, would need two native integrations from Rust, and by default
  lets signing failures expire after 20 days.
- None of them documents protection against freeze attacks (stale metadata served
  forever).
- The crates an updater of our own needs (`ring`, `sha2`, `reqwest`, `semver`) are
  already in the app.

## Decision

We build our own minimal updater. Its pure logic (the manifest, the rollback and freeze
rules, the download checks) is its own crate, `crates/updater`, with no I/O, so it is
tested without a network. `client-core` fetches, stores and calls it:

1. **Manifest:** one JSON manifest per channel and platform
   (`<channel>/<platform>.json`) with `channel`, `platform`, `version`, `serial`,
   `issued`, `expires`, `url`, `size`, `sha256`. It is signed with ed25519 by the
   founder's offline key, using a detached signature over the exact bytes.
2. **Keys:** the app compiles in two public keys, current and next, and accepts a
   manifest signed by either. Each release after a rotation carries a new next key.
3. **Rollback and freeze:** the app refuses a manifest whose `version` isn't above the
   installed one, or whose `serial` isn't above the highest it has seen for that channel
   and platform (stored per pair: each channel counts its own serials, so one number
   across channels would starve a tester who moves from beta to stable). It
   also refuses one past its `expires` time, which is at most 14 days after `issued`.
4. **Download:**
   - only from the update host;
   - capped at the signed `size`;
   - checked against the signed `sha256`;
   - a partial download is thrown away;
   - it goes to `updates/downloads` in the app's data folder, made right before (an
     AppImage's goes beside itself), and one never swapped in is deleted after an hour.
5. **Swap:**
   - macOS: `codesign --verify --strict` on the new bundle, requiring our team ID and
     bundle id (a release built without a team ID doesn't update itself), then atomic
     `rename`. A
     translocated or unwritable app gets a download link instead, never a password
     prompt.
   - Linux: `rename` over the AppImage.
   - Windows: rename the running exe aside, then delete it on the next start.
     The programs beside the app come along, each by a name the app knows (`yapp-term.exe`,
     `yapp-game.exe`, `yapp-panel.exe`). It goes by the list of the version that updates, so a new program's
     name has to be out one release before the program.
   - A failed swap leaves the old app working.
6. **Privacy:** the update check is a plain GET with no identifier; the User-Agent
   carries only the version.
7. **When it applies:** never restart into an update during a call or a share. "Restart
   to update" is the person's choice.
8. **No deltas** in the beta.

The slice 3 build plan, tests first, and the threat-model changes are in the spike
document: T55 extended, and a new T57 for the update check.

## Alternatives considered

- **Velopack:** a maintained cross-platform framework with a Rust crate, deltas, and
  per-user Windows installs. It lost because, as documented, it doesn't check a
  signature with our key (we would wrap it anyway). It adds a .NET 8 toolchain to CI and
  to the founder's Mac, and its `vpk` signs and notarizes on its own, duplicating
  `scripts/release-macos.sh`. If it documents signed feeds or packages, it is the first
  to look at again.
- **Sparkle with WinSparkle:** mature, signed with EdDSA, signed feeds since Sparkle 2.9,
  and the best handling of macOS edge cases. It lost because it has no Linux, needs two
  native integrations from Rust (an embedded framework and a DLL), and weakens signing
  after 20 days by default. It also documents no rollback or freeze protection.
- **TUF (The Update Framework) in full:** threshold signatures and separate roles. It
  lost as too much for the beta. We borrow its rollback and freeze rules (version floor,
  expiry) and keep threshold signing for later.

## Consequences

- We own the most dangerous code in the app. Every step lands test-first, and the swap
  sits behind a trait with fakes. An outside review of the updater comes before 1.0.
- Whoever holds the update key can ship code to every user. The key is offline on the
  founder's Mac with a backup, and there is no second signature in the beta (T55
  residual).
- Each update is a full download, about 34 MB on macOS.
- The release pipeline (`docs/ops/releasing.md`) gains a manifest-signing step on the
  founder's Mac.
- **Revisit when:**
  - full downloads hurt (deltas);
  - Velopack documents signatures with our key;
  - a swap bug reaches a tester;
  - before 1.0 (outside review, threshold signing).
