//! The download and the serials on disk (beta slice 3, step 4; ADR-0018 decisions 3
//! and 4): a download goes to a fresh partial file beside the target, is cut off past
//! the signed size, checked against the signed SHA-256, and thrown away on any failure;
//! only a whole, checked file gets its final name. The highest serial per channel and
//! platform survives a restart.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "update_host/mod.rs"]
mod update_host;

use std::path::Path;
use std::time::Duration;

use update_host::{Reply, Routes, host};
use yapp_client_core::updater::{
    DownloadFailure, SerialStore, StoreError, UpdateCheck, UpdateCheckConfig,
};
use yapp_updater::{
    Channel, DownloadError, Platform, PublicKey, Serials, Sha256, TrustedKeys, Update, UpdateSource,
};

/// The file every test serves: "test", whose SHA-256 this is.
const FILE: &[u8] = b"test";
const FILE_SHA256: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
const PATH: &str = "/desktop/YAPP-1.4.0-macos-aarch64.dmg";

fn update(port: u16, size: u64) -> Update {
    Update {
        version: "1.4.0".parse().unwrap(),
        url: format!("https://localhost:{port}{PATH}").parse().unwrap(),
        size,
        sha256: Sha256::from_hex(FILE_SHA256).unwrap(),
    }
}

fn check(port: u16, ca: &[u8]) -> UpdateCheck {
    check_with(port, ca, Duration::from_secs(5))
}

fn check_with(port: u16, ca: &[u8], timeout: Duration) -> UpdateCheck {
    UpdateCheck::new(UpdateCheckConfig {
        source: UpdateSource::new(&format!("https://localhost:{port}/desktop/")).unwrap(),
        // Not used for downloads: the manifest was checked before.
        keys: TrustedKeys::new(
            PublicKey::from_base64("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=").unwrap(),
            None,
        ),
        app_version: "1.3.0".parse().unwrap(),
        timeout,
        extra_root_certs: vec![ca.to_vec()],
    })
    .unwrap()
}

fn serving(reply: Reply) -> update_host::Host {
    host(Routes::from([(PATH.to_owned(), reply)]), false)
}

/// The names of the files in `dir`.
fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_checked_download_gets_its_final_name() {
    let h = serving(Reply::ok(FILE));
    let dir = tempfile::tempdir().unwrap();
    let path = check(h.addr.port(), &h.ca)
        .download(&update(h.addr.port(), 4), dir.path())
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), FILE);
    assert_eq!(
        files(dir.path()),
        ["update-1.4.0.download"],
        "nothing else left"
    );
    let head = h.requests.lock().unwrap()[0].clone();
    assert!(head.starts_with(&format!("GET {PATH} HTTP/1.1")), "{head}");
    assert!(
        !head.to_ascii_lowercase().contains("cookie") && !head.contains("authorization"),
        "{head}"
    );
}

#[tokio::test]
async fn a_changed_byte_in_the_download_is_refused() {
    let h = serving(Reply::ok(*b"tesT"));
    let dir = tempfile::tempdir().unwrap();
    let r = check(h.addr.port(), &h.ca)
        .download(&update(h.addr.port(), 4), dir.path())
        .await;
    assert_eq!(r, Err(DownloadFailure::Check(DownloadError::Mismatch)));
    assert!(
        files(dir.path()).is_empty(),
        "thrown away: {:?}",
        files(dir.path())
    );
}

#[tokio::test]
async fn a_download_bigger_than_announced_is_cut_off() {
    // Said up front (content-length), or only found while reading (no length given).
    for reply in [
        Reply::ok(vec![b'x'; 1024 * 1024]),
        Reply::until_close(vec![b'x'; 64 * 1024]),
    ] {
        let h = serving(reply);
        let dir = tempfile::tempdir().unwrap();
        let r = check(h.addr.port(), &h.ca)
            .download(&update(h.addr.port(), 4), dir.path())
            .await;
        assert!(
            matches!(
                r,
                Err(DownloadFailure::Check(DownloadError::TooBig {
                    announced: 4
                })) | Err(DownloadFailure::Unreachable(_))
            ),
            "{r:?}"
        );
        assert!(files(dir.path()).is_empty(), "{:?}", files(dir.path()));
    }
}

#[tokio::test]
async fn an_interrupted_download_starts_clean() {
    let dir = tempfile::tempdir().unwrap();
    // The connection drops after two of four bytes.
    let h = serving(Reply::cut(&FILE[..2], 4));
    let r = check(h.addr.port(), &h.ca)
        .download(&update(h.addr.port(), 4), dir.path())
        .await;
    assert!(r.is_err(), "{r:?}");
    assert!(files(dir.path()).is_empty(), "no partial file kept");

    // A partial file left by a crash is removed, never continued.
    std::fs::write(dir.path().join(".update-1.4.0.part"), b"te").unwrap();
    let h = serving(Reply::ok(FILE));
    let path = check(h.addr.port(), &h.ca)
        .download(&update(h.addr.port(), 4), dir.path())
        .await
        .unwrap();
    assert_eq!(std::fs::read(path).unwrap(), FILE);
    assert_eq!(files(dir.path()), ["update-1.4.0.download"]);
}

#[tokio::test]
async fn a_download_that_isnt_a_200_is_refused() {
    let h = serving(Reply::status(302));
    let dir = tempfile::tempdir().unwrap();
    let r = check(h.addr.port(), &h.ca)
        .download(&update(h.addr.port(), 4), dir.path())
        .await;
    assert_eq!(r, Err(DownloadFailure::Status(302)));
    assert!(files(dir.path()).is_empty());
}

#[test]
fn the_serial_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let store = SerialStore::new(dir.path().join("update-serials.json"));
    assert_eq!(store.load().unwrap(), Serials::default(), "none yet");
    // As `decide` left it after a manifest with serial 9 passed.
    let serials: Serials = serde_json::from_str(r#"{"beta/macos-aarch64": 9}"#).unwrap();
    store.save(&serials).unwrap();
    let again = SerialStore::new(dir.path().join("update-serials.json"))
        .load()
        .unwrap();
    assert_eq!(again.highest(Channel::Beta, Platform::MacosAarch64), 9);
    assert_eq!(
        files(dir.path()),
        ["update-serials.json"],
        "no temp file left"
    );
}

#[test]
fn a_damaged_serial_file_is_an_error_not_a_fresh_start() {
    // Starting over from 0 would let a replayed manifest in.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("update-serials.json");
    std::fs::write(&path, b"{not json").unwrap();
    assert!(matches!(
        SerialStore::new(path).load(),
        Err(StoreError::Damaged(_))
    ));
}

#[tokio::test]
async fn a_stalled_download_gives_up_at_the_read_timeout() {
    let h = serving(Reply::stalled(&FILE[..2], 4));
    let dir = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    let r = check_with(h.addr.port(), &h.ca, Duration::from_millis(500))
        .download(&update(h.addr.port(), 4), dir.path())
        .await;
    assert!(matches!(r, Err(DownloadFailure::Unreachable(_))), "{r:?}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(files(dir.path()).is_empty(), "{:?}", files(dir.path()));
}

#[tokio::test]
async fn a_cancelled_download_leaves_no_partial_file() {
    let h = serving(Reply::stalled(&FILE[..2], 4));
    let dir = tempfile::tempdir().unwrap();
    let c = check(h.addr.port(), &h.ca);
    let u = update(h.addr.port(), 4);
    // Dropped while it waits for the rest (the person quit, say).
    let r = tokio::time::timeout(Duration::from_millis(500), c.download(&u, dir.path())).await;
    assert!(r.is_err(), "still waiting when dropped");
    assert!(files(dir.path()).is_empty(), "{:?}", files(dir.path()));
}

#[tokio::test]
async fn two_downloads_of_one_version_never_mix() {
    let h = serving(Reply::ok(FILE));
    let dir = tempfile::tempdir().unwrap();
    let c = check(h.addr.port(), &h.ca);
    let u = update(h.addr.port(), 4);
    let (a, b) = tokio::join!(c.download(&u, dir.path()), c.download(&u, dir.path()));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a, b);
    assert_eq!(std::fs::read(&a).unwrap(), FILE);
    assert_eq!(files(dir.path()), ["update-1.4.0.download"]);
}

#[tokio::test]
async fn a_download_off_the_update_source_is_never_requested() {
    let h = serving(Reply::ok(FILE));
    let dir = tempfile::tempdir().unwrap();
    let mut u = update(h.addr.port(), 4);
    u.url = format!("https://localhost:{}/elsewhere/YAPP.dmg", h.addr.port())
        .parse()
        .unwrap();
    let r = check(h.addr.port(), &h.ca).download(&u, dir.path()).await;
    assert_eq!(r, Err(DownloadFailure::OffSource));
    assert!(h.requests.lock().unwrap().is_empty(), "no request made");
}

#[test]
fn saves_from_two_places_at_once_leave_one_whole_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("update-serials.json");
    let threads: Vec<_> = (1..=8u64)
        .map(|n| {
            let path = path.clone();
            std::thread::spawn(move || {
                let serials: Serials =
                    serde_json::from_str(&format!(r#"{{"beta/macos-aarch64": {n}}}"#)).unwrap();
                SerialStore::new(path).save(&serials)
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap().unwrap();
    }
    let read = SerialStore::new(path).load().unwrap();
    assert!((1..=8).contains(&read.highest(Channel::Beta, Platform::MacosAarch64)));
    assert_eq!(
        files(dir.path()),
        ["update-serials.json"],
        "no temp file left"
    );
}
