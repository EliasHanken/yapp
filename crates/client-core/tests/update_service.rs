//! The updater as the app runs it (beta slice 3, step 6; ADR-0018): it checks when asked
//! (and on its schedule), downloads, swaps in and then waits for a restart, and says what
//! happened in a state the About page shows. A refusal is never "up to date". Against a
//! local HTTPS host; the only app swapped is a stand-in AppImage in a temporary folder.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "update_host/mod.rs"]
mod update_host;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use time::OffsetDateTime;
use update_host::{Host, Reply, Routes, host};
use yapp_client_core::updater::swap::{Install, InstallKind, ManualReason, RealSystem};
use yapp_client_core::updater::{
    Failure, ManualWhy, Pause, UpdateCheckConfig, UpdateStatus, Updater, UpdaterConfig,
    default_channel,
};
use yapp_updater::{Channel, Platform, PublicKey, TrustedKeys, UpdateSource, Version};

const RUNNING: &str = "1.3.0";
const FILE: &[u8] = b"test";
const FILE_SHA256: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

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
    issued: OffsetDateTime,
}

impl Default for Offer {
    fn default() -> Offer {
        Offer {
            channel: "stable",
            version: "1.4.0",
            issued: OffsetDateTime::now_utc() - time::Duration::hours(1),
        }
    }
}

/// `offer` for Linux, signed, served by `h`, with the download at `h` too.
fn serve(h: &Host, offer: &Offer) {
    let port = h.addr.port();
    let rfc = |t: OffsetDateTime| {
        t.format(&time::format_description::well_known::Rfc3339)
            .unwrap()
    };
    let body = format!(
        r#"{{"channel":"{}","platform":"linux-x86_64","version":"{}","serial":3,"issued":"{}","expires":"{}","url":"https://localhost:{port}/desktop/YAPP.AppImage","size":4,"sha256":"{FILE_SHA256}"}}"#,
        offer.channel,
        offer.version,
        rfc(offer.issued),
        rfc(offer.issued + time::Duration::days(7)),
    );
    let sig = STANDARD.encode(key().sign(body.as_bytes()).as_ref());
    let base = format!("/desktop/{}/linux-x86_64", offer.channel);
    *h.script.lock().unwrap() = [
        (format!("{base}.json"), Reply::ok(body)),
        (format!("{base}.json.sig"), Reply::ok(format!("{sig}\n"))),
        ("/desktop/YAPP.AppImage".to_owned(), Reply::ok(FILE)),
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
            platform: Platform::LinuxX86_64,
            install,
            system: Arc::new(RealSystem::default()),
            state_dir: dir.join("state"),
            first_check: None,
        },
    )
}

/// Ask for a check and wait until it has settled.
async fn check_now(u: &Updater) -> UpdateStatus {
    let mut changes = u.subscribe();
    changes.borrow_and_update();
    u.check_now();
    tokio::time::timeout(Duration::from_secs(10), async {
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
    assert_eq!(requested(&h, "/desktop/YAPP.AppImage"), 1);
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
    assert_eq!(requested(&h, "/desktop/YAPP.AppImage"), 0);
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
