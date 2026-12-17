//! The manifest and its signature (ADR-0018 decisions 1 and 2): only bytes signed by
//! a key compiled into the app are read at all, and only a well-formed manifest passes.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use support::{bytes, key, manifest, sign, trusted};
use yapp_updater::{Channel, ManifestError, Platform, verify};

#[test]
fn a_manifest_signed_by_our_key_is_read() {
    let k = key(1);
    let b = bytes(&manifest("1.4.0", 7));
    let m = verify(&b, &sign(&k, &b), &trusted(&k, None)).unwrap();
    assert_eq!(m.channel, Channel::Beta);
    assert_eq!(m.platform, Platform::MacosAarch64);
    assert_eq!(m.version.to_string(), "1.4.0");
    assert_eq!(m.serial, 7);
    assert_eq!(m.size, 34_400_000);
}

#[test]
fn a_manifest_signed_by_another_key_is_refused() {
    let (ours, theirs) = (key(1), key(2));
    let b = bytes(&manifest("1.4.0", 7));
    assert_eq!(
        verify(&b, &sign(&theirs, &b), &trusted(&ours, None)),
        Err(ManifestError::NotOurSignature)
    );
}

#[test]
fn a_changed_byte_in_the_manifest_is_refused() {
    let k = key(1);
    let b = bytes(&manifest("1.4.0", 7));
    let sig = sign(&k, &b);
    let mut changed = b.clone();
    let at = changed.iter().position(|&c| c == b'7').unwrap();
    changed[at] = b'9';
    assert_eq!(
        verify(&changed, &sig, &trusted(&k, None)),
        Err(ManifestError::NotOurSignature)
    );
}

#[test]
fn the_next_key_can_take_over() {
    let (current, next) = (key(1), key(3));
    let b = bytes(&manifest("1.4.0", 7));
    let keys = trusted(&current, Some(&next));
    assert!(
        verify(&b, &sign(&current, &b), &keys).is_ok(),
        "the current key"
    );
    assert!(verify(&b, &sign(&next, &b), &keys).is_ok(), "the next key");
    assert_eq!(
        verify(&b, &sign(&key(4), &b), &keys),
        Err(ManifestError::NotOurSignature),
        "and no other"
    );
}

#[test]
fn a_signature_that_isnt_base64_or_64_bytes_is_refused() {
    let k = key(1);
    let b = bytes(&manifest("1.4.0", 7));
    let keys = trusted(&k, None);
    assert_eq!(
        verify(&b, "not base64!", &keys),
        Err(ManifestError::BadSignature)
    );
    assert_eq!(verify(&b, "AAAA", &keys), Err(ManifestError::BadSignature));
    // A trailing newline, as a `.sig` file written by hand has, is fine.
    assert!(verify(&b, &format!("{}\n", sign(&k, &b)), &keys).is_ok());
}

/// `change` made to a good manifest, then signed by our key: what verify says.
fn signed_after(change: impl FnOnce(&mut serde_json::Value)) -> Result<(), ManifestError> {
    let k = key(1);
    let mut v = manifest("1.4.0", 7);
    change(&mut v);
    let b = bytes(&v);
    verify(&b, &sign(&k, &b), &trusted(&k, None)).map(|_| ())
}

#[test]
fn a_manifest_with_unknown_fields_is_refused() {
    // Signed and strict: a field this build doesn't know may change what an update
    // means, so it isn't skipped (unlike the server's API, ADR-0007).
    let r = signed_after(|v| v["delta_from"] = "1.3.0".into());
    assert!(matches!(r, Err(ManifestError::Malformed(_))), "{r:?}");
    let r = signed_after(|v| v["channel"] = "nightly".into());
    assert!(matches!(r, Err(ManifestError::Malformed(_))), "{r:?}");
    let r = signed_after(|v| v["platform"] = "macos-x86_64".into());
    assert!(matches!(r, Err(ManifestError::Malformed(_))), "{r:?}");
}

#[test]
fn a_manifest_missing_a_field_or_with_a_bad_value_is_refused() {
    for field in ["version", "serial", "expires", "url", "size", "sha256"] {
        let r = signed_after(|v| {
            v.as_object_mut().unwrap().remove(field);
        });
        assert!(
            matches!(r, Err(ManifestError::Malformed(_))),
            "{field}: {r:?}"
        );
    }
    for (field, bad) in [
        ("version", "1.4"),
        ("sha256", "9F86D0"),
        (
            "sha256",
            "zz86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
        ),
        ("expires", "next week"),
        ("url", "not a url"),
    ] {
        let r = signed_after(|v| v[field] = bad.into());
        assert!(
            matches!(r, Err(ManifestError::Malformed(_))),
            "{field}={bad}: {r:?}"
        );
    }
}

#[test]
fn a_manifest_may_live_at_most_14_days() {
    assert_eq!(
        signed_after(|v| v["expires"] = "2027-01-03T11:00:01Z".into()),
        Err(ManifestError::LivesTooLong)
    );
    assert_eq!(
        signed_after(|v| v["expires"] = "2027-01-03T11:00:00Z".into()),
        Ok(()),
        "exactly 14 days"
    );
    assert_eq!(
        signed_after(|v| v["expires"] = "2026-12-20T11:00:00Z".into()),
        Err(ManifestError::LivesTooLong),
        "it must outlive its issue"
    );
}

#[test]
fn a_download_must_be_https_and_of_a_bounded_size() {
    assert_eq!(
        signed_after(|v| v["url"] = "http://updates.example.org/desktop/YAPP.dmg".into()),
        Err(ManifestError::NotHttps)
    );
    assert_eq!(
        signed_after(|v| v["size"] = 0.into()),
        Err(ManifestError::BadSize)
    );
    assert_eq!(
        signed_after(|v| v["size"] = (yapp_updater::MAX_DOWNLOAD_BYTES + 1).into()),
        Err(ManifestError::BadSize)
    );
}
