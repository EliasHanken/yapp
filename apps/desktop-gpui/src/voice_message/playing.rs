//! Playing a recording, on a thread of its own. It stops when the [`Playing`] is dropped.
//!
//! While it plays, a call doesn't hear you. So it always ends, whatever happens to that
//! thread or to the speakers: see [`EndsAnyhow`] and [`Patience`].

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use yapp_media_livekit::clips::{self, Player};

use super::devices::{Devices, WaitsFor};
use super::patience::Patience;

/// How often it decodes ahead: less than the player decodes at once.
const TICK: Duration = Duration::from_millis(50);
/// Speakers that took no sound for this long, opening them included, won't.
const STUCK_AFTER: Duration = Duration::from_secs(3);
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
    /// How fast it was last told to play.
    #[cfg(test)]
    speed: Mutex<f64>,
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

    #[cfg(test)]
    fn plays_at(&self, speed: f64) {
        *self.speed.lock().expect("no panic") = speed;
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

enum Ask {
    Seek(Duration),
    Speed(f64),
}

pub(super) struct Playing {
    shared: Arc<Shared>,
    /// Closed as this is dropped, which ends the thread.
    asks: Sender<Ask>,
    /// How long the speakers may take no sound.
    stuck_after: Duration,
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
        let stuck_after = devices.patience(WaitsFor::Speakers, STUCK_AFTER);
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
            stuck_after,
            patience: Patience::new(Instant::now()),
        }
    }

    /// Look at it now and then while it plays: it ends if the speakers do nothing.
    pub(super) fn look(&mut self, now: Instant) {
        let moved = self.shared.moved.load(Ordering::Relaxed);
        if self.patience.is_over(moved, self.stuck_after, now) {
            let why = "no sound got to the speakers".to_owned();
            // Ended by itself just now: that stands.
            if self.shared.end.set(Err(CantPlay::Speakers(why))).is_ok() {
                log::warn!("playing a voice message hangs: given up");
            }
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

    /// How fast it plays by now; 0 before it does.
    #[cfg(test)]
    pub(super) fn speed(&self) -> f64 {
        *self.shared.speed.lock().expect("no panic")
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
        #[cfg(test)]
        shared.plays_at(speed);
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
                        Ask::Speed(speed) => {
                            player.set_speed(speed);
                            #[cfg(test)]
                            shared.plays_at(speed);
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use yapp_client_core::call::NoiseSuppression;

    use super::super::pretend::Pretend;
    use super::*;

    /// Whether playing on `speakers` is given up when they take nothing for a minute.
    fn is_given_up(speakers: Pretend) -> bool {
        let devices = Devices {
            input: None,
            output: None,
            preset: NoiseSuppression::Off,
            pretend: Some(speakers),
        };
        let mut file = yapp_ogg_opus::Writer::new(0);
        for _ in 0..500 {
            file.push(&[31 << 3; 80]).unwrap();
        }
        let file = file.finish(480_000).unwrap();
        let mut playing = Playing::start(devices, file, Duration::ZERO, 1.0);
        let start = Instant::now();
        for at in 0..600 {
            playing.look(start + Duration::from_millis(at * 100));
        }
        playing.end().is_some()
    }

    /// A slow machine may be that late to run the ones that work.
    #[test]
    fn only_speakers_that_hang_are_given_up_in_a_test() {
        assert!(is_given_up(Pretend::Hanging));
        assert!(is_given_up(Pretend::Stuck));
        assert!(!is_given_up(Pretend::Speech));
    }
}
