//! The updater as the app runs it (beta slice 3, step 6; ADR-0018): it checks when asked
//! (and on its schedule), downloads, swaps in and then waits for a restart, and says what
//! happened in a state the About page shows. A refusal is never "up to date". Against a
//! local HTTPS host; the only apps swapped are stand-ins in temporary folders.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "update_host/mod.rs"]
mod update_host;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use time::OffsetDateTime;
use update_host::{Host, Reply, Routes, host};
use yapp_client_core::updater::swap::{
    CodeRequirement, Install, InstallKind, ManualReason, RealSystem, System,
};
use yapp_client_core::updater::{
    Failure, ManualWhy, Pause, UpdateCheckConfig, UpdateStatus, Updater, UpdaterConfig,
    default_channel,
};
use yapp_updater::{Channel, Platform, PublicKey, TrustedKeys, UpdateSource, Version};

const RUNNING: &str = "1.3.0";
const FILE: &[u8] = b"test";
/// Where the host has the download, whatever it's for.
const DOWNLOAD: &str = "/desktop/YAPP-1.4.0";

fn key() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap()
}

fn trusted() -> TrustedKeys {
    TrustedKeys::new(
        PublicKey::from_base64(&STANDARD.encode(key().public_key().as_ref())).unwrap(),
        None,
    )
}

/// What the manifest says, beyond what every test shares.
struct Offer {
    channel: &'static str,
    version: &'static str,
    platform: Platform,
    file: Vec<u8>,
    issued: OffsetDateTime,
}

impl Default for Offer {
    fn default() -> Offer {
        Offer {
            channel: "stable",
            version: "1.4.0",
            platform: Platform::LinuxX86_64,
            file: FILE.to_vec(),
            issued: OffsetDateTime::now_utc() - time::Duration::hours(1),
        }
    }
}

/// `offer`, signed, served by `h`, with the download at `h` too.
fn serve(h: &Host, offer: &Offer) {
    let port = h.addr.port();
    let rfc = |t: OffsetDateTime| {
        t.format(&time::format_description::well_known::Rfc3339)
            .unwrap()
    };
    let platform = offer.platform.as_str();
    let sha256: String = ring::digest::digest(&ring::digest::SHA256, &offer.file)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let body = format!(
        r#"{{"channel":"{}","platform":"{platform}","version":"{}","serial":3,"issued":"{}","expires":"{}","url":"https://localhost:{port}{DOWNLOAD}","size":{},"sha256":"{sha256}"}}"#,
        offer.channel,
        offer.version,
        rfc(offer.issued),
        rfc(offer.issued + time::Duration::days(7)),
        offer.file.len(),
    );
    let sig = STANDARD.encode(key().sign(body.as_bytes()).as_ref());
    let base = format!("/desktop/{}/{platform}", offer.channel);
    *h.script.lock().unwrap() = [
        (format!("{base}.json"), Reply::ok(body)),
        (format!("{base}.json.sig"), Reply::ok(format!("{sig}\n"))),
        (DOWNLOAD.to_owned(), Reply::ok(offer.file.clone())),
    ]
    .into_iter()
    .map(|(p, r)| (p, vec![r]))
    .collect();
}

/// A stand-in AppImage, "old", in `dir`.
fn appimage(dir: &Path) -> Install {
    let app = dir.join("YAPP.AppImage");
    std::fs::write(&app, "old").unwrap();
    Install::new(InstallKind::LinuxAppImage, app)
}

fn start(h: &Host, dir: &Path, install: Option<Install>) -> Updater {
    start_with(h, dir, install, RealSystem::default())
}

/// The platform an `install` is for; Linux for none.
fn platform(install: Option<&Install>) -> Platform {
    match install.map(Install::kind) {
        Some(InstallKind::MacBundle) => Platform::MacosAarch64,
        Some(InstallKind::WindowsExe) => Platform::WindowsX86_64,
        Some(InstallKind::LinuxAppImage) | None => Platform::LinuxX86_64,
    }
}

fn start_with(
    h: &Host,
    dir: &Path,
    install: Option<Install>,
    system: impl System + Send + Sync + 'static,
) -> Updater {
    Updater::start(
        &tokio::runtime::Handle::current(),
        UpdaterConfig {
            check: UpdateCheckConfig {
                source: UpdateSource::new(&format!("https://localhost:{}/desktop/", h.addr.port()))
                    .unwrap(),
                keys: trusted(),
                app_version: RUNNING.parse().unwrap(),
                timeout: Duration::from_secs(5),
                extra_root_certs: vec![h.ca.clone()],
            },
            platform: platform(install.as_ref()),
            install,
            system: Arc::new(system),
            state_dir: dir.join("state"),
            first_check: None,
        },
    )
}

/// How long a check may take: on a Mac its own disk image tools unpack the update, which took
/// them over 10 s on a busy one. Only a failing test waits this long.
const SETTLES: Duration = Duration::from_secs(60);

/// Ask for a check and wait until it has settled.
async fn check_now(u: &Updater) -> UpdateStatus {
    let mut changes = u.subscribe();
    changes.borrow_and_update();
    u.check_now();
    tokio::time::timeout(SETTLES, async {
        loop {
            changes.changed().await.unwrap();
            let status = changes.borrow_and_update().clone();
            if !matches!(
                status,
                UpdateStatus::Checking | UpdateStatus::Downloading(_)
            ) {
                return status;
            }
        }
    })
    .await
    .expect("the check settles")
}

fn requested(h: &Host, path: &str) -> usize {
    h.requests
        .lock()
        .unwrap()
        .iter()
        .filter(|head| head.starts_with(&format!("GET {path} ")))
        .count()
}

fn version(v: &str) -> Version {
    v.parse().unwrap()
}

#[tokio::test]
async fn nothing_is_checked_until_asked_or_due() {
    let h = host(Routes::new(), false);
    let dir = tempfile::tempdir().unwrap();
    let u = start(&h, dir.path(), None);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(u.status(), UpdateStatus::NotChecked);
    assert!(h.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_same_version_is_up_to_date() {
    let h = host(Routes::new(), false);
    serve(
        &h,
        &Offer {
            version: RUNNING,
            ..Offer::default()
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let u = start(&h, dir.path(), Some(appimage(dir.path())));
    assert_eq!(check_now(&u).await, UpdateStatus::UpToDate);
}

#[tokio::test]
async fn an_update_is_downloaded_swapped_in_and_waits_for_a_restart() {
    let h = host(Routes::new(), false);
    serve(&h, &Offer::default());
    let dir = tempfile::tempdir().unwrap();
    let install = appimage(dir.path());
    let app = install.app().to_owned();
    let u = start(&h, dir.path(), Some(install));
    assert_eq!(
        check_now(&u).await,
        UpdateStatus::ReadyToRestart(version("1.4.0"))
    );
    assert_eq!(
        std::fs::read(&app).unwrap(),
        FILE,
        "the new app is in place"
    );

    // Checked again before the restart: nothing more is fetched or swapped.
    assert_eq!(
        check_now(&u).await,
        UpdateStatus::ReadyToRestart(version("1.4.0"))
    );
    assert_eq!(requested(&h, DOWNLOAD), 1);
}

#[tokio::test]
async fn a_clock_far_behind_says_updates_are_paused() {
    let h = host(Routes::new(), false);
    serve(
        &h,
        &Offer {
            issued: OffsetDateTime::now_utc() + time::Duration::days(3),
            ..Offer::default()
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let u = start(&h, dir.path(), Some(appimage(dir.path())));
    assert_eq!(check_now(&u).await, UpdateStatus::Paused(Pause::WrongClock));
}

#[tokio::test]
async fn a_damaged_serials_file_pauses_updates() {
    let h = host(Routes::new(), false);
    serve(&h, &Offer::default());
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("state")).unwrap();
    std::fs::write(dir.path().join("state/serials.json"), "{ not json").unwrap();
    let u = start(&h, dir.path(), Some(appimage(dir.path())));
    assert_eq!(
        check_now(&u).await,
        UpdateStatus::Paused(Pause::DamagedSerials)
    );
    assert!(h.requests.lock().unwrap().is_empty(), "nothing fetched");
}

#[tokio::test]
async fn an_app_that_cant_update_itself_offers_the_download_page_without_downloading() {
    let h = host(Routes::new(), false);
    serve(&h, &Offer::default());
    let dir = tempfile::tempdir().unwrap();
    let u = start(&h, dir.path(), None);
    assert_eq!(
        check_now(&u).await,
        UpdateStatus::Manual {
            version: version("1.4.0"),
            why: ManualWhy::Swap(ManualReason::NotInstalled),
        }
    );
    assert_eq!(requested(&h, DOWNLOAD), 0);
}

#[tokio::test]
async fn an_unreachable_host_is_a_failed_check_never_up_to_date() {
    let h = host(Routes::new(), false);
    let dir = tempfile::tempdir().unwrap();
    let u = start(&h, dir.path(), Some(appimage(dir.path())));
    // Nothing served: 404s.
    assert_eq!(
        check_now(&u).await,
        UpdateStatus::Failed(Failure::Unreachable)
    );
}

#[tokio::test]
async fn the_channel_is_kept_on_this_device_and_checked_at_once() {
    let h = host(Routes::new(), false);
    serve(
        &h,
        &Offer {
            channel: "beta",
            version: RUNNING,
            ..Offer::default()
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let u = start(&h, dir.path(), Some(appimage(dir.path())));
    assert_eq!(u.channel(), Channel::Stable);
    let mut changes = u.subscribe();
    u.set_channel(Channel::Beta);
    tokio::time::timeout(Duration::from_secs(10), async {
        while *changes.borrow_and_update() != UpdateStatus::UpToDate {
            changes.changed().await.unwrap();
        }
    })
    .await
    .expect("switching checks the new channel");
    assert_eq!(u.channel(), Channel::Beta);
    assert_eq!(requested(&h, "/desktop/beta/linux-x86_64.json"), 1);
    drop(u);

    let again = start(&h, dir.path(), None);
    assert_eq!(again.channel(), Channel::Beta, "kept across a restart");
}

#[test]
fn a_pre_release_starts_on_the_beta_channel() {
    assert_eq!(default_channel(&version("0.4.0-beta.2")), Channel::Beta);
    assert_eq!(default_channel(&version("1.0.0")), Channel::Stable);
}

/// `start`, but with `extra_root_certs` that can't be read: the check can't be made.
fn start_broken(dir: &Path) -> Updater {
    Updater::start(
        &tokio::runtime::Handle::current(),
        UpdaterConfig {
            check: UpdateCheckConfig {
                source: UpdateSource::new("https://localhost:1/desktop/").unwrap(),
                keys: trusted(),
                app_version: RUNNING.parse().unwrap(),
                timeout: Duration::from_secs(5),
                extra_root_certs: vec![Vec::new()],
            },
            platform: Platform::LinuxX86_64,
            install: None,
            system: Arc::new(RealSystem::default()),
            state_dir: dir.join("state"),
            first_check: None,
        },
    )
}

#[tokio::test]
async fn an_updater_that_cant_run_says_why_and_takes_no_commands() {
    let dir = tempfile::tempdir().unwrap();
    let u = start_broken(dir.path());
    let mut changes = u.subscribe();
    let status = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let s = changes.borrow_and_update().clone();
            if s != UpdateStatus::NotChecked {
                return s;
            }
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(matches!(status, UpdateStatus::CantRun(_)), "{status:?}");

    u.set_channel(Channel::Beta);
    u.check_now();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        u.channel(),
        Channel::Stable,
        "the channel shown doesn't change"
    );
    assert!(
        !dir.path().join("state/channel").exists(),
        "nor is it saved"
    );
    assert!(matches!(u.status(), UpdateStatus::CantRun(_)));
}

#[tokio::test]
async fn what_the_last_swap_set_aside_is_removed_at_start() {
    let h = host(Routes::new(), false);
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("YAPP.exe");
    let aside = dir.path().join(".YAPP.exe.old");
    std::fs::write(&app, "new").unwrap();
    std::fs::write(&aside, "old").unwrap();
    let _u = start(
        &h,
        dir.path(),
        Some(Install::new(InstallKind::WindowsExe, app.clone())),
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while aside.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the old copy goes");
    assert_eq!(std::fs::read(&app).unwrap(), b"new");
}

#[test]
fn the_compiled_in_source_is_read_or_said_to_be_wrong_never_dropped() {
    use yapp_client_core::updater::build_source;
    let key = STANDARD.encode(key().public_key().as_ref());
    let src = "https://updates.example.org/desktop/";

    assert!(
        build_source(None, None, None).is_none(),
        "not set: no updates"
    );
    assert!(
        build_source(Some(""), Some(""), Some("")).is_none(),
        "set empty, as CI does"
    );
    let (source, _) = build_source(Some(src), Some(&key), None).unwrap().unwrap();
    assert_eq!(
        source
            .manifest_url(Channel::Beta, Platform::MacosAarch64)
            .as_str(),
        "https://updates.example.org/desktop/beta/macos-aarch64.json"
    );
    assert!(
        build_source(Some(src), Some(&key), Some(&key))
            .unwrap()
            .is_ok()
    );

    for (source, k, next, says) in [
        (
            Some("http://updates.example.org/"),
            Some(key.as_str()),
            None,
            "update source",
        ),
        (Some(src), Some("not-a-key"), None, "update key"),
        (
            Some(src),
            Some(key.as_str()),
            Some("not-a-key"),
            "next update key",
        ),
        (Some(src), None, None, "update key"),
        (None, Some(key.as_str()), None, "update source"),
    ] {
        let err = build_source(source, k, next)
            .expect("something was set")
            .expect_err("malformed");
        assert!(err.contains(says), "{err}");
    }
}

/// The real disk, but nothing is unpacked or signed: the download is the new app. So a Mac
/// and a Windows install are followed through on every system.
#[derive(Default)]
struct PlainDownloads(RealSystem);

impl System for PlainDownloads {
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.0.rename(from, to)
    }
    fn remove(&self, path: &Path) -> io::Result<()> {
        self.0.remove(path)
    }
    fn exists(&self, path: &Path) -> bool {
        self.0.exists(path)
    }
    fn is_running(&self, path: &Path) -> bool {
        self.0.is_running(path)
    }
    fn can_write(&self, dir: &Path) -> bool {
        self.0.can_write(dir)
    }
    fn is_translocated(&self, app: &Path) -> bool {
        self.0.is_translocated(app)
    }
    fn unpack(&self, download: &Path, _kind: InstallKind, into: &Path) -> Result<(), String> {
        std::fs::copy(download, into)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn unpack_beside(&self, download: &Path, _name: &str, into: &Path) -> Result<(), String> {
        self.unpack(download, InstallKind::WindowsExe, into)
    }
    fn verify_signature(&self, _: &Path, _: &CodeRequirement) -> Result<(), String> {
        Ok(())
    }
    fn make_executable(&self, path: &Path) -> io::Result<()> {
        self.0.make_executable(path)
    }
}

/// A stand-in for an app that's unpacked from its download, "old", in `dir`.
fn unpacked_app(dir: &Path, kind: InstallKind) -> Install {
    let app = dir.join(match kind {
        InstallKind::MacBundle => "YAPP.app",
        _ => "YAPP.exe",
    });
    std::fs::write(&app, "old").unwrap();
    Install::new(kind, app).requiring(CodeRequirement::AnyValidSignature)
}

/// The names in `dir`; none if it isn't there.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Wait until `done`, a few seconds at most.
async fn until(what: &str, done: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("not in time: {what}"));
}

/// 0.0.4 and 0.0.5 never updated themselves: nothing made the folder for the download.
#[tokio::test]
async fn a_mac_or_windows_app_updates_from_its_first_start_to_the_next() {
    for kind in [InstallKind::MacBundle, InstallKind::WindowsExe] {
        let h = host(Routes::new(), false);
        let dir = tempfile::tempdir().unwrap();
        let install = unpacked_app(dir.path(), kind);
        let app = install.app().to_owned();
        serve(
            &h,
            &Offer {
                platform: platform(Some(&install)),
                ..Offer::default()
            },
        );
        assert!(!dir.path().join("state").exists(), "nothing made yet");
        let u = start_with(
            &h,
            dir.path(),
            Some(install.clone()),
            PlainDownloads::default(),
        );
        assert_eq!(
            check_now(&u).await,
            UpdateStatus::ReadyToRestart(version("1.4.0")),
            "{kind:?}"
        );
        assert_eq!(std::fs::read(&app).unwrap(), FILE, "{kind:?}: the new app");
        let downloads = names(&dir.path().join("state/downloads"));
        assert!(downloads.is_empty(), "{kind:?} left {downloads:?}");
        drop(u);

        let aside = |name: &str| name.ends_with(".old");
        assert!(names(dir.path()).iter().any(|n| aside(n)), "{kind:?}");
        let _next = start_with(&h, dir.path(), Some(install), PlainDownloads::default());
        until("the old app goes at the next start", || {
            !names(dir.path()).iter().any(|n| aside(n))
        })
        .await;
        assert_eq!(std::fs::read(&app).unwrap(), FILE, "{kind:?}: still there");
    }
}

#[tokio::test]
async fn an_updaters_folder_removed_while_the_app_runs_is_made_again() {
    for kind in [InstallKind::MacBundle, InstallKind::WindowsExe] {
        let h = host(Routes::new(), false);
        let dir = tempfile::tempdir().unwrap();
        let install = unpacked_app(dir.path(), kind);
        let offer = Offer {
            platform: platform(Some(&install)),
            ..Offer::default()
        };
        serve(&h, &offer);
        (h.script.lock().unwrap()).insert(DOWNLOAD.to_owned(), vec![Reply::status(404)]);
        let u = start_with(&h, dir.path(), Some(install), PlainDownloads::default());
        assert_eq!(
            check_now(&u).await,
            UpdateStatus::Failed(Failure::Download),
            "{kind:?}"
        );

        std::fs::remove_dir_all(dir.path().join("state")).unwrap();
        serve(&h, &offer);
        assert_eq!(
            check_now(&u).await,
            UpdateStatus::ReadyToRestart(version("1.4.0")),
            "{kind:?}"
        );
    }
}

/// A finished download at `path`, last written `ago`.
fn left_download(path: PathBuf, ago: Duration) -> PathBuf {
    let file = std::fs::File::create(&path).unwrap();
    file.set_modified(SystemTime::now() - ago).unwrap();
    path
}

/// The app quit between a download and its swap.
#[tokio::test]
async fn a_finished_download_left_behind_goes_but_never_one_in_use() {
    let hours = |n: u64| Duration::from_secs(n * 3600);
    for kind in [InstallKind::MacBundle, InstallKind::LinuxAppImage] {
        let h = host(Routes::new(), false);
        let dir = tempfile::tempdir().unwrap();
        let (install, downloads) = match kind {
            InstallKind::LinuxAppImage => (appimage(dir.path()), dir.path().to_owned()),
            _ => {
                let downloads = dir.path().join("state/downloads");
                std::fs::create_dir_all(&downloads).unwrap();
                (unpacked_app(dir.path(), kind), downloads)
            }
        };
        serve(
            &h,
            &Offer {
                version: RUNNING,
                platform: platform(Some(&install)),
                ..Offer::default()
            },
        );
        let old = left_download(downloads.join("update-1.2.9.download"), hours(2));
        // Another copy of the app may be putting this one in place right now.
        let fresh = left_download(downloads.join("update-1.4.0.download"), hours(0));
        let not_ours = left_download(downloads.join("update-notes.download"), hours(2));
        let u = start(&h, dir.path(), Some(install));
        assert_eq!(check_now(&u).await, UpdateStatus::UpToDate, "{kind:?}");
        assert!(!old.exists(), "{kind:?}");
        assert!(fresh.exists(), "{kind:?}");
        assert!(not_ours.exists(), "{kind:?}");
    }
}

/// `tool` with `args`, which has to work.
#[cfg(any(windows, target_os = "macos"))]
fn made_with(tool: &str, args: &[&std::ffi::OsStr]) {
    let out = std::process::Command::new(tool)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{tool}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A disk image with an app signed by nobody in particular, through the Mac's own tools.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn on_a_mac_a_real_disk_image_is_unpacked_checked_and_swapped_in() {
    let made = tempfile::tempdir().unwrap();
    let bundle = made.path().join("YAPP.app");
    let exe = bundle.join("Contents/MacOS/yapp");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::copy("/usr/bin/true", &exe).unwrap();
    std::fs::write(
        bundle.join("Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>dev.yapp.test</string>
<key>CFBundleExecutable</key><string>yapp</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>"#,
    )
    .unwrap();
    let sign = ["--force", "--sign", "-"].map(std::ffi::OsStr::new);
    made_with(
        "/usr/bin/codesign",
        &[&sign[..], &[bundle.as_os_str()]].concat(),
    );
    let dmg = made.path().join("YAPP.dmg");
    let create = ["create", "-quiet", "-format", "UDZO", "-srcfolder"].map(std::ffi::OsStr::new);
    made_with(
        "/usr/bin/hdiutil",
        &[&create[..], &[bundle.as_os_str(), dmg.as_os_str()]].concat(),
    );

    let h = host(Routes::new(), false);
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("YAPP.app");
    std::fs::create_dir_all(app.join("Contents")).unwrap();
    let install = Install::new(InstallKind::MacBundle, app.clone())
        .requiring(CodeRequirement::AnyValidSignature);
    let offer = |file: Vec<u8>| Offer {
        platform: Platform::MacosAarch64,
        file,
        ..Offer::default()
    };
    serve(&h, &offer(b"not a disk image".to_vec()));
    let u = start(&h, dir.path(), Some(install));
    assert_eq!(check_now(&u).await, UpdateStatus::Failed(Failure::Install));
    assert_eq!(
        names(dir.path()),
        ["YAPP.app", "state"],
        "nothing half-made"
    );

    serve(&h, &offer(std::fs::read(&dmg).unwrap()));
    assert_eq!(
        check_now(&u).await,
        UpdateStatus::ReadyToRestart(version("1.4.0"))
    );
    assert!(app.join("Contents/MacOS/yapp").exists(), "the new app");
    assert_eq!(names(dir.path()), [".YAPP.app.old", "YAPP.app", "state"]);
}

/// Real zips, as 0.0.5's and with the game window's program, through `tar`, which reads zips on Windows and a Mac.
#[cfg(any(windows, target_os = "macos"))]
#[tokio::test]
async fn a_real_zip_is_unpacked_and_swapped_in() {
    swaps_in_a_zip_of(&["YAPP.exe", "yapp-term.exe"]).await;
    swaps_in_a_zip_of(&["YAPP.exe", "yapp-game.exe", "yapp-term.exe"]).await;
}

#[cfg(any(windows, target_os = "macos"))]
async fn swaps_in_a_zip_of(programs: &[&str]) {
    let made = tempfile::tempdir().unwrap();
    let zip = made.path().join("YAPP.zip");
    for name in programs {
        std::fs::write(made.path().join(name), format!("new {name}")).unwrap();
    }
    let args = ["-a", "-cf"].map(std::ffi::OsStr::new);
    let from = ["-C".as_ref(), made.path().as_os_str()];
    let what: Vec<&std::ffi::OsStr> = programs.iter().map(std::ffi::OsStr::new).collect();
    made_with(
        "tar",
        &[&args[..], &[zip.as_os_str()], &from, &what].concat(),
    );

    let h = host(Routes::new(), false);
    let dir = tempfile::tempdir().unwrap();
    let install = unpacked_app(dir.path(), InstallKind::WindowsExe);
    serve(
        &h,
        &Offer {
            platform: Platform::WindowsX86_64,
            file: std::fs::read(&zip).unwrap(),
            ..Offer::default()
        },
    );
    let u = start(&h, dir.path(), Some(install));
    assert_eq!(
        check_now(&u).await,
        UpdateStatus::ReadyToRestart(version("1.4.0"))
    );
    for name in programs {
        let read = std::fs::read_to_string(dir.path().join(name)).unwrap();
        assert_eq!(read, format!("new {name}"));
    }
    let mut all = [&[".YAPP.exe.old", "state"], programs].concat();
    all.sort_unstable();
    assert_eq!(names(dir.path()), all);
}
