# Auto-updater: which one (beta slice 3 spike)

Beta plan decision 12 and slice 3; ADR-0018 (accepted 2026-12-17). This is a written spike: nothing
was downloaded, installed or built. Vendor facts are cited from the vendors' own docs and
repositories, read on 2026-12-17. Anything not confirmed there is marked *to verify*.

## What any updater must do (beta plan, decision 12)

- Check an **ed25519 signature on the channel manifest** against a public key compiled
  into the app, and **check each download's SHA-256**.
- **Never install an older version** than the one installed.
- Work with **notarized macOS bundles** and with **Windows SmartScreen**.
- **Rotate the key** through a "next key" slot.
- Offer **stable and beta channels**.
- Install **per user, without admin**.
- **Send no identifier** with the update check.

## The candidates

1. **Velopack**: a cross-platform install and update framework with a Rust crate.
2. **Sparkle** on macOS plus **WinSparkle** on Windows: the two long-standing native
   updaters, which share an appcast format. Linux would need something else.
3. **Our own minimal updater**:
   - a signed JSON manifest per channel and platform, ed25519-checked against keys
     compiled into the app;
   - download, then check the SHA-256;
   - then swap: an atomic `rename` of the app bundle on macOS and of the AppImage on
     Linux, and the rename-aside trick on Windows (details below).

## Findings per criterion

### 1. Signature checking and key rotation

- **Velopack**
  - Its docs describe the downloaded package being checked by size and hash:
    `ChecksumFailedException`, "a downloaded package failed size or hash verification"
    ([integrating overview](https://docs.velopack.io/integrating/overview)).
  - The hash comes from the release feed (`releases.{channel}.json`). Neither the
    signing page nor the integration page describes a signature on that feed or the
    packages, only OS code signing done at packaging time
    ([signing](https://docs.velopack.io/packaging/signing)).
  - A code search of the repository finds checksum code (`FileChecksums.cs`,
    `lib-rust/src/misc.rs`) and nothing for ed25519 or signature verification.
  - So **as documented, Velopack trusts whoever serves the feed** (*to verify with its
    maintainers*). Making it check our key would mean wrapping its update source in our
    own signed-manifest check (*whether the Rust crate's source type can be replaced:
    to verify*).
  - No key rotation, since there is no key.
- **Sparkle**
  - Signs archives with EdDSA (ed25519). `generate_keys` keeps the private key in the
    login keychain and prints the public key for `SUPublicEDKey`
    ([documentation](https://sparkle-project.org/documentation/)).
  - Since 2.9 it can require a **signed appcast** (`SURequireSignedFeed`, with
    `SUVerifyUpdateBeforeExtraction`), and since 2.11 it can bind the feed to the bundle
    id (`SURequireFeedBundleIdentifier`)
    ([customization](https://sparkle-project.org/documentation/customization/)).
  - Key rotation is supported "by issuing a new update". But signing failures expire
    after 20 days by default (`SUSignedFeedFailureExpirationInterval`), after which
    Sparkle "will finally present new updates": a lost-key failsafe that **weakens
    signing unless set to 0**.
- **WinSparkle**: "Updates must be cryptographically signed", with EdDSA (ed25519) and
  the public key in the app ([README](https://github.com/vslavik/winsparkle)). Nothing on
  feed signing or rotation (*to verify*).
- **Our own**
  - The manifest itself is signed: the app checks it with `ring`'s ed25519, already
    linked into the app through rustls.
  - The app carries two public keys, **current and next**. A manifest signed with the
    next key is accepted, and each release after a rotation ships a new next key.
  - Exactly the plan's design, and nothing weakens it on a timer.

### 2. An attacker who controls our server or CDN

TUF names the two attacks that signing alone doesn't stop
([TUF spec §1.5.2](https://theupdateframework.github.io/specification/latest/)):
- **Rollback**: serving an older, signed release with a known hole. TUF's rule: clients
  "MUST NOT replace a metadata file with a version number less than the one currently
  trusted".
- **Indefinite freeze**: serving the same stale metadata forever, so a fix never
  arrives. TUF's rule: clients "MUST NOT trust an expired file".

| | Rollback | Freeze | Arbitrary code |
|---|---|---|---|
| Velopack | Client compares versions (*to verify*) | No expiry documented | **Yes, as documented**: the feed and its hashes are unsigned, so OS code signing is the only barrier left (Authenticode or Gatekeeper, if they check a swapped-in file at all: *to verify*) |
| Sparkle / WinSparkle | Offers only newer versions; nothing documented against a replayed old appcast | No expiry on the appcast | No, with EdDSA and a signed feed |
| Our own | **Version floor**: the manifest's `version` must be above the installed one, and its `serial` above the highest the app has seen **for that channel and platform** (stored per pair, since each channel's manifests count on their own), so an old signed manifest replays to nothing | **Expiry**: `expires` at most 14 days after `issued`; an expired manifest offers nothing and says so in Settings → About and updates | No, without the key |

In every option, **whoever holds the signing key can run code on every user's machine**
(beta plan, Risks). That is the residual in T55.

### 3. Delta updates

- **Velopack:** yes. It falls back to the full package after 10 deltas, when the deltas
  outweigh it, or **when no local base package exists, which off Windows' installer
  means the first update is always full** (integrating overview).
- **Sparkle:** yes (`generate_appcast` makes `*.delta` files). **WinSparkle:** not
  documented (*to verify*).
- **Our own:** no. Each update is the full download, about 34 MB for the macOS DMG
  (`docs/ops/releasing.md`) and similar for the update archive. That's fine at the
  beta's cadence and audience. Deltas are the first thing to add if it isn't.

### 4. Size added to the app

- **Velopack:** the Rust crate, plus its own updater binaries, which `vpk` signs
  separately ("the Velopack binaries (such as Update and Setup)").
  *Their sizes: to verify.*
- **Sparkle:** a framework embedded in `Contents/Frameworks`, plus XPC services that may
  be removed to save space. The release tarball is 16.3 MB with its tools, so the
  framework is smaller (*to verify*). **WinSparkle:** a DLL (*size to verify*).
- **Our own:** **no new crates for the core.** `ring` (ed25519), `sha2`, `reqwest` and
  `semver` are already in the app (`cargo tree -p yapp-gpui -i ring`, `sha2`, `semver`,
  read 2026-12-17). Our code is likely tens of KB. Windows may add `self-replace`
  (small; *licence to verify*). Against the 64 MB budget (`packaging/size-budget.env`),
  ours costs the least.

### 5. Licences

- **Velopack:** MIT (GitHub's licence metadata).
- **Sparkle:** MIT-style, the permission notice in its `LICENSE`.
- **WinSparkle:** MIT.
- **Our own:** ours. The crates it uses are already allowed by `cargo deny`.

### 6. Notarization, Gatekeeper and quarantine; Windows SmartScreen

- **macOS (all options):**
  - The update must itself be a notarized, stapled bundle, which `scripts/release-macos.sh`
    already produces.
  - A file our process downloads with `reqwest` gets **no quarantine attribute** unless
    the app opts into file quarantine (`LSFileQuarantineEnabled`), so Gatekeeper doesn't
    stop the swapped bundle at launch (*to verify on a real notarized build*). We check
    the ed25519 signature and the SHA-256 ourselves, and then also run
    `codesign --verify --strict` on the new bundle before swapping, as defence in depth.
  - **App Translocation:** an app run straight from the DMG, or not yet moved, runs from
    a read-only randomized path (*to verify*). The updater must detect that, and tell the
    person to move YAPP to Applications instead of failing silently.
  - Sparkle handles these cases itself. That is its strongest argument.
- **Windows:**
  - SmartScreen judges files that carry the Mark of the Web. A file we download with
    `reqwest` carries none (*to verify*), so the swap triggers no prompt.
  - The first install still meets SmartScreen until the build is signed and has earned
    reputation (`docs/ops/releasing.md`).
  - **Velopack** signs its own `Update.exe` and `Setup.exe` through `vpk`
    (`--signParams`, Azure). **WinSparkle** runs a downloaded installer, so it is up to
    that installer.

### 7. Per-user install without admin

- **Velopack (Windows):** installs to `%LocalAppData%\{packId}`, with the app in
  `current` beside `Update.exe` (integrating overview). Per user. That admin is never
  needed is implied, not stated (*to verify*).
- **Sparkle:** updates in place. If the app's folder isn't writable by the person, it
  asks for an administrator's password (*to verify*).
- **Our own:**
  - macOS: works where the person can write the app's folder. `/Applications` is
    writable by admin users but not by standard users (*to verify*). Otherwise it says
    "download the new version" and links to it, never asking for a password.
  - Windows: the slice 4 installer puts YAPP under `%LocalAppData%\Programs\YAPP`, which
    the person owns.
  - Linux: the AppImage's own file (`$APPIMAGE`) must be writable.

### 8. Stable and beta channels

- **Velopack:** `releases.{channel}.json`, with `UpdateOptions` to switch.
- **Sparkle:** `<sparkle:channel>` with `allowedChannels`; the default channel is always
  included ([publishing](https://sparkle-project.org/documentation/publishing/)).
- **Our own:** one manifest per channel and platform, `<channel>/<platform>.json`.
  - Switching beta to stable never downgrades, by the version floor: a beta tester stays
    on their beta until stable passes it (`switching_to_stable_never_downgrades`).

### 9. Offline behaviour

All three simply fail the check. Ours makes these rules explicit and tests them:
- the check never blocks start-up or the UI;
- it retries with backoff;
- an expired manifest is reported in Settings → About and updates, not as an error dialog;
- a half download is thrown away and started again
  (`an_interrupted_download_starts_clean`).

### 10. How much code we own

- **Velopack:**
  - Little in the app.
  - But a **.NET 8 SDK** to install for `vpk`, in CI and on the founder's Mac.
  - `vpk` re-signs and notarizes on macOS, which would replace or duplicate
    `scripts/release-macos.sh` (#222).
  - Plus the signed-feed wrapper we'd still have to write, since it doesn't verify our
    key.
- **Sparkle + WinSparkle:**
  - Two native integrations from Rust: Objective-C through `objc2`, and C FFI.
  - An embedded framework (with rpath and signing of nested code).
  - A third updater for Linux anyway.
  - The appcast (RSS) toolchain.
- **Our own:**
  - The code: an `updater` module in `client-core`, about 800–1,200 lines with tests
    (*estimate*), covering the manifest, verify, download, swap and the Windows rename.
  - A `scripts/sign-update-manifest.sh` that runs on the founder's Mac.
  - It is the riskiest code in the app (beta plan, Risks), and we own every bug in it.

## Comparison

| Criterion | Velopack | Sparkle + WinSparkle | Our own |
|---|---|---|---|
| Our ed25519 key on the manifest | **No** (needs a wrapper) | Yes (signed feed, Sparkle ≥ 2.9) | Yes |
| Key rotation | No key | Yes, but signing failures expire in 20 days unless set to 0 | Current + next key |
| Rollback / freeze | Version compare / no expiry | Version compare / no expiry | Version floor + serial / expiry |
| Deltas | Yes (first update full off Windows) | Sparkle yes; WinSparkle *to verify* | No |
| Size added | Crate + updater binaries (*to verify*) | Framework + DLL (*to verify*) | ~0 new crates |
| Licence | MIT | MIT | Ours |
| Notarization / quarantine | Signs and notarizes via `vpk` | Handled by Sparkle | Ours to get right (translocation, codesign check) |
| SmartScreen | Signs its own binaries | Up to the installer | Nothing new (no Mark of the Web, *to verify*) |
| Per-user, no admin | Windows yes | May ask for admin | Yes, or "download it" |
| Channels | Yes | Yes | Yes |
| Linux | AppImage | **None** | AppImage |
| New toolchain | **.NET 8 SDK** | Sparkle tools, appcast | None |
| Code we own | Wrapper + pipeline changes | Two FFI layers + Linux | The whole updater, ~1k lines |

## Recommendation (decision-log style)

| Decision | Chosen | Why | Self-critique | Revisit when |
|---|---|---|---|---|
| Auto-updater (beta slice 3) | **Our own minimal updater**: a signed JSON manifest per channel and platform (ed25519, current and next key compiled in), a version floor with a stored serial, an expiry, SHA-256 per download, a `codesign --verify` before the macOS swap, atomic `rename` on macOS and Linux, rename-aside on Windows | Neither maintained option checks **our** key on every platform as documented: Velopack's feed is unsigned and adds a .NET toolchain plus its own signing and notarizing; Sparkle has no Linux, needs two FFI integrations and weakens signing after 20 days by default. Ours adds no crates (`ring`, `sha2`, `reqwest`, `semver` are already in the app), fits the release pipeline we have, and enforces rollback and freeze protection, which none of the others document | We own the most dangerous code in the app: a bug can brick updates for everyone, or worse. No deltas. The macOS edge cases Sparkle has solved over years (translocation, read-only folders, quarantine) are ours to find, some only on real machines. The beta plan warned "rolling our own would be worse"; this spike finds the alternatives don't meet decision 12 without a wrapper of our own anyway | Updates get large or frequent enough that full downloads hurt (deltas); Velopack documents signed feeds or package signatures with our key; a swap bug reaches a tester; before 1.0 (an outside security review of the updater) |

## Slice 3 build plan (tests first)

Each step lands with its failing test first, then the code. The test names follow the
beta plan's.

1. **The manifest and its verification** (`crates/updater`, its own crate, pure, no
   I/O; built 2026-12-17 with steps 2 and 4's rules).
   - Format:
     `{ "channel", "platform", "version", "serial", "issued", "expires", "url", "size", "sha256", "min_version"? }`,
     canonical JSON bytes plus a detached base64 ed25519 signature.
   - Tests:
     - `a_manifest_signed_by_another_key_is_refused`
     - `the_next_key_can_take_over`
     - `an_older_version_is_never_installed` (a replayed old manifest)
     - `a_lower_serial_is_refused_even_if_newer_looking`
     - `an_expired_manifest_offers_nothing`
     - `a_manifest_for_another_channel_or_platform_is_refused`
     - `a_manifest_with_unknown_fields_is_refused`
2. **Channel state.** The chosen `channel`, and a stored `highest_serial` **per
   (channel, platform)**. Each channel's manifests count their own serials, so one
   number across channels would make a tester who moves from beta to stable refuse every
   stable manifest until stable's serial caught up: silently, no updates.
   - Tests: `switching_to_stable_never_downgrades`,
     `switching_from_beta_to_stable_still_takes_stable_updates`,
     `the_serial_survives_a_restart`.
3. **The check request.** A plain GET of
   `https://<updates host>/<channel>/<platform>.json`, with no cookie, token or device
   id, and a fixed User-Agent with the version only.
   - Tests:
     - `the_update_check_sends_no_identifier` (the request recorded by a local test
       server)
     - `an_offline_check_retries_later_and_never_blocks`
4. **The download.** To a temp file beside the target, with size capped at the
   manifest's `size`, then the SHA-256 check.
   - Tests: `a_changed_byte_in_the_download_is_refused`,
     `an_interrupted_download_starts_clean`, `a_download_bigger_than_announced_is_cut_off`.
5. **The swap, per platform**, behind a `System` trait with a fake for tests
   (`crates/client-core/src/updater/swap.rs`, built 2026-12-17; the real commands run
   only on screen in step 8).
   - **macOS:** unpack beside the app, then `codesign --verify --strict` the new bundle,
     then `rename` the old one aside, `rename` the new one in, and remove the old one on
     next start.
   - **Linux:** `rename` over `$APPIMAGE`.
   - **Windows:** rename the running `YAPP.exe` aside, put the new one in, and delete the
     old one on next start.
   - Tests:
     - `a_failed_swap_leaves_the_old_app_working`
     - `a_translocated_app_asks_to_be_moved` (macOS)
     - `an_unwritable_install_offers_a_download_link`
     - `a_bundle_that_fails_codesign_is_not_swapped` (macOS, with a fake codesign)
     - `a_second_update_before_a_restart_waits_for_the_restart`: once swapped, the app
       runs from the one set aside, so `Installer` swaps nothing more until a restart
       (`SwapError::RestartPending`), and a path the running app is at is never removed
       (`System::is_running`; on Unix by file identity taken at start).
     - `a_leftover_that_cant_be_removed_is_stepped_around`: spare names `.old-1` …
       `.old-9`; with every one stuck, the download link
       (`ManualReason::LeftoverInTheWay`).
     - `can_swap` is asked before downloading, so an app that can't update itself
       fetches nothing.
6. **The UI** (desktop; built 2026-12-17: `client-core/src/updater/service.rs` runs the
   checks and says an `UpdateStatus`, `apps/desktop-gpui/src/updates.rs` shows it).
   - The updater runs for the whole app, not per account. A build without
     `YAPP_UPDATE_SOURCE` and `YAPP_UPDATE_KEY` compiled in says that it was built from
     the source code and doesn't update itself, and offers the download. The first check
     is a minute after start, then on the schedule.
   - The channel is kept in the data folder (`updates/channel`); a pre-release starts on
     beta. Switching checks the new channel at once.
   - Every state has its line and at most one action (Check now, Restart to update,
     Download); only a check that worked says "up to date"
     (`only_a_check_that_worked_says_up_to_date`).
   - "Restart to update" saves every composer's draft and waits for the saves, then a
     shell waits for this process to end and opens the new app (Windows starts the new
     exe at once). The download page is a constant (*to decide: a site of our own*).
     Since 0.0.13 (#973) a press is answered at once ("Restarting…"), saving that takes over
     3 seconds says so and can be skipped or taken back, and in a call or a share it's
     "Restart when the call ends": 2 seconds after the last one, if no other is starting and
     nothing is unsent, attached files included (`restarting.rs`). Signing out takes it back.
   - Settings → About and updates: the channel picker, "Check now", and the state (up to date,
     downloading, "Restart to update", "update information expired").
   - The quiet dot, and a notice over your bar while a version waits for you.
   - A refusal is never shown as "up to date". In particular, a manifest refused as
     `FromTheFuture` (issued more than a day ahead of this computer's clock, see
     `yapp_updater::CLOCK_SKEW`) shows: "Updates are paused: your computer's clock looks
     wrong. Fix the date and time to get updates." (decided 2026-12-17 with the clock
     rule: an app whose clock runs more than a day behind refuses fresh manifests, and
     must say why.)
   - Tests: `no_restart_while_in_a_call`, `the_draft_survives_the_restart` (on screen),
     `a_clock_far_behind_says_updates_are_paused` (the About state for `FromTheFuture`;
     never "up to date").
7. **The release side.**
   - Built 2026-12-17. `yapp-update` (`crates/update-tool`) makes the keys (0600, never
     overwritten), signs a manifest, and verifies a pair with the app's own `verify`.
     `scripts/publish-update.sh` runs it on the founder's Mac, taking the key from a 0600
     file or from stdin (a password manager), and uploads with `scp` (*the update host is
     to decide*). The release steps are in `docs/ops/releasing.md`. Tests in
     `crates/update-tool/tests/tool.rs`, including the publish script's dry run.
   - `scripts/release-macos.sh` builds with `YAPP_TEAM_ID` set to the team ID in
     `YAPP_SIGN_IDENTITY` (the `(…)` at its end), so a signed release requires its
     updates to be signed by our team (`CodeRequirement::OurTeam`, a `codesign -R`
     designated requirement that also pins the bundle id `dev.yapp.desktop`). A macOS
     build without a team ID doesn't update itself: it offers the download page
     (`ManualReason::UnsignedBuild`), and Settings › About and updates says "unsigned build". Only a
     build made with `YAPP_UPDATER_DEV` set (dev and tests) accepts any valid signature,
     since an ad-hoc one passes `codesign --verify --strict`. A real release refuses to
     go without the team ID, `YAPP_UPDATE_SOURCE` and `YAPP_UPDATE_KEY`
     (`packaging/check.sh` runs each refusal). CI builds Windows and Linux with the
     same public values, from repository variables.
   - **Publishing order:** upload the download first, then the `.json.sig`, then the
     `.json` (or both to new names and switch atomically, if the host can; *to
     verify*). The app fetches the manifest and then its signature, so a check made
     during the upload can see an old manifest with a new signature. It fetches both
     again once on a mismatch, and calls a pair that changed again "update information
     changed, retry later", never tampering (`CheckError::Changing`). Only the same
     bytes failing twice count as a bad signature. The script checks the published pair
     with the app's verifier after upload.
   - `packaging/check.sh` asserts the private key is never in the repository or CI.
   - **[Founder]** generates the current and next key pairs on their Mac and keeps them
     offline. Backing them up in a password manager is the beta's accepted risk.
8. **On screen.** A beta build sees a newer beta, downloads it, restarts into it, and the
   draft you were writing is still there. Shown on macOS, then on Windows.

### Threat-model rows it adds (extending T55, and one new row)

- **T55 (extend), Releases: app updates.**
  - Mitigation:
    - the manifest is ed25519-signed by the founder's offline key, with the next key
      compiled in for rotation;
    - a version floor plus a serial stored per channel and platform stops rollback, and the expiry (at most 14
      days) stops freeze;
    - SHA-256 and the announced size for each download;
    - `codesign --verify --strict` before the macOS swap;
    - the swap is atomic, or leaves the old app working.
  - Residual:
    - the key holder can ship code to every user (no threshold signing in the beta);
    - a lost key strands users until they reinstall by hand (the next key is the remedy
      only if it survives);
    - no deltas, so large downloads.
  - Evidence: the slice 3 tests above.
- **T57 (new), The update check as a tracking and denial channel.**
  - Threat: the update host learns who is online, a network attacker blocks updates, or
    a hostile manifest tries to make the app download something huge or from elsewhere.
  - Mitigation:
    - the check sends no identifier, only the version in the User-Agent;
    - it is a plain GET, with HTTPS via rustls;
    - the download URL must be on the update host, and the size is capped by the signed
      manifest;
    - a blocked check only delays, and the expiry makes it visible.
  - Residual: the update host sees IP addresses and the version (personal data, logged
    no longer than T54's 14 days).
  - Evidence: `the_update_check_sends_no_identifier`,
    `a_download_bigger_than_announced_is_cut_off`, `a_manifest_url_off_the_update_host_is_refused`.

## To verify

1. Velopack: that neither the feed nor the packages carry a signature its client checks
   (asked of the maintainers or read in `lib-rust`); whether the Rust crate accepts a
   custom update source; the size of its updater binaries.
2. macOS:
   - that a bundle downloaded by `reqwest` has no quarantine attribute, so Gatekeeper
     doesn't assess it on first launch after the swap;
   - App Translocation, and how to detect it;
   - whether standard (non-admin) users can write `/Applications`.
3. Windows: that a `reqwest` download has no Mark of the Web; that renaming the running
   `YAPP.exe` works on Windows 10 and 11 without admin (the `self-replace` crate's method;
   its licence).
4. Sparkle's framework size and WinSparkle's DLL size, if we ever revisit.
