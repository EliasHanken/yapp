//! On a real chip where there is one: what it makes of drawn pictures, and the way back.

use super::*;

const WIDTH: usize = 1280;
const HEIGHT: usize = 720;

fn wanted(width: u32, height: u32, fps: u32) -> H264Wanted {
    H264Wanted {
        width,
        height,
        fps,
        start_bps: 4_000_000,
        max_bps: 10_000_000,
        goes_on: false,
        owes_ms: 0,
    }
}

/// Picture `n` of a drawing that moves.
fn drawn(n: usize) -> [Vec<u8>; 3] {
    let y = (0..WIDTH * HEIGHT)
        .map(|at| ((at % WIDTH + n * 4) ^ (at / WIDTH)) as u8)
        .collect();
    let colour = vec![128; WIDTH * HEIGHT / 4];
    [y, colour.clone(), colour]
}

fn encode(encoder: &mut OnChip, n: usize, key_frame: bool) -> (H264Outcome, Vec<u8>) {
    let [y, u, v] = &drawn(n);
    let picture = H264Picture {
        y,
        u,
        v,
        stride_y: WIDTH,
        stride_u: WIDTH / 2,
        stride_v: WIDTH / 2,
    };
    let mut coded = Vec::new();
    (encoder.encode(&picture, key_frame, &mut coded), coded)
}

/// The kinds of the units in a coded picture.
fn units(coded: &[u8]) -> Vec<u8> {
    let starts = coded
        .windows(4)
        .filter(|bytes| bytes.starts_with(&[0, 0, 1]));
    starts.map(|bytes| bytes[3] & 0x1f).collect()
}

#[test]
fn a_share_up_to_1080p60_is_for_the_chip_either_way_round() {
    for (width, height, fps) in [(1920, 1080, 60), (1080, 1920, 60), (1280, 720, 30)] {
        assert!(is_for_the_chip(&wanted(width, height, fps)), "{width}");
    }
    for (width, height, fps) in [(2560, 1440, 60), (1920, 1200, 60), (1920, 1080, 120)] {
        assert!(!is_for_the_chip(&wanted(width, height, fps)), "{width}");
    }
}

#[test]
fn only_geforce_is_used_for_now() {
    assert!(is_good(0x10de));
    let (amd, intel, microsoft) = (0x1002, 0x8086, 0x1414);
    assert!(![amd, intel, microsoft].into_iter().any(is_good));
}

#[test]
fn no_chip_is_no_encoder() {
    assert!(OnChip::open(wanted(1280, 720, 60), |_| false).is_none());
}

/// Every chip here, also those that "Automatic" leaves out. Says so and passes without one, as
/// on CI.
#[test]
fn a_chip_encodes_key_frames_when_asked_and_ends_cleanly() {
    const NVIDIA: u32 = 0x10de;
    const INTEL: u32 = 0x8086;
    const AMD: u32 = 0x1002;
    type Makers = fn(u32) -> bool;
    let chips: [(&str, Makers); 3] = [
        ("NVIDIA", |maker| maker == NVIDIA),
        ("Intel", |maker| maker == INTEL),
        ("AMD", |maker| maker == AMD),
    ];
    for (name, good) in chips {
        // Twice: the second finds nothing left of the first.
        for _ in 0..2 {
            let Some(mut encoder) = OnChip::open(wanted(1280, 720, 60), good) else {
                eprintln!("{name}: no encoder here, not tried");
                break;
            };
            encoder.set_rates(8_000_000, 60.0);
            // Faster than they'd come, so the rule for slow lines would leave some out.
            encoder.pace = Pace::new((2, 2), 60, u32::MAX);
            for n in 0..40 {
                let (outcome, coded) = encode(&mut encoder, n, n == 0 || n == 20);
                let key_frame = n == 0 || n == 20;
                let expected = match key_frame {
                    true => H264Outcome::CodedKeyFrame,
                    false => H264Outcome::Coded,
                };
                assert_eq!(outcome, expected, "{name}, {n}");
                let units = units(&coded);
                assert_eq!(units.contains(&5), key_frame, "{name}, {n}: {units:?}");
                if key_frame {
                    assert!(units.contains(&7) && units.contains(&8), "{units:?}");
                }
            }
            eprintln!("{name}: 40 pictures");
        }
    }
}

/// It took the whole program down with AMD's once, when a lost one was told to finish.
#[test]
fn one_that_is_lost_says_so_and_can_be_let_go_of() {
    /// Shuts its encoder after the third picture.
    struct Losing(windows::Encoder, usize);
    impl worker::Chip for Losing {
        type Error = ::windows::core::Error;

        fn set_rate(&mut self, bps: u32) -> Result<(), Self::Error> {
            self.0.set_rate(bps)
        }

        fn encode(
            &mut self,
            nv12: &[u8],
            key_frame: bool,
            coded: &mut Vec<u8>,
        ) -> Result<bool, Self::Error> {
            self.1 += 1;
            if self.1 == 4 {
                self.0.lose();
            }
            self.0.encode(nv12, key_frame, coded)
        }
    }

    let chips = windows::adapters().unwrap_or_default();
    for n in 0..chips.len() {
        let name = chips[n].name.clone();
        let opened = Worker::start(move || {
            let chips = windows::adapters()?;
            windows::Encoder::open(&chips[n], wanted(1280, 720, 60)).map(|e| Losing(e, 0))
        });
        let Ok(worker) = opened else {
            eprintln!("{name}: no encoder, not tried");
            continue;
        };
        let picture = || Picture {
            nv12: vec![100; WIDTH * HEIGHT * 3 / 2],
            ..Picture::default()
        };
        for _ in 0..3 {
            assert!(worker.encode(picture()).is_ok(), "{name}");
        }
        let why = worker.encode(picture()).err();
        eprintln!("{name}: {why:?}");
        assert!(why.is_some(), "{name}");
        drop(worker);
        // The next share has one again.
        let again = Worker::start(move || {
            let chips = windows::adapters()?;
            windows::Encoder::open(&chips[n], wanted(1280, 720, 60))
        });
        assert!(
            again.and_then(|worker| worker.encode(picture())).is_ok(),
            "{name}"
        );
    }
}

/// By hand: put the computer to sleep or restart the driver (Win+Ctrl+Shift+B) while it runs. It
/// says when a picture came late or not at all, and opens another encoder where one was lost.
/// `YAPP_CHIP_SECONDS` is how long (120).
///
/// `cargo test -p yapp-media-livekit --lib by_hand_through -- --ignored --nocapture`
#[test]
#[ignore = "by hand, with a sleep or a driver restart in it"]
fn by_hand_through_a_sleep_or_a_driver_restart() {
    let say = |what: String| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        println!("{} {what}", now.unwrap_or_default().as_millis());
    };
    let secs = std::env::var("YAPP_CHIP_SECONDS").ok();
    let secs = secs.and_then(|s| s.parse().ok()).unwrap_or(120);
    let every = std::time::Duration::from_micros(16_667);
    let (from, mut last) = (Instant::now(), Instant::now());
    let (mut n, mut came, mut opened) = (0, 0, 0);
    let mut encoder = None;
    while from.elapsed().as_secs() < secs {
        let encoding = encoder.get_or_insert_with(|| {
            opened += 1;
            let at = Instant::now();
            let encoder = OnChip::open(wanted(1280, 720, 60), is_good);
            say(format!(
                "open {opened}: {} after {:?}",
                encoder.is_some(),
                at.elapsed()
            ));
            encoder
        });
        let Some(chip) = encoding else {
            std::thread::sleep(std::time::Duration::from_millis(500));
            encoder = None;
            continue;
        };
        chip.set_rates(6_000_000, 60.0);
        let at = Instant::now();
        let (outcome, coded) = encode(chip, n % 40, came == 0);
        n += 1;
        if outcome == H264Outcome::Lost {
            say(format!("lost at picture {n}, after {:?}", at.elapsed()));
            encoder = None;
            continue;
        }
        if outcome != H264Outcome::Skipped {
            came += 1;
            if last.elapsed().as_millis() > 100 {
                say(format!(
                    "picture {n} ({} bytes): {:?} after the last",
                    coded.len(),
                    last.elapsed()
                ));
            }
            last = Instant::now();
        }
        if n % 600 == 0 {
            say(format!("{n} pictures, {came} came, {opened} opened"));
        }
        std::thread::sleep(every.saturating_sub(at.elapsed()));
    }
    say(format!("end: {n} pictures, {came} came, {opened} opened"));
}
