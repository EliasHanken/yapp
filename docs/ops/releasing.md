# Releasing the desktop app

Beta slice 2: signed builds. **Nothing here has run for real yet.** No Developer ID
certificate or notary profile exists, so only the dry run and the offline checks have
run.

Each vendor fact is either cited or marked *to verify*.

## What a release is

| Platform | Built by | What ships | Signed |
|---|---|---|---|
| macOS (Apple silicon) | The founder's Mac: `scripts/release-macos.sh` | `YAPP-<version>-macos-arm64.dmg` holding `YAPP.app` | Developer ID, hardened runtime, notarized and stapled (the app and the DMG) |
| Windows (x86_64) | GitHub Actions: `.github/workflows/desktop-release.yml` | `YAPP-<version>-windows-x86_64-setup.exe`, an installer (Inno Setup, `packaging/windows/yapp.iss`: per user, no admin, registers `yapp://`), and `YAPP-<version>-windows-x86_64.zip` holding `YAPP.exe` | **No, not yet** (see "Windows signing") |
| Linux (x86_64) | GitHub Actions: the same workflow | `YAPP-<version>-linux-x86_64.AppImage`, and the bare binary as `YAPP-<version>-linux-x86_64.tar.gz` | No (Linux has no common scheme); SHA-256 in the run's summary |

- **Version:** taken from `apps/desktop-gpui/Cargo.toml`. The release is tagged
  `desktop-v<version>`.
- **Build profile:** everything is built with `cargo build --profile dist` (`Cargo.toml`):
  fat LTO, no symbols in the shipped binary. The macOS symbols (`.dSYM`) are kept beside
  the DMG for crash reports (beta slice 8) and never shipped.
- **Size budget:** `packaging/size-budget.env` is the one place it's set: **64 MB now,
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
   shaders at launch.

## Each release

1. **[Lead]** Raise the version in `apps/desktop-gpui/Cargo.toml` in a PR, and merge it.
2. **[Lead]** GitHub → Actions → **desktop-release** → Run workflow. It:
   - makes a **draft** release `desktop-v<version>`;
   - builds Windows and Linux, checks their size, and uploads them;
   - writes each asset's size and SHA-256 to its job's summary.
3. **[Founder]** On your Mac, on `main` at the same commit:

   ```sh
   YAPP_SIGN_IDENTITY="Developer ID Application: <your name> (<team id>)" scripts/release-macos.sh
   ```

   It works through these steps:
   - refuses a tree with changes, prints the commit, and compares it with the commit the
     draft release (and so the Windows and Linux assets) was built from, when the draft
     exists (`gh release view`, metadata only);
   - builds `--profile dist` with the precompiled shaders (never a binary handed to it:
     `YAPP_RELEASE_BINARY` is for `--dry-run` only);
   - bundles `YAPP.app` (bundle id `dev.yapp.desktop`; the dev build is
     `dev.yapp.desktop.dev`);
   - **fails over the size budget**;
   - signs under the hardened runtime with `packaging/macos/YAPP.entitlements` (the
     microphone only) and a secure timestamp, then runs
     `codesign --verify --deep --strict`;
   - notarizes the app (`notarytool submit --keychain-profile yapp-notary --wait`, reading
     the verdict from its JSON), staples it, and runs `stapler validate` and
     `spctl --assess -vv`;
   - makes the DMG, then signs, notarizes, staples and assesses it the same way;
   - writes its SHA-256.

   macOS may ask you to allow `codesign` to use the key in your keychain: that is the
   signing key never leaving the keychain. The script prints the upload command:

   ```sh
   gh release upload desktop-v<version> target/release-macos/YAPP-<version>-macos-arm64.dmg target/release-macos/YAPP-<version>-macos-arm64.dmg.sha256
   ```
4. **[Founder] On screen, before publishing:**
   - In a **fresh macOS user account**, download the DMG from the draft, open it, and
     drag YAPP to Applications. YAPP must open with **no Gatekeeper warning**.
   - Joining a voice channel must ask for the microphone with YAPP's sentence.
5. **[Lead]** Publish the draft: `gh release edit desktop-v<version> --draft=false`. It
   stays marked as a pre-release during the beta.

`scripts/release-macos.sh --dry-run` runs everything that needs no certificate and no
network: the build, the bundle, the size gate, an ad hoc signature under the same
hardened runtime and entitlements with `codesign --verify`, and the DMG. It prints the
notarizing, stapling and Gatekeeper commands instead of running them.
`packaging/check.sh` runs that dry run with a stand-in binary on every
`scripts/check.sh`, and checks that a too-big app is refused.

## Symbols (for crash reports, beta slice 8)

The shipped binaries carry no symbols. Each release keeps them, never as public
release assets:
- **macOS:** `target/release-macos/YAPP-<version>-macos-arm64.dSYM`, on the founder's
  Mac, beside the DMG. Back it up with the release (where: *to decide with slice 8*).
- **Windows:** `yapp_gpui.pdb`, the workflow artifact `symbols-<version>-windows-x86_64`.
- **Linux:** `yapp-gpui.dwp`, the artifact `symbols-<version>-linux-x86_64`.

Both artifacts are kept 90 days. Download them with
`gh run download <run id> --name symbols-<version>-<platform>`. Slice 8 must move them
somewhere permanent before they expire. The file names are what cargo writes with
`split-debuginfo = "packed"` (*to verify on the first run; the upload fails if a file
is missing*).

## Windows signing (not chosen: a hook is waiting)

The Windows build ships **unsigned** until this is decided, so SmartScreen warns people.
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
- `usr/bin/yapp`, with `AppRun` linking to it;
- `packaging/linux/yapp.desktop`;
- a placeholder icon (Lucide's `messages-square`) until the app has its own.

No libraries are bundled, so the AppImage needs the same system libraries as the
tar.gz: libxkbcommon, Wayland or X11, Vulkan, ALSA, fontconfig
(`.github/actions/linux-desktop-deps`). Bundling them (`linuxdeploy`) is for later if
testers on other distributions hit missing libraries.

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
  without a note: there is no "last release" yet.

## To verify on the first real release

1. The size with precompiled shaders (the Metal library is added; expected to be small).
2. That notarytool's JSON has `status` and `id` as `release-macos.sh` reads them, and
   that `Accepted` is the success value.
3. `LSMinimumSystemVersion` 11.0 (the Rust toolchain's default for Apple silicon), on the
   oldest Mac available.
4. That screen sharing needs no Info.plist key or entitlement under the hardened runtime.
   It uses ScreenCaptureKit's system picker, and macOS asks the person.
5. Windows: that `7z` is on the `windows-2025` runner, and that the build with
   `--profile dist` links (fat LTO with libwebrtc's static C runtime).
6. That the Linux tar.gz and AppImage run on a stock Ubuntu 24.04 desktop and on Fedora.
7. That `APPIMAGE_EXTRACT_AND_RUN=1` lets appimagetool run on the runner without FUSE,
   and that the Lucide SVG is accepted as the AppImage's icon.
8. `yapp://` links (beta slice 4):
   - macOS: that clicking "Open in YAPP" opens the installed app (`CFBundleURLTypes`)
     and GPUI's open-URL callback delivers it, both when YAPP is closed and when it runs;
   - Windows: that ISCC is found on the `windows-2025` image (on `PATH` or under
     `Program Files (x86)\Inno Setup 6`), that `ArchitecturesAllowed=x64compatible` is
     accepted by its version, that `{autopf}` lands in `%LocalAppData%\Programs\YAPP`,
     and that a link reaches the app as its argument, both when YAPP is closed and,
     handed over through the pipe, when it runs (no second window; the running one
     comes forward, restored if minimized, with the invite card);
   - Linux: that a desktop that integrates the AppImage picks up `MimeType`, and the
     same two cases through the socket in the server's folder. On X11 the window
     comes forward; on Wayland it may only ask for attention (GPUI can't use an
     activation token from a later start), which is expected.
