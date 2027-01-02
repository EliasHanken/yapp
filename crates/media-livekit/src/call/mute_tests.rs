//! What's said after a mute, or after you leave, as someone else in the call hears it:
//! nothing, however late the media server hears of it. And what's said right after an
//! unmute: as much of it as can be. Against a real LiveKit; skipped unless one is running (tests/calls.rs's header
//! says how).
//!
//! `YAPP_MUTE_ROUNDS` says how often (12 if not said; 60 for the numbers in
//! docs/benchmarks/voice.md).

use std::f64::consts::TAU;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use yapp_client_core::call::NoiseSuppression;
use yapp_domain::ChannelId;

use super::reconnect_tests::{Placed, Turn, placed_in, placed_through, turn};
use super::relay::Relay;
use super::*;
use crate::{Headless, Pace, SAMPLES_PER_FRAME};

/// What you say before you mute, and what nobody is to hear. Whole periods in 10 ms, so
/// one piece tells them apart.
const TALK_HZ: f64 = 400.0;
const WORD_HZ: f64 = 1_000.0;
const LOUDNESS: f64 = 8_000.0;

/// More of the word than this in 10 ms is the word, and not where what came before breaks
/// off: that has a little of every tone.
const SOME: f64 = 2.0;

/// How long you stay muted, and how long what's on its way takes to arrive and play out,
/// late messages too.
const MUTED: Duration = Duration::from_millis(500);
const SETTLES: Duration = Duration::from_millis(700);

/// How long the word is that's said right after an unmute.
const WORD: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Saying {
    Nothing,
    Talk,
    Word,
}

/// You, saying one thing or another as a microphone hands it over, and someone who listens.
struct Spoken {
    _turn: Turn,
    /// Unless you left.
    you: Option<Placed>,
    listener: Placed,
    channel: ChannelId,
    speaking: Headless,
    /// LiveKit's signalling for you, if not where it is.
    url: Option<String>,
    saying: Arc<AtomicU8>,
    /// How much of the word was heard in each piece that held some, in ms, and when.
    words: Arc<Mutex<Vec<(Instant, f64)>>>,
}

fn rounds() -> usize {
    let asked = std::env::var("YAPP_MUTE_ROUNDS").ok();
    asked.map_or(12, |rounds| rounds.parse().expect("a number"))
}

fn tone(hz: f64, n: u64, piece: &mut [i16]) {
    let start = n * SAMPLES_PER_FRAME as u64;
    for (i, sample) in piece.iter_mut().enumerate() {
        let at = (start + i as u64) as f64 / f64::from(SAMPLE_RATE);
        *sample = ((TAU * hz * at).sin() * LOUDNESS) as i16;
    }
}

/// How much of `piece` (10 ms) is the word, in ms.
fn ms_of_the_word(piece: &[i16]) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, sample) in piece.iter().enumerate() {
        let at = TAU * WORD_HZ * i as f64 / f64::from(SAMPLE_RATE);
        re += f64::from(*sample) * at.cos();
        im += f64::from(*sample) * at.sin();
    }
    10.0 * 2.0 * (re * re + im * im).sqrt() / piece.len() as f64 / LOUDNESS
}

impl Spoken {
    /// With LiveKit's signalling for you through `relay`, if there's one.
    async fn starts(relay: Option<&Relay>) -> Option<Spoken> {
        let turn = turn().await;
        let channel = ChannelId::new();
        let saying = Arc::new(AtomicU8::new(Saying::Talk as u8));
        let words = Arc::<Mutex<Vec<_>>>::default();
        let hear = {
            let words = words.clone();
            move |_: &str, piece: &[i16]| {
                let held = ms_of_the_word(piece);
                if held > SOME {
                    words.lock().unwrap().push((Instant::now(), held));
                }
            }
        };
        let say = {
            let saying = saying.clone();
            move |n: u64, piece: &mut [i16]| match saying.load(Ordering::SeqCst) {
                now if now == Saying::Talk as u8 => tone(TALK_HZ, n, piece),
                now if now == Saying::Word as u8 => tone(WORD_HZ, n, piece),
                _ => piece.fill(0),
            }
        };
        let listening = Headless {
            say: Arc::new(|_, piece| piece.fill(0)),
            hear: Some(Arc::new(hear)),
            pace: Pace::default(),
        };
        let speaking = Headless {
            say: Arc::new(say),
            hear: None,
            pace: Pace::Live,
        };
        let listener = placed_in(channel, listening).await?;
        let mut spoken = Spoken {
            _turn: turn,
            you: None,
            listener,
            channel,
            speaking,
            url: relay.map(|r| r.url.clone()),
            saying,
            words,
        };
        spoken.joins().await;
        Some(spoken)
    }

    /// You're in the call, and heard there.
    async fn joins(&mut self) {
        let speaking = self.speaking.clone();
        self.say(Saying::Word);
        self.you = placed_through(self.url.as_deref(), self.channel, speaking).await;
        let start = Instant::now();
        while self.heard_since(start).is_empty() {
            assert!(start.elapsed() < super::reconnect_tests::T, "never heard");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.say(Saying::Talk);
        tokio::time::sleep(SETTLES).await;
    }

    /// You press Leave. The call is over once what this answers is.
    fn leaves(&mut self) -> BoxFuture<'static, ()> {
        Box::new(self.you.take().expect("in the call").call).hang_up()
    }

    fn say(&self, what: Saying) {
        self.saying.store(what as u8, Ordering::SeqCst);
    }

    fn send(&self, send: bool) {
        let you = self.you.as_ref().expect("in the call");
        you.call.apply(CallControls {
            send,
            deafened: false,
            noise_suppression: NoiseSuppression::Off,
            even_voices: false,
            quieter_shares: false,
            voice_places: false,
        });
    }

    fn heard_since(&self, since: Instant) -> Vec<(Instant, f64)> {
        let words = self.words.lock().unwrap();
        words
            .iter()
            .filter(|(at, _)| *at >= since)
            .copied()
            .collect()
    }

    async fn over(mut self) {
        if self.you.is_some() {
            self.leaves().await;
        }
        Box::new(self.listener.call).hang_up().await;
    }
}

/// `values` in the middle, and from the least to the most.
fn spread(mut values: Vec<f64>) -> String {
    values.sort_by(f64::total_cmp);
    match values.as_slice() {
        [] => "none".into(),
        all @ [least, .., most] | all @ [least @ most] => {
            format!("{:.0} ({least:.0} to {most:.0})", all[all.len() / 2])
        }
    }
}

/// How much of what's said from a mute on is heard, in ms, for each mute that let some by.
async fn heard_after_muting(late: u64) -> Option<Vec<f64>> {
    let relay = Relay::start().await?;
    let spoken = Spoken::starts(Some(&relay)).await?;
    relay.slow_down(late);
    let mut heard = Vec::new();
    for _ in 0..rounds() {
        spoken.send(false);
        spoken.say(Saying::Word);
        let muted = Instant::now();
        tokio::time::sleep(MUTED).await;
        spoken.say(Saying::Talk);
        // What was said before that has been handed over.
        tokio::time::sleep(Duration::from_millis(50)).await;
        spoken.send(true);
        tokio::time::sleep(SETTLES).await;
        let some: f64 = spoken.heard_since(muted).iter().map(|(_, held)| held).sum();
        heard.extend((some > 0.0).then_some(some));
    }
    eprintln!(
        "muted {} times, one message in {late} late: heard after {}, ms of it: {}",
        rounds(),
        heard.len(),
        spread(heard.clone())
    );
    spoken.over().await;
    Some(heard)
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_said_after_a_mute_is_heard_however_late_the_server_knows() {
    let Some(on_time) = heard_after_muting(0).await else {
        return;
    };
    let late = heard_after_muting(2).await.unwrap();
    assert_eq!((on_time, late), (vec![], vec![]));
}

/// How much of what's said from Leave on is heard, in ms, for each leave that let some by, if
/// the call's end gets on only after `held_up`. After each you join again.
async fn heard_after_leaving(held_up: Duration) -> Option<Vec<f64>> {
    let relay = Relay::start().await?;
    let mut spoken = Spoken::starts(Some(&relay)).await?;
    let mut heard = Vec::new();
    for _ in 0..rounds() {
        relay.slow_down(2);
        let over = spoken.leaves();
        spoken.say(Saying::Word);
        let left = Instant::now();
        tokio::time::sleep(held_up).await;
        over.await;
        tokio::time::sleep(SETTLES).await;
        let some: f64 = spoken.heard_since(left).iter().map(|(_, held)| held).sum();
        heard.extend((some > 0.0).then_some(some));
        relay.slow_down(0);
        spoken.joins().await;
    }
    eprintln!(
        "left {} times, held up for {held_up:?}: heard after {}, ms of it: {}",
        rounds(),
        heard.len(),
        spread(heard.clone())
    );
    spoken.over().await;
    Some(heard)
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_said_after_you_leave_is_heard_however_long_leaving_takes() {
    let Some(at_once) = heard_after_leaving(Duration::ZERO).await else {
        return;
    };
    let held_up = heard_after_leaving(MUTED).await.unwrap();
    assert_eq!((at_once, held_up), (vec![], vec![]));
}

/// The first of what's said after an unmute counts most: "no" is over in 200 ms. Some of it
/// is lost on the way (docs/benchmarks/voice.md), and shutting the gate mustn't add to that.
#[tokio::test(flavor = "multi_thread")]
async fn a_word_said_right_after_an_unmute_is_heard() {
    let Some(spoken) = Spoken::starts(None).await else {
        return;
    };
    let (mut after, mut much) = (Vec::new(), Vec::new());
    for _ in 0..rounds() {
        spoken.send(false);
        spoken.say(Saying::Nothing);
        tokio::time::sleep(SETTLES).await;
        spoken.send(true);
        spoken.say(Saying::Word);
        let unmuted = Instant::now();
        tokio::time::sleep(WORD).await;
        spoken.say(Saying::Nothing);
        tokio::time::sleep(SETTLES).await;
        let heard = spoken.heard_since(unmuted);
        let (first, _) = heard.first().expect("heard at all");
        after.push((*first - unmuted).as_secs_f64() * 1000.0);
        much.push(heard.iter().map(|(_, held)| held).sum::<f64>());
    }
    eprintln!(
        "unmuted {} times: heard after {} ms, {} ms of {} ms",
        rounds(),
        spread(after),
        spread(much.clone()),
        WORD.as_millis()
    );
    spoken.over().await;
    much.sort_by(f64::total_cmp);
    assert!(much[much.len() / 2] > 80.0, "less than ever: {much:?}");
}
