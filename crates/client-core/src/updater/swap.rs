//! Swapping an update in (beta slice 3, step 5; ADR-0018 decision 5). The steps are
//! here; what they do to the disk and which tools they run are a [`System`], so tests
//! run every failure against a fake and never touch an installed app.
//!
//! - **macOS:** the download (a disk image) is unpacked beside the app as
//!   `.YAPP.app.new`, and `codesign --verify --strict` must pass on it before anything
//!   moves. Then the old bundle is renamed aside (`.YAPP.app.old`) and the new one
//!   renamed in: renames in one directory, so each is atomic. A translocated app (run
//!   from where Gatekeeper put a copy) or one in a folder this user can't write gets a
//!   download link instead: never a password prompt.
//! - **Windows:** the zip is unpacked beside the exe as `.YAPP.exe.new`; the running
//!   `YAPP.exe` is renamed aside (Windows allows that for a running exe) and the new
//!   one renamed in. Then each program that belongs beside it ([`BESIDE`]) the same way, if
//!   the zip has it; without one the app still works, so that failing undoes nothing.
//! - **Linux:** the download is the new AppImage: made executable, then renamed over
//!   the old one in one step (the running process keeps the old file open).
//!
//! If the new app can't be moved in, the old one is moved back. What's set aside is
//! removed on the next start ([`finish_previous`]), once the old app no longer runs.

use std::io;
use std::path::{Path, PathBuf};

use yapp_updater::Platform;

/// What kind of install the running app is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    /// `YAPP.app`, updated from a disk image.
    MacBundle,
    /// `YAPP.exe`, updated from a zip.
    WindowsExe,
    /// An AppImage (`$APPIMAGE`), updated by the new AppImage itself.
    LinuxAppImage,
}

/// What a new macOS bundle's code signature must satisfy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeRequirement {
    /// A release: signed by our Apple team, as our app. `codesign -R` with the
    /// designated requirement `anchor apple generic and identifier "dev.yapp.desktop"
    /// and certificate leaf[subject.OU] = "<team>"`.
    OurTeam(String),
    /// Dev and test builds only (built with `YAPP_UPDATER_DEV` set): any valid
    /// signature, checked strictly. An ad-hoc signature passes, so never in a release.
    AnyValidSignature,
    /// Built without a team ID: the app doesn't update itself on macOS (it offers the
    /// download page), since without our team nothing ties the new bundle to us.
    /// Settings › About and updates says "unsigned build".
    Unsigned,
}

/// The release app's bundle identifier (`packaging/macos/Info.plist`).
pub const BUNDLE_ID: &str = "dev.yapp.desktop";

/// The team ID this build was made with: `YAPP_TEAM_ID` at compile time, set by
/// `scripts/release-macos.sh` for signed releases. A malformed one fails the build.
const BUILD_TEAM_ID: Option<&str> = option_env!("YAPP_TEAM_ID");
const _: () = assert!(
    match BUILD_TEAM_ID {
        Some(t) => is_team_id(t),
        None => true,
    },
    "YAPP_TEAM_ID must be an Apple team ID: ten capital letters or digits"
);

/// Ten capital letters or digits, as Apple writes team IDs.
const fn is_team_id(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() != 10 {
        return false;
    }
    let mut i = 0;
    while i < b.len() {
        if !(b[i].is_ascii_uppercase() || b[i].is_ascii_digit()) {
            return false;
        }
        i += 1;
    }
    true
}

impl CodeRequirement {
    /// What this build requires: its team, if it was built with one; any valid
    /// signature in a dev build; else it doesn't update itself.
    pub fn of_this_build() -> CodeRequirement {
        match (
            BUILD_TEAM_ID.and_then(CodeRequirement::team),
            option_env!("YAPP_UPDATER_DEV"),
        ) {
            (Some(ours), _) => ours,
            (None, Some(_)) => CodeRequirement::AnyValidSignature,
            (None, None) => CodeRequirement::Unsigned,
        }
    }

    /// Our team `id`, if it is one (ten capital letters or digits).
    pub fn team(id: &str) -> Option<CodeRequirement> {
        is_team_id(id).then(|| CodeRequirement::OurTeam(id.to_owned()))
    }

    /// Whether this requires our team (a signed release), not just any signature.
    pub fn is_ours(&self) -> bool {
        matches!(self, CodeRequirement::OurTeam(_))
    }

    /// The designated requirement for `codesign -R`, if any.
    pub fn designated(&self) -> Option<String> {
        match self {
            CodeRequirement::OurTeam(team) => Some(format!(
                "anchor apple generic and identifier \"{BUNDLE_ID}\" and certificate leaf[subject.OU] = \"{team}\""
            )),
            CodeRequirement::AnyValidSignature | CodeRequirement::Unsigned => None,
        }
    }
}

/// The running app: its kind, where it is (the bundle, the exe, or the AppImage), and
/// (macOS) what an update's signature must satisfy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    kind: InstallKind,
    app: PathBuf,
    required: CodeRequirement,
}

impl Install {
    /// Requiring what this build requires ([`CodeRequirement::of_this_build`]).
    pub fn new(kind: InstallKind, app: PathBuf) -> Install {
        Install {
            kind,
            app,
            required: CodeRequirement::of_this_build(),
        }
    }

    /// The same install, requiring `required` of an update instead.
    pub fn requiring(self, required: CodeRequirement) -> Install {
        Install { required, ..self }
    }

    pub fn kind(&self) -> InstallKind {
        self.kind
    }

    pub fn app(&self) -> &Path {
        &self.app
    }

    fn dir(&self) -> &Path {
        self.app.parent().unwrap_or(Path::new("."))
    }

    /// `.<name>.<suffix>` beside the app: in the same directory, so renames between
    /// them are atomic.
    fn beside(&self, suffix: &str) -> PathBuf {
        let name = self
            .app
            .file_name()
            .map_or_else(|| "YAPP".into(), |n| n.to_string_lossy());
        self.dir().join(format!(".{name}.{suffix}"))
    }

    /// Where a new app is unpacked, then each spare name if a leftover there can't be
    /// removed.
    fn staged(&self) -> Vec<PathBuf> {
        self.spares("new")
    }

    /// Where the old app is moved, and its spare names.
    fn aside(&self) -> Vec<PathBuf> {
        self.spares("old")
    }

    /// The programs that come beside the app in the same download, by name, each as if it
    /// were an app of its own. In a macOS bundle and an AppImage they're inside.
    fn beside_it(&self) -> impl Iterator<Item = (&'static str, Install)> {
        let names = match self.kind {
            InstallKind::WindowsExe => BESIDE,
            InstallKind::MacBundle | InstallKind::LinuxAppImage => &[],
        };
        names.iter().map(|name| {
            let app = self.dir().join(name);
            let install = self.clone();
            (*name, Install { app, ..install })
        })
    }

    fn spares(&self, suffix: &str) -> Vec<PathBuf> {
        std::iter::once(self.beside(suffix))
            .chain((1..SPARE_NAMES).map(|n| self.beside(&format!("{suffix}-{n}"))))
            .collect()
    }
}

/// The install the app runs from, on `platform`, given its executable `exe` and (Linux)
/// the `APPIMAGE` it was started from. `None` when it isn't one that can update itself:
/// a build folder, or a Linux app not run from an AppImage.
pub fn install_of(platform: Platform, exe: &Path, appimage: Option<&Path>) -> Option<Install> {
    match platform {
        Platform::MacosAarch64 => exe
            .ancestors()
            .find(|p| p.extension().is_some_and(|e| e == "app"))
            .map(|app| Install::new(InstallKind::MacBundle, app.to_owned())),
        Platform::WindowsX86_64 => Some(Install::new(InstallKind::WindowsExe, exe.to_owned())),
        Platform::LinuxX86_64 => {
            appimage.map(|a| Install::new(InstallKind::LinuxAppImage, a.to_owned()))
        }
    }
}

impl Install {
    /// The install this process runs from ([`install_of`]).
    pub fn of_this_process() -> Option<Install> {
        let exe = std::env::current_exe().ok()?;
        let appimage = std::env::var_os("APPIMAGE").map(PathBuf::from);
        install_of(Platform::this()?, &exe, appimage.as_deref())
    }
}

/// Windows: the programs beside the app and in the zip, and nothing else is taken from it.
/// `yapp-term` shares a terminal. `yapp-game` is the window of web games. `yapp-panel` keeps a
/// panel going that someone made. An app updates itself with the list it was built with, so a
/// program has to be here one release before the one that first brings it.
const BESIDE: &[&str] = &["yapp-term.exe", "yapp-game.exe", "yapp-panel.exe"];

/// How many names a staged or set-aside app may take (`.YAPP.app.old`, then
/// `.YAPP.app.old-1` …), so one leftover that can't be removed doesn't block updates.
const SPARE_NAMES: usize = 10;

/// Why the app can't update itself in place: it offers the download page instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManualReason {
    /// macOS runs a translocated copy (the app wasn't moved out of Downloads): move it
    /// to Applications, or download it again.
    Translocated,
    /// The folder the app is in can't be written by this user.
    ReadOnly,
    /// The app isn't where it says (not run from an AppImage, say).
    NotInstalled,
    /// A macOS build without our team ID ("unsigned build"): see
    /// [`CodeRequirement::Unsigned`].
    UnsignedBuild,
    /// Leftovers from earlier updates that can't be removed fill every spare name.
    LeftoverInTheWay,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SwapError {
    #[error("this app can't update itself here")]
    Manual(ManualReason),
    /// An update is already in and the app runs from the one set aside: restart first.
    #[error("an update is waiting for a restart")]
    RestartPending,
    #[error("the update couldn't be unpacked: {0}")]
    Unpack(String),
    #[error("the update's code signature didn't check out: {0}")]
    BadSignature(String),
    /// The old app is where it was, and works.
    #[error("the update couldn't be moved in: {0}")]
    Io(String),
    /// The new app couldn't be moved in, and the old one couldn't be put back: it is at
    /// `old_app`. Never deleted; the app says where it is.
    #[error("the update failed, and the old app is at {}", old_app.display())]
    Stranded { old_app: PathBuf },
}

/// What a swap does to the disk, and the tools it runs.
pub trait System {
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    /// Remove a file or a directory with everything in it; nothing there is fine.
    fn remove(&self, path: &Path) -> io::Result<()>;
    fn exists(&self, path: &Path) -> bool;
    /// Whether the running app is at `path` now (after a swap, the one set aside). Such
    /// a path is never removed.
    fn is_running(&self, path: &Path) -> bool;
    /// Whether this user can create files in `dir`, without asking for a password.
    fn can_write(&self, dir: &Path) -> bool;
    /// macOS: whether `app` runs from a translocated copy.
    fn is_translocated(&self, app: &Path) -> bool;
    /// Put the new app from `download` at `into` (a bundle or an exe).
    fn unpack(&self, download: &Path, kind: InstallKind, into: &Path) -> Result<(), String>;
    /// Windows: put the program `name`, which comes beside the app, from `download` at `into`.
    fn unpack_beside(&self, download: &Path, name: &str, into: &Path) -> Result<(), String>;
    /// macOS: `codesign --verify --strict` on `bundle`, and `required`'s designated
    /// requirement if it has one.
    fn verify_signature(&self, bundle: &Path, required: &CodeRequirement) -> Result<(), String>;
    fn make_executable(&self, path: &Path) -> io::Result<()>;
}

/// One app's updates from start to restart: once an update is swapped in, the app runs
/// from the one set aside until it restarts, so nothing is swapped again; the app offers
/// "Restart to update".
#[derive(Debug)]
pub struct Installer {
    install: Install,
    swapped: bool,
}

impl Installer {
    pub fn new(install: Install) -> Installer {
        Installer {
            install,
            swapped: false,
        }
    }

    pub fn install(&self) -> &Install {
        &self.install
    }

    /// An update is in: the next start runs it.
    pub fn waiting_for_restart(&self) -> bool {
        self.swapped
    }

    /// [`swap`] once; after that, [`SwapError::RestartPending`] (and `download` removed).
    pub fn swap(&mut self, sys: &dyn System, download: &Path) -> Result<(), SwapError> {
        if self.swapped {
            let _ = sys.remove(download);
            return Err(SwapError::RestartPending);
        }
        swap(sys, &self.install, download)?;
        self.swapped = true;
        Ok(())
    }
}

/// Swap the update at `download` in for `install`. On success the new app is in place
/// and starts on the next launch ("Restart to update"); on any failure the old app is
/// where it was (or, if even that failed, [`SwapError::Stranded`] says where), and
/// nothing half-made is left. The download is removed, unless it became the app.
pub fn swap(sys: &dyn System, install: &Install, download: &Path) -> Result<(), SwapError> {
    let result = can_swap(sys, install).and_then(|()| match install.kind {
        InstallKind::LinuxAppImage => swap_appimage(sys, install, download),
        InstallKind::MacBundle | InstallKind::WindowsExe => swap_aside(sys, install, download),
    });
    if result.is_ok() {
        for (name, program) in install.beside_it() {
            if let Err(e) = swap_beside(sys, name, &program, download) {
                tracing::warn!("the update is in, but without its {name}: {e}");
            }
        }
    }
    // A fresh download is fetched for the next try; this one is done with, unless it
    // became the app (an AppImage).
    let became_the_app = install.kind == InstallKind::LinuxAppImage && result.is_ok();
    if !became_the_app {
        let _ = sys.remove(download);
    }
    result
}

/// Whether `install` can update itself here; asked before downloading, so an app that
/// can't gets the download link without fetching anything.
pub fn can_swap(sys: &dyn System, install: &Install) -> Result<(), SwapError> {
    let manual = |reason| Err(SwapError::Manual(reason));
    if install.kind == InstallKind::MacBundle {
        if install.required == CodeRequirement::Unsigned {
            return manual(ManualReason::UnsignedBuild);
        }
        if sys.is_translocated(&install.app) {
            return manual(ManualReason::Translocated);
        }
    }
    if install.kind != InstallKind::LinuxAppImage
        && install.aside().iter().any(|p| sys.is_running(p))
    {
        return Err(SwapError::RestartPending);
    }
    if !sys.can_write(install.dir()) {
        return manual(ManualReason::ReadOnly);
    }
    if !sys.exists(&install.app) {
        return manual(ManualReason::NotInstalled);
    }
    Ok(())
}

/// The first of `names` that is free, removing a leftover there if it can (never the
/// running app).
fn free_name(sys: &dyn System, names: Vec<PathBuf>) -> Result<PathBuf, SwapError> {
    names
        .into_iter()
        .find(|p| !sys.exists(p) || (!sys.is_running(p) && sys.remove(p).is_ok() && !sys.exists(p)))
        .ok_or(SwapError::Manual(ManualReason::LeftoverInTheWay))
}

/// The AppImage is the download: one rename over the old one.
fn swap_appimage(sys: &dyn System, install: &Install, download: &Path) -> Result<(), SwapError> {
    let io = |e: io::Error| SwapError::Io(e.to_string());
    sys.make_executable(download).map_err(io)?;
    sys.rename(download, &install.app).map_err(io)
}

/// Unpack beside the app, check it, move the old one aside, move the new one in.
fn swap_aside(sys: &dyn System, install: &Install, download: &Path) -> Result<(), SwapError> {
    // Past leftovers from an earlier try that didn't finish.
    let staged = free_name(sys, install.staged())?;
    let aside = free_name(sys, install.aside())?;
    if let Err(e) = sys.unpack(download, install.kind, &staged) {
        let _ = sys.remove(&staged);
        return Err(SwapError::Unpack(e));
    }
    if install.kind == InstallKind::MacBundle
        && let Err(e) = sys.verify_signature(&staged, &install.required)
    {
        let _ = sys.remove(&staged);
        return Err(SwapError::BadSignature(e));
    }
    move_in(sys, install, &staged, aside)
}

/// The same for the program `name` beside the app, which an older version may not have
/// brought.
fn swap_beside(
    sys: &dyn System,
    name: &str,
    program: &Install,
    download: &Path,
) -> Result<(), SwapError> {
    let staged = free_name(sys, program.staged())?;
    let aside = free_name(sys, program.aside())?;
    if let Err(e) = sys.unpack_beside(download, name, &staged) {
        let _ = sys.remove(&staged);
        return Err(SwapError::Unpack(e));
    }
    if sys.exists(&program.app) {
        return move_in(sys, program, &staged, aside);
    }
    sys.rename(&staged, &program.app).map_err(|e| {
        let _ = sys.remove(&staged);
        SwapError::Io(e.to_string())
    })
}

/// Move the old one to `aside` and the new one in from `staged`, or leave it as it was.
fn move_in(
    sys: &dyn System,
    install: &Install,
    staged: &Path,
    aside: PathBuf,
) -> Result<(), SwapError> {
    if let Err(e) = sys.rename(&install.app, &aside) {
        let _ = sys.remove(staged);
        return Err(SwapError::Io(e.to_string()));
    }
    if let Err(e) = sys.rename(staged, &install.app) {
        let _ = sys.remove(staged);
        return match sys.rename(&aside, &install.app) {
            Ok(()) => Err(SwapError::Io(e.to_string())),
            Err(_) => Err(SwapError::Stranded { old_app: aside }),
        };
    }
    Ok(())
}

/// On start: remove what the last swap set aside and any half-made leftovers, now that
/// the old app isn't running (never the running app). What can't be removed is stepped
/// around by the next swap.
pub fn finish_previous(sys: &dyn System, install: &Install) {
    if install.kind == InstallKind::LinuxAppImage {
        return;
    }
    for app in std::iter::once(install.clone()).chain(install.beside_it().map(|(_, app)| app)) {
        // Without the app itself, one set aside is all there is.
        if !sys.exists(&app.app) {
            continue;
        }
        for leftover in app.aside().into_iter().chain(app.staged()) {
            if sys.exists(&leftover) && !sys.is_running(&leftover) {
                let _ = sys.remove(&leftover);
            }
        }
    }
}

/// The real disk and tools. Run only by the app itself, on its own install.
#[derive(Debug, Default)]
pub struct RealSystem {
    /// Unix only: Windows won't remove a running exe, so it needs no record of it
    /// (`is_running`).
    #[cfg(unix)]
    running: Option<Running>,
}

/// The running app's executable as it was at start: where it sits in the app, and which
/// file it is, so it's recognised after a swap moves it.
#[cfg(unix)]
#[derive(Debug)]
struct Running {
    within_app: PathBuf,
    file: (u64, u64),
}

impl RealSystem {
    /// For the app running from `install`: made at start, before any swap.
    pub fn for_this_process(install: &Install) -> RealSystem {
        match std::env::current_exe() {
            Ok(exe) => RealSystem::started_from(install, &exe),
            Err(_) => RealSystem::default(),
        }
    }

    /// As if the running app's executable were `exe`, inside `install`'s app (or the app
    /// itself, for an exe or an AppImage).
    #[cfg(unix)]
    pub fn started_from(install: &Install, exe: &Path) -> RealSystem {
        use std::os::unix::fs::MetadataExt as _;
        let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
        let (exe, app) = (canonical(exe), canonical(&install.app));
        let Ok(within_app) = exe.strip_prefix(&app).map(Path::to_owned) else {
            return RealSystem::default();
        };
        let Ok(meta) = std::fs::metadata(&exe) else {
            return RealSystem::default();
        };
        RealSystem {
            running: Some(Running {
                within_app,
                file: (meta.dev(), meta.ino()),
            }),
        }
    }

    /// Windows keeps no record of the running exe (see `RealSystem`).
    #[cfg(not(unix))]
    pub fn started_from(_install: &Install, _exe: &Path) -> RealSystem {
        RealSystem::default()
    }
}

impl System for RealSystem {
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        let result = match std::fs::symlink_metadata(path) {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
            Ok(_) => std::fs::remove_file(path),
            Err(e) => Err(e),
        };
        match result {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    fn exists(&self, path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok()
    }

    #[cfg(unix)]
    fn is_running(&self, path: &Path) -> bool {
        use std::os::unix::fs::MetadataExt as _;
        self.running.as_ref().is_some_and(|r| {
            std::fs::metadata(path.join(&r.within_app)).is_ok_and(|m| (m.dev(), m.ino()) == r.file)
        })
    }

    /// Windows won't remove a running exe (the remove fails and the swap steps around
    /// it), so no file identity is needed there.
    #[cfg(not(unix))]
    fn is_running(&self, _path: &Path) -> bool {
        false
    }

    fn can_write(&self, dir: &Path) -> bool {
        let probe = dir.join(format!(".yapp-write-probe-{}", std::process::id()));
        let ok = std::fs::File::create(&probe).is_ok();
        let _ = std::fs::remove_file(&probe);
        ok
    }

    fn is_translocated(&self, app: &Path) -> bool {
        // App Translocation runs a quarantined app from a randomized read-only path
        // under `/private/var/folders/.../AppTranslocation/` (*to verify on macOS 26;
        // `SecTranslocateIsTranslocatedURL` is the API, not public*).
        app.components()
            .any(|c| c.as_os_str() == "AppTranslocation")
    }

    fn unpack(&self, download: &Path, kind: InstallKind, into: &Path) -> Result<(), String> {
        match kind {
            InstallKind::MacBundle => unpack_dmg(download, into),
            InstallKind::WindowsExe => unpack_zip(download, "YAPP.exe", into),
            InstallKind::LinuxAppImage => Err("an AppImage isn't unpacked".into()),
        }
    }

    fn unpack_beside(&self, download: &Path, name: &str, into: &Path) -> Result<(), String> {
        unpack_zip(download, name, into)
    }

    fn verify_signature(&self, bundle: &Path, required: &CodeRequirement) -> Result<(), String> {
        let mut cmd = std::process::Command::new("/usr/bin/codesign");
        cmd.args(["--verify", "--strict", "--deep"]);
        if let Some(requirement) = required.designated() {
            // Signed by our Developer ID, not just by someone.
            cmd.arg(format!("-R={requirement}"));
        }
        run(cmd.arg(bundle))
    }

    #[cfg(unix)]
    fn make_executable(&self, path: &Path) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
    }

    #[cfg(not(unix))]
    fn make_executable(&self, _path: &Path) -> io::Result<()> {
        Ok(())
    }
}

/// Run `cmd`; its stderr is the error.
fn run(cmd: &mut std::process::Command) -> Result<(), String> {
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// Mount the disk image read-only and out of sight, copy `YAPP.app` out of it with
/// `ditto` (which keeps the signature and extended attributes), and detach it.
fn unpack_dmg(dmg: &Path, into: &Path) -> Result<(), String> {
    let mount = into.with_extension("mount");
    std::fs::create_dir_all(&mount).map_err(|e| e.to_string())?;
    let copied = run(std::process::Command::new("/usr/bin/hdiutil")
        .args([
            "attach",
            "-nobrowse",
            "-readonly",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(&mount)
        .arg(dmg))
    .and_then(|()| {
        let copied = run(std::process::Command::new("/usr/bin/ditto")
            .arg(mount.join("YAPP.app"))
            .arg(into));
        let _ = run(std::process::Command::new("/usr/bin/hdiutil")
            .args(["detach", "-quiet"])
            .arg(&mount));
        copied
    });
    let _ = std::fs::remove_dir(&mount);
    copied
}

/// Extract the file `name` from the zip with Windows' own `tar` (bsdtar, in Windows 10 1803
/// and later; *to verify on the beta's Windows versions*).
fn unpack_zip(zip: &Path, name: &str, into: &Path) -> Result<(), String> {
    let dir = into.with_extension("unzip");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let result = run(std::process::Command::new("tar")
        .arg("-xf")
        .arg(zip)
        .arg("-C")
        .arg(&dir)
        .arg(name))
    .and_then(|()| std::fs::rename(dir.join(name), into).map_err(|e| e.to_string()));
    let _ = std::fs::remove_dir_all(&dir);
    result
}
