//! What a verified manifest leads to (ADR-0018 decision 3): never an older version,
//! never a replayed or stale manifest, serials counted per (channel, platform), and
//! downloads only from the update host.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use serde_json::Value;
use support::{NOW, bytes, installed, key, manifest, sign, source, trusted};
use yapp_updater::{Channel, Manifest, Outcome, Platform, Refusal, Serials, decide, verify};

fn read(v: &Value) -> Manifest {
    let k = key(1);
    let b = bytes(v);
    verify(&b, &sign(&k, &b), &trusted(&k, None)).unwrap()
}

#[test]
fn a_newer_version_is_offered_with_what_the_download_must_be() {
    let mut serials = Serials::default();
    let m = read(&manifest("1.4.0", 7));
    let Ok(Outcome::Update(u)) = decide(&m, &installed("1.3.0"), &mut serials, &source(), NOW)
    else {
        panic!("an update");
    };
    assert_eq!(u.version.to_string(), "1.4.0");
    assert_eq!(u.size, 34_400_000);
    assert_eq!(
        u.url.as_str(),
        "https://updates.example.org/desktop/YAPP-1.4.0-macos-aarch64.dmg"
    );
    assert_eq!(
        serials.highest(Channel::Beta, Platform::MacosAarch64),
        7,
        "remembered"
    );
}

#[test]
fn an_older_version_is_never_installed() {
    let mut serials = Serials::default();
    // A replayed old manifest, with a fresh serial (say, the signer's mistake): still
    // nothing older than what runs.
    for older in ["1.3.0", "1.2.9", "1.3.0-beta.4"] {
        let m = read(&manifest(older, 8));
        assert_eq!(
            decide(&m, &installed("1.3.0"), &mut serials, &source(), NOW),
            Ok(Outcome::UpToDate),
            "{older}"
        );
    }
}

#[test]
fn a_lower_serial_is_refused_even_if_newer_looking() {
    let mut serials = Serials::default();
    let fresh = read(&manifest("1.4.0", 9));
    decide(&fresh, &installed("1.3.0"), &mut serials, &source(), NOW).unwrap();
    let replayed = read(&manifest("1.5.0", 8));
    assert_eq!(
        decide(&replayed, &installed("1.3.0"), &mut serials, &source(), NOW),
        Err(Refusal::Replayed {
            serial: 8,
            highest: 9
        })
    );
    // Fetching the same manifest again is how every later check goes.
    assert!(decide(&fresh, &installed("1.3.0"), &mut serials, &source(), NOW).is_ok());
}

#[test]
fn an_expired_manifest_offers_nothing() {
    let mut serials = Serials::default();
    let m = read(&manifest("1.4.0", 7));
    let later = time::macros::datetime!(2026-12-27 11:00 UTC);
    assert_eq!(
        decide(&m, &installed("1.3.0"), &mut serials, &source(), later),
        Err(Refusal::Expired { expires: m.expires })
    );
    assert_eq!(
        serials.highest(Channel::Beta, Platform::MacosAarch64),
        0,
        "a refused manifest leaves no trace"
    );
}

#[test]
fn a_manifest_for_another_channel_or_platform_is_refused() {
    let mut serials = Serials::default();
    let mut v = manifest("1.4.0", 7);
    v["channel"] = "stable".into();
    assert_eq!(
        decide(&read(&v), &installed("1.3.0"), &mut serials, &source(), NOW),
        Err(Refusal::WrongChannel)
    );
    let mut v = manifest("1.4.0", 7);
    v["platform"] = "windows-x86_64".into();
    assert_eq!(
        decide(&read(&v), &installed("1.3.0"), &mut serials, &source(), NOW),
        Err(Refusal::WrongPlatform)
    );
}

#[test]
fn a_manifest_url_off_the_update_host_is_refused() {
    let mut serials = Serials::default();
    for url in [
        "https://evil.example.net/desktop/YAPP.dmg",
        "https://updates.example.org.evil.example.net/YAPP.dmg",
        "https://updates.example.org:8443/desktop/YAPP.dmg",
        "https://someone@updates.example.org/desktop/YAPP.dmg",
        // The update host, but outside the update path.
        "https://updates.example.org/other/YAPP.dmg",
        "https://updates.example.org/desktopx/YAPP.dmg",
        "https://updates.example.org/desktop/../other/YAPP.dmg",
        "https://updates.example.org/desktop/%2e%2e/other/YAPP.dmg",
        "https://updates.example.org/desktop/%2E%2E/other/YAPP.dmg",
    ] {
        let mut v = manifest("1.4.0", 7);
        v["url"] = url.into();
        assert_eq!(
            decide(&read(&v), &installed("1.3.0"), &mut serials, &source(), NOW),
            Err(Refusal::OffHost),
            "{url}"
        );
    }
}

#[test]
fn a_download_anywhere_under_the_update_path_is_fine() {
    let mut serials = Serials::default();
    let mut v = manifest("1.4.0", 7);
    v["url"] = "https://updates.example.org/desktop/beta/1.4.0/YAPP.dmg".into();
    assert!(matches!(
        decide(&read(&v), &installed("1.3.0"), &mut serials, &source(), NOW),
        Ok(Outcome::Update(_))
    ));
}

#[test]
fn a_manifest_from_the_future_is_refused() {
    // Signed on a machine whose clock ran years ahead: within 14 days of its own issue,
    // but it would hold every app back until 2030.
    let mut serials = Serials::default();
    let mut v = manifest("1.4.0", 7);
    v["issued"] = "2030-01-01T00:00:00Z".into();
    v["expires"] = "2030-01-10T00:00:00Z".into();
    assert_eq!(
        decide(&read(&v), &installed("1.3.0"), &mut serials, &source(), NOW),
        Err(Refusal::FromTheFuture)
    );
    assert_eq!(serials.highest(Channel::Beta, Platform::MacosAarch64), 0);

    // Issued a little ahead of this app's clock (within a day): fine.
    let mut v = manifest("1.4.0", 7);
    v["issued"] = "2026-12-21T06:00:00Z".into();
    v["expires"] = "2027-01-04T06:00:00Z".into();
    assert!(decide(&read(&v), &installed("1.3.0"), &mut serials, &source(), NOW).is_ok());

    // Issued in time, but expiring further from now than any manifest may live.
    let mut v = manifest("1.4.0", 8);
    v["issued"] = "2026-12-21T13:00:00Z".into();
    v["expires"] = "2027-01-04T13:00:00Z".into();
    assert_eq!(
        decide(&read(&v), &installed("1.3.0"), &mut serials, &source(), NOW),
        Err(Refusal::FromTheFuture),
        "more than a day ahead"
    );
}

#[test]
fn an_app_below_the_floor_is_sent_to_the_download_page() {
    let mut serials = Serials::default();
    let mut v = manifest("2.0.0", 7);
    v["min_version"] = "1.5.0".into();
    let m = read(&v);
    assert!(matches!(
        decide(&m, &installed("1.4.0"), &mut serials, &source(), NOW),
        Ok(Outcome::ManualInstall(_))
    ));
    assert!(matches!(
        decide(&m, &installed("1.5.0"), &mut serials, &source(), NOW),
        Ok(Outcome::Update(_))
    ));
}

#[test]
fn switching_to_stable_never_downgrades() {
    let mut serials = Serials::default();
    let mut on_stable = installed("1.4.0-beta.3");
    on_stable.channel = Channel::Stable;
    let mut v = manifest("1.3.2", 30);
    v["channel"] = "stable".into();
    assert_eq!(
        decide(&read(&v), &on_stable, &mut serials, &source(), NOW),
        Ok(Outcome::UpToDate),
        "the beta keeps running until stable passes it"
    );
    let mut v = manifest("1.4.0", 31);
    v["channel"] = "stable".into();
    assert!(matches!(
        decide(&read(&v), &on_stable, &mut serials, &source(), NOW),
        Ok(Outcome::Update(_))
    ));
}

#[test]
fn switching_from_beta_to_stable_still_takes_stable_updates() {
    let mut serials = Serials::default();
    // Weeks on beta: its serials ran far ahead of stable's.
    let beta = read(&manifest("1.4.0-beta.9", 120));
    decide(
        &beta,
        &installed("1.4.0-beta.8"),
        &mut serials,
        &source(),
        NOW,
    )
    .unwrap();
    let mut on_stable = installed("1.4.0-beta.9");
    on_stable.channel = Channel::Stable;
    let mut v = manifest("1.4.0", 12);
    v["channel"] = "stable".into();
    assert!(
        matches!(
            decide(&read(&v), &on_stable, &mut serials, &source(), NOW),
            Ok(Outcome::Update(_))
        ),
        "stable counts its own serials"
    );
    assert_eq!(serials.highest(Channel::Beta, Platform::MacosAarch64), 120);
    assert_eq!(serials.highest(Channel::Stable, Platform::MacosAarch64), 12);
}

#[test]
fn the_serials_survive_a_restart() {
    let mut serials = Serials::default();
    decide(
        &read(&manifest("1.4.0", 9)),
        &installed("1.3.0"),
        &mut serials,
        &source(),
        NOW,
    )
    .unwrap();
    let stored = serde_json::to_string(&serials).unwrap();
    let mut again: Serials = serde_json::from_str(&stored).unwrap();
    assert_eq!(
        decide(
            &read(&manifest("1.5.0", 8)),
            &installed("1.3.0"),
            &mut again,
            &source(),
            NOW
        ),
        Err(Refusal::Replayed {
            serial: 8,
            highest: 9
        })
    );
}

#[test]
fn the_manifest_lives_at_the_channel_and_platform_path() {
    let s = source();
    assert_eq!(
        s.manifest_url(Channel::Beta, Platform::MacosAarch64)
            .as_str(),
        "https://updates.example.org/desktop/beta/macos-aarch64.json"
    );
    assert_eq!(
        s.signature_url(Channel::Stable, Platform::WindowsX86_64)
            .as_str(),
        "https://updates.example.org/desktop/stable/windows-x86_64.json.sig"
    );
    assert!(yapp_updater::UpdateSource::new("http://updates.example.org/").is_err());
}
