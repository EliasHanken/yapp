//! How a share steps back while people talk, measured: recorded speech (the noise suppression
//! tests' fixture) and made-up sounds as the voice, and a level so steady as the share that
//! each sample of it says how far it's turned down. The same for the room's voices, while
//! someone talks aside to you.

use std::sync::atomic::AtomicU8;

use livekit::webrtc::native::playout_processing::PlayoutProcessor as _;

use super::*;
use crate::even::tests::{FRAME, RATE, db, hum, noise, rms, speech, typing};
use crate::even::{EvenVoices, Voice};
use crate::share::sound::Playing;

/// Every sample of a share, left and right: -10 dBFS.
const LEVEL: i16 = 10_000;
/// The level of a share turned down by [`BACK`].
const DOWN_TO: f64 = 2_512.0;

/// You in a call, one frame at a time.
struct Listener {
    voices: EvenVoices,
    volume: Arc<AtomicU8>,
    share: Playing,
    now: Instant,
}

impl Listener {
    /// Hears a share of `sharer` at `percent`.
    fn of(sharer: &str, percent: u8) -> Listener {
        let voices = EvenVoices::default();
        voices.quieter().set_on(true);
        let volume = Arc::new(AtomicU8::new(percent));
        let share = Playing::new(volume.clone(), voices.quieter().step_back(sharer));
        let mut listener = Listener {
            voices,
            volume,
            share,
            now: Instant::now(),
        };
        // Past the first frame, which fades in.
        listener.hears(&mut [], 1);
        listener
    }

    fn voice(&self, of: &str, percent: u8) -> Voice {
        self.voices.voice(of, Arc::new(AtomicU8::new(percent)))
    }

    /// What's played of the share in `frames` frames, while each of `talking` says theirs, and
    /// nothing after it.
    fn hears(&mut self, talking: &mut [(&mut Voice, &[i16])], frames: usize) -> Vec<i16> {
        self.hears_a_share(talking, &vec![LEVEL; frames * FRAME])
    }

    /// Hears no share for `frames` frames, while `voice` says `said`.
    fn hears_no_share(&mut self, voice: &mut Voice, said: &[i16], frames: usize) {
        for n in 0..frames {
            let frame = said.get(n * FRAME..(n + 1) * FRAME);
            let mut frame = frame.map_or(vec![0; FRAME], <[i16]>::to_vec);
            voice.process(RATE as i32, 1, &mut frame);
            self.now += FRAME_TIME;
        }
    }

    /// The same, of a share that sends `sent`.
    fn hears_a_share(&mut self, talking: &mut [(&mut Voice, &[i16])], sent: &[i16]) -> Vec<i16> {
        let mut played = Vec::new();
        for (n, share) in sent.chunks(FRAME).enumerate() {
            for (voice, said) in talking.iter_mut() {
                let mut frame = said
                    .get(n * FRAME..(n + 1) * FRAME)
                    .map_or(vec![0; FRAME], <[i16]>::to_vec);
                voice.process(RATE as i32, 1, &mut frame);
            }
            let mut both: Vec<i16> = share.iter().flat_map(|s| [*s, *s]).collect();
            self.now += FRAME_TIME;
            self.share.play(self.now, 2, &mut both);
            assert!(both.chunks(2).all(|s| s[0] == s[1]), "left and right alike");
            played.extend(both.iter().step_by(2));
        }
        played
    }
}

const SECOND: usize = 100;
const FRAME_TIME: Duration = Duration::from_millis(10);

fn seconds(samples: usize) -> f64 {
    samples as f64 / RATE as f64
}

/// When `said` begins to be loud, and is loud last.
fn talks(said: &[i16]) -> (usize, usize) {
    let loudest = said.chunks(FRAME).map(rms).fold(0.0, f64::max);
    let loud = |frame: &[i16]| rms(frame) > loudest / 10.0;
    let first = said.chunks(FRAME).position(loud).unwrap();
    let last = said.chunks(FRAME).rposition(loud).unwrap();
    (first * FRAME, (last + 1) * FRAME)
}

/// A made-up voice at `hz`, as a vowel, for so many frames.
fn vowel(hz: f64, frames: usize, dbfs: f64) -> Vec<i16> {
    let peak = 10f64.powf(dbfs / 20.0) * 32_768.0;
    let length = frames * FRAME;
    (0..length)
        .map(|i| {
            let at = std::f64::consts::TAU * hz * i as f64 / RATE as f64;
            let sound: f64 = (1..6)
                .map(|n| (at * f64::from(n)).sin() / f64::from(n))
                .sum();
            // Comes and goes within 10 ms.
            let edge = (i.min(length - i) as f64 / FRAME as f64).min(1.0);
            (sound * edge * peak) as i16
        })
        .collect()
}

fn quiet(frames: usize) -> Vec<i16> {
    noise(1, -70.0)
        .into_iter()
        .cycle()
        .take(frames * FRAME)
        .collect()
}

/// Chords of plucked notes, one each `every` frames, with a drum.
fn music(seconds: usize, every: usize, dbfs: f64) -> Vec<i16> {
    let mut out = vec![0.0; seconds * RATE];
    let hiss = noise(1, -12.0);
    for (n, start) in (0..out.len()).step_by(every * FRAME).enumerate() {
        let root = 110.0 * 2f64.powf([0.0, 5.0, 7.0, 3.0][n / 4 % 4] / 12.0);
        for (i, sample) in out[start..].iter_mut().enumerate().take(2 * RATE) {
            let t = i as f64 / RATE as f64;
            let chord = [1.0, 1.26, 1.5, 2.0].map(|up| {
                let at = std::f64::consts::TAU * root * up * t;
                (at.sin() + (2.0 * at).sin() / 2.0 + (3.0 * at).sin() / 3.0) * (-3.0 * t).exp()
            });
            let drum = f64::from(hiss[i % RATE]) / 32_768.0 * (-40.0 * t).exp();
            *sample += chord.iter().sum::<f64>() / 4.0 + 4.0 * drum;
        }
    }
    let loud = (out.iter().map(|s| s * s).sum::<f64>() / out.len() as f64).sqrt();
    let scale = 10f64.powf(dbfs / 20.0) / loud * 32_768.0;
    out.iter()
        .map(|s| (s * scale).clamp(-32_768.0, 32_767.0) as i16)
        .collect()
}

/// `sound` as a microphone in the same room has it: fainter by `db`, later by so many frames,
/// with the room's noise.
fn from_the_loudspeakers(sound: &[i16], fainter: f64, frames: usize) -> Vec<i16> {
    let scale = 10f64.powf(-fainter / 20.0);
    let late = std::iter::repeat_n(0, frames * FRAME).chain(sound.iter().copied());
    late.zip(noise(1, -62.0).into_iter().cycle())
        .take(sound.len())
        .map(|(s, room)| (f64::from(s) * scale) as i16 + room)
        .collect()
}

fn mixed(one: &[i16], other: &[i16]) -> Vec<i16> {
    let mut mixed = one.to_vec();
    for (sample, more) in mixed.iter_mut().zip(other) {
        *sample = sample.saturating_add(*more);
    }
    mixed
}

/// How far down `played` is of `sent` at the most, in dB, over stretches of 0.1 s that have
/// sound in them.
fn furthest_down(played: &[i16], sent: &[i16]) -> f64 {
    let parts = played.chunks(10 * FRAME).zip(sent.chunks(10 * FRAME));
    parts
        .filter(|(_, sent)| rms(sent) > 0.003)
        .map(|(played, sent)| db(rms(played) / rms(sent)))
        .fold(0.0, f64::min)
}

#[test]
fn a_share_is_a_quarter_as_loud_within_a_moment_of_a_voice_and_back_after_the_last_word() {
    for even in [false, true] {
        for dbfs in [-40.0, -22.0] {
            let mut you = Listener::of("ada", 100);
            you.voices.set_on(even);
            let mut bo = you.voice("bo", 100);
            let mut said = quiet(SECOND);
            said.extend(speech(5, dbfs, 1.0));
            let (first, last) = talks(&said);
            let played = you.hears(&mut [(&mut bo, &said)], 10 * SECOND);

            let begins = played
                .iter()
                .position(|s| *s < LEVEL)
                .expect("it steps back");
            let down = (played.iter()).position(|s| f64::from(*s) < DOWN_TO * 1.03);
            let down = down.expect("all the way down");
            let up = played.iter().rposition(|s| f64::from(*s) < DOWN_TO * 1.03);
            let back = played.iter().rposition(|s| *s < LEVEL).unwrap() + 1;
            let [begins, down] = [begins, down].map(|at| seconds(at) - seconds(first));
            let [up, back] = [up.unwrap(), back].map(|at| seconds(at) - seconds(last));
            println!(
                "a voice at {dbfs} dBFS, evened out: {even}. Down from {begins:.2} s to {down:.2} s \
                 after the first sound, up from {up:.2} s to {back:.2} s after the last"
            );
            assert!(down <= 0.3, "down only after {down:.2} s");
            assert!((2.5..=3.0).contains(&back), "back after {back:.2} s");
            let least = f64::from(*played.iter().min().unwrap());
            assert!((least / DOWN_TO - 1.0).abs() < 0.02, "{least}");
        }
    }
}

#[test]
fn the_voice_itself_is_as_it_was() {
    let said = speech(4, -30.0, 1.0);
    for even in [false, true] {
        let heard = [false, true].map(|on| {
            let you = Listener::of("ada", 100);
            you.voices.quieter().set_on(on);
            you.voices.set_on(even);
            let mut bo = you.voice("bo", 100);
            let mut heard = said.clone();
            for frame in heard.chunks_mut(FRAME) {
                bo.process(RATE as i32, 1, frame);
            }
            heard
        });
        assert!(heard[0] == heard[1], "evened out: {even}");
    }
}

#[test]
fn it_stays_down_between_words_and_sentences() {
    // A word of 0.2 s and 1.3 s of nothing, over and over; and someone who says a sentence
    // of 0.8 s and then nothing for 1.4 s.
    let word = [vowel(130.0, 20, -20.0), quiet(130)].concat();
    let words = [quiet(20), word.repeat(12)].concat();
    let talk = [quiet(20), speech(10, -26.0, 1.0)].concat();
    for (what, said) in [("single words", words), ("talk", talk)] {
        let mut you = Listener::of("ada", 100);
        let mut bo = you.voice("bo", 100);
        let played = you.hears(&mut [(&mut bo, &said)], said.len() / FRAME);
        let most = f64::from(*played[5 * SECOND / 4 * FRAME..].iter().max().unwrap());
        let is = db(most / f64::from(LEVEL));
        println!("{what}: {is:.2} dB at the loudest in between");
        assert!(most < DOWN_TO * 1.03, "it pumps: {is:.2} dB");
    }
}

#[test]
fn it_goes_down_and_comes_back_without_a_click() {
    let mut you = Listener::of("ada", 100);
    let mut bo = you.voice("bo", 100);
    let word = |frames| [vowel(130.0, 30, -20.0), quiet(frames)].concat();
    // Some come back before it's all the way up again.
    let said = [quiet(20), word(200), word(230), word(350)].concat();
    let played = you.hears(&mut [(&mut bo, &said)], said.len() / FRAME);
    assert!(played.iter().any(|s| f64::from(*s) < DOWN_TO * 1.03));
    let step = played
        .windows(2)
        .map(|w| w[0].abs_diff(w[1]))
        .max()
        .unwrap();
    println!("largest step {step} of {LEVEL} from one sample to the next");
    assert!(step <= 3, "a jump of {step}");
}

/// A cough: a burst, a moment of voice, and breath.
fn cough() -> Vec<i16> {
    let burst: Vec<i16> = noise(1, -14.0)[..6 * FRAME].to_vec();
    let breath: Vec<i16> = noise(1, -30.0)[..12 * FRAME].to_vec();
    [burst, vowel(160.0, 7, -16.0), breath].concat()
}

/// A hiccup: a short, sudden sound with a pitch, and a little air.
fn hiccup() -> Vec<i16> {
    let air = noise(1, -35.0)[..4 * FRAME].to_vec();
    [vowel(220.0, 8, -18.0), air].concat()
}

fn louder(sound: &[i16], by: f64) -> Vec<i16> {
    let scale = 10f64.powf(by / 20.0);
    sound
        .iter()
        .map(|s| (f64::from(*s) * scale) as i16)
        .collect()
}

#[test]
fn a_click_typing_a_cough_a_hiccup_or_a_fan_change_nothing() {
    let click = {
        let mut click = quiet(5 * SECOND);
        for at in (RATE..5 * RATE).step_by(RATE) {
            click[at..at + 100].fill(20_000);
        }
        click
    };
    let coughs = [quiet(SECOND), cough(), quiet(20), cough(), quiet(SECOND)].concat();
    let fit = [quiet(SECOND), [cough(), quiet(5)].concat().repeat(8)].concat();
    let hiccups = [quiet(SECOND), [hiccup(), quiet(60)].concat().repeat(10)].concat();
    for (what, sound) in [
        ("silence", vec![0; RATE]),
        ("clicks", click),
        ("typing", typing(10)),
        ("loud typing", louder(&typing(10), 12.0)),
        ("a fan", noise(10, -30.0)),
        ("mains hum", hum(10, 100.0, -40.0)),
        ("two coughs", coughs),
        ("a fit of coughs", fit),
        ("hiccups", hiccups),
    ] {
        for even in [false, true] {
            let mut you = Listener::of("ada", 100);
            you.voices.set_on(even);
            let mut bo = you.voice("bo", 100);
            let played = you.hears(&mut [(&mut bo, &sound)], sound.len() / FRAME);
            let least = f64::from(*played.iter().min().unwrap());
            let is = db(least / f64::from(LEVEL));
            assert!(is == 0.0, "{what}, evened out: {even}: {is:.1} dB");
        }
    }
}

#[test]
fn typing_coughs_or_hiccups_after_the_last_word_dont_keep_it_down() {
    let said = [quiet(SECOND), speech(4, -26.0, 1.0)].concat();
    let (_, last) = talks(&said);
    for (what, after) in [
        ("nothing", quiet(5 * SECOND)),
        ("typing", typing(5)),
        ("coughs", [cough(), quiet(75)].concat().repeat(5)),
        ("hiccups", [hiccup(), quiet(88)].concat().repeat(5)),
    ] {
        let sound = [said.clone(), after].concat();
        let mut you = Listener::of("ada", 100);
        let mut bo = you.voice("bo", 100);
        let played = you.hears(&mut [(&mut bo, &sound)], sound.len() / FRAME);
        let back = played.iter().rposition(|s| *s < LEVEL).unwrap() + 1;
        let back = seconds(back) - seconds(last);
        println!("{what} after the last word: back after {back:.2} s");
        assert!((2.5..=3.1).contains(&back), "{what}: {back:.2} s");
    }
}

#[test]
fn someone_you_muted_or_nobody_at_all_changes_nothing() {
    let mut you = Listener::of("ada", 100);
    let mut muted = you.voice("bo", 0);
    let said = speech(5, -20.0, 1.0);
    let played = you.hears(&mut [(&mut muted, &said)], 5 * SECOND);
    assert!(played.iter().all(|s| *s == LEVEL));
    let mut heard = you.voice("cy", 10);
    let played = you.hears(&mut [(&mut heard, &said)], 5 * SECOND);
    assert!(played.iter().any(|s| *s < LEVEL), "turned down, but heard");
}

#[test]
fn switched_off_it_stays_as_it_is_and_comes_back_at_once() {
    let said = speech(5, -20.0, 1.0);
    let mut you = Listener::of("ada", 100);
    let mut bo = you.voice("bo", 100);
    you.voices.quieter().set_on(false);
    let played = you.hears(&mut [(&mut bo, &said)], 5 * SECOND);
    assert!(played.iter().all(|s| *s == LEVEL), "off");
    you.voices.quieter().set_on(true);
    let played = you.hears(&mut [(&mut bo, &said)], 2 * SECOND);
    assert!(f64::from(*played.last().unwrap()) < DOWN_TO * 1.03, "on");
    you.voices.quieter().set_on(false);
    let played = you.hears(&mut [(&mut bo, &said)], 2 * SECOND);
    let back = played.iter().position(|s| *s == LEVEL).expect("back");
    assert!(
        seconds(back) < 1.6,
        "still down after {:.2} s",
        seconds(back)
    );
}

#[test]
fn someone_who_leaves_in_the_middle_of_a_word_keeps_nothing_down() {
    let mut you = Listener::of("ada", 100);
    let mut bo = you.voice("bo", 100);
    let said = vowel(130.0, SECOND, -20.0);
    let word = [quiet(20), said].concat();
    let played = you.hears(&mut [(&mut bo, &word)], word.len() / FRAME);
    assert!(f64::from(*played.last().unwrap()) < DOWN_TO * 1.03);
    drop(bo);
    let played = you.hears(&mut [], 4 * SECOND);
    assert_eq!(*played.last().unwrap(), LEVEL);
}

#[test]
fn it_only_ever_turns_down_what_you_chose() {
    for percent in [0, 10, 70, 100] {
        let mut you = Listener::of("ada", percent);
        let mut bo = you.voice("bo", 200);
        let said = [speech(4, -20.0, 1.0), quiet(4 * SECOND)].concat();
        let played = you.hears(&mut [(&mut bo, &said)], 8 * SECOND);
        let yours = LEVEL / 100 * i16::from(percent);
        let [least, most] = [played.iter().min(), played.iter().max()].map(|s| *s.unwrap());
        assert_eq!(most, yours);
        let quarter = f64::from(yours) * DOWN_TO / f64::from(LEVEL);
        assert!((f64::from(least) - quarter).abs() <= 1.0, "{least}");
        // Closed while they talk: silent, and nothing opens it again.
        you.hears(&mut [(&mut bo, &said)], 2 * SECOND);
        you.volume.store(0, Ordering::Relaxed);
        you.hears(&mut [(&mut bo, &said)], 1);
        let played = you.hears(&mut [(&mut bo, &said)], 8 * SECOND);
        assert!(played.iter().all(|s| *s == 0), "closed at {percent} %");
    }
}

/// What the sharer's own microphone hears of the music they share, through loudspeakers.
#[test]
fn faint_music_in_the_sharers_microphone_changes_nothing() {
    let singing = mixed(&speech(12, -18.0, 1.1), &music(12, 50, -20.0));
    for (what, song) in [
        ("slow chords", music(12, 60, -16.0)),
        ("fast chords", music(12, 20, -14.0)),
        ("quiet chords", music(12, 40, -32.0)),
        ("a song with a singer", singing),
        ("only a singer", speech(12, -16.0, 1.0)),
    ] {
        for (fainter, late) in [(20.0, 0), (20.0, 15), (28.0, 5)] {
            let leaks = from_the_loudspeakers(&song, fainter, late);
            let mut you = Listener::of("ada", 100);
            let mut ada = you.voice("ada", 100);
            let played = you.hears_a_share(&mut [(&mut ada, &leaks)], &song);
            let down = furthest_down(&played, &song);
            assert!(down > -0.1, "{what}, {fainter} dB fainter: {down:.1} dB");
        }
    }
}

#[test]
fn whoever_shares_is_heard_over_their_music_and_so_is_anyone_else() {
    for loud in [-16.0, -24.0] {
        let song = music(12, 30, loud);
        let said = [quiet(3 * SECOND), speech(9, -22.0, 1.0)].concat();
        let talks_over_it = mixed(&said, &from_the_loudspeakers(&song, 24.0, 5));
        for who in ["ada", "bo"] {
            let mut you = Listener::of("ada", 100);
            let mut voice = you.voice(who, 100);
            let played = you.hears_a_share(&mut [(&mut voice, &talks_over_it)], &song);
            let after = 4 * RATE;
            let is = db(rms(&played[after..]) / rms(&song[after..]));
            println!("{who} talks over music at {loud} dBFS: it's at {is:.1} dB");
            assert!(is < -10.0, "{who}: {is:.1} dB");
        }
    }
}

/// It's only while their share is that loud that the sharer has to be.
#[test]
fn a_loud_moment_of_their_share_is_soon_forgotten() {
    let song = [music(3, 30, -10.0), music(9, 30, -34.0)].concat();
    let said = [quiet(5 * SECOND), speech(7, -32.0, 1.0)].concat();
    let mut you = Listener::of("ada", 100);
    let mut ada = you.voice("ada", 100);
    let played = you.hears_a_share(&mut [(&mut ada, &said)], &song);
    let is = db(rms(&played[7 * RATE..]) / rms(&song[7 * RATE..]));
    assert!(is < -11.0, "{is:.1} dB");
}

/// A share that's closed, or over, sends no more frames: how loud it was is forgotten.
#[test]
fn a_share_thats_over_makes_nobody_harder_to_hear() {
    let mut you = Listener::of("ada", 100);
    let quieter = you.voices.quieter().clone();
    you.hears_a_share(&mut [], &noise(2, -4.0));
    let mut bos = quieter.step_back("bo");
    let mut ada = you.voice("ada", 100);
    let said = [quiet(3 * SECOND), speech(3, -32.0, 1.0)].concat();
    let level = [LEVEL; FRAME];
    let (mut least, mut now) = (1.0_f32, you.now);
    for frame in said.chunks(FRAME) {
        now += FRAME_TIME;
        ada.process(RATE as i32, 1, &mut frame.to_vec());
        least = least.min(bos.next(now, &level));
    }
    assert!(
        (f64::from(least) - DOWN_TO / f64::from(LEVEL)).abs() < 0.01,
        "{least}"
    );
}

#[test]
fn a_share_that_comes_back_isnt_turned_down_for_what_was_said_meanwhile() {
    let mut you = Listener::of("ada", 100);
    let mut bo = you.voice("bo", 100);
    let said = speech(2, -22.0, 1.0);
    let down = you.hears(&mut [(&mut bo, &said)], 2 * SECOND);
    let to = *down.last().unwrap();
    assert!((f64::from(to) - DOWN_TO).abs() < 5.0, "he talks: {to}");

    // It's closed while he goes on, and opened again long after.
    you.hears_no_share(&mut bo, &said, 10 * SECOND);
    let back = you.hears(&mut [], 4 * SECOND);
    // Past the first frame, which fades in.
    let least = back[FRAME..].iter().min();
    assert_eq!(least, Some(&LEVEL), "nobody has talked for 8 s");

    // A short break in its frames while he talks doesn't bring it up.
    you.hears(&mut [(&mut bo, &said)], 2 * SECOND);
    you.hears_no_share(&mut bo, &said, 10);
    let on = *you.hears(&mut [], 1).last().unwrap();
    assert!((f64::from(on) - DOWN_TO).abs() < 5.0, "{on}");
}

#[test]
fn nothing_listens_for_a_voice_while_no_share_is_heard() {
    let mut you = Listener::of("ada", 100);
    let mut talk = you.voices.quieter().talk("bo", false);
    assert!(!talk.is_wanted(), "none has come since he's here");
    you.hears(&mut [], 1);
    assert!(talk.is_wanted());
    let goes_on = (0..10 * SECOND).filter(|_| talk.is_wanted()).count();
    assert!(goes_on <= SECOND, "the share is closed: {goes_on} frames");
    you.hears(&mut [], 1);
    assert!(talk.is_wanted(), "and open again");
}

/// The level of a voice turned down by [`ROOM_BACK`].
const ROOM_DOWN_TO: f64 = 5_012.0;

/// You in a call where ada talks aside to you, while bo speaks to the room.
struct Leaned {
    voices: EvenVoices,
    bo: Voice,
    /// Ada's track to the room, which goes on beside the other.
    usual: Voice,
    aside: Voice,
    now: Instant,
}

impl Leaned {
    /// You hear ada at `percent`.
    fn over(percent: u8) -> Leaned {
        let voices = EvenVoices::default();
        let at = |percent| Arc::new(AtomicU8::new(percent));
        Leaned {
            bo: voices.voice("bo", at(100)),
            usual: voices.voice("ada", at(percent)),
            aside: voices.aside("ada", at(percent)),
            voices,
            now: Instant::now(),
        }
    }

    /// What's played of bo, who's as steady as a share, and of what ada says aside.
    fn hears(&mut self, said: &[i16]) -> (Vec<i16>, Vec<i16>) {
        let (mut room, mut aside) = (Vec::new(), said.to_vec());
        for said in aside.chunks_mut(FRAME) {
            self.now += FRAME_TIME;
            let mut silence = vec![0; FRAME];
            (self.usual).play(self.now, RATE as i32, 1, &mut silence);
            self.aside.play(self.now, RATE as i32, 1, said);
            room.extend(self.room_hears(&[LEVEL; FRAME]));
        }
        (room, aside)
    }

    fn room_hears(&mut self, said: &[i16]) -> Vec<i16> {
        let mut said = said.to_vec();
        self.bo.play(self.now, RATE as i32, 1, &mut said);
        said
    }
}

#[test]
fn the_room_is_half_as_loud_while_someone_talks_aside_to_you_and_their_word_is_as_it_was() {
    for dbfs in [-40.0, -22.0] {
        let mut you = Leaned::over(100);
        let said = [quiet(SECOND), speech(5, dbfs, 1.0), quiet(4 * SECOND)].concat();
        let (first, last) = talks(&said);
        let (room, aside) = you.hears(&said);
        assert!(aside == said, "the word said aside is touched");

        let is_down = |s: &i16| f64::from(*s) < ROOM_DOWN_TO * 1.03;
        let down = room.iter().position(is_down).expect("all the way down");
        let down = seconds(down) - seconds(first);
        let back = room.iter().rposition(|s| *s < LEVEL).unwrap() + 1;
        let back = seconds(back) - seconds(last);
        println!("aside at {dbfs} dBFS: down after {down:.2} s, back after {back:.2} s");
        assert!(down <= 0.3, "down only after {down:.2} s");
        assert!((1.8..=2.4).contains(&back), "back after {back:.2} s");
        let least = f64::from(*room.iter().min().unwrap());
        assert!((least / ROOM_DOWN_TO - 1.0).abs() < 0.02, "{least}");
        let steps = room.windows(2).map(|w| w[0].abs_diff(w[1]));
        assert!(steps.max().unwrap() <= 3, "a click");
    }
}

/// Evened out they're as loud as anyone, and the room still steps back from there.
#[test]
fn the_room_steps_back_with_everyone_equally_loud_too() {
    let mut you = Leaned::over(100);
    you.voices.set_on(true);
    let (room, _) = you.hears(&[quiet(SECOND), speech(5, -30.0, 1.0)].concat());
    let least = f64::from(*room.iter().min().unwrap());
    assert!((least / ROOM_DOWN_TO - 1.0).abs() < 0.02, "{least}");
}

#[test]
fn what_someone_shares_steps_back_for_what_is_said_aside_as_far_as_ever() {
    let mut you = Listener::of("cy", 100);
    let mut ada = you.voices.aside("ada", Arc::new(AtomicU8::new(100)));
    let said = [quiet(SECOND), speech(4, -22.0, 1.0)].concat();
    let played = you.hears(&mut [(&mut ada, &said)], 5 * SECOND);
    let least = f64::from(*played.iter().min().unwrap());
    assert!((least / DOWN_TO - 1.0).abs() < 0.02, "{least}");
}

#[test]
fn the_room_stays_as_it_is_for_what_is_said_to_the_room() {
    let mut you = Listener::of("ada", 100);
    let (mut bo, mut cy) = (you.voice("bo", 100), you.voice("cy", 100));
    let (mut said, before) = (speech(5, -22.0, 1.0), speech(5, -22.0, 1.1));
    let mut heard = before.clone();
    for (bos, cys) in said.chunks_mut(FRAME).zip(heard.chunks_mut(FRAME)) {
        // With a share too, for which it's listened to.
        you.hears(&mut [], 1);
        bo.process(RATE as i32, 1, bos);
        cy.process(RATE as i32, 1, cys);
    }
    assert!(heard == before);
}

#[test]
fn typing_aside_or_someone_you_muted_doesnt_turn_the_room_down() {
    for (what, percent, sound) in [
        ("typing", 100, typing(5)),
        ("a fan", 100, noise(5, -30.0)),
        ("muted", 0, speech(5, -20.0, 1.0)),
    ] {
        let (room, _) = Leaned::over(percent).hears(&sound);
        assert!(room.iter().all(|s| *s == LEVEL), "{what}");
    }
}

/// Also with "Quieter while people talk" off, as it is here: that's about shares.
#[test]
fn faint_music_in_the_microphone_of_who_talks_aside_doesnt_turn_the_room_down() {
    let song = speech(8, -16.0, 1.0);
    let leaks = from_the_loudspeakers(&song, 20.0, 5);
    let mut you = Leaned::over(100);
    let mut share = Playing::new(
        Arc::new(AtomicU8::new(100)),
        you.voices.quieter().step_back("ada"),
    );
    let mut room = Vec::new();
    for (song, leak) in song.chunks(FRAME).zip(leaks.chunks(FRAME)) {
        share.play(you.now, 1, &mut song.to_vec());
        room.extend(you.hears(leak).0);
    }
    assert!(room.iter().all(|s| *s == LEVEL));
}

#[test]
fn whoever_goes_in_the_middle_of_a_word_aside_keeps_the_room_down_no_longer() {
    let mut you = Leaned::over(100);
    let (room, _) = you.hears(&[quiet(20), vowel(130.0, SECOND / 2, -20.0)].concat());
    assert!(f64::from(*room.last().unwrap()) < ROOM_DOWN_TO * 1.03);
    let mut last = 0;
    for _ in 0..3 * SECOND {
        you.now += FRAME_TIME;
        last = *you.room_hears(&[LEVEL; FRAME]).last().unwrap();
    }
    assert_eq!(last, LEVEL);
}

/// One whose sound wasn't there meanwhile, as you had muted them.
#[test]
fn a_voice_that_comes_back_isnt_turned_down_for_what_was_said_aside_meanwhile() {
    let mut you = Leaned::over(100);
    you.hears(&[quiet(20), vowel(130.0, SECOND / 2, -20.0)].concat());
    you.now += Duration::from_secs(8);
    // Past the first frame, which goes there evenly.
    you.room_hears(&[LEVEL; FRAME]);
    assert!(you.room_hears(&[LEVEL; FRAME]).iter().all(|s| *s == LEVEL));
}
