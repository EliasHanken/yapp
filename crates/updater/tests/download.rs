//! Checking a download as it arrives (ADR-0018 decision 4): never more than the signed
//! size, and the signed SHA-256 at the end. The caller throws away a file that fails.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use support::{NOW, bytes, installed, key, manifest, sign, source, trusted};
use yapp_updater::{DownloadCheck, DownloadError, Outcome, Serials, Update, decide, verify};

const FILE: &[u8] = b"test";

/// An update for [`FILE`]: its size and SHA-256 (of "test").
fn update() -> Update {
    let k = key(1);
    let mut v = manifest("1.4.0", 7);
    v["size"] = FILE.len().into();
    let b = bytes(&v);
    let m = verify(&b, &sign(&k, &b), &trusted(&k, None)).unwrap();
    match decide(
        &m,
        &installed("1.3.0"),
        &mut Serials::default(),
        &source(),
        NOW,
    )
    .unwrap()
    {
        Outcome::Update(u) => u,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_announced_bytes_pass() {
    let mut check = DownloadCheck::new(&update());
    check.feed(&FILE[..2]).unwrap();
    check.feed(&FILE[2..]).unwrap();
    assert_eq!(check.finish(), Ok(()));
}

#[test]
fn a_changed_byte_in_the_download_is_refused() {
    let mut check = DownloadCheck::new(&update());
    check.feed(b"tesT").unwrap();
    assert_eq!(check.finish(), Err(DownloadError::Mismatch));
}

#[test]
fn a_download_bigger_than_announced_is_cut_off() {
    let mut check = DownloadCheck::new(&update());
    check.feed(FILE).unwrap();
    assert_eq!(
        check.feed(b"!"),
        Err(DownloadError::TooBig { announced: 4 }),
        "at the first byte too many, not at the end"
    );
}

#[test]
fn a_short_download_is_refused() {
    let mut check = DownloadCheck::new(&update());
    check.feed(&FILE[..3]).unwrap();
    assert_eq!(
        check.finish(),
        Err(DownloadError::Short {
            received: 3,
            announced: 4
        })
    );
}

#[test]
fn an_interrupted_download_starts_clean() {
    {
        // The connection drops after two bytes: the caller deletes the partial file,
        // and this check goes with it.
        let mut first = DownloadCheck::new(&update());
        first.feed(&FILE[..2]).unwrap();
    }
    let mut again = DownloadCheck::new(&update());
    again.feed(FILE).unwrap();
    assert_eq!(again.finish(), Ok(()), "nothing carried over");
}
