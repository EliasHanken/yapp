use std::collections::VecDeque;
use std::sync::Arc;

use yapp_client_core::call::{Picture, ShareFrame};

use super::*;
use crate::videos::apart::shape::since_start;

const MS: fn(u64) -> Duration = Duration::from_millis;
const NS: fn(u64) -> Duration = Duration::from_nanos;
const RATE: u32 = 44_100;

/// What Media Foundation gave on Windows Server 2025 (10.0.26100) for a file without an edit
/// list: when each is due in its ticks, and how many samples there are of it.
struct Recorded {
    pictures: &'static [i64],
    sound: &'static [(i64, usize)],
}

/// halves.mp4, opened at its beginning.
const HALVES: Recorded = Recorded {
    pictures: &[0, 333_333, 666_667, 1_000_000, 1_333_333, 1_666_667],
    sound: &[
        (0, 910),
        (206_349, 941),
        (419_728, 941),
        (633_108, 940),
        (846_260, 941),
        (1_059_639, 941),
        (1_273_019, 941),
        (1_486_398, 941),
        (1_699_777, 940),
        (1_912_930, 941),
    ],
};

/// The same, opened at 300 ms.
const HALVES_LATER: Recorded = Recorded {
    pictures: HALVES.pictures,
    sound: &[
        (213_333, 910),
        (419_682, 941),
        (633_062, 941),
        (846_441, 940),
        (1_059_593, 941),
        (1_272_973, 941),
        (1_486_352, 941),
        (1_699_731, 941),
        (1_913_111, 940),
        (2_126_263, 941),
    ],
};

/// lead-in.mov, opened at its beginning. At 300 ms it was the same.
const LEAD_IN: Recorded = Recorded {
    pictures: &[666_666, 999_999, 1_333_333, 1_666_666, 1_999_999, 2_333_333],
    sound: &[
        (0, 1_024),
        (232_199, 1_024),
        (464_399, 1_024),
        (696_598, 1_024),
        (928_798, 1_024),
        (1_160_997, 1_024),
        (1_393_197, 1_024),
        (1_625_396, 1_024),
        (1_857_596, 1_024),
        (2_089_795, 1_024),
    ],
};

/// What was recorded. Each sample says which one of its file it is.
struct Replayed {
    pictures: VecDeque<Duration>,
    sound: VecDeque<Sound>,
}

impl Replayed {
    fn new(recorded: &Recorded) -> Box<Replayed> {
        let mut next = (recorded.sound[0].0 as f64 * f64::from(RATE) / 1e7).round() as usize;
        let sound = recorded.sound.iter().map(|(ticks, there)| {
            let samples = (next..next + there).flat_map(|n| [n as f32; 2]).collect();
            next += there;
            let at = since_start(*ticks);
            Sound { at, samples }
        });
        Box::new(Replayed {
            sound: sound.collect(),
            pictures: recorded.pictures.iter().map(|t| since_start(*t)).collect(),
        })
    }
}

impl Decoder for Replayed {
    fn frame(&mut self) -> Result<Option<Frame>, Refused> {
        let picture = ShareFrame {
            width: 0,
            height: 0,
            picture: Picture::Bgra(Arc::new(Vec::new())),
        };
        let at = self.pictures.pop_front();
        Ok(at.map(|at| Frame { at, picture }))
    }

    fn sound(&mut self) -> Result<Option<Sound>, Refused> {
        Ok(self.sound.pop_front())
    }

    fn goes_on(&self) -> bool {
        false
    }
}

/// When its pictures are due, in microseconds, and its sound.
fn cut(recorded: &Recorded, cuts: Cuts, from: Duration) -> (Vec<u128>, Vec<Sound>) {
    let mut decoder = Cutting::new(Replayed::new(recorded), cuts, from, Some(RATE));
    let pictures = std::iter::from_fn(|| decoder.frame().expect("a picture"));
    let pictures = pictures.map(|frame| frame.at.as_micros()).collect();
    let sound = std::iter::from_fn(|| decoder.sound().expect("sound")).collect();
    (pictures, sound)
}

/// `begins` for pictures and sound, and that they play for `length`.
fn from_there(pictures: Duration, sound: Duration, length: Duration) -> Cuts {
    let cut = |begins| Cut {
        begins,
        after: Duration::ZERO,
        length: Some(length),
    };
    Cuts {
        pictures: cut(pictures),
        sound: cut(sound),
    }
}

/// All that Windows gave, for each file as it is and cut further in, from its beginning and
/// from later on: no stretch is refused by YAPP, none is missing or there twice, and the first
/// sample is the one the file says, to the sample.
#[test]
fn what_windows_gives_is_cut_as_the_file_says() {
    const SECOND: Duration = Duration::from_secs(1);
    let halves = from_there(Duration::ZERO, NS(21_333_333), SECOND);
    let halves_cut = from_there(NS(266_666_666), NS(106_666_666), SECOND);
    let lead_in = from_there(NS(66_666_666), NS(47_891_156), SECOND);
    let lead_in_cut = from_there(NS(333_333_333), NS(140_770_975), SECOND);
    // The sample of the file that's heard first, and where in the video.
    let cases = [
        ("halves", &HALVES, halves, MS(0), 941, MS(0)),
        ("halves", &HALVES, halves, MS(100), 941 + 4_410, MS(100)),
        (
            "halves later",
            &HALVES_LATER,
            halves,
            MS(100),
            941 + 4_410,
            MS(100),
        ),
        ("halves cut", &HALVES, halves_cut, MS(0), 4_704, MS(0)),
        (
            "halves cut",
            &HALVES_LATER,
            halves_cut,
            MS(50),
            4_704 + 2_205,
            MS(50),
        ),
        ("lead-in", &LEAD_IN, lead_in, MS(0), 2_112, MS(0)),
        (
            "lead-in",
            &LEAD_IN,
            lead_in,
            MS(100),
            2_112 + 4_410,
            MS(100),
        ),
        ("lead-in cut", &LEAD_IN, lead_in_cut, MS(0), 6_208, MS(0)),
    ];
    for (name, recorded, cuts, from, first, at) in cases {
        let (_, sound) = cut(recorded, cuts, from);
        assert_eq!(sound[0].samples[0], first as f32, "{name} from {from:?}");
        assert!(
            sound[0].at.abs_diff(at) < NS(23_000),
            "{name}: {:?}",
            sound[0].at
        );
        let all = sound.iter().flat_map(|s| s.samples.iter().step_by(2));
        let all: Vec<f32> = all.copied().collect();
        assert!(all.windows(2).all(|two| two[1] == two[0] + 1.0), "{name}");
        let mut before = 0;
        for stretch in &sound {
            // Each is where those before it end.
            let due = at.as_secs_f64() + f64::from(before) / f64::from(RATE);
            let off = (stretch.at.as_secs_f64() - due).abs();
            assert!(off < 25e-6, "{name}: {:?} rather than {due}", stretch.at);
            before += stretch.samples.len() as u32 / 2;
        }
        assert!(sound.windows(2).all(|two| two[0].at < two[1].at), "{name}");
    }

    // The pictures, too, begin at 0 whatever the file begins with.
    let pictures = |recorded, cuts, from| cut(recorded, cuts, from).0;
    let all = [0, 33_333, 66_666, 100_000, 133_333, 166_666];
    assert_eq!(pictures(&HALVES, halves, MS(0)), all);
    assert_eq!(pictures(&HALVES_LATER, halves, MS(100)), all[3..]);
    let near = |are: Vec<u128>, due: &[u128]| {
        are.len() == due.len() && are.iter().zip(due).all(|(a, b)| a.abs_diff(*b) <= 1)
    };
    assert!(near(pictures(&LEAD_IN, lead_in, MS(0)), &all));
    assert!(near(pictures(&LEAD_IN, lead_in, MS(100)), &all[3..]));
    let cut_at_100 = from_there(MS(100), MS(0), SECOND);
    assert!(near(pictures(&HALVES, cut_at_100, MS(0)), &all[..3]));
}

/// A picture stays until the next, so a jump in between shows the one that's there, as on a
/// Mac. Some videos of a screen have only a few.
#[test]
fn the_picture_that_is_there_still_shows() {
    let pictures = |cuts, from| cut(&HALVES, cuts, from).0;
    let all = Cuts::default();
    assert_eq!(pictures(all, MS(110)), [110_000, 133_333, 166_666]);
    assert_eq!(pictures(all, MS(900)), [900_000], "the last one");
    let cuts = from_there(MS(110), MS(0), MS(50));
    assert_eq!(pictures(cuts, MS(0)), [0, 23_333]);
    assert_eq!(pictures(cuts, MS(40)), [40_000]);
    assert!(pictures(cuts, MS(60)).is_empty(), "beyond its end");
}

/// What comes after the last of it neither shows nor sounds, and isn't decoded for long.
#[test]
fn it_ends_where_the_file_says() {
    let cuts = from_there(NS(66_666_666), NS(47_891_156), MS(100));
    let (pictures, sound) = cut(&LEAD_IN, cuts, MS(0));
    assert_eq!(pictures.len(), 3);
    let there: usize = sound.iter().map(|s| s.samples.len() / 2).sum();
    assert_eq!(there, 4_410);
    let mut decoder = Cutting::new(Replayed::new(&LEAD_IN), cuts, MS(0), Some(RATE));
    while decoder.sound().expect("sound").is_some() {}
    let left = std::iter::from_fn(|| decoder.decoder.sound().expect("sound")).count();
    assert_eq!(left, 3, "no more was asked for");
    // Nor from beyond it.
    assert!(cut(&LEAD_IN, cuts, MS(100)).1.is_empty());
}

/// Sound that begins after the pictures.
#[test]
fn it_can_begin_later_than_the_video() {
    let mut cuts = Cuts::default();
    cuts.sound.after = MS(500);
    let first = |from| cut(&LEAD_IN, cuts, from).1.remove(0);
    assert_eq!((first(MS(0)).at, first(MS(0)).samples[0]), (MS(500), 0.0));
    assert_eq!(first(MS(600)).samples[0], 4_410.0);
    assert_eq!(opens_at(&cuts, MS(400)), Duration::ZERO);
    assert_eq!(opens_at(&cuts, MS(1_000)), MS(372));
}

/// Only rounding is evened out: a hole stays one, and what's due again is said to be, for YAPP
/// to refuse.
#[test]
fn a_hole_or_a_real_step_back_is_not_hidden() {
    let mut count = Count::new(Cut::default(), MS(0), 1_000);
    // Ten samples of 1 ms.
    let mut at = |ms| {
        let samples = vec![0.5; 20];
        let sound = Sound {
            at: MS(ms),
            samples,
        };
        count.heard(sound).expect("some").at
    };
    assert_eq!(
        [0, 12, 18, 33, 33, 0].map(&mut at),
        [0, 10, 20, 33, 33, 0].map(MS)
    );
}

/// Numbers no video has don't end the process.
#[test]
fn nothing_is_too_large_to_be_counted() {
    let most = Cut {
        begins: Duration::MAX,
        after: Duration::MAX,
        length: Some(Duration::MAX),
    };
    let cuts = Cuts {
        pictures: most,
        sound: most,
    };
    for from in [Duration::ZERO, Duration::MAX] {
        opens_at(&cuts, from);
        assert!(cut(&LEAD_IN, cuts, from).1.is_empty());
    }
}
