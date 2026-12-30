# Releasing the desktop app

Beta slice 2: signed builds. Windows and Linux have had real releases since 0.0.2, macOS
since 0.0.4, checked by Apple (notarization).

Each vendor fact is either cited or marked *to verify*.

## What a release is

| Platform | Built by | What ships | Signed |
|---|---|---|---|
| macOS (Apple silicon) | GitHub Actions, unsigned: the same workflow as below. The founder's Mac signs it: `scripts/release-desktop.sh` | `YAPP-<version>-macos-arm64.dmg` holding `YAPP.app` | Developer ID, hardened runtime, notarized and stapled (the app and the DMG) |
| Windows (x86_64) | GitHub Actions: `.github/workflows/desktop-release.yml` | `YAPP-<version>-windows-x86_64-setup.exe`, an installer (Inno Setup, `packaging/windows/yapp.iss`: per user, no admin, registers `yapp://`), and `YAPP-<version>-windows-x86_64.zip`; both hold `YAPP.exe`, `yapp-term.exe`, which shares a terminal, `yapp-game.exe`, the window of web games, and `yapp-panel.exe`, which keeps a panel of your own going | **No, not yet** (see "Windows signing") |
| Linux (x86_64) | GitHub Actions: the same workflow | `YAPP-<version>-linux-x86_64.AppImage`, and the bare binary as `YAPP-<version>-linux-x86_64.tar.gz` | No (Linux has no common scheme); SHA-256 in the run's summary |

- **Version:** taken from `apps/desktop-gpui/Cargo.toml`. The release is tagged
  `desktop-v<version>`.
- **Build profile:** everything is built with `cargo build --profile dist` (`Cargo.toml`):
  fat LTO, no symbols in the shipped binary. The macOS symbols (`.dSYM`) are kept
  for crash reports (beta slice 8) and never shipped.
- **An attestation for all files:** at the end of its run, GitHub attests the name and SHA-256 of each file the jobs
  reported. It proves the workflow, the commit, the branch and the run, and that these sums were reported there. It doesn't
  prove on which machine a file was built, so the founder's Mac also asks GitHub for the runner group of every job of that
  run, and takes only GitHub's own. It signs nothing without both (`scripts/lib/attested.sh`).
- **Size budget:** `packaging/size-budget.env` is the one place it's set: **110 MB now,
  target 60 or less**. MB means 1,000,000 bytes, as Finder and Explorer count. Every build
  prints its installed size and fails over the budget.
- **Measured on 2026-12-17** (Apple silicon, `--profile dist`, shaders compiled at launch):
  - `YAPP.app` is **62.4 MB** installed; `release` with its default strip would be
    67.2 MB.
  - The DMG is 34.4 MB.
  - The dSYM matches the binary's UUID and holds its symbols; the shipped binary has
    none.

## [Founder] One-time steps on your Mac

1. **Developer ID Application certificate.**
   - In Xcode → Settings → Accounts → your team → Manage Certificates, choose **+** →
     **Developer ID Application**.
   - Only the team's Account Holder can create it (*menu names and the role rule: to
     verify*).
   - Check it's in your keychain:

     ```sh
     security find-identity -v -p codesigning
     ```

     It lists `"Developer ID Application: <your name> (<team id>)"`. That quoted text is
     the identity the release script asks for: it names the certificate, it is not a
     secret.
2. **The notary profile.**
   - Make an app-specific password for your Apple ID at appleid.apple.com (*to verify*).
   - In your own terminal, run:

     ```sh
     xcrun notarytool store-credentials yapp-notary --apple-id <your Apple ID> --team-id <team id>
     ```

     notarytool then asks for the password at a secure prompt and saves it in your
     keychain. That behaviour is from `xcrun notarytool store-credentials --help`:
     "You will be given a secure prompt on the command line if Apple ID and Team ID are
     provided and '--password' option is not specified".
   - Never pass `--password` on the command line, where it would stay in your shell
     history. The release script only ever passes the name `yapp-notary`.
   - An App Store Connect API key works too (`--key`, `--key-id`, `--issuer`). If you
     use one, keep the `.p8` file out of the repository.
3. **Xcode's Metal Toolchain.** The shipped app compiles its Metal shaders at build time,
   so it starts faster. That needs a download (your yes first):

   ```sh
   xcodebuild -downloadComponent MetalToolchain
   ```

   `xcodebuild -showComponent MetalToolchain` then says `Status: installed`. Until then,
   the release script refuses to build a real release; a dry run falls back to compiling
   shaders at launch. Only building on your own Mac needs this (see "If GitHub can't build").
4. **The update keys** (beta slice 3, ADR-0018). Apps install an update only if its
   manifest is signed by a key compiled into them: the current one, or the next one, so
   the key can change without stranding anyone.
   - Make both on your Mac, offline if you like:

     ```sh
     cargo run --release -p yapp-update-tool -- keygen ~/yapp-update-current.key
     cargo run --release -p yapp-update-tool -- keygen ~/yapp-update-next.key
     ```

     Each prints its **public** key (44 characters of base64). Keep those two lines: they
     are `YAPP_UPDATE_KEY` and `YAPP_UPDATE_NEXT_KEY`, and they aren't secret.
   - Each file is the **private** key, readable only by you (0600); the tool refuses to
     overwrite one. Copy each file's contents into your password manager (or onto an
     offline drive), then **delete the files**: every program you run can read a file of yours.
   - The current key must come out of it with a command, for step 6: your password manager's own, or
     macOS's keychain. There, this asks for the key (paste the long line, without the one with `#`), and `-T ""` makes
     macOS ask you each time a program wants it (*to verify*):

     ```sh
     security add-generic-password -a "$USER" -s yapp-update-key -T "" -w
     ```

     The command that prints it is then `security find-generic-password -s yapp-update-key -w`. When macOS asks, choose
     **Allow**, each time, and **never "Always Allow"**: that lets `security` read the key from then on without asking, so
     every program you run could. (If you did: delete the item in Keychain Access and add it again.) See that it's the right
     one before you delete the file; this prints the public key only:

     ```sh
     <the command> | cargo run --release -p yapp-update-tool -- public-key -
     ```
   - **Never** put a private key on a server, in CI, in the repository or in a chat.
     `packaging/check.sh` fails if one is committed, and no workflow signs updates.
   - Losing the current key is survivable while the next key is safe: sign with the next
     one, and ship a release that names a new next key. Losing both strands every app
     until it's reinstalled by hand.
5. **The update host**: the YAPP server itself (decided 2026-12-19). Caddy serves
   `/srv/yapp-updates` at `https://<chat domain>/desktop/` (`deployment/hetzner/Caddyfile`),
   and `ops` publishes into it over Tailscale, so:
   - `YAPP_UPDATE_SOURCE=https://<chat domain>/desktop/`
   - `YAPP_UPDATE_UPLOAD=ops@yapp-1:/srv/yapp-updates/`

   After a move to a new domain, this folder keeps the **old** chat domain as its source: the
   apps that look here have it built in (`deployment/hetzner/README.md`, section 11).

   Either way, it's a static HTTPS host the apps fetch from:
   - `<source>stable/<platform>.json` and `<source>beta/<platform>.json`, each with a
     `.json.sig` beside it;
   - the downloads under `<source>downloads/`.

   It must serve without redirects: the apps never follow one. `YAPP_UPDATE_SOURCE` is
   its base URL, ending in `/`. `YAPP_UPDATE_UPLOAD` is the same folder for `scp`
   (`user@host:/path/`), with `stable/`, `beta/` and `downloads/` made in it.
6. **What the apps are built with, and what your Mac trusts.** The update source, the two public keys and the Apple team
   are in one committed file, `packaging/update-values.env`. All three builds read it and nothing else
   (`scripts/update-values.sh`), so a change to it is a reviewed commit like any other. The same four are in
   `~/.local/state/yapp/release.env` on your Mac, and a release goes on only if the two say the same. None of it is secret.
   Compare the committed file with your own notes **before you copy anything**: your Mac's file is your own word, so type
   or paste it from what you kept in steps 4 and 5, not from the repository.

   ```sh
   YAPP_TEAM_ID=<team id>
   YAPP_UPDATE_SOURCE=https://<chat domain>/desktop/
   YAPP_UPDATE_KEY=<current public key>
   YAPP_UPDATE_NEXT_KEY=<next public key>
   YAPP_UPDATE_UPLOAD=ops@yapp-1:/srv/yapp-updates/
   YAPP_UPDATE_KEY_COMMAND=<the command that prints the update key>
   ```

   - The command isn't secret, the key is: never write that here. It runs only after you typed the version, once for each
     of the six updates (so it may ask you six times), and what it prints goes straight into the signing tool.
   - Second best, instead of the command: `YAPP_UPDATE_SIGNING_KEY=<file>`, readable only by you (0600). The script reminds
     you to delete it.
   - `YAPP_UPDATE_SSH_CONFIG=<file>` too if `scp` needs a config of its own.
   - To change a value (a new key, say): a PR that changes the committed file, then the same line on your Mac.
   - The repository variables `YAPP_UPDATE_SOURCE`, `YAPP_UPDATE_KEY` and `YAPP_UPDATE_NEXT_KEY` are no longer read. Delete
     them, so nobody takes them for the real ones (Settings → Secrets and variables → Actions → Variables).
7. **Settings of the repository**, both yours to turn on, and neither is needed for the script:
   - **Protect the release tags.** Settings → Rules → Rulesets → New tag ruleset, two of them for `desktop-v*`, as a bypass
     counts for a whole ruleset:
     1. *Restrict creations*, with **only the repository's admin** in the bypass list: going public makes the tag, and that
        is you, on your Mac.
     2. *Restrict updates* and *Restrict deletions*, with nobody in the bypass list.

     **Try it with a draft before a real release**, with the first ruleset on and the second not yet: make a draft
     pre-release `desktop-v0.0.0-try` without files, make it public with `gh release edit desktop-v0.0.0-try --draft=false`,
     see that the tag is there, and delete both (`gh release delete desktop-v0.0.0-try --cleanup-tag`). Then turn on the
     second. The workflow makes its draft as `github-actions`, which can't make tags then: a draft has none yet, so that
     should work (*to verify* with the first real draft). The script checks the tag as it releases; this keeps it where it
     is after that.
   - **Immutable releases** (Settings → General → Releases; see "Releases that can't change"). Then a public release and
     its tag stay as they are. The price: the script can't make a release a draft again if the look from outside fails, and
     says so. That version then stays as it is, and the next number follows.

## Each release

**Does the server go too?** Look at what changed in it since its last release: `git diff --stat
server-v<last> -- apps/server crates/protocol deployment`. If the app needs any of it, **the server goes first**:
released, deployed and seen working before the app is published. An older app works on a newer server, but a
newer app on an older one leaves out what that server doesn't know, right after What's new told people about it.
- Raise `apps/server/Cargo.toml` in the same PR as the app. The two versions are counted apart.
- Actions → **server-release** → Run workflow, with that same version. It publishes `server-v<version>` by itself.
- Deploy it with the line from the run's summary (`deployment/hetzner/README.md`). A changed Caddyfile and new
  one-time scripts aren't part of a deploy: do them by hand, as that guide says.

If the app needs nothing of it, the app can go alone.

1. **[Lead]** Raise the version in `apps/desktop-gpui/Cargo.toml` in a PR, with its What's new, and merge it.
2. **[Lead]** GitHub → Actions → **desktop-release** → Run workflow, on `main`, `trial` off. It:
   - makes a **draft** release `desktop-v<version>`;
   - builds Windows and Linux, checks their size, and uploads them to the draft;
   - builds the Mac app **unsigned** and keeps it, with its symbols, as the run's artifact `macos-unsigned-<version>`;
   - writes each file's size and SHA-256 to its job's summary, and has GitHub attest them all.

   It takes 30 to 65 minutes, by the machine GitHub gives the Mac build. Tried on 2026-12-29: the app is as big as one built
   on the founder's Mac (80.3 MB). Thin LTO needs less memory and makes the app itself 88 MB instead of 75, so it stays fat.
   With `trial` on, only the Mac app is built and nothing is drafted.
3. **[Founder]** On your Mac, in the repository, on `main`:

   ```sh
   git pull
   scripts/release-desktop.sh <version> --dry-run   # if you like: nothing is sent
   scripts/release-desktop.sh <version>
   ```

   It takes a few minutes, most of them Apple's, and stops at the first doubt. Started again, it goes on from what is done.
   - **Its own copy of the code**, at the release's commit, which must be on `main`:
     `~/.local/state/yapp/releases/<version>/`. Your own checkout stays as it is. If there is a tag `desktop-v<version>`
     already, it must be on that commit.
   - **Builds the tool that signs updates**, before any key is in reach.
   - **Compares** `packaging/update-values.env` at that commit with your Mac's `release.env`: what all three apps were built
     with is what you trust.
   - **Fetches what GitHub built** and checks each file: attested under its own name for this workflow and this commit of
     `main`, by a run whose jobs were all on GitHub's machines. A file swapped in the draft has no attestation, and a `trial`
     run doesn't count.
   - **Looks at what apps are offered now**, and stops if that is newer than this version, or this version with other files.
   - **Signs the Mac app** (`scripts/release-macos.sh --built`, below) and puts the DMG in the draft. It notes the DMG's
     SHA-256 in `made`, in the version's folder. Started again, it takes that DMG only; without the note, only the one in a
     manifest your key signed. If neither is there and the version is out, it stops.
   - **Asks you.** Right before, it shows the commit's title and date, and how many commits `main` is ahead of it: is this
     the version you mean? Look at the Mac app first (step 4), then type the version. Until then nobody has seen anything.
   - **Signs the updates** for `stable` and `beta`: only now does it ask for the update key (step 6 of the one-time steps).
   - **Puts them on the update host** (`scripts/publish-update.sh`, below), all downloads before the first manifest, then
     fetches them as an app does and checks them.
   - **Compares the release with what it checked, once more**: the commit, the tag, and every file, none missing and none
     more. **Only then makes it public**, and downloads each file as a visitor does. If that isn't right, it makes the
     release a draft again and says so. Apps are offered the update by then, with the files that were checked.
4. **[Founder] On screen, before you type the version:**
   - In a **fresh macOS user account**, open the DMG and drag YAPP to Applications. YAPP must open with **no Gatekeeper
     warning**.
   - Joining a voice channel must ask for the microphone with YAPP's sentence.

### Small releases, on any day

There's no need to wait for a big one. A small release is a release like any other, with the next number.

- **The number:** versions have three numbers, as Cargo and the updater read them: after 0.0.11 comes 0.0.12, for one fix
  too. 0.0.11.1 isn't a version, and the build refuses it. Numbers cost nothing.
- **Green before step 2**, on the commit that is released:
  - the pull requests in it had their required checks (Linux, Windows, the title);
  - `ci` ran on `main` as it is now: Actions → **ci** → Run workflow. Pull requests are tested by themselves, so two that
    are fine alone can break each other;
  - `scripts/check.sh` passed on a Mac: `ci` has no macOS;
  - somebody has used the app built from `main`, at least what changed;
  - if the app needs a newer server, that server runs already (above).
- **Green before step 3:** the whole run of **desktop-release**, its last job (Attest every file) too. The script looks.
- **An urgent fix goes through `main` too**: a small PR with the next number, reviewed and merged, then these same steps.

### If something on `main` can't ship

Releases are made from `main` only: GitHub attests the branch, and the script refuses any other commit. A release branch, as
0.0.7 had, no longer works. So:

1. **Take it out**, in a PR that reverts it (`git revert <commit>`, or the Revert button of its PR). If something later was
   built on it, revert that too, or switch the feature off in the app instead. Merge it like any other PR.
2. **Raise the version** if a draft with this number was made already, or delete that draft first: a draft belongs to the
   commit it was built from.
3. **Release** `main` as it is then, with the same steps as always.
4. **Bring it back** after the release, in a PR that reverts the revert, with what was missing.

What isn't ready is better kept off `main`, or behind a switch that is off, than taken out later.

### If somebody made the draft public too early

The script does that itself, last. If it happens before, people can download files that nobody has checked, though no app
is offered them: that takes the update key.

1. **Make it a draft again**, at once: `gh release edit desktop-v<version> --draft=true`.
2. **Find out who did it.** `gh release view desktop-v<version> --json publishedAt` says when. GitHub's API doesn't say who: it
   names `github-actions[bot]`, which made the draft, also when a person published it. Ask everybody who can write here, and
   look at which workflows ran then (`gh run list --created <day>`). If it was none of us, stop and sign nothing: somebody
   has access who shouldn't.
3. If it was one of us, run `scripts/release-desktop.sh <version>` as usual. It checks every file again, and stops if one was
   swapped. If it already stopped with "is out, and its … isn't here", that is this case: it goes on once the release is a
   draft again.

With immutable releases on, step 1 doesn't work, for the script either: leave that version, and release the next number.

### `beta` and `stable`

A version is published to both, and the script stops if either offers a newer one. So after a `0.0.13-rc.1` on `beta` no
0.0.12 can go out any more, not to `stable` either: release 0.0.13.

### Releases that can't change

GitHub can make releases **immutable**, a setting of the repository. A release published after that can't have its files
swapped or its tag moved, by us either, and a deleted one's tag can't be used again
([GitHub's page](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases)). It fits these steps, as every file is in the draft before it's published. It's the
founder's to turn on, and isn't yet.

### What `scripts/release-macos.sh --built` does

`release-desktop.sh` runs it, with the unsigned programs. A real release:

- refuses a tree with changes, and an identity of another team than the one in `packaging/update-values.env`. It
  compares the commit with the one the draft was made from;
- takes the programs only with GitHub's attestation for this commit, from a run on GitHub's machines, and only the four programs and the symbols. It never
  starts one. `YAPP_RELEASE_BINARY` is for `--dry-run` only;
- checks that they're for Apple silicon, have their shaders compiled in, and were built with your update source, your keys
  and your team (`scripts/check-macos-build.sh`). With the team ID in it, an app installs only updates signed by your
  team, as `dev.yapp.desktop`;
- bundles `YAPP.app` (bundle id `dev.yapp.desktop`; the dev build is `dev.yapp.desktop.dev`), with `yapp-term`,
  `yapp-game` and `yapp-panel` beside the app's binary in `Contents/MacOS`, and refuses a `yapp-game` built for its trial;
- **fails over the size budget**;
- signs under the hardened runtime with `packaging/macos/YAPP.entitlements` (the microphone and the camera only) and a
  secure timestamp, then runs `codesign --verify --deep --strict`; the three beside the app are signed first, without
  entitlements;
- notarizes the app (`notarytool submit --keychain-profile yapp-notary --wait`, reading the verdict from its JSON),
  staples it, and runs `stapler validate` and `spctl --assess -vv`;
- makes the DMG, then signs, notarizes, staples and assesses it the same way, and writes its SHA-256.

macOS may ask you to allow `codesign` to use the key in your keychain: that is the signing key never leaving the keychain.

**If GitHub can't build**, the same script without `--built` builds on your Mac, from a clean checkout of the release's commit,
with the Metal Toolchain. It took 19 to 80 minutes and about 13 GB of memory:

```sh
YAPP_SIGN_IDENTITY="Developer ID Application: <your name> (<team id>)" scripts/release-macos.sh
```

The app gets its update values from `packaging/update-values.env`, as on GitHub: compare them with your own first.

It prints the command that puts the DMG in the draft. `release-desktop.sh` doesn't take such a DMG for a finished run it
can't find: publish the updates with `publish-update.sh`, once per channel and platform, and the draft with
`gh release edit desktop-v<version> --draft=false`.

### What `scripts/publish-update.sh` does

It publishes one update, for one channel and platform: the macOS DMG, the Windows zip or the Linux AppImage. (0.0.5 and
before take only `YAPP.exe` out of the zip: whoever updates from those inside the app needs the installer once to share a
terminal.) Publish to `stable` and to `beta`. An app follows `stable` unless its own version is a pre-release one, so with
`beta` alone nobody on 0.0.2 or 0.0.3 would see the update.

- It refuses a file that isn't this version's.
- It signs the manifest with the key (a serial from the time it signs, live 7 days; `YAPP_UPDATE_DAYS` up to 14, which
  `release-desktop.sh` uses), and refuses a key the apps don't trust.
- It checks the manifest with the app's own verifier.
- It uploads **the download, then the signature, then the manifest**. An app checking mid-upload sees a pair that doesn't
  match, fetches again, and says "changed, retry later", never tampering.
- It fetches all three back over HTTPS, as an app does (no redirects), compares them with what it signed, and verifies them
  again.

The key comes from `YAPP_UPDATE_KEY_COMMAND`, else from the file in `YAPP_UPDATE_SIGNING_KEY`, else from its input:
`<command> | scripts/publish-update.sh …`. `--only sign`, `--only download` and `--only manifest` do one part at a time.

`scripts/publish-update.sh --dry-run` signs and checks without the network, and prints the uploads and fetches. **Sign again
before a manifest expires**, or apps report "the update information has expired" (a freeze, on purpose).

The **download page** the apps send people to when they can't update themselves is a
constant, `DOWNLOAD_PAGE` in `apps/desktop-gpui/src/updates.rs`: this repository's GitHub
releases page for now (*to decide: a site of our own*).

`scripts/release-macos.sh --dry-run` runs everything that needs no certificate and no
network: the build (or, with `--built <file>`, the programs GitHub built), the bundle, the size gate, an ad hoc signature under the same
hardened runtime and entitlements with `codesign --verify`, and the DMG. It prints the
notarizing, stapling and Gatekeeper commands instead of running them.
`packaging/check.sh` runs that dry run with a stand-in binary on every
`scripts/check.sh`, and checks that a too-big app is refused.

`packaging/rehearse-release.sh` rehearses `release-desktop.sh` on a Mac, in some minutes: the whole way, a second go, and
every case where it must stop. GitHub (its `main` and its tags too), Apple, the certificate and the update host are stand-ins, and the update key is made
for it. Nothing leaves the Mac. **Run it whenever one of the release scripts changes.**

## Symbols (for crash reports, beta slice 8)

The shipped binaries carry no symbols. Each release keeps them, never as public
release assets:
- **macOS:** `symbols-<version>-macos-arm64.tar.gz`, on the founder's Mac, in
  `~/.local/state/yapp/releases/<version>/`. Back it up (where: *to decide with slice 8*). They're also in the run's
  artifact `macos-unsigned-<version>`.
- **Windows:** `yapp_desktop.pdb`, the workflow artifact `symbols-<version>-windows-x86_64`.
- **Linux:** `yapp-desktop.dwp`, the artifact `symbols-<version>-linux-x86_64`.

The artifacts are kept 90 days. Download them with
`gh run download <run id> --name symbols-<version>-<platform>`. Slice 8 must move them
somewhere permanent before they expire. The file names are what cargo writes with
`split-debuginfo = "packed"`; the upload fails if a file is missing.

## Windows signing (not chosen: a hook is waiting)

The Windows build (`YAPP.exe` and the programs beside it) ships **unsigned** until this is decided, so SmartScreen warns people.
The workflow has a step marked `HOOK: Windows signing`. It is off unless the repository
variable `YAPP_WINDOWS_SIGNING` is `on`. If it is switched on before a signing command is
written, the build fails rather than ship unsigned by surprise.

The options, all *to verify* (price, eligibility, and how SmartScreen treats each):
- **Azure Trusted Signing**, Microsoft's signing service. It is paid monthly and needs an
  identity validation that may require a registered business or a minimum company age.
- **A code-signing certificate from a CA.** OV is cheaper but builds reputation slowly.
  EV costs more and today needs a hardware token or a cloud HSM.

Deciding and buying is the founder's. Then the lead replaces the hook's `run` with the
signing command, taking the secrets from the repository's secrets.

## Linux AppImage

The release workflow downloads `appimagetool` 1.9.1 and the AppImage type2 runtime
20251108 in CI. Both are pinned to those releases and checked against their SHA-256
before use (GitHub's digests of the release assets, read 2026-12-17); a mismatch fails
the build. Nothing AppImage runs on the founder's Mac. `--runtime-file` stops
appimagetool from fetching the newest runtime unchecked, which it does by default
([its README](https://github.com/AppImage/appimagetool)).

The AppDir holds:
- `usr/bin/yapp`, `usr/bin/yapp-term`, which shares a terminal in a call, and
  `usr/bin/yapp-panel`, which keeps a panel of your own going;
- `AppRun` (`packaging/linux/AppRun`): starts `yapp`, or `yapp-term` when that is the first
  argument (`./YAPP-<version>-linux-x86_64.AppImage yapp-term`);
- `packaging/linux/yapp.desktop`;
- a placeholder icon (Lucide's `messages-square`) until the app has its own.

No libraries are bundled, so the AppImage and the tar.gz need these from the system. A
desktop nearly always has them; the package names are Ubuntu 24.04's:

| Needed | Packages | Without it |
|---|---|---|
| To start at all | `libxcb1`, `libxkbcommon0`, `libxkbcommon-x11-0`, `libasound2t64`, `libglib2.0-0t64` | "error while loading shared libraries: libxcb.so.1" in a terminal; nothing at all when started from a file manager |
| A Vulkan or OpenGL driver | Mesa's (`mesa-vulkan-drivers`), or the card's own | "yapp-gpui: can't open a window: Failed to create surface…", and the app ends |
| A display | Wayland first (`WAYLAND_DISPLAY`), else X11 (`DISPLAY`) | "yapp-gpui: can't open a window: no display…", and the app ends |

Bundling them (`linuxdeploy`) is for later if testers on other distributions hit missing
libraries.

**The window is checked.** 0.0.2's Linux builds were made without GPUI's `x11` and
`wayland` features, so they start and run without a window; no test looked. Now CI and the
release both run `scripts/linux-window-smoke.sh`: it starts the real binary (and, in the
release, the AppImage) on X11 (Xvfb) and on Wayland (sway without a screen), and fails
unless a window shows with text drawn in it. The release checks each file before uploading
it. The runner has no GPU, so this proves nothing about a real desktop's driver, and it
doesn't type, click, or use the microphone, screen sharing or notifications.

To upgrade either tool, change its URL and SHA-256 in `desktop-release.yml` together:
`packaging/check.sh` refuses a `continuous` URL or a missing hash.

## SBOM (a tool to pick)

**TODO (on hold, 2026-12-17):** waiting for the founder's answer on turning on the
repository's dependency graph (a repository setting). Then add the SBOM step to
`desktop-release.yml`.


AGENT.md §11 asks for an SBOM per release. None ships yet, because every option needs
something new:
- **GitHub's dependency-graph SBOM** (SPDX; `gh api repos/<owner>/yapp/dependency-graph/sbom`).
  It needs no install, but it covers the whole repository, not one binary. It answered
  404 here on 2026-12-17, so the repository's dependency graph is probably off; turning
  it on is a repository setting (*to verify*).
- **`cargo cyclonedx` or `cargo sbom`**: one SBOM per binary from `Cargo.lock`, but it is
  a tool to install, in CI and maybe on the Mac.

## Not done yet

- **Intel Macs:** the beta is **Apple silicon only** (decision log in
  `docs/roadmap.md`). A universal build needs the `x86_64-apple-darwin` target and
  libwebrtc for it: two more downloads and build time. Revisit when a tester asks.
- **App icon:** the bundle has none yet (`CFBundleIconFile`).
- **The DMG layout** (an Applications link and a background): the app inside registers
  `yapp://` already. The Windows installer and the Linux `.desktop` came with beta
  slice 4.
- **The beta plan's check** that a release grows less than 10 % over the last one
  without a note: nothing compares the two yet.

## `yapp-cli` as a download (looked into, not built)

Making and installing a bot needs `yapp-cli`, and today that means Rust and this
repository. Neither release workflow builds it. What a download would need:

- **A job per system**: `cargo build --profile dist --locked -p yapp-cli`, packed as
  `yapp-cli-<version>-<arch>-<system>` with its SHA-256 in the summary, as the server's is.
  It's a small job: the CLI doesn't use libwebrtc or GPUI. Bots run on servers and small
  boxes, so Linux on x86_64 **and** aarch64 comes first (`server-release.yml` has both
  runners); then Windows and Apple silicon.
- **A version.** The CLI says 0.0.1 and isn't released with anything. The least work is to
  ship it with the server: it's the server's API it speaks, and one release has both.
- **Linux:** built on Ubuntu 24.04 it needs that glibc (2.39) or newer, so not Debian 12 or
  Raspberry Pi OS before trixie. An older build image or a static build would fix that.
- **macOS:** signed and notarized on the founder's Mac like the app, or macOS stops it.
  **Windows:** unsigned, so SmartScreen asks once.
- **Before it ships:** `app new` without a checkout at hand takes the Rust SDK from the
  repository's newest commit. A released CLI should name the tag it was built from, or a
  bot made today may not build tomorrow.

## Still to verify

Seen in the public release 0.0.8 (its workflow run and its files), so no longer here: the Windows build links and
`7z` packs it, Inno Setup is on the runner and accepts `x64compatible`, appimagetool runs there without FUSE and
takes the icon, the AppImage opens its window, and both symbol files are written. The Mac app is 76.4 MB installed,
with its shaders and the programs beside it, and macOS accepts it as notarized, which `release-macos.sh` only gets
to if it reads notarytool's answer right.

1. `LSMinimumSystemVersion` 11.0 (the Rust toolchain's default for Apple silicon), on the
   oldest Mac available.
2. That screen sharing needs no Info.plist key or entitlement under the hardened runtime.
   It uses ScreenCaptureKit's system picker, and macOS asks the person.
3. That the Linux tar.gz and AppImage run on a stock Ubuntu 24.04 desktop and on Fedora,
   with a real GPU. (CI opens their window with a software renderer.)
4. `yapp://` links (beta slice 4):
   - macOS: that clicking "Open in YAPP" opens the installed app (`CFBundleURLTypes`)
     and GPUI's open-URL callback delivers it, both when YAPP is closed and when it runs;
   - Windows: that `{autopf}` lands in `%LocalAppData%\Programs\YAPP`,
     and that a link reaches the app as its argument, both when YAPP is closed and,
     handed over through the pipe, when it runs (no second window; the running one
     comes forward, restored if minimized, with the invite card);
   - Linux: that a desktop that integrates the AppImage picks up `MimeType`, and the
     same two cases through the socket in the server's folder. On X11 the window
     comes forward; on Wayland it may only ask for attention (GPUI can't use an
     activation token from a later start), which is expected.
