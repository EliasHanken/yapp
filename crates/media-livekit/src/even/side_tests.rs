//! What each ear gets of a voice with a place, at the end of the mix: through the mixer a
//! call plays with, as the playout thread runs it.

use std::f64::consts::TAU;

use livekit::webrtc::native::playout_source::{PlayoutMix, PlayoutSource};

use super::side::{QUIETER_DB, Side, WIDEST, later};
use super::tests::{FRAME, RATE, db, hum, noise, plays_at, rms, speech};
use super::*;
use crate::noise::tests::counting;

/// What someone says, frame by frame.
pub(super) struct Says(pub(super) std::vec::IntoIter<i16>);

impl PlayoutSource for Says {
    fn fill(&mut self, samples: &mut [i16]) -> bool {
        for sample in samples {
            *sample = self.0.next().unwrap_or(0);
        }
        true
    }
}

pub(super) fn says(said: &[i16]) -> Box<Says> {
    Box::new(Says(Vec::from(said).into_iter()))
}

/// A voice as it was before there were places.
pub(super) struct Before(pub(super) Voice);

impl PlayoutProcessor for Before {
    fn process(&mut self, rate: i32, channels: usize, samples: &mut [i16]) {
        self.0.process(rate, channels, samples);
    }
}

/// With places used.
fn placed(places: &[(&str, f32)]) -> EvenVoices {
    let voices = EvenVoices::default();
    voices.places.set_on(true);
    for (who, angle) in places {
        voices.places.put(who, *angle);
    }
    voices
}

/// Both sides of what's played of `mix` for so many samples.
fn sides(mix: &PlayoutMix, samples: usize) -> [Vec<i16>; 2] {
    let mut sides = [Vec::new(), Vec::new()];
    for _ in 0..samples / FRAME {
        for pair in mix.mix(2).as_chunks::<2>().0 {
            sides[0].push(pair[0]);
            sides[1].push(pair[1]);
        }
    }
    sides
}

/// Left and right of everyone in `said` at once.
fn heard(voices: &EvenVoices, said: &[(&str, &[i16])]) -> [Vec<i16>; 2] {
    let mix = PlayoutMix::default();
    for (who, said) in said {
        mix.add_voice(says(said), Box::new(voices.voice(who, plays_at(100))));
    }
    sides(&mix, said[0].1.len())
}

/// The same without places in the way at all.
fn heard_before(said: &[(&str, &[i16])]) -> [Vec<i16>; 2] {
    let voices = EvenVoices::default();
    let mix = PlayoutMix::default();
    for (who, said) in said {
        let voice = Before(voices.voice(who, plays_at(100)));
        mix.add_voice(says(said), Box::new(voice));
    }
    sides(&mix, said[0].1.len())
}

/// How strong `hz` is in `samples`, and where in its wave it begins, in radians.
fn tone(samples: &[i16], hz: f64) -> (f64, f64) {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, sample) in samples.iter().enumerate() {
        let (sin, cos) = (TAU * hz * i as f64 / RATE as f64).sin_cos();
        re += f64::from(*sample) * cos;
        im -= f64::from(*sample) * sin;
    }
    (re.hypot(im), im.atan2(re))
}

/// How much louder the left side has `hz` than the right one, in dB, and how much sooner, in µs.
fn left_over_right([left, right]: &[Vec<i16>; 2], hz: f64) -> (f64, f64) {
    // A second, once it has settled.
    let last = |side: &[i16]| tone(&side[side.len() - RATE..], hz);
    let ((left, left_at), (right, right_at)) = (last(left), last(right));
    let apart = (left_at - right_at + TAU / 2.0).rem_euclid(TAU) - TAU / 2.0;
    (db(left / right), apart / (TAU * hz) * 1e6)
}

fn loudest(samples: &[i16]) -> i32 {
    let all = samples.iter().map(|s| i32::from(*s).abs());
    all.max().unwrap_or(0)
}

/// How sharp the sharpest corner is: a wave alone has gentle ones, and a click doesn't.
fn sharpest(samples: &[i16]) -> i32 {
    let corner = |w: &[i16]| i32::from(w[0]) - 2 * i32::from(w[1]) + i32::from(w[2]);
    samples.windows(3).map(|w| corner(w).abs()).max().unwrap()
}

#[test]
fn off_everything_plays_bit_for_bit_as_before_there_were_places() {
    let said = [
        speech(2, -26.0, 1.0),
        speech(2, -12.0, 1.3),
        noise(2, -30.0),
    ];
    let all = [("ann", &said[0][..]), ("bo", &said[1]), ("cy", &said[2])];
    let voices = placed(&[("ann", -30.0), ("bo", 20.0), ("cy", 5.0)]);
    voices.places.set_on(false);
    for some in [&all[..1], &all[1..2], &all[..]] {
        assert!(heard(&voices, some) == heard_before(some));
    }
    // And it's what nobody has asked for yet.
    assert!(heard(&EvenVoices::default(), &all) == heard_before(&all));
}

#[test]
fn in_the_middle_both_ears_hear_exactly_what_they_do_without_places() {
    let said = speech(2, -20.0, 1.0);
    let [left, right] = heard(&placed(&[("ann", 0.0)]), &[("ann", &said)]);
    assert!(left == right && left == said);
}

#[test]
fn the_far_ear_hears_it_later_and_quieter_by_as_much_as_intended() {
    // Low enough to tell which wave it is, and below the treble.
    let (low, high) = (hum(2, 300.0, -20.0), hum(2, 8_000.0, -20.0));
    for angle in [-WIDEST, -15.0, -4.0, 8.0, 20.0, WIDEST] {
        let voices = placed(&[("ann", angle)]);
        let (louder, sooner) = left_over_right(&heard(&voices, &[("ann", &low)]), 300.0);
        let (at_8k, _) = left_over_right(&heard(&voices, &[("ann", &high)]), 8_000.0);
        println!("{angle}°: {louder:.2} dB, {sooner:.0} µs; at 8 kHz {at_8k:.2} dB");

        let to_the_left = -f64::from(angle.signum());
        let part = f64::from(angle.abs()).to_radians().sin() * 2.0;
        let level = to_the_left * f64::from(QUIETER_DB) * part;
        assert!(
            (louder - level).abs() < 0.1,
            "{louder:.2} dB, not {level:.2}"
        );
        let time = to_the_left * f64::from(later(angle.abs())) * 1e6;
        assert!((sooner - time).abs() < 5.0, "{sooner:.0} µs, not {time:.0}");
        // The treble goes too, and gently.
        let cut = (at_8k - louder) * to_the_left;
        assert!(cut > part && cut < 7.0, "{cut:.1} dB more at 8 kHz");
    }
    assert!((later(WIDEST) * 1e6 - 261.0).abs() < 1.0);
}

#[test]
fn every_rate_has_the_same_sides() {
    for rate in [8_000, 16_000, 32_000, 44_100, 48_000, 96_000, 192_000] {
        let n = rate / 100;
        let mut side = Side::new(-WIDEST);
        let mut sides = [Vec::new(), Vec::new()];
        for frame in 0..100 {
            let mut samples = vec![0; 2 * n];
            for (i, sample) in samples[..n].iter_mut().enumerate() {
                let t = (frame * n + i) as f64 / rate as f64;
                *sample = ((TAU * 300.0 * t).sin() * 8_000.0) as i16;
            }
            assert!(side.spread(-WIDEST, rate as u32, &mut samples));
            for pair in samples.as_chunks::<2>().0 {
                sides[0].push(pair[0]);
                sides[1].push(pair[1]);
            }
        }
        let loud = |side: &[i16]| rms(&side[rate / 2..]);
        let apart = db(loud(&sides[0]) / loud(&sides[1]));
        assert!((apart - 3.0).abs() < 0.1, "{apart:.2} dB at {rate} Hz");
        // By how many samples they fit best.
        let miss = |by: usize| -> f64 {
            let pairs = sides[0][rate / 2 - by..].iter().zip(&sides[1][rate / 2..]);
            let quieter = 10f64.powf(-apart / 20.0);
            pairs
                .map(|(l, r)| (f64::from(*l) * quieter - f64::from(*r)).powi(2))
                .sum()
        };
        let best = (0..60)
            .min_by(|a, b| miss(*a).total_cmp(&miss(*b)))
            .unwrap();
        let meant = f64::from(later(WIDEST)) * rate as f64;
        assert!((best as f64 - meant).abs() <= 1.0, "{best} at {rate} Hz");
    }
}

#[test]
fn nobody_is_lost_in_one_ear_and_everybody_stays_as_loud() {
    let said = speech(3, -24.0, 1.0);
    for angle in [-1e9, -90.0, -WIDEST, -10.0, 10.0, WIDEST, 180.0, f32::NAN] {
        let ears = heard(&placed(&[("ann", angle)]), &[("ann", &said)]);
        let [left, right] = [rms(&ears[0]) / rms(&said), rms(&ears[1]) / rms(&said)];
        let both = db(((left * left + right * right) / 2.0).sqrt());
        let (left, right) = (db(left), db(right));
        println!("{angle}°: left {left:.2} dB, right {right:.2} dB, both {both:.2} dB");
        assert!(left.min(right) > -3.0, "{left:.2} and {right:.2} dB");
        assert!(both.abs() < 0.3, "{both:.2} dB");
    }
}

#[test]
fn two_people_add_up() {
    let (ann, bo) = (speech(2, -30.0, 1.0), speech(2, -30.0, 1.3));
    let voices = placed(&[("ann", -30.0), ("bo", 30.0)]);
    let both = heard(&voices, &[("ann", &ann), ("bo", &bo)]);
    let (ann, bo) = (
        heard(&voices, &[("ann", &ann)]),
        heard(&voices, &[("bo", &bo)]),
    );
    for ear in 0..2 {
        let off = (both[ear].iter().zip(&ann[ear]).zip(&bo[ear]))
            .map(|((both, ann), bo)| (i32::from(*both) - i32::from(*ann) - i32::from(*bo)).abs());
        assert!(off.max() <= Some(1), "but for rounding");
    }
}

/// As loud as a call lets anyone be, and then both at once.
#[test]
fn loud_ones_dont_clip_alone_or_together() {
    let voices = placed(&[("ann", -30.0), ("bo", -25.0)]);
    let ann = hum(2, 300.0, -4.0);
    let alone = heard(&voices, &[("ann", &ann)]);
    let ceiling = (limiter::CEILING * 32_768.0) as i32 + 1;
    assert!(loudest(&ann) > 28_000, "turned up, it would clip");
    assert!(loudest(&alone[0]) <= ceiling.max(loudest(&ann)));
    // Held back before the two ears part: they're as far apart as ever.
    let (louder, _) = left_over_right(&alone, 300.0);
    assert!((louder - 3.0).abs() < 0.1, "{louder:.2} dB");

    let cut = |ears: [Vec<i16>; 2]| {
        let all = ears.iter().flatten();
        all.filter(|s| s.unsigned_abs() >= 32_767).count()
    };
    // Two voices on one side, in the same ear. Evening out makes them -22 dBFS, and so loud
    // that the mixer can't hold all of it back, they're cut now and then without places too.
    for (dbfs, most) in [(-22.0, 0), (-18.0, 0), (-14.0, 10)] {
        let (ann, bo) = (speech(3, dbfs, 1.0), speech(3, dbfs, 1.3));
        let both = [("ann", &ann[..]), ("bo", &bo[..])];
        let (now, before) = (cut(heard(&voices, &both)), cut(heard_before(&both)));
        println!("{dbfs} dBFS: {now} samples at full scale, {before} without places");
        assert!(now <= most, "{now} at {dbfs} dBFS");
    }
}

#[test]
fn moving_someone_doesnt_click() {
    let said = hum(8, 440.0, -12.0);
    let voices = placed(&[("ann", 0.0)]);
    let mix = PlayoutMix::default();
    mix.add_voice(says(&said), Box::new(voices.voice("ann", plays_at(100))));
    let mut ears = sides(&mix, RATE / 2);
    for angle in [30.0, -30.0, 3.0, -3.0, 0.0, -17.0, 30.0] {
        voices.places.put("ann", angle);
        // The last ones on the way still.
        let moved = sides(&mix, if angle == -3.0 { 5 * FRAME } else { RATE / 2 });
        for (ear, moved) in ears.iter_mut().zip(moved) {
            ear.extend(moved);
        }
    }
    voices.places.set_on(false);
    let back = sides(&mix, RATE);
    assert!(back[0][RATE / 2..] == back[1][RATE / 2..], "in the middle");
    // The near ear's wave is this much higher at the most.
    let most = f64::from(sharpest(&said)) * 1.16 + 4.0;
    for (ear, back) in ears.iter_mut().zip(back) {
        ear.extend(back);
        let sharpest = f64::from(sharpest(ear));
        assert!(sharpest <= most, "{sharpest} over {most}");
    }
    // It would show: the same wave, from one place to the other at once.
    let [left, right] = heard(&placed(&[("ann", 30.0)]), &[("ann", &said)]);
    let jump = [&left[..RATE + 100], &right[RATE + 100..]].concat();
    assert!(f64::from(sharpest(&jump)) > 2.0 * most, "a jump is heard");
}

#[test]
fn whoever_comes_is_at_their_place_at_once_and_gone_from_it_in_another_room() {
    let voices = placed(&[("ann", -30.0)]);
    let said = hum(1, 300.0, -20.0);
    let [left, right] = heard(&voices, &[("ann", &said)]);
    let first = |ear: &[i16]| rms(&ear[..FRAME]);
    assert!(db(first(&left) / first(&right)) > 2.0);
    voices.enter("another");
    let [left, right] = heard(&voices, &[("ann", &said)]);
    assert!(left == right);
}

#[test]
fn what_has_no_direction_plays_as_before() {
    let voices = placed(&[("ann", -30.0)]);
    let said = speech(1, -20.0, 1.0);
    // Said aside to you: in the middle.
    let mix = PlayoutMix::default();
    mix.add_voice(says(&said), Box::new(voices.aside("ann", plays_at(100))));
    let [left, right] = sides(&mix, said.len());
    assert!(left == right && left == said);
    // Speakers, or a headset in a call, with one channel.
    let mix = PlayoutMix::default();
    mix.add_voice(says(&said), Box::new(voices.voice("ann", plays_at(100))));
    let one: Vec<i16> = (0..100).flat_map(|_| mix.mix(1)).collect();
    assert!(one == said);
}

#[test]
fn the_playout_thread_allocates_nothing() {
    let voices = placed(&[("ann", -30.0)]);
    let mut voice = voices.voice("ann", plays_at(100));
    let mut frame = [0; 2 * FRAME];
    let said = speech(1, -20.0, 1.0);
    // On macOS a lock makes room for itself the first time it's taken, and the voice has one.
    voice.process(RATE as i32, 1, &mut frame[..FRAME]);
    let (allocations, first) = counting::during(|| {
        for (n, said) in said.chunks(FRAME).enumerate() {
            // Still, moving, off and on again.
            let to = if n < 20 { -30.0_f32 } else { 30.0 };
            let at = &voice.side.as_ref().unwrap().1;
            at.look_at(to, !(50..70).contains(&n));
            frame[..FRAME].copy_from_slice(said);
            voice.process(RATE as i32, 1, &mut frame[..FRAME]);
            voice.spread(RATE as i32, &mut frame);
        }
    });
    assert_eq!(allocations, 0, "the first:\n{}", first.unwrap_or_default());
}
