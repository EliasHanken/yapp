//! Your voice and the people around you, through the processor as a call runs it: they're
//! turned down with Strong, you never are, and what was learned wrong mends itself.
//! Recorded speech (tests/fixtures/), which is dry, for you; the same across a made-up
//! room for the others. The clock stands still, and the suppressor changes nothing unless
//! a test says so, so what's measured is [`super::near`] alone.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use livekit::webrtc::native::capture_processing::CaptureProcessor as _;
use yapp_client_core::call::VoiceLevel;

use super::clock::{SharedClock, TestClock};
use super::gain_tests::{loudness, sentence};
use super::line::Line;
use super::near::Near;
use super::resample::Resampler;
use super::tests::{PanicsAt, across_a_room, offloaded_dfn3};
use super::{CaptureNoise, FRAME, IN_A_CALL, NoiseControl, RATE, Running};

/// How loud you are, and the people around you, in dBFS.
const YOU: f64 = -26.0;
const OTHERS: f64 = -36.0;
/// A sentence you say so softly that it's no louder than the others.
const SOFTLY: f64 = -37.0;

struct Mic {
    processor: CaptureNoise,
    control: NoiseControl,
}

impl Mic {
    fn with_strong() -> Mic {
        Mic::on(TestClock::still())
    }

    fn on(clock: SharedClock) -> Mic {
        let (processor, control) = CaptureNoise::with_clock(Some(IN_A_CALL), clock);
        let changes_nothing = Box::new(PanicsAt(usize::MAX));
        control.want(true);
        Mic {
            processor: processor.with_light(changes_nothing),
            control,
        }
    }

    /// One at which it's known how loud you and the others are.
    fn that_knows() -> Mic {
        let mut mic = Mic::with_strong();
        mic.learns();
        mic
    }

    fn learns(&mut self) {
        for _ in 0..8 {
            self.hears(&you(YOU), 2);
            self.hears(&others(OTHERS), 4);
        }
        self.hears(&you(YOU), 2);
    }

    /// `said` so many times over: how much louder each comes out, in dB.
    fn hears(&mut self, said: &[f32], times: usize) -> Vec<f64> {
        (0..times)
            .map(|_| {
                let mut out = said.to_vec();
                out.chunks_mut(FRAME)
                    .for_each(|f| self.processor.process_frame(f));
                loudness(&out) - loudness(said)
            })
            .collect()
    }
}

fn you(level: f64) -> Vec<f32> {
    sentence(level)
}

/// Someone else's sentence, from across the room.
fn others(level: f64) -> Vec<f32> {
    let far = across_a_room(&sentence(YOU), RATE);
    let gain = 10_f64.powf((level - loudness(&far)) / 20.0) as f32;
    far.iter().map(|s| s * gain).collect()
}

/// Nothing but the microphone's own noise.
fn nobody() -> Vec<f32> {
    (0..90 * FRAME)
        .map(|i| ((i * 7_919) % 7) as f32 - 3.0)
        .collect()
}

fn last(gains: &[f64]) -> f64 {
    *gains.last().unwrap()
}

#[test]
fn the_people_around_you_are_turned_down_and_you_are_not() {
    let mut mic = Mic::that_knows();
    let you_are = last(&mic.hears(&you(YOU), 2));
    let they_are = mic.hears(&others(OTHERS), 8);
    eprintln!("you {you_are:.1} dB, others {they_are:.1?}");
    // The first one is still held open, as it could have been you.
    for they_are in &they_are[2..] {
        assert!(you_are - they_are >= 8.0, "{you_are:.1}, {they_are:.1}");
        assert!(you_are - they_are <= 13.0, "softer, not gone");
    }
}

#[test]
fn a_soft_word_of_yours_comes_through_while_they_talk() {
    let mut mic = Mic::that_knows();
    let you_are = last(&mic.hears(&you(YOU), 2));
    mic.hears(&others(OTHERS), 8);
    let softly = mic.hears(&you(SOFTLY), 3);
    eprintln!("you {you_are:.1} dB, softly {softly:.1?}");
    assert!(softly[0] >= you_are - 6.0, "its first word: {softly:.1?}");
    assert!(softly[1] >= you_are - 1.0, "{softly:.1?}");
}

#[test]
fn alone_nothing_of_yours_is_turned_down_however_soft() {
    let mut mic = Mic::with_strong();
    let you_are = last(&mic.hears(&you(YOU), 8));
    for level in [SOFTLY, -45.0, YOU, -42.0] {
        let gains = mic.hears(&you(level), 4);
        assert!(gains.iter().all(|g| *g >= you_are - 1.0), "{gains:.1?}");
        mic.hears(&nobody(), 3);
    }
}

#[test]
fn a_new_microphone_turns_nobody_down_and_doesnt_start_loud() {
    for said in [you(YOU), others(YOU)] {
        let gains = Mic::with_strong().hears(&said, 12);
        assert!(gains[0].abs() <= 1.0, "as it is: {gains:.1?}");
        assert!(gains.iter().all(|g| *g >= -1.0), "{gains:.1?}");
    }
}

#[test]
fn at_a_known_microphone_you_are_as_loud_from_the_first_word() {
    let quiet = you(-38.0);
    let mut mic = Mic::with_strong();
    mic.hears(&quiet, 20);
    let level = mic.control.learned().unwrap();
    let settled = last(&mic.hears(&quiet, 1));
    assert!(settled >= 9.0, "{settled:.1} dB");

    let mut next_call = Mic::with_strong();
    next_call.control.new_microphone(Some(level));
    let first = next_call.hears(&quiet, 1)[0];
    assert!((first - settled).abs() <= 1.0, "{first:.1}, {settled:.1}");

    // At another one nothing is known.
    next_call.control.new_microphone(None);
    assert_eq!(next_call.control.learned(), None);
    let first = next_call.hears(&quiet, 1)[0];
    assert!(first <= 1.0, "{first:.1} dB");
}

/// The system's volume changed, or someone else sat at it last time.
#[test]
fn a_level_known_wrong_mends_itself_and_turns_nobody_down_meanwhile() {
    let settled = {
        let mut mic = Mic::with_strong();
        last(&mic.hears(&you(YOU), 20))
    };
    for known in [-8, -45] {
        let mut mic = Mic::with_strong();
        mic.control.new_microphone(Some(VoiceLevel::new(known)));
        let gains = mic.hears(&you(YOU), 25);
        eprintln!("known as {known}: {gains:.1?}, {settled:.1} settled");
        assert!(gains.iter().all(|g| *g >= -1.0), "{known}: {gains:.1?}");
        let off = (last(&gains) - settled).abs();
        assert!(off <= 1.5, "{known}: {off:.1} dB off");
    }
}

#[test]
fn if_nobody_near_talks_for_minutes_nobody_is_turned_down_until_you_do() {
    let mut mic = Mic::that_knows();
    let you_are = last(&mic.hears(&you(YOU), 2));
    let long = mic.hears(&others(OTHERS), 300);
    // For a minute and a half at least: you may only be listening.
    assert!(long[100] <= you_are - 8.0, "{:.1} dB", long[100]);
    assert!(last(&long) >= you_are - 1.0, "maybe you moved: {long:.1?}");
    // Then it's learned anew who is how loud.
    mic.learns();
    let they_are = last(&mic.hears(&others(OTHERS), 4));
    assert!(they_are <= you_are - 8.0, "{they_are:.1} dB");
}

/// As the gate has it hear nothing at all while you're muted ([`crate::gate`]).
#[test]
fn the_first_words_after_unmuting_are_whole_however_far_off() {
    let mut mic = Mic::that_knows();
    let you_are = last(&mic.hears(&you(YOU), 2));
    assert!(last(&mic.hears(&others(OTHERS), 4)) <= you_are - 8.0);
    mic.hears(&vec![0.0; 100 * FRAME], 1);
    let from_afar = mic.hears(&others(OTHERS), 1)[0];
    assert!(from_afar >= you_are - 1.0, "{from_afar:.1} dB");
}

/// On a real device capture stops while you're muted: there are no frames at all.
#[test]
fn a_gap_in_capture_opens_it_too_and_ends_what_the_line_held_open() {
    let clock = TestClock::still();
    let mut mic = Mic::on(clock.clone());
    mic.learns();
    let you_are = last(&mic.hears(&you(YOU), 2));
    assert!(last(&mic.hears(&others(OTHERS), 4)) <= you_are - 8.0);
    clock.advance(Duration::from_secs(5));
    let from_afar = mic.hears(&others(OTHERS), 1)[0];
    assert!(from_afar >= you_are - 1.0, "{from_afar:.1} dB");

    mic.control.silent_below(Some(-30));
    mic.hears(&you(YOU), 1);
    clock.advance(Duration::from_secs(5));
    let mut quiet = you(-60.0);
    (quiet.chunks_mut(FRAME)).for_each(|f| mic.processor.process_frame(f));
    assert!(quiet.iter().all(|s| *s == 0.0), "muted in between");
}

/// Off and Standard can't tell others by how they echo.
#[test]
fn without_strong_people_who_talk_for_long_while_you_listen_arent_taken_for_you() {
    let mut mic = Mic::with_strong();
    mic.control.want(false);
    mic.hears(&you(YOU), 10);
    let level = mic.control.learned().unwrap();
    mic.hears(&others(OTHERS - 4.0), 40);
    let now = mic.control.learned().unwrap();
    assert!(now.db().abs_diff(level.db()) <= 3, "{now:?}, not {level:?}");
}

/// Or it'd be wrong again in each call: someone else sat there, or you moved far off.
#[test]
fn a_level_nobody_near_has_had_for_minutes_is_forgotten_and_then_learned_anew() {
    let mut mic = Mic::with_strong();
    mic.control.new_microphone(Some(VoiceLevel::new(-20)));
    let far = others(-34.0);
    mic.hears(&far, 100);
    assert!(!mic.control.has_forgotten(), "you may only be listening");
    mic.hears(&far, 200);
    assert!(mic.control.has_forgotten());
    assert_eq!(mic.control.learned(), None);
    mic.hears(&you(YOU), 12);
    assert!(!mic.control.has_forgotten());
    let level = mic.control.learned().unwrap().db();
    assert!((-26..=-18).contains(&level), "{level}");
}

#[test]
fn only_strong_turns_people_down() {
    let mut mic = Mic::that_knows();
    mic.control.want(false);
    let you_are = last(&mic.hears(&you(YOU), 2));
    let they_are = mic.hears(&others(OTHERS), 6);
    assert!(
        they_are.iter().all(|g| (g - you_are).abs() <= 3.0),
        "{you_are:.1}, {they_are:.1?}"
    );
}

#[test]
fn it_works_at_the_microphones_own_rate() {
    for rate in [16_000, 44_100, 96_000] {
        let frame = (rate / 100) as usize;
        let at_rate = |said: &[f32]| {
            let mut resampler = Resampler::new(RATE, rate).unwrap();
            let mut out = vec![0.0; said.len() / FRAME * frame];
            for (said, out) in said.chunks(FRAME).zip(out.chunks_mut(frame)) {
                resampler.process(said, out);
            }
            out
        };
        let mut mic = Mic::with_strong();
        mic.processor.initialize(rate as i32, 1);
        let mut hears = |said: &[f32]| {
            let mut out = said.to_vec();
            out.chunks_mut(frame)
                .for_each(|f| mic.processor.process_frame(f));
            loudness(&out) - loudness(said)
        };
        let (you, others) = (at_rate(&you(YOU)), at_rate(&others(OTHERS)));
        let (mut you_are, mut they_are) = (0.0, 0.0);
        for _ in 0..8 {
            (0..2).for_each(|_| you_are = hears(&you));
            (0..4).for_each(|_| they_are = hears(&others));
        }
        eprintln!("{rate} Hz: you {you_are:.1} dB, others {they_are:.1} dB");
        assert!(you_are - they_are >= 8.0, "{rate} Hz");
    }
}

/// The whole of it, with the model.
#[test]
fn with_the_model_people_are_turned_down_too_and_your_soft_words_are_not() {
    let clock = TestClock::still();
    let (processor, control) = CaptureNoise::with_clock(Some(IN_A_CALL), clock.clone());
    control.offer_dfn3(Ok(offloaded_dfn3(clock)));
    control.want(true);
    let mut mic = Mic { processor, control };
    for _ in 0..6 {
        mic.hears(&you(YOU), 2);
        mic.hears(&others(OTHERS), 4);
    }
    let you_are = last(&mic.hears(&you(YOU), 2));
    let they_are = last(&mic.hears(&others(OTHERS), 5));
    let softly = mic.hears(&you(SOFTLY), 3);
    eprintln!("you {you_are:.1} dB, others {they_are:.1}, softly {softly:.1?}");
    assert!(you_are - they_are >= 8.0);
    assert!(softly[1] >= you_are - 3.0);
}

#[test]
fn under_the_line_you_set_its_silence_with_any_preset_and_the_meter_still_shows_it() {
    for strong in [true, false] {
        let mut mic = Mic::with_strong();
        mic.control.want(strong);
        mic.hears(&you(YOU), 8);
        mic.control.silent_below(Some(-30));
        let gains = mic.hears(&you(YOU), 3);
        assert!(last(&gains) >= -1.0, "you're over it: {gains:.1?}");
        let mut soft = you(-60.0);
        for _ in 0..3 {
            soft = you(-60.0);
            soft.chunks_mut(FRAME)
                .for_each(|f| mic.processor.process_frame(f));
        }
        assert!(soft.iter().all(|s| *s == 0.0), "strong: {strong}");
        assert!(mic.processor.judged_by_the_line().unwrap() > 0.0);
        mic.control.silent_below(None);
        assert!(mic.hears(&you(-60.0), 1)[0] >= -3.0, "automatic again");
    }
}

/// The line is a promise: whoever set it isn't heard under it, whatever else fails.
#[test]
fn if_the_volume_fails_the_line_you_set_still_holds() {
    let mut mic = Mic::with_strong();
    mic.processor = mic.processor.with_near(Near::that_panics());
    mic.control.silent_below(Some(-30));
    assert!(last(&mic.hears(&you(YOU), 2)) >= -0.1, "you're over it");
    assert_silent_under_it(&mut mic);
}

/// Frames a microphone shouldn't give, but might.
#[test]
fn the_line_holds_for_frames_of_any_length() {
    let mut mic = Mic::with_strong();
    mic.control.silent_below(Some(-30));
    let mut out = you(-60.0);
    for _ in 0..3 {
        out = you(-60.0);
        out.chunks_mut(FRAME / 2)
            .for_each(|f| mic.processor.process_frame(f));
    }
    assert!(out.iter().all(|s| *s == 0.0));
}

/// Or the line would let more by as the volume is learned, and less if it stopped.
#[test]
fn the_line_means_the_same_however_far_you_are_turned_up() {
    // Under it as the microphone gives it, and over it turned up.
    let quiet = you(-45.0);
    let peak = quiet.iter().fold(0.0_f32, |most, s| most.max(s.abs())) / 32_768.0;
    let line = (20.0 * peak.log10()) as i8 + 3;
    let mut mic = Mic::with_strong();
    mic.control.new_microphone(Some(VoiceLevel::new(-45)));
    assert!(last(&mic.hears(&quiet, 2)) >= 10.0);
    mic.control.silent_below(Some(line));
    let mut out = quiet.clone();
    for _ in 0..3 {
        out.copy_from_slice(&quiet);
        out.chunks_mut(FRAME)
            .for_each(|f| mic.processor.process_frame(f));
    }
    assert!(out.iter().all(|s| *s == 0.0));
}

/// Neither a fallback, another rate or microphone, nor another preset takes it away.
#[test]
fn the_line_stays_through_a_fallback_and_another_microphone() {
    let mut mic = Mic::with_strong();
    mic.processor = mic.processor.with_light(Box::new(PanicsAt(20)));
    mic.control.silent_below(Some(-30));
    assert_silent_under_it(&mut mic);
    assert_eq!(mic.control.running(), Running::GaveUp);
    mic.control.new_microphone(Some(VoiceLevel::new(-50)));
    assert_silent_under_it(&mut mic);
    mic.processor.initialize(44_100, 1);
    mic.processor.initialize(48_000, 1);
    assert_silent_under_it(&mut mic);
    mic.control.want(false);
    assert_silent_under_it(&mut mic);
}

/// Nothing may pass a line that failed; and with none set there's nothing to keep back.
#[test]
fn if_the_line_itself_fails_silence_goes_out_until_its_tried_again() {
    let mut mic = Mic::with_strong();
    mic.processor = mic.processor.with_line(Line::that_panics());
    mic.control.silent_below(Some(-30));
    let mut out = you(YOU);
    out.chunks_mut(FRAME)
        .for_each(|f| mic.processor.process_frame(f));
    assert!(out.iter().all(|s| *s == 0.0));
    assert!(mic.control.is_silenced(), "said");
    mic.control.silent_below(None);
    assert!(!mic.control.is_silenced());
    assert!(mic.hears(&you(YOU), 1)[0] >= -0.1);
    mic.control.silent_below(Some(-30));
    mic.control.try_the_line_again();
    assert!(mic.hears(&you(YOU), 1)[0] >= -0.5);
    assert!(!mic.control.is_silenced());
    assert_silent_under_it(&mut mic);
}

fn assert_silent_under_it(mic: &mut Mic) {
    let mut out = Vec::new();
    for _ in 0..3 {
        out = you(-60.0);
        out.chunks_mut(FRAME)
            .for_each(|f| mic.processor.process_frame(f));
    }
    assert!(out.iter().all(|s| *s == 0.0), "{:.1} dBFS", loudness(&out));
}
