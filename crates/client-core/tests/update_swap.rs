//! Swapping in an update (beta slice 3, step 5; ADR-0018 decision 5), against a fake
//! system: no app on this computer is touched. Every failure leaves the old app where it
//! was and working, and nothing half-made behind; an app that can't be updated in place
//! (translocated, read-only, not run from an AppImage) gets a download link instead,
//! never a password prompt.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use yapp_client_core::updater::swap::{
    CodeRequirement, Install, InstallKind, Installer, ManualReason, RealSystem, SwapError, System,
    can_swap, finish_previous, swap,
};

/// A file system in memory: each path holds a label ("old", "new"); a directory's
/// contents are the paths under it. Failures are injected per operation.
#[derive(Default)]
struct Fake {
    files: RefCell<BTreeMap<PathBuf, &'static str>>,
    log: RefCell<Vec<String>>,
    read_only: bool,
    translocated: bool,
    signature: Option<String>,
    unpack_fails: bool,
    /// The programs the zip has besides `YAPP.exe`: `yapp-term.exe` since 0.0.5.
    brings: &'static [&'static str],
    /// Renames that fail: (from, to).
    failing_renames: Vec<(PathBuf, PathBuf)>,
    /// Paths that can't be removed (say, a file another program holds open).
    stuck: Vec<PathBuf>,
    /// Where the running app is now (after a swap, the one set aside).
    running: Option<PathBuf>,
}

impl Fake {
    fn with(files: &[(&str, &'static str)]) -> Fake {
        let f = Fake::default();
        for (p, label) in files {
            f.files.borrow_mut().insert(PathBuf::from(p), label);
        }
        f
    }

    fn at(&self, p: &str) -> Option<&'static str> {
        self.files.borrow().get(Path::new(p)).copied()
    }

    fn paths(&self) -> Vec<String> {
        self.files.borrow().keys().map(|p| shown(p)).collect()
    }

    fn stuck(mut self, path: &str) -> Fake {
        self.stuck.push(PathBuf::from(path));
        self
    }

    fn running_at(mut self, path: &str) -> Fake {
        self.running = Some(PathBuf::from(path));
        self
    }

    fn fail_rename(mut self, from: &str, to: &str) -> Fake {
        self.failing_renames
            .push((PathBuf::from(from), PathBuf::from(to)));
        self
    }
}

/// A path as the log shows it: with `/` on every system, so one expected line serves
/// Windows too (where `Path::join` puts a `\` before the joined part).
fn shown(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

impl System for Fake {
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.log
            .borrow_mut()
            .push(format!("rename {} {}", shown(from), shown(to)));
        if self
            .failing_renames
            .iter()
            .any(|(f, t)| f == from && t == to)
        {
            return Err(io::Error::other("injected"));
        }
        let mut files = self.files.borrow_mut();
        let label = files
            .remove(from)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        files.insert(to.to_owned(), label);
        Ok(())
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        self.log
            .borrow_mut()
            .push(format!("remove {}", shown(path)));
        if self.stuck.iter().any(|s| s == path) {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        self.files.borrow_mut().remove(path);
        Ok(())
    }

    fn is_running(&self, path: &Path) -> bool {
        self.running.as_deref() == Some(path)
    }

    fn exists(&self, path: &Path) -> bool {
        self.files.borrow().contains_key(path)
    }

    fn can_write(&self, _dir: &Path) -> bool {
        !self.read_only
    }

    fn is_translocated(&self, _app: &Path) -> bool {
        self.translocated
    }

    fn unpack(&self, download: &Path, kind: InstallKind, into: &Path) -> Result<(), String> {
        self.log.borrow_mut().push(format!(
            "unpack {} {kind:?} {}",
            shown(download),
            shown(into)
        ));
        if self.unpack_fails {
            return Err("not a disk image".into());
        }
        self.files.borrow_mut().insert(into.to_owned(), "new");
        Ok(())
    }

    fn unpack_beside(&self, _download: &Path, name: &str, into: &Path) -> Result<(), String> {
        if !self.brings.contains(&name) {
            return Err("not found in the archive".into());
        }
        self.files.borrow_mut().insert(into.to_owned(), "new");
        Ok(())
    }

    fn verify_signature(&self, bundle: &Path, required: &CodeRequirement) -> Result<(), String> {
        self.log.borrow_mut().push(format!(
            "codesign {} {}",
            shown(bundle),
            required
                .designated()
                .unwrap_or_else(|| "strict-only".into())
        ));
        self.signature.clone().map_or(Ok(()), Err)
    }

    fn make_executable(&self, path: &Path) -> io::Result<()> {
        self.log.borrow_mut().push(format!("chmod {}", shown(path)));
        Ok(())
    }
}

const APP: &str = "/Applications/YAPP.app";
const ASIDE: &str = "/Applications/.YAPP.app.old";
const TEAM: &str = "ABCDE12345";
const DMG: &str = "/Applications/update-1.4.0.download";

/// A dev/test build's requirement, so the swap's steps can be checked without a team.
fn mac() -> Install {
    Install::new(InstallKind::MacBundle, PathBuf::from(APP))
        .requiring(CodeRequirement::AnyValidSignature)
}

fn mac_fake() -> Fake {
    Fake::with(&[(APP, "old"), (DMG, "dmg")])
}

#[test]
fn a_good_bundle_is_swapped_in_and_the_old_one_removed_on_next_start() {
    let f = mac_fake();
    swap(&f, &mac(), Path::new(DMG)).unwrap();
    assert_eq!(f.at(APP), Some("new"));
    assert_eq!(
        f.at("/Applications/.YAPP.app.old"),
        Some("old"),
        "kept until restart"
    );
    assert_eq!(f.at(DMG), None, "the download is cleaned up");
    let log = f.log.borrow().clone();
    let signed = log.iter().position(|l| l.starts_with("codesign")).unwrap();
    let moved = log
        .iter()
        .position(|l| l.starts_with("rename /Applications/YAPP.app"))
        .unwrap();
    assert!(signed < moved, "codesign before anything is moved: {log:?}");

    finish_previous(&f, &mac());
    assert_eq!(f.paths(), [APP], "only the new app is left");
}

#[test]
fn a_translocated_app_asks_to_be_moved() {
    let f = Fake {
        translocated: true,
        ..mac_fake()
    };
    assert_eq!(
        swap(&f, &mac(), Path::new(DMG)),
        Err(SwapError::Manual(ManualReason::Translocated))
    );
    assert_eq!(f.at(APP), Some("old"));
    assert!(f.log.borrow().iter().all(|l| !l.starts_with("rename")));
}

#[test]
fn an_unwritable_install_offers_a_download_link() {
    for install in [
        mac(),
        Install::new(InstallKind::WindowsExe, PathBuf::from("C:/YAPP/YAPP.exe")),
        Install::new(
            InstallKind::LinuxAppImage,
            PathBuf::from("/opt/YAPP.AppImage"),
        ),
    ] {
        let f = Fake {
            read_only: true,
            ..mac_fake()
        };
        assert_eq!(
            swap(&f, &install, Path::new(DMG)),
            Err(SwapError::Manual(ManualReason::ReadOnly)),
            "{install:?}"
        );
        assert_eq!(
            *f.log.borrow(),
            vec![format!("remove {DMG}")],
            "nothing tried; the download isn't kept"
        );
        let f = Fake {
            read_only: true,
            ..mac_fake()
        };
        assert_eq!(
            can_swap(&f, &install),
            Err(SwapError::Manual(ManualReason::ReadOnly)),
            "known before downloading"
        );
    }
}

#[test]
fn a_bundle_that_fails_codesign_is_not_swapped() {
    let f = Fake {
        signature: Some("a sealed resource is missing or invalid".into()),
        ..mac_fake()
    };
    let r = swap(&f, &mac(), Path::new(DMG));
    assert!(matches!(r, Err(SwapError::BadSignature(_))), "{r:?}");
    assert_eq!(f.paths(), [APP], "the old app, and nothing half-made");
    assert_eq!(f.at(APP), Some("old"));
}

#[test]
fn a_download_that_wont_unpack_is_not_swapped() {
    let f = Fake {
        unpack_fails: true,
        ..mac_fake()
    };
    assert!(matches!(
        swap(&f, &mac(), Path::new(DMG)),
        Err(SwapError::Unpack(_))
    ));
    assert_eq!(f.paths(), [APP]);
}

#[test]
fn a_failed_swap_leaves_the_old_app_working() {
    // Moving the old app aside fails: nothing changed.
    let f = mac_fake().fail_rename(APP, "/Applications/.YAPP.app.old");
    assert!(matches!(
        swap(&f, &mac(), Path::new(DMG)),
        Err(SwapError::Io(_))
    ));
    assert_eq!(f.paths(), [APP]);
    assert_eq!(f.at(APP), Some("old"));

    // Moving the new one in fails: the old one goes back.
    let f = mac_fake().fail_rename("/Applications/.YAPP.app.new", APP);
    assert!(matches!(
        swap(&f, &mac(), Path::new(DMG)),
        Err(SwapError::Io(_))
    ));
    assert_eq!(f.paths(), [APP]);
    assert_eq!(f.at(APP), Some("old"), "put back");
}

#[test]
fn if_even_putting_it_back_fails_the_app_says_where_the_old_one_is() {
    let f = mac_fake()
        .fail_rename("/Applications/.YAPP.app.new", APP)
        .fail_rename("/Applications/.YAPP.app.old", APP);
    assert_eq!(
        swap(&f, &mac(), Path::new(DMG)),
        Err(SwapError::Stranded {
            old_app: PathBuf::from("/Applications/.YAPP.app.old")
        })
    );
    assert_eq!(
        f.at("/Applications/.YAPP.app.old"),
        Some("old"),
        "not deleted"
    );
}

#[test]
fn a_leftover_from_an_earlier_try_is_cleared_first() {
    let f = Fake::with(&[
        (APP, "old"),
        (DMG, "dmg"),
        ("/Applications/.YAPP.app.new", "stale"),
        ("/Applications/.YAPP.app.old", "older"),
    ]);
    swap(&f, &mac(), Path::new(DMG)).unwrap();
    assert_eq!(f.at(APP), Some("new"));
    assert_eq!(f.at("/Applications/.YAPP.app.old"), Some("old"));
}

const EXE: &str = "C:/YAPP/YAPP.exe";
const ZIP: &str = "C:/YAPP/update-1.4.0.download";

fn windows() -> Install {
    Install::new(InstallKind::WindowsExe, PathBuf::from(EXE))
}

#[test]
fn on_windows_the_running_exe_is_renamed_aside_then_replaced() {
    let f = Fake::with(&[(EXE, "old"), (ZIP, "zip")]);
    swap(&f, &windows(), Path::new(ZIP)).unwrap();
    assert_eq!(f.at(EXE), Some("new"));
    assert_eq!(
        f.at("C:/YAPP/.YAPP.exe.old"),
        Some("old"),
        "still running: kept"
    );
    assert!(f.log.borrow().iter().all(|l| !l.starts_with("codesign")));
    finish_previous(&f, &windows());
    assert_eq!(f.paths(), [EXE]);

    let f = Fake::with(&[(EXE, "old"), (ZIP, "zip")]).fail_rename("C:/YAPP/.YAPP.exe.new", EXE);
    assert!(swap(&f, &windows(), Path::new(ZIP)).is_err());
    assert_eq!(f.paths(), [EXE]);
    assert_eq!(f.at(EXE), Some("old"));
}

const HELPER: &str = "C:/YAPP/yapp-term.exe";
const HELPER_ASIDE: &str = "C:/YAPP/.yapp-term.exe.old";

#[test]
fn on_windows_yapp_term_comes_along() {
    // The version before had none, or it has the older one, which may be running.
    for before in [None, Some((HELPER, "old"))] {
        let files = [Some((EXE, "old")), Some((ZIP, "zip")), before];
        let files: Vec<_> = files.into_iter().flatten().collect();
        let f = Fake {
            brings: &["yapp-term.exe"],
            ..Fake::with(&files)
        };
        swap(&f, &windows(), Path::new(ZIP)).unwrap();
        assert_eq!([f.at(EXE), f.at(HELPER)], [Some("new"); 2]);
        assert_eq!(f.at(HELPER_ASIDE), before.map(|(_, label)| label));
        assert_eq!(f.at(ZIP), None);
        finish_previous(&f, &windows());
        assert_eq!(f.paths(), [EXE, HELPER]);
    }
}

#[test]
fn an_update_without_yapp_term_is_in_all_the_same_and_leaves_the_old_one() {
    let files = [(EXE, "old"), (HELPER, "old"), (ZIP, "zip")];
    let staged = "C:/YAPP/.yapp-term.exe.new";
    let without = Fake::with(&files);
    let stays_out = Fake {
        brings: &["yapp-term.exe"],
        ..Fake::with(&files).fail_rename(staged, HELPER)
    };
    let in_the_way = Fake {
        brings: &["yapp-term.exe"],
        ..Fake::with(&files).fail_rename(HELPER, HELPER_ASIDE)
    };
    for f in [without, stays_out, in_the_way] {
        swap(&f, &windows(), Path::new(ZIP)).unwrap();
        assert_eq!([f.at(EXE), f.at(HELPER)], [Some("new"), Some("old")]);
        finish_previous(&f, &windows());
        assert_eq!(f.paths(), [EXE, HELPER]);
    }
    // An app that didn't get in brings nothing else either.
    let f = Fake {
        brings: &["yapp-term.exe"],
        ..Fake::with(&files).fail_rename("C:/YAPP/.YAPP.exe.new", EXE)
    };
    assert!(swap(&f, &windows(), Path::new(ZIP)).is_err());
    assert_eq!([f.at(EXE), f.at(HELPER)], [Some("old"); 2]);
}

const GAME: &str = "C:/YAPP/yapp-game.exe";
const PANEL: &str = "C:/YAPP/yapp-panel.exe";

/// Whichever of them the zip has, and whichever were here: those it has come along, and
/// those it hasn't stay as they were.
#[test]
fn on_windows_each_program_beside_the_app_comes_along_by_itself() {
    let brings: [&'static [&'static str]; 6] = [
        &[],
        &["yapp-term.exe"],
        &["yapp-game.exe"],
        &["yapp-term.exe", "yapp-game.exe"],
        &["yapp-panel.exe"],
        &["yapp-term.exe", "yapp-game.exe", "yapp-panel.exe"],
    ];
    for brings in brings {
        let befores: [&[&str]; 5] = [
            &[],
            &[HELPER],
            &[GAME],
            &[HELPER, GAME],
            &[HELPER, GAME, PANEL],
        ];
        for before in befores {
            let mut files = vec![(EXE, "old"), (ZIP, "zip")];
            files.extend(before.iter().map(|path| (*path, "old")));
            let f = Fake {
                brings,
                ..Fake::with(&files)
            };
            swap(&f, &windows(), Path::new(ZIP)).unwrap();
            assert_eq!(f.at(EXE), Some("new"));
            let programs = [
                (HELPER, "yapp-term.exe"),
                (GAME, "yapp-game.exe"),
                (PANEL, "yapp-panel.exe"),
            ];
            for (path, name) in programs {
                let now = match (brings.contains(&name), before.contains(&path)) {
                    (true, _) => Some("new"),
                    (false, true) => Some("old"),
                    (false, false) => None,
                };
                assert_eq!(f.at(path), now, "{name}: {brings:?} over {before:?}");
            }
            finish_previous(&f, &windows());
            assert!(
                f.paths().iter().all(|p| !p.contains("/.")),
                "{:?}",
                f.paths()
            );
        }
    }
}

/// A program that's in the zip and isn't one of ours is left there.
#[test]
fn an_update_brings_no_program_with_another_name() {
    let f = Fake {
        brings: &["other.exe", "YAPP-game.exe", "../yapp-game.exe"],
        ..Fake::with(&[(EXE, "old"), (ZIP, "zip")])
    };
    swap(&f, &windows(), Path::new(ZIP)).unwrap();
    finish_previous(&f, &windows());
    assert_eq!(f.paths(), [EXE]);
}

const APPIMAGE: &str = "/home/ada/Apps/YAPP.AppImage";
const DOWNLOAD: &str = "/home/ada/Apps/update-1.4.0.download";

fn linux() -> Install {
    Install::new(InstallKind::LinuxAppImage, PathBuf::from(APPIMAGE))
}

#[test]
fn on_linux_an_appimage_is_replaced_in_one_rename() {
    let f = Fake::with(&[(APPIMAGE, "old"), (DOWNLOAD, "new")]);
    swap(&f, &linux(), Path::new(DOWNLOAD)).unwrap();
    assert_eq!(f.paths(), [APPIMAGE]);
    assert_eq!(f.at(APPIMAGE), Some("new"));
    let log = f.log.borrow().clone();
    assert_eq!(
        log,
        [
            format!("chmod {DOWNLOAD}"),
            format!("rename {DOWNLOAD} {APPIMAGE}")
        ]
    );

    let f = Fake::with(&[(APPIMAGE, "old"), (DOWNLOAD, "new")]).fail_rename(DOWNLOAD, APPIMAGE);
    assert!(swap(&f, &linux(), Path::new(DOWNLOAD)).is_err());
    assert_eq!(f.at(APPIMAGE), Some("old"));
    assert_eq!(f.paths(), [APPIMAGE], "the download is removed");
}

#[test]
fn an_app_not_where_it_says_offers_a_download_link() {
    // Run from somewhere other than an installed app (a Linux binary from the tar.gz,
    // say): nothing to swap.
    let f = Fake::with(&[(DOWNLOAD, "new")]);
    assert_eq!(
        swap(&f, &linux(), Path::new(DOWNLOAD)),
        Err(SwapError::Manual(ManualReason::NotInstalled))
    );
}

// The real system, only on files in a temporary folder made here: never an installed app.

#[test]
fn the_real_system_renames_and_removes_in_a_temp_folder() {
    let dir = tempfile::tempdir().unwrap();
    let sys = RealSystem::default();
    let bundle = dir.path().join(".YAPP.app.old");
    std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
    std::fs::write(bundle.join("Contents/MacOS/yapp"), b"old").unwrap();
    assert!(sys.exists(&bundle));
    sys.remove(&bundle).unwrap();
    assert!(!sys.exists(&bundle), "a bundle goes with everything in it");
    sys.remove(&bundle).unwrap();
    assert!(sys.can_write(dir.path()));
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        0,
        "no probe left"
    );
}

#[test]
fn translocation_is_recognised_by_its_path() {
    let sys = RealSystem::default();
    assert!(sys.is_translocated(Path::new(
        "/private/var/folders/xy/abc/T/AppTranslocation/0A1B/d/YAPP.app"
    )));
    assert!(!sys.is_translocated(Path::new("/Applications/YAPP.app")));
}

#[cfg(unix)]
#[test]
fn the_real_system_sees_a_folder_it_cant_write() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let locked = dir.path().join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    let writable = RealSystem::default().can_write(&locked);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!writable);
}

#[cfg(unix)]
#[test]
fn an_appimage_in_a_temp_folder_is_swapped_for_real() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("YAPP.AppImage");
    let download = dir.path().join("update-1.4.0.download");
    std::fs::write(&app, b"old").unwrap();
    std::fs::write(&download, b"new").unwrap();
    let install = Install::new(InstallKind::LinuxAppImage, app.clone());
    swap(&RealSystem::default(), &install, &download).unwrap();
    assert_eq!(std::fs::read(&app).unwrap(), b"new");
    let mode = std::fs::metadata(&app).unwrap().permissions().mode();
    assert_eq!(mode & 0o111, 0o111, "executable");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn a_build_with_our_team_id_requires_it_and_our_bundle_id_of_the_new_bundle() {
    let install = mac().requiring(CodeRequirement::team(TEAM).unwrap());
    let f = mac_fake();
    swap(&f, &install, Path::new(DMG)).unwrap();
    let wanted = format!(
        "codesign /Applications/.YAPP.app.new anchor apple generic and identifier \"dev.yapp.desktop\" and certificate leaf[subject.OU] = \"{TEAM}\""
    );
    assert!(f.log.borrow().contains(&wanted), "{:?}", f.log.borrow());

    // A bundle signed by someone else fails that requirement: not swapped.
    let f = Fake {
        signature: Some("code failed to satisfy specified code requirement(s)".into()),
        ..mac_fake()
    };
    assert!(matches!(
        swap(&f, &install, Path::new(DMG)),
        Err(SwapError::BadSignature(_))
    ));
    assert_eq!(f.at(APP), Some("old"));
}

#[test]
fn a_build_without_a_team_id_does_not_update_itself_and_says_it_is_unsigned() {
    let install = mac().requiring(CodeRequirement::Unsigned);
    let f = mac_fake();
    assert_eq!(
        swap(&f, &install, Path::new(DMG)),
        Err(SwapError::Manual(ManualReason::UnsignedBuild))
    );
    assert_eq!(f.at(APP), Some("old"));
    assert!(
        !f.log.borrow().iter().any(|l| l.starts_with("unpack")),
        "nothing unpacked: {:?}",
        f.log.borrow()
    );
    assert_eq!(f.at(DMG), None, "the download isn't kept");
    assert!(!CodeRequirement::Unsigned.is_ours());
    assert!(!CodeRequirement::AnyValidSignature.is_ours());
    assert!(CodeRequirement::team(TEAM).unwrap().is_ours());
}

#[test]
fn only_a_dev_build_accepts_any_valid_signature() {
    // This test binary was built without YAPP_TEAM_ID or YAPP_UPDATER_DEV.
    assert_eq!(CodeRequirement::of_this_build(), CodeRequirement::Unsigned);
}

#[test]
fn a_team_id_is_ten_capitals_or_digits() {
    for bad in [
        "",
        "abcde12345",
        "ABCDE1234",
        "ABCDE123456",
        "ABCDE\"1234",
        "ABCDE 1234",
    ] {
        assert!(CodeRequirement::team(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn a_second_update_before_a_restart_waits_for_the_restart() {
    let f = mac_fake();
    let mut installer = Installer::new(mac());
    assert!(!installer.waiting_for_restart());
    installer.swap(&f, Path::new(DMG)).unwrap();
    assert!(installer.waiting_for_restart());

    // The running app is now the one set aside; a newer update doesn't touch it.
    let newer = "/Applications/update-1.5.0.download";
    f.files.borrow_mut().insert(PathBuf::from(newer), "dmg");
    let before = f.log.borrow().len();
    assert_eq!(
        installer.swap(&f, Path::new(newer)),
        Err(SwapError::RestartPending)
    );
    assert_eq!(f.at(ASIDE), Some("old"));
    assert_eq!(f.at(APP), Some("new"));
    let after: Vec<String> = f.log.borrow()[before..].to_vec();
    assert_eq!(
        after,
        vec![format!("remove {newer}")],
        "only the download goes"
    );
}

#[test]
fn an_aside_that_is_the_running_app_is_never_removed() {
    // A swap happened (in another `Installer`, say); the old app still runs from aside.
    let f = Fake::with(&[(APP, "new"), (ASIDE, "old"), (DMG, "dmg")]).running_at(ASIDE);
    assert_eq!(
        swap(&f, &mac(), Path::new(DMG)),
        Err(SwapError::RestartPending)
    );
    finish_previous(&f, &mac());
    assert_eq!(f.at(ASIDE), Some("old"));
    assert!(
        !f.log.borrow().contains(&format!("remove {ASIDE}")),
        "{:?}",
        f.log.borrow()
    );
}

#[test]
fn a_leftover_that_cant_be_removed_is_stepped_around() {
    let f = Fake::with(&[(APP, "old"), (ASIDE, "older"), (DMG, "dmg")]).stuck(ASIDE);
    swap(&f, &mac(), Path::new(DMG)).unwrap();
    assert_eq!(f.at(APP), Some("new"));
    assert_eq!(f.at("/Applications/.YAPP.app.old-1"), Some("old"));
    assert_eq!(f.at(ASIDE), Some("older"), "still stuck, still there");
}

#[test]
fn a_staged_leftover_that_cant_be_removed_is_stepped_around() {
    let staged = "/Applications/.YAPP.app.new";
    let f = Fake::with(&[(APP, "old"), (staged, "half"), (DMG, "dmg")]).stuck(staged);
    swap(&f, &mac(), Path::new(DMG)).unwrap();
    assert_eq!(f.at(APP), Some("new"));
    assert!(
        f.log
            .borrow()
            .contains(&format!("unpack {DMG} MacBundle {staged}-1")),
        "{:?}",
        f.log.borrow()
    );
}

#[test]
fn when_every_spare_name_is_stuck_the_app_offers_a_download_link() {
    let mut f = Fake::with(&[(APP, "old"), (DMG, "dmg")]);
    for n in std::iter::once(String::new()).chain((1..10).map(|n| format!("-{n}"))) {
        let p = format!("{ASIDE}{n}");
        f.files.borrow_mut().insert(PathBuf::from(&p), "older");
        f = f.stuck(&p);
    }
    assert_eq!(
        swap(&f, &mac(), Path::new(DMG)),
        Err(SwapError::Manual(ManualReason::LeftoverInTheWay))
    );
    assert_eq!(f.at(APP), Some("old"));
    assert_eq!(
        f.at("/Applications/.YAPP.app.new"),
        None,
        "nothing half-made"
    );
}

#[test]
fn the_next_start_clears_every_leftover_but_the_running_app() {
    let f = Fake::with(&[
        (APP, "new"),
        (ASIDE, "older"),
        ("/Applications/.YAPP.app.old-1", "old"),
        ("/Applications/.YAPP.app.new-1", "half"),
    ]);
    finish_previous(&f, &mac());
    assert_eq!(f.paths(), vec![APP.to_owned()]);
}

#[cfg(unix)]
#[test]
fn the_real_system_knows_the_running_app_after_it_moves() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("YAPP.app");
    let exe = app.join("Contents/MacOS/yapp");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "old").unwrap();
    let install = Install::new(InstallKind::MacBundle, app.clone());
    let sys = RealSystem::started_from(&install, &exe);
    assert!(sys.is_running(&app));

    let aside = dir.path().join(".YAPP.app.old");
    std::fs::rename(&app, &aside).unwrap();
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "new").unwrap();
    assert!(sys.is_running(&aside), "it moved aside");
    assert!(!sys.is_running(&app), "a new app is where it was");
}

#[test]
fn the_running_install_is_found_from_the_executable() {
    use yapp_client_core::updater::Platform;
    use yapp_client_core::updater::swap::install_of;

    let mac = install_of(
        Platform::MacosAarch64,
        Path::new("/Applications/YAPP.app/Contents/MacOS/yapp-gpui"),
        None,
    )
    .unwrap();
    assert_eq!(mac.kind(), InstallKind::MacBundle);
    assert_eq!(mac.app(), Path::new(APP));
    assert!(
        install_of(
            Platform::MacosAarch64,
            Path::new("/Users/me/yapp/target/release/yapp-gpui"),
            None
        )
        .is_none(),
        "a build folder isn't an install"
    );

    let windows = install_of(
        Platform::WindowsX86_64,
        Path::new("C:/Users/me/AppData/Local/YAPP/YAPP.exe"),
        None,
    )
    .unwrap();
    assert_eq!(windows.kind(), InstallKind::WindowsExe);
    assert_eq!(
        windows.app(),
        Path::new("C:/Users/me/AppData/Local/YAPP/YAPP.exe")
    );

    let appimage = Path::new("/home/me/Apps/YAPP.AppImage");
    let linux = install_of(
        Platform::LinuxX86_64,
        Path::new("/tmp/.mount_YAPPxyz/usr/bin/yapp-gpui"),
        Some(appimage),
    )
    .unwrap();
    assert_eq!(linux.kind(), InstallKind::LinuxAppImage);
    assert_eq!(linux.app(), appimage);
    assert!(
        install_of(Platform::LinuxX86_64, Path::new("/usr/bin/yapp-gpui"), None).is_none(),
        "not run from an AppImage"
    );
}
