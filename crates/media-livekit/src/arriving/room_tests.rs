//! The watch on a made-up room, where what the media server and the SDK do late, or not at
//! all, comes on cue. What the SDK does was read from its source (0.13): a track that is
//! announced is attached whether or not we still want it, and only giving it back takes it
//! off again.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

use super::*;

/// How often the room does something.
const TICK: Duration = Duration::from_millis(100);

/// When an announcement comes once the server sends a sound; `None`: never.
type Word = Option<Duration>;

#[derive(Debug)]
struct Voice {
    muted: bool,
    desired: bool,
    here: bool,
    /// The media server sends it.
    sent: bool,
    announced_at: Option<Instant>,
    /// For the times it will be sent, in turn; after that soon.
    words: VecDeque<Word>,
    /// Asks on their way to the server.
    asks: Vec<(Instant, bool)>,
    given_back: usize,
    heard_at: Option<Instant>,
}

#[derive(Debug, Default)]
struct State {
    voices: Vec<Voice>,
    reconnecting: bool,
    /// So long an ask is on its way. One isn't lost but by a reconnect.
    asks_take: Duration,
    silenced: u64,
}

#[derive(Debug, Clone, Default)]
struct Made(Arc<Mutex<State>>);

impl Made {
    fn new() -> Self {
        let made = Made::default();
        made.lock().asks_take = TICK / 2;
        made
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    /// Someone comes into the room, and is asked for: whether they're `muted`, and how their
    /// sound is announced each time it's sent.
    fn comes(&self, muted: bool, words: impl IntoIterator<Item = Word>) -> usize {
        let mut voice = Voice {
            muted,
            desired: true,
            here: false,
            sent: false,
            announced_at: None,
            words: words.into_iter().collect(),
            asks: Vec::new(),
            given_back: 0,
            heard_at: None,
        };
        voice.is_sent(true);
        let mut state = self.lock();
        state.voices.push(voice);
        state.voices.len() - 1
    }

    /// The room does what it does, and the watch looks after it, for as long as this lasts.
    fn runs(&self) -> [Going; 2] {
        let (room, seen, counted) = (self.clone(), self.clone(), self.clone());
        let ticks = async move {
            loop {
                tokio::time::sleep(TICK).await;
                room.lock().tick();
            }
        };
        let sounds = move || {
            let state = seen.lock();
            let all = (0..state.voices.len()).map(|n| Heard(seen.clone(), n));
            (!state.reconnecting).then(|| all.collect::<Vec<_>>())
        };
        let watch = keep_claimed(sounds, move || counted.lock().silenced);
        [tokio::spawn(ticks), tokio::spawn(watch)].map(Going)
    }

    fn is_heard(&self, voice: usize) -> bool {
        let heard_at = self.lock().voices[voice].heard_at;
        heard_at.is_some_and(|at| at.elapsed() <= TICK * 2)
    }
}

struct Going(tokio::task::JoinHandle<()>);

impl Drop for Going {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Voice {
    fn is_sent(&mut self, sent: bool) {
        if sent && !self.sent {
            let word = self.words.pop_front().unwrap_or(Some(TICK));
            // Nothing of it is announced before it's heard of.
            self.announced_at = word.map(|after| Instant::now() + after);
        }
        self.sent = sent;
    }
}

impl State {
    /// What was on its way as the connection dropped is lost; as it's back, the SDK sends
    /// what is desired by then.
    fn reconnects(&mut self, reconnecting: bool) {
        for voice in &mut self.voices {
            if reconnecting {
                voice.asks.clear();
            } else if self.reconnecting && voice.desired {
                voice.is_sent(true);
            }
        }
        self.reconnecting = reconnecting;
    }

    fn tick(&mut self) {
        let now = Instant::now();
        for voice in &mut self.voices {
            let (due, later) = voice.asks.drain(..).partition(|(at, _)| *at <= now);
            voice.asks = later;
            let mut due: Vec<(Instant, bool)> = due;
            due.sort_by_key(|(at, _)| *at);
            for (_, wanted) in due {
                voice.is_sent(wanted);
            }
            if voice.announced_at.is_some_and(|at| at <= now) && !voice.muted {
                voice.announced_at = None;
                voice.here = true;
            }
            if voice.sent && !voice.muted {
                match voice.here {
                    true => voice.heard_at = Some(now),
                    false => self.silenced += 10,
                }
            }
        }
    }
}

/// A voice as the watch sees it.
struct Heard(Made, usize);

impl Sound for Heard {
    fn sid(&self) -> TrackSid {
        format!("TR_{}", self.1).try_into().unwrap()
    }

    fn is_here(&self) -> bool {
        self.0.lock().voices[self.1].here
    }

    fn is_desired(&self) -> bool {
        self.0.lock().voices[self.1].desired
    }

    fn is_muted(&self) -> bool {
        self.0.lock().voices[self.1].muted
    }

    fn set_subscribed(&self, subscribed: bool) {
        let mut state = self.0.lock();
        let (arrives, lost) = (Instant::now() + state.asks_take, state.reconnecting);
        let voice = &mut state.voices[self.1];
        voice.desired = subscribed;
        if !subscribed {
            voice.here = false;
            voice.given_back += 1;
        }
        if !lost {
            voice.asks.push((arrives, subscribed));
        }
    }
}

const SOON: Duration = Duration::from_secs(8);

#[tokio::test(start_paused = true)]
async fn a_voice_nobody_was_told_of_is_heard() {
    let room = Made::new();
    let voice = room.comes(false, [None]);
    let _running = room.runs();
    tokio::time::sleep(SOON).await;
    assert!(room.is_heard(voice));
    assert_eq!(room.lock().voices[voice].given_back, 1);
}

#[tokio::test(start_paused = true)]
async fn one_that_never_comes_right_is_asked_for_less_and_less_often_but_never_given_up() {
    let room = Made::new();
    let voice = room.comes(false, [None; 100]);
    let _running = room.runs();
    let times = |room: &Made| room.lock().voices[voice].given_back;
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(times(&room) >= 3, "{room:?}");
    tokio::time::sleep(Duration::from_secs(290)).await;
    let so_far = times(&room);
    assert!(so_far < 15, "{so_far}");
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert!(times(&room) > so_far);
}

#[tokio::test(start_paused = true)]
async fn a_voice_told_of_just_after_it_was_given_back_is_heard() {
    // Wherever in that second the word comes.
    for late in (10..40).map(|n| TICK * n) {
        let room = Made::new();
        let voice = room.comes(false, [Some(late)]);
        let running = room.runs();
        tokio::time::sleep(SOON).await;
        assert!(room.is_heard(voice), "told of after {late:?}: {room:?}");
        drop(running);
    }
}

#[tokio::test(start_paused = true)]
async fn a_voice_given_back_as_the_connection_drops_is_heard_after_it() {
    for from in (10..40).map(|n| TICK * n) {
        let room = Made::new();
        let voice = room.comes(false, [None]);
        let running = room.runs();
        tokio::time::sleep(from).await;
        room.lock().reconnects(true);
        tokio::time::sleep(LOOK * 5).await;
        room.lock().reconnects(false);
        tokio::time::sleep(SOON).await;
        assert!(room.is_heard(voice), "gone from {from:?} on: {room:?}");
        drop(running);
    }
}

#[tokio::test(start_paused = true)]
async fn one_voice_nobody_was_told_of_leaves_those_who_are_muted_alone() {
    let room = Made::new();
    let muted = room.comes(true, []);
    let voice = room.comes(false, [None]);
    let _running = room.runs();
    tokio::time::sleep(SOON).await;
    assert!(room.is_heard(voice));
    assert_eq!(room.lock().voices[muted].given_back, 0);
    room.lock().voices[muted].muted = false;
    tokio::time::sleep(TICK * 2).await;
    assert!(room.is_heard(muted), "at once");
}

#[tokio::test(start_paused = true)]
async fn someone_who_unmutes_after_they_were_given_back_is_heard_at_once() {
    // Whenever that is between two looks.
    for later in 0..5 {
        let room = Made::new();
        let voice = room.comes(false, [None]);
        let running = room.runs();
        while room.lock().voices[voice].given_back == 0 {
            tokio::time::sleep(TICK).await;
        }
        room.lock().voices[voice].muted = true;
        tokio::time::sleep(SOON + TICK * later).await;
        room.lock().voices[voice].muted = false;
        tokio::time::sleep(TICK * 2).await;
        assert!(room.is_heard(voice), "{later}: {room:?}");
        tokio::time::sleep(SOON).await;
        assert_eq!(room.lock().voices[voice].given_back, 1, "{later}");
        drop(running);
    }
}

#[tokio::test(start_paused = true)]
async fn a_stray_frame_now_and_then_gives_nobody_back() {
    let room = Made::new();
    // Its first words take their time, as on a slow connection.
    let slow = room.comes(false, [Some(Duration::from_secs(9))]);
    room.lock().voices[slow].sent = false;
    let _running = room.runs();
    for _ in 0..8 {
        room.lock().silenced += 1;
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert_eq!(room.lock().voices[slow].given_back, 0);
}

/// Numbers without order, the same at every run.
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 33) % most
    }

    fn ticks(&mut self, most: u64) -> Duration {
        TICK * self.below(most) as u32
    }
}

/// The rule above all others: whatever went wrong, once it no longer does, everyone is heard
/// who isn't muted.
#[tokio::test(start_paused = true)]
async fn whatever_happened_nobody_stays_silent() {
    // 300 of them passed too, in 20 s.
    for seed in 0..60 {
        let (room, mut dice) = (Made::new(), Dice(seed));
        for _ in 0..4 {
            let words: Vec<Word> = (0..6)
                .map(|_| (dice.below(3) > 0).then(|| dice.ticks(30)))
                .collect();
            room.comes(dice.below(3) == 0, words);
        }
        let running = room.runs();
        for _ in 0..60 {
            {
                let mut state = room.lock();
                state.reconnects(dice.below(6) == 0);
                state.asks_take = dice.ticks(14);
                let one = dice.below(4) as usize;
                if dice.below(4) == 0 {
                    state.voices[one].muted ^= true;
                }
            }
            tokio::time::sleep(dice.ticks(20)).await;
        }
        {
            let mut state = room.lock();
            state.reconnects(false);
            state.asks_take = TICK / 2;
            for voice in &mut state.voices {
                (voice.muted, voice.words) = (false, VecDeque::new());
            }
        }
        // As long as it waits at most before it asks anew, twice.
        tokio::time::sleep((PATIENCE * 2_u32.pow(DOUBLINGS) + UNTIL_GONE + LOOK * 2) * 2).await;
        for voice in 0..4 {
            assert!(room.is_heard(voice), "seed {seed}, voice {voice}: {room:?}");
        }
        drop(running);
    }
}
