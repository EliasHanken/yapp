# Releasing the desktop app

Beta slice 2: signed builds. Windows and Linux have had real releases since 0.0.2, macOS
since 0.0.4, checked by Apple (notarization).

Each vendor fact is either cited or marked *to verify*.

## What a release is

| Platform | Built by | What ships | Signed |
|---|---|---|---|
| macOS (Apple silicon) | The founder's Mac: `scripts/release-macos.sh` | `YAPP-<version>-macos-arm64.dmg` holding `YAPP.app` | Developer ID, hardened runtime, notarized and stapled (the app and the DMG) |
| Windows (x86_64) | GitHub Actions: `.github/workflows/desktop-release.yml` | `YAPP-<version>-windows-x86_64-setup.exe`, an installer (Inno Setup, `packaging/windows/yapp.iss`: per user, no admin, registers `yapp://`), and `YAPP-<version>-windows-x86_64.zip`; both hold `YAPP.exe`, `yapp-term.exe`, which shares a terminal, `yapp-game.exe`, the window of web games, and `yapp-panel.exe`, which keeps a panel of your own going | **No, not yet** (see "Windows signing") |
| Linux (x86_64) | GitHub Actions: the same workflow | `YAPP-<version>-linux-x86_64.AppImage`, and the bare binary as `YAPP-<version>-linux-x86_64.tar.gz` | No (Linux has no common scheme); SHA-256 in the run's summary |

- **Version:** taken from `apps/desktop-gpui/Cargo.toml`. The release is tagged
  `desktop-v<version>`.
- **Build profile:** everything is built with `cargo build --profile dist` (`Cargo.toml`):
  fat LTO, no symbols in the shipped binary. The macOS symbols (`.dSYM`) are kept beside
  the DMG for crash reports (beta slice 8) and never shipped.
- **libwebrtc is always the checked one:** `YAPP_OWN_WEBRTC=1`, with which people build YAPP with
  a libwebrtc of their own, stops every build with a `dist` profile.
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
   shaders at launch.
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
     offline drive), then delete the files.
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
   (`user@host:/path/`), with `stable/`, `beta/` and `downloads/` made in it. Once it
   exists, set the repository variables `YAPP_UPDATE_SOURCE`, `YAPP_UPDATE_KEY` and
   `YAPP_UPDATE_NEXT_KEY` (Settings → Secrets and variables → Actions → Variables), so the
   Windows and Linux builds check for updates too.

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

1. **[Lead]** Raise the version in `apps/desktop-gpui/Cargo.toml` in a PR, and merge it.
2. **[Lead]** GitHub → Actions → **desktop-release** → Run workflow. It:
   - makes a **draft** release `desktop-v<version>`;
   - builds Windows and Linux, checks their size, and uploads them;
   - writes each asset's size and SHA-256 to its job's summary.
3. **[Founder]** On your Mac, on `main` at the same commit:

   ```sh
   YAPP_SIGN_IDENTITY="Developer ID Application: <your name> (<team id>)" \
   YAPP_UPDATE_SOURCE=https://<update host>/desktop/ \
   YAPP_UPDATE_KEY=<current public key> YAPP_UPDATE_NEXT_KEY=<next public key> \
       scripts/release-macos.sh
   ```

   A real release refuses to start without `YAPP_UPDATE_SOURCE` and `YAPP_UPDATE_KEY`, or
   without a team ID at the end of the identity. The app is built with that team ID
   (`YAPP_TEAM_ID`), so it installs only updates signed by your team, as
   `dev.yapp.desktop`. A dry run has no team: its app says "unsigned build" and doesn't
   update itself.

   It works through these steps:
   - refuses a tree with changes, prints the commit, and compares it with the commit the
     draft release (and so the Windows and Linux assets) was built from, when the draft
     exists (`gh release view`, metadata only);
   - builds `--profile dist` with the precompiled shaders (never a binary handed to it:
     `YAPP_RELEASE_BINARY` is for `--dry-run` only);
   - bundles `YAPP.app` (bundle id `dev.yapp.desktop`; the dev build is
     `dev.yapp.desktop.dev`), with `yapp-term`, `yapp-game` and `yapp-panel` beside the app's binary in
     `Contents/MacOS`,
     and refuses a `yapp-game` built for its trial;
   - **fails over the size budget**;
   - signs under the hardened runtime with `packaging/macos/YAPP.entitlements` (the
     microphone and the camera only) and a secure timestamp, then runs
     `codesign --verify --deep --strict`; the three beside the app are signed first, without entitlements;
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
6. **[Founder] Publish the updates**, once per platform, from the release's assets:
   - The macOS DMG.
   - The Windows zip (*to verify: whether the swap unpacks the zip as shipped*). 0.0.5 and
     before take only `YAPP.exe` out of it: whoever updates from those inside the app needs
     the installer once to share a terminal.
   - The Linux AppImage.

   Take the private key from your password manager straight into the script:

   ```sh
   <your password manager's read command> | \
     YAPP_UPDATE_SOURCE=https://<update host>/desktop/ YAPP_UPDATE_KEY=<current public key> \
     YAPP_UPDATE_UPLOAD=<user>@<update host>:/<path>/ \
       scripts/publish-update.sh stable macos-aarch64 target/release-macos/YAPP-<version>-macos-arm64.dmg
   ```

   Publish to `stable` and to `beta`. An app follows `stable` unless its own version is a
   pre-release one, so with `beta` alone nobody on 0.0.2 or 0.0.3 would see the update.

   The script does these steps:
   - It refuses a file that isn't this version's.
   - It signs the manifest with the key (a serial from the time it signs, live 7 days;
     `YAPP_UPDATE_DAYS` up to 14), and refuses a key the apps don't trust.
   - It checks the manifest with the app's own verifier.
   - It uploads **the download, then the signature, then the manifest**. An app checking
     mid-upload sees a pair that doesn't match, fetches again, and says "changed, retry
     later", never tampering.
   - It fetches all three back over HTTPS, as an app does (no redirects), compares them
     with what it signed, and verifies them again.

   `scripts/publish-update.sh --dry-run` signs and checks without the network, and prints
   the uploads and fetches. **Sign again before a manifest expires**, or apps report "the
   update information has expired" (a freeze, on purpose).

The **download page** the apps send people to when they can't update themselves is a
constant, `DOWNLOAD_PAGE` in `apps/desktop-gpui/src/updates.rs`: this repository's GitHub
releases page for now (*to decide: a site of our own*).

`scripts/release-macos.sh --dry-run` runs everything that needs no certificate and no
network: the build, the bundle, the size gate, an ad hoc signature under the same
hardened runtime and entitlements with `codesign --verify`, and the DMG. It prints the
notarizing, stapling and Gatekeeper commands instead of running them.
The build makes a small Swift library too (`scripts/speech-macos.sh`), for which it takes the macOS
26 SDK, Xcode 26 or later. The app opens it on macOS 26 and later, and `--check` refuses an app that's
linked with it, as that wouldn't start on macOS 11.
`packaging/check.sh` runs that dry run with a stand-in binary on every
`scripts/check.sh`, and checks that a too-big app is refused.

## Symbols (for crash reports, beta slice 8)

The shipped binaries carry no symbols. Each release keeps them, never as public
release assets:
- **macOS:** `target/release-macos/YAPP-<version>-macos-arm64.dSYM`, on the founder's
  Mac, beside the DMG. Back it up with the release (where: *to decide with slice 8*).
- **Windows:** `yapp_desktop.pdb`, the workflow artifact `symbols-<version>-windows-x86_64`.
- **Linux:** `yapp-desktop.dwp`, the artifact `symbols-<version>-linux-x86_64`.

Both artifacts are kept 90 days. Download them with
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

## Licences of what we use

Most licences ask that their text goes along with the program. `crates/licences` has them all,
packed to about 110 kB for each system. People read them in **Settings › About and updates ›
Licences**.

- `built-in.txt` is the list: each crate cargo builds into a program we release, for each system,
  and everything that isn't a crate. `texts/` has the crates' texts, each once. A script writes both:
  **run `scripts/licences.py` when `Cargo.lock` changes**, and commit what it writes.
- `by-hand.toml` is written by hand: fonts, icons, models, code from elsewhere, what's in WebRTC,
  the installer, and the texts of crates that bring none.
- `scripts/licences.py --check` runs in `scripts/check.sh` and in CI. It's red when the list isn't
  what's built in, when something has no text for its licence, when a font, sound, picture, model or
  script isn't named, when a crate has a stricter licence in it than it says, and when a program is
  released that the script doesn't know. `--count` says how often each licence occurs.
- The app shows its own in its settings. **The server and `yapp-agent` get a file beside them**:
  `scripts/licences.py --file server-linux > LICENCES.txt`, as `server-release.yml` does. `yapp-agent`
  is in no release yet: the one that adds it writes `agent-linux`, `agent-macos` and `agent-windows`
  in the same way, and the check is red until it does.
- **When a crate has no text**: look in its repository, at the commit in its `.cargo_vcs_info.json`.
  Put the text in `by-hand/`, and say in `by-hand.toml` where it's from. If there is none there
  either, take `standard-MIT.txt` or its like, and say so in `note`. Never write a copyright line
  nobody wrote.
- **What's under the LGPL** (FFmpeg, libfuse, KDE's blur protocol) has `steps` in `by-hand.toml`: how
  somebody builds YAPP with a changed one. They name commits and tags, so when one of these changes,
  go through its steps again. The check is red for one without steps.
- **When WebRTC, Rust, SQLite, the AppImage runtime or the WebView2 loader changes**, the check
  says so: look at the new one's licence first.

Only what ends up in a program is listed, not what helps to build it (build scripts, macros) or test
it. Libraries of the system a program is started on aren't in it either.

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
