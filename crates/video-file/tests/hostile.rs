//! Random and changed files, from a fixed seed: whatever the bytes, reading them ends, with
//! a new file no longer than the old one and a little, or with an error.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::{Duration, Instant};

use fastrand::Rng;
use support::cleaned;
use yapp_video_file::samples::Recipe;

const SEED: u64 = 0x5EED_0536;

/// Whether `bytes` could be written again. What was must be sound.
fn passes(bytes: &[u8]) -> bool {
    let Ok(clean) = cleaned(bytes) else {
        return false;
    };
    assert!(clean.len() < bytes.len() + 1024, "a small file stays small");
    assert_eq!(cleaned(&clean).as_ref(), Ok(&clean), "and is read again");
    true
}

#[test]
fn one_cut_off_anywhere_never_panics() {
    for recipe in [Recipe::PHONE, Recipe::MP4] {
        let video = recipe.video();
        (0..video.len()).for_each(|n| {
            passes(&video[..n]);
        });
    }
}

#[test]
fn random_bytes_are_refused() {
    let mut rng = Rng::with_seed(SEED);
    for _ in 0..20_000 {
        let mut bytes: Vec<u8> = (0..rng.usize(..400)).map(|_| rng.u8(..)).collect();
        if rng.bool() && bytes.len() > 16 {
            bytes[..8].copy_from_slice(b"\0\0\0\x08ftyp");
            bytes[12..16].copy_from_slice(b"moov");
        }
        assert!(!passes(&bytes));
    }
}

#[test]
fn good_files_changed_at_random_never_panic() {
    let passed = change_for(Rng::with_seed(SEED), |n| n < 40_000);
    assert!(
        passed > 1_000,
        "only {passed} still read: too much was changed"
    );
}

/// As long as you like: `YAPP_FUZZ_SECONDS=60`, another seed each time. One that failed is
/// gone through again with `YAPP_FUZZ_SEED=0x…`.
#[test]
#[ignore = "takes as long as YAPP_FUZZ_SECONDS says"]
fn good_files_changed_at_random_for_longer() {
    let seconds = std::env::var("YAPP_FUZZ_SECONDS");
    let seconds = seconds.ok().and_then(|s| s.parse().ok()).unwrap_or(10);
    let seed = std::env::var("YAPP_FUZZ_SEED").ok().map(|seed| {
        u64::from_str_radix(seed.trim_start_matches("0x"), 16).expect("a seed as it's printed")
    });
    let seed = seed.unwrap_or_else(|| fastrand::u64(..));
    println!("seed {seed:#x}");
    let until = Instant::now() + Duration::from_secs(seconds);
    let passed = change_for(Rng::with_seed(seed), |_| Instant::now() < until);
    println!("{passed} still read");
}

/// Reads changed files while `more` says so of how many there were. Returns how many could
/// still be read.
fn change_for(mut rng: Rng, more: impl Fn(u32) -> bool) -> u32 {
    let good = [
        Recipe::PHONE.video(),
        Recipe::MP4.video(),
        Recipe {
            codec: *b"av01",
            ..Recipe::MP4
        }
        .video(),
        Recipe {
            index_first: true,
            ..Recipe::PHONE
        }
        .video(),
    ];
    let (mut n, mut passed) = (0, 0);
    while more(n) {
        let mut bytes = rng.choice(&good).unwrap().clone();
        for _ in 0..rng.usize(1..5) {
            change(&mut bytes, &mut rng);
        }
        passed += u32::from(passes(&bytes));
        n += 1;
    }
    passed
}

/// Changes a byte, a number, a name, or takes out or doubles a stretch.
fn change(bytes: &mut Vec<u8>, rng: &mut Rng) {
    if bytes.len() < 64 {
        return;
    }
    let at = rng.usize(..bytes.len() - 32);
    match rng.u8(..8) {
        0..3 => bytes[at] = rng.u8(..),
        3 => bytes[at] ^= 1 << rng.u8(..8),
        4 | 5 => {
            let odd = [0, 1, 7, 8, 0x7FFF_FFFF, 0x8000_0000, u32::MAX, u32::MAX - 7];
            let number = *rng.choice(&odd).unwrap();
            bytes[at..at + 4].copy_from_slice(&number.to_be_bytes());
        }
        6 => {
            bytes.drain(at..at + rng.usize(1..32));
        }
        _ => {
            let twice = bytes[at..at + rng.usize(1..32)].to_vec();
            bytes.splice(at..at, twice);
        }
    }
}

/// Tables that say they're huge cost no memory or time, and an index that is, isn't read.
#[test]
fn a_claimed_length_is_not_believed() {
    let video = Recipe::MP4.video();
    for name in [
        b"stts", b"stsz", b"stsc", b"stco", b"elst", b"stsd", b"stss", b"stps",
    ] {
        let mut huge = video.clone();
        let at = video.windows(4).position(|w| w == name).unwrap();
        let count = if name == b"stsz" { at + 12 } else { at + 8 };
        huge[count..count + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        let began = Instant::now();
        assert!(!passes(&huge), "{name:?}");
        assert!(began.elapsed() < Duration::from_secs(1), "{name:?}");
    }
    let mut large = b"\0\0\0\0moov".to_vec();
    large.resize(large.len() + (9 << 20), 0);
    assert!(!passes(&large));
}

#[test]
fn a_file_of_nothing_but_beginnings_ends() {
    let many = b"\0\0\0\x08free".repeat(1 << 20);
    let began = Instant::now();
    assert!(!passes(&many));
    assert!(began.elapsed() < Duration::from_secs(1));
}
