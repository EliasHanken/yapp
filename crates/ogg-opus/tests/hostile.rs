//! Random and changed files, from a fixed seed: whatever the bytes, reading them ends,
//! with an answer or an error, and what passes is what it says.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use fastrand::Rng;
use support::{FRAME, Page, file, pages};
use yapp_ogg_opus::{MAX_PACKET_SAMPLES, RATE, Recording, check};

const SEED: u64 = 0x5EED_0905;
const LONGEST: Duration = Duration::from_secs(5);

/// Reads `bytes` both ways; if they pass, checks what must then hold.
/// Returns whether they passed.
fn holds(bytes: &[u8]) -> bool {
    let checked = check(bytes, LONGEST);
    let read = Recording::read(bytes, LONGEST);
    let elsewhere = Recording::read_from_elsewhere(bytes, LONGEST);
    if let Ok(whole) = &elsewhere {
        is_sound(whole, bytes);
    }
    let Ok(whole) = read else {
        assert_eq!(checked, Err(read.unwrap_err()));
        return false;
    };
    assert_eq!(checked, Ok(whole.length()));
    assert_eq!(elsewhere.map(|w| w.samples()), Ok(whole.samples()));
    is_sound(&whole, bytes);
    true
}

/// What holds of anything read from `bytes`.
fn is_sound(whole: &Recording, bytes: &[u8]) {
    assert!(whole.length() > Duration::ZERO && whole.length() <= LONGEST);
    let packets: Vec<&[u8]> = whole.packets().collect();
    assert!(packets.iter().all(|p| !p.is_empty()));
    let kept: usize = packets.iter().map(|p| p.len()).sum();
    assert!(kept < bytes.len(), "no more kept than was sent");
    let most = (packets.len() * MAX_PACKET_SAMPLES) as u64;
    assert!(whole.samples() <= most.min(LONGEST.as_secs() * u64::from(RATE)));
}

#[test]
fn random_bytes_are_refused() {
    let mut rng = Rng::with_seed(SEED);
    for _ in 0..20_000 {
        let mut bytes: Vec<u8> = (0..rng.usize(..400)).map(|_| rng.u8(..)).collect();
        if rng.bool() && bytes.len() > 4 {
            bytes[..5].copy_from_slice(b"OggS\0");
        }
        assert!(!holds(&bytes));
    }
}

/// Good files with bytes changed, taken out, put in, doubled and cut: the checksums
/// catch nearly all of it.
#[test]
fn good_files_changed_at_random_never_panic() {
    let mut rng = Rng::with_seed(SEED);
    for _ in 0..20_000 {
        let mut bytes = file(&some_pages(&mut rng));
        for _ in 0..rng.usize(1..6) {
            change(&mut bytes, &mut rng);
        }
        holds(&bytes);
    }
}

/// The same, with every checksum right again afterwards, so the changes reach what is
/// behind them.
#[test]
fn changed_pages_with_right_checksums_never_panic() {
    let mut rng = Rng::with_seed(SEED);
    let mut passed = 0;
    for _ in 0..60_000 {
        let mut pages = some_pages(&mut rng);
        for _ in 0..rng.usize(1..4) {
            let at = rng.usize(..pages.len());
            change_page(&mut pages, at, &mut rng);
        }
        passed += usize::from(holds(&file(&pages)));
    }
    assert!(passed > 1_000, "some changes are harmless: {passed}");
    assert!(passed < 40_000, "most are not: {passed}");
}

fn some_pages(rng: &mut Rng) -> Vec<Page> {
    let packets: Vec<usize> = (0..rng.usize(1..4)).map(|_| rng.usize(1..6)).collect();
    pages(&packets, rng.u64(..FRAME - 400))
}

fn change(bytes: &mut Vec<u8>, rng: &mut Rng) {
    if bytes.is_empty() {
        return;
    }
    let at = rng.usize(..bytes.len());
    let end = (at + rng.usize(1..40)).min(bytes.len());
    match rng.u8(..5) {
        0 => bytes[at] = rng.u8(..),
        1 => drop(bytes.drain(at..end)),
        2 => bytes.insert(at, rng.u8(..)),
        3 => bytes.extend_from_within(at..end),
        _ => bytes.truncate(at),
    }
}

fn change_page(pages: &mut Vec<Page>, at: usize, rng: &mut Rng) {
    /// Numbers at the edges, where sums go wrong.
    const EDGES: [u64; 8] = [0, 1, 959, 960, 1 << 31, 1 << 63, u64::MAX - 1, u64::MAX];
    let count = pages.len();
    let page = &mut pages[at];
    match rng.u8(..12) {
        0 => page.flags = rng.u8(..8),
        1 => page.position = EDGES[rng.usize(..EDGES.len())],
        2 => {
            page.position = page
                .position
                .wrapping_add(rng.u64(..2000))
                .wrapping_sub(1000)
        }
        3 => page.number = rng.u32(..5),
        4 => page.stream = rng.u32(6..9),
        5 if !page.segments.is_empty() => {
            // The body stays as it was: the sizes lie.
            let s = rng.usize(..page.segments.len());
            page.segments[s] = [0, 1, 254, 255, rng.u8(..)][rng.usize(..5)];
        }
        6 => page.segments = (0..rng.usize(..256)).map(|_| rng.u8(..)).collect(),
        7 => page.segments.clear(),
        8 | 9 if !page.body.is_empty() => {
            let b = rng.usize(..page.body.len());
            page.body[b] = rng.u8(..);
        }
        10 => pages.swap(at, rng.usize(..count)),
        _ => {
            let again = pages[at].clone();
            pages.insert(rng.usize(..=count), again);
        }
    }
}
