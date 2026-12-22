//! Playing a recording, on a thread of its own. It stops when the [`Playing`] is dropped.
//!
//! While it plays, a call doesn't hear you. So it always ends, whatever happens to that
//! thread or to the speakers: see [`EndsAnyhow`] and [`Patience`].

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use yapp_media_livekit::clips::{self, Player};

use super::devices::Devices;

/// How often it decodes ahead: less than the player decodes at once.
const TICK: Duration = Duration::from_millis(50);
/// Speakers that took no sound for this long, opening them included, won't.
const STUCK_AFTER: Duration = Duration::from_secs(3);
/// The most that one look at it counts for: after a longer time without one the computer
/// slept or the app was paused, and the speakers had no chance either.
const LONGEST_LOOK: Duration = Duration::from_millis(500);
/// How long the speakers stay open once it's stopped, for its last sound to fade out.
const FADES_OUT: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CantPlay {
    /// It's no recording, or not a whole one.
    Damaged,
    /// The speakers can't be used, and why.
    Speakers(String),
}

#[derive(Default)]
struct Shared {
    place: Mutex<Place>,
    /// How often the speakers were found to have taken more.
    moved: AtomicU64,
    /// Nobody listens any more: not another sound, even from speakers that open only now.
    stopped: AtomicBool,
    /// Set once: it played to its end, or why it couldn't.
    end: OnceLock<Result<(), CantPlay>>,
}

/// How far into the recording it is.
#[derive(Default)]
struct Place {
    at: Duration,
    /// How many jumps were asked for: where the speakers are before they've made them all
    /// is no news.
    jumps: u64,
}

impl Shared {
    fn place(&self) -> MutexGuard<'_, Place> {
        // Nothing here holds an invariant a panic midway could break.
        self.place.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Says that it ended when its thread does, also if that panicked.
struct EndsAnyhow(Arc<Shared>);

impl Drop for EndsAnyhow {
    fn drop(&mut self) {
        // Said already, unless it panicked.
        let _ = (self.0.end).set(Err(CantPlay::Speakers("something went wrong".into())));
    }
}

/// How long the speakers may take no sound. Counted where it's looked at, not on the
/// thread that plays: opening them may never come back.
struct Patience {
    moved: u64,
    looked: Instant,
    waited: Duration,
}

impl Patience {
    fn new(now: Instant) -> Patience {
        Patience {
            moved: 0,
            looked: now,
            waited: Duration::ZERO,
        }
    }

    /// Whether it's over, `moved` being how often they took more.
    fn is_over(&mut self, moved: u64, now: Instant) -> bool {
        let since = now.saturating_duration_since(self.looked);
        self.looked = now;
        if moved == self.moved {
            self.waited += since.min(LONGEST_LOOK);
        } else {
            (self.moved, self.waited) = (moved, Duration::ZERO);
        }
        self.waited >= STUCK_AFTER
    }
}

enum Ask {
    Seek(Duration),
    Speed(f64),
}

pub(super) struct Playing {
    shared: Arc<Shared>,
    /// Closed as this is dropped, which ends the thread.
    asks: Sender<Ask>,
    patience: Patience,
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Relaxed);
    }
}

impl Playing {
    /// Play `file`, which may be anyone's bytes, `from` this far in and `speed` times as
    /// fast as it was spoken.
    pub(super) fn start(devices: Devices, file: Vec<u8>, from: Duration, speed: f64) -> Playing {
        let shared = Arc::new(Shared::default());
        shared.place().at = from;
        let (asks, asked) = mpsc::channel();
        let thread = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("yapp-voice-playing".into())
                .spawn(move || {
                    let _ends = EndsAnyhow(shared.clone());
                    let end = run(&devices, &file, from, speed, &shared, &asked);
                    let _ = shared.end.set(end);
                })
        };
        if let Err(e) = thread {
            let _ = shared.end.set(Err(CantPlay::Speakers(e.to_string())));
        }
        Playing {
            shared,
            asks,
            patience: Patience::new(Instant::now()),
        }
    }

    /// Look at it now and then while it plays: it ends if the speakers do nothing.
    pub(super) fn look(&mut self, now: Instant) {
        let moved = self.shared.moved.load(Ordering::Relaxed);
        if self.patience.is_over(moved, now) {
            let why = "no sound got to the speakers".to_owned();
            // Ended by itself just now: that stands.
            let _ = self.shared.end.set(Err(CantPlay::Speakers(why)));
        }
    }

    /// How far into the recording it is.
    pub(super) fn position(&self) -> Duration {
        self.shared.place().at
    }

    /// Go on `to` this far in.
    pub(super) fn seek(&self, to: Duration) {
        let mut place = self.shared.place();
        (place.at, place.jumps) = (to, place.jumps + 1);
        drop(place);
        // Ended already: `end` says so.
        let _ = self.asks.send(Ask::Seek(to));
    }

    pub(super) fn set_speed(&self, speed: f64) {
        let _ = self.asks.send(Ask::Speed(speed));
    }

    /// Whether any of it has come out of the speakers.
    pub(super) fn has_sounded(&self) -> bool {
        self.shared.moved.load(Ordering::Relaxed) > 0
    }

    /// How it ended, once it has.
    pub(super) fn end(&self) -> Option<&Result<(), CantPlay>> {
        self.shared.end.get()
    }
}

fn run(
    devices: &Devices,
    file: &[u8],
    mut from: Duration,
    speed: f64,
    shared: &Arc<Shared>,
    asked: &Receiver<Ask>,
) -> Result<(), CantPlay> {
    let recording = clips::read(file).map_err(|_| CantPlay::Damaged)?;
    let mut made = None;
    let opened = devices.open_speakers(|rate| {
        let (mut player, mut speakers) = Player::new(recording, rate, speed)?;
        player.seek(from)?;
        // Something to play from the first block on.
        player.decode_ahead();
        // As it counts, before the speakers take any.
        from = player.position();
        made = Some(player);
        let shared = shared.clone();
        Ok(move |out: &mut [f32], channels: usize| {
            if shared.stopped.load(Ordering::Relaxed) {
                speakers.stop();
            }
            speakers.play(out, channels)
        })
    });
    let speakers = opened.map_err(CantPlay::Speakers)?;
    let mut player = made.ok_or_else(|| CantPlay::Speakers("nothing plays on them".into()))?;
    let mut jumps = 0;
    while !player.is_finished() {
        if speakers.is_broken() {
            return Err(CantPlay::Speakers("the speakers stopped".into()));
        }
        player.decode_ahead();
        let position = player.position();
        if position != from {
            from = position;
            shared.moved.fetch_add(1, Ordering::Relaxed);
            let mut place = shared.place();
            if place.jumps == jumps {
                place.at = position;
            }
        }
        match asked.recv_timeout(TICK) {
            Err(RecvTimeoutError::Disconnected) => {
                std::thread::sleep(FADES_OUT);
                break;
            }
            Err(RecvTimeoutError::Timeout) => {}
            // A key held down asks often: all at once.
            Ok(first) => {
                for ask in std::iter::once(first).chain(asked.try_iter()) {
                    match ask {
                        Ask::Seek(to) => {
                            player.seek(to).map_err(CantPlay::Speakers)?;
                            from = player.position();
                            jumps += 1;
                        }
                        Ask::Speed(speed) => player.set_speed(speed),
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn speakers_that_take_nothing_are_given_up_after_three_seconds() {
        let start = Instant::now();
        let mut patience = Patience::new(start);
        let over = |at: u64, moved, patience: &mut Patience| {
            (patience).is_over(moved, start + MS(at * 100))
        };
        assert!((1..30).all(|at| !over(at, 0, &mut patience)));
        assert!(over(30, 0, &mut patience));
        // Each time they take some, they have as long again.
        let mut patience = Patience::new(start);
        assert!((1..200).all(|at| !over(at, at / 25, &mut patience)));
    }

    #[test]
    fn a_computer_that_slept_is_no_reason_to_give_up() {
        let start = Instant::now();
        let mut patience = Patience::new(start);
        assert!(!patience.is_over(1, start + MS(100)));
        let woke = start + Duration::from_secs(3_600);
        // They get time to come back too.
        assert!((0..25).all(|n| !patience.is_over(1, woke + MS(n * 100))));
        assert!((25..32).any(|n| patience.is_over(1, woke + MS(n * 100))));
    }
}
