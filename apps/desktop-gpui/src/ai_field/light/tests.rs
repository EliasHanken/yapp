//! The light's own time: what it does in each mood, and how often it's drawn for that.

use std::time::Duration;

use gpui::{Hsla, point};

use super::life::{ALONE, CREW, RESTS, WORKS};
use super::*;

const FIELD: [f32; 4] = [100.0, 600.0, 700.0, 146.0];

fn field() -> Bounds<Pixels> {
    let [x, y, wide, high] = FIELD.map(px);
    Bounds::new(point(x, y), size(wide, high))
}

/// A light, and the time that goes by for it.
struct Lives {
    life: Life,
    told: Told,
    now: Instant,
    seen: bool,
    less: bool,
}

impl Lives {
    fn new() -> Self {
        let told = Told {
            dark: true,
            lit: true,
            mood: Mood::Rest,
            tint: 0,
            home: Rc::default(),
            caret: None,
            typed: None,
            you: None,
        };
        let now = Instant::now();
        Lives {
            life: Life::new(&told, now),
            told,
            now,
            seen: true,
            less: false,
        }
    }

    /// Draws it whenever it asks for that, for `time`. How many pictures that were.
    fn goes_on(&mut self, time: Duration) -> usize {
        let ends = self.now + time;
        let mut pictures = 0;
        loop {
            pictures += 1;
            let next = (self.life).go_on(&self.told, self.now, self.seen, self.less);
            match next.map(|every| self.now + every) {
                Some(next) if next < ends => self.now = next,
                _ => break,
            }
        }
        self.now = ends;
        // The first was drawn for what was said, not because it asked.
        pictures - 1
    }

    fn says(&mut self, mood: Mood) {
        self.told.mood = mood;
    }

    fn moment(&self) -> Moment {
        self.life.at(Edge::new(field(), 18.0), self.less, self.now)
    }

    /// How bright it is at each place of the way round.
    fn round(&self) -> Vec<f32> {
        let (moment, edge) = (self.moment(), Edge::new(field(), 18.0));
        let all = (0..60).map(|i| i as f32 / 60.0);
        all.map(|s| {
            let at = edge.at(s * edge.long());
            moment.shines(s, [at.x.into(), at.y.into()]).1
        })
        .collect()
    }
}

const SECOND: Duration = Duration::from_secs(1);

fn most(of: &[f32]) -> f32 {
    of.iter().copied().fold(0.0, f32::max)
}

fn is_near(a: &[f32], b: &[f32], by: f32) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < by)
}

/// The limit of what may move at rest: 15 pictures in any second, and none once nobody did
/// anything for 30.
#[test]
fn at_rest_it_breathes_for_half_a_minute_and_no_more() {
    let mut lives = Lives::new();
    let first = lives.round();
    for second in 0..30 {
        let pictures = lives.goes_on(SECOND);
        assert!(pictures <= 15, "{pictures} in second {second}");
        if second < 20 {
            assert!(pictures >= 10, "it breathes: {pictures} in second {second}");
        }
        if second == 3 {
            assert!(!is_near(&first, &lives.round(), 0.03), "and that's seen");
        }
    }
    assert_eq!(lives.goes_on(60 * SECOND), 0);
}

#[test]
fn whatever_you_do_wakes_it_up() {
    let wakes: [fn(&mut Lives); 3] = [
        |lives| lives.told.you = Some(lives.now),
        |lives| lives.told.typed = Some(lives.now),
        |lives| {
            let far = point(px(5.0), px(5.0));
            assert!(lives.life.pointer(Some(far), field(), lives.now), "asks");
        },
    ];
    for (nth, wake) in wakes.into_iter().enumerate() {
        let mut lives = Lives::new();
        lives.goes_on(40 * SECOND);
        assert_eq!(lives.goes_on(5 * SECOND), 0, "{nth}");
        wake(&mut lives);
        assert!(lives.goes_on(5 * SECOND) > 40, "{nth}");
        lives.goes_on(25 * SECOND);
        assert_eq!(lives.goes_on(5 * SECOND), 0, "{nth}, and it rests again");
    }
}

#[test]
fn nothing_is_drawn_that_nobody_sees() {
    for mood in [
        Mood::Rest,
        Mood::Thinks,
        Mood::Builds { helpers: 3 },
        Mood::Done,
    ] {
        let mut lives = Lives::new();
        lives.goes_on(SECOND);
        lives.seen = false;
        lives.says(mood);
        assert_eq!(lives.goes_on(10 * SECOND), 0, "{mood:?}");
        // It goes on as it's seen again.
        lives.seen = true;
        assert!(lives.goes_on(SECOND) >= 10, "{mood:?}");
    }
}

#[test]
fn in_the_chat_there_is_none() {
    let mut lives = Lives::new();
    lives.goes_on(SECOND);
    lives.told.lit = false;
    lives.goes_on(SECOND);
    assert_eq!(lives.goes_on(10 * SECOND), 0);
    assert_eq!(most(&lives.round()), 0.0);
    let at = point(px(300.0), px(650.0));
    assert!(!lives.life.pointer(Some(at), field(), lives.now));
}

/// With less motion asked for it changes its colour and how bright it is, and then stands.
#[test]
fn with_less_motion_it_stands() {
    let mut lives = Lives::new();
    lives.less = true;
    assert_eq!(lives.goes_on(5 * SECOND), 0);
    for mood in [
        Mood::Thinks,
        Mood::Builds { helpers: 2 },
        Mood::Needs,
        Mood::Done,
    ] {
        lives.says(mood);
        lives.goes_on(4 * SECOND);
        let stands = lives.round();
        assert_eq!(lives.goes_on(5 * SECOND), 0, "{mood:?}");
        assert!(is_near(&stands, &lives.round(), 0.001), "{mood:?}");
    }
}

/// It works for as long as the agent does, whether you're there or not, as often as its ball.
#[test]
fn at_work_it_goes_on() {
    for mood in [Mood::Thinks, Mood::Builds { helpers: 0 }] {
        let mut lives = Lives::new();
        lives.says(mood);
        lives.goes_on(60 * SECOND);
        let pictures = lives.goes_on(10 * SECOND);
        assert!((280..=300).contains(&pictures), "{mood:?}: {pictures}");
    }
}

/// It stops and is warm all the way round, and stays so without a picture.
#[test]
fn it_waits_for_you_warm_and_still() {
    let mut lives = Lives::new();
    lives.says(Mood::Builds { helpers: 2 });
    lives.goes_on(3 * SECOND);
    lives.says(Mood::Needs);
    lives.goes_on(4 * SECOND);
    assert_eq!(lives.goes_on(30 * SECOND), 0);
    let all = lives.round();
    assert!(all.iter().all(|one| (one - all[0]).abs() < 0.01), "{all:?}");
    for i in 0..10 {
        let Hsla { h, s, .. } = lives.moment().color(i as f32 / 10.0);
        assert!((0.06..0.14).contains(&h) && s > 0.5, "{h} {s}");
    }
}

/// Once round as it's done, and then it's as calm as before.
#[test]
fn done_goes_round_once() {
    let mut lives = Lives::new();
    lives.says(Mood::Builds { helpers: 0 });
    lives.goes_on(5 * SECOND);
    lives.says(Mood::Done);
    let mut brightest = Vec::new();
    for _ in 0..5 {
        lives.goes_on(Duration::from_millis(330));
        let all = lives.round();
        let at = all.iter().position(|one| *one == most(&all));
        brightest.push(at.expect("one of them"));
    }
    // Not the first, as the heads are still going.
    assert!(brightest[1..4].is_sorted(), "{brightest:?}");
    lives.goes_on(4 * SECOND);
    assert!(most(&lives.round()) < 0.35);
    lives.goes_on(25 * SECOND);
    assert_eq!(lives.goes_on(10 * SECOND), 0);
}

/// Each helper has a light of its own, up to [`CREW`]. From there on it stays the same.
#[test]
fn helpers_have_a_light_each_up_to_five() {
    let with = |helpers| {
        let mut lives = Lives::new();
        lives.says(Mood::Builds { helpers });
        lives.goes_on(5 * SECOND);
        lives.round()
    };
    let bright = |helpers| with(helpers).iter().sum::<f32>();
    let most = CREW as u32;
    for helpers in 1..=most {
        assert!(bright(helpers) > bright(helpers - 1) + 1.0, "{helpers}");
    }
    assert_eq!(with(most), with(9));
}

/// It's brighter round the caret as you write, and that goes again.
#[test]
fn it_follows_what_you_write() {
    let mut lives = Lives::new();
    lives.goes_on(2 * SECOND);
    let edge = Edge::new(field(), 18.0);
    let at = |lives: &Lives, x: f32| {
        let along = x - FIELD[0] - 18.0;
        let p = edge.at(along);
        let moment = lives.moment();
        moment.bright(along / edge.long(), [p.x.into(), p.y.into()])
    };
    let before = at(&lives, 300.0);
    (lives.told.caret, lives.told.typed) = (Some(px(300.0)), Some(lives.now));
    lives.goes_on(Duration::from_millis(600));
    let (here, beside) = (at(&lives, 300.0), at(&lives, 700.0));
    assert!(
        here > before + 0.3 && here > beside + 0.3,
        "{here} {beside}"
    );
    lives.goes_on(4 * SECOND);
    assert!(at(&lives, 300.0) < 0.35);
}

/// It leans to the pointer, and from far away it doesn't.
#[test]
fn it_leans_to_the_pointer() {
    let mut lives = Lives::new();
    lives.goes_on(2 * SECOND);
    let sides = |lives: &Lives| {
        let all = lives.round();
        let half = all.len() / 2;
        // Top and right, and bottom and left.
        (
            all[..half].iter().sum::<f32>(),
            all[half..].iter().sum::<f32>(),
        )
    };
    let pointer = |lives: &mut Lives, x: f32, y: f32| {
        for _ in 0..10 {
            (lives.life).pointer(Some(point(px(x), px(y))), field(), lives.now);
            lives.goes_on(SECOND / 5);
        }
        sides(lives)
    };
    let (near, far) = pointer(&mut lives, 790.0, 610.0);
    assert!(near > far + 1.5, "{near} {far}");
    let (one, other) = pointer(&mut lives, 790.0, 20.0);
    assert!((one - other).abs() < 2.0, "{one} {other}");
}

#[test]
fn its_clocks_ring_together() {
    // The agent's ball is drawn in the same pictures, and at rest it's 12 a second.
    assert_eq!(WORKS.as_micros(), 33_333);
    assert!(SECOND.as_micros() / RESTS.as_micros() <= 15);
    assert!(ALONE < 30 * SECOND);
}

/// It's gone before the sheet under the field ends, which would cut it off there.
#[test]
fn it_goes_out_within_the_sheet() {
    /// How far the sheet goes on beside the field.
    const BESIDE: f32 = 16.0;
    let around = Bounds::new(point(px(0.0), px(0.0)), size(px(700.0), px(146.0)));
    let edge = Edge::new(around, 18.0);
    for dots in [GLOW, RIM] {
        for i in 0..200 {
            let at = edge.under(dots.under).at(i as f32 / 200.0 * edge.long());
            let (_, deep) = edge.between_sides(at, dots.deep);
            let dot = dots.at(deep);
            // Two times its softness away from a soft edge there's a fiftieth of it.
            let room = deep + BESIDE - dot.wide / 2.0;
            assert!(room > 2.0 * dot.soft, "{deep}: {room}");
        }
    }
}
