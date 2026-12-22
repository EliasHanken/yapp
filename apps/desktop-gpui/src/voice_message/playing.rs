//! Playing a recording, on a thread of its own. It stops when the [`Playing`] is dropped.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use yapp_media_livekit::clips::{self, Player};

use super::devices::Devices;

/// How often it decodes ahead: less than the player decodes at once.
const TICK: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CantPlay {
    /// It's no recording, or not a whole one.
    Damaged,
    /// The speakers can't be used, and why.
    Speakers(String),
}

#[derive(Default)]
struct Shared {
    millis: AtomicU64,
    /// The speakers have it.
    sounds: AtomicBool,
    /// Set once: it played to its end, or why it couldn't.
    end: OnceLock<Result<(), CantPlay>>,
}

impl Shared {
    fn is_at(&self, place: Duration) {
        let millis = u64::try_from(place.as_millis()).unwrap_or(u64::MAX);
        self.millis.store(millis, Ordering::Relaxed);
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
}

impl Playing {
    /// Play `file`, which may be anyone's bytes, `from` this far in and `speed` times as
    /// fast as it was spoken.
    pub(super) fn start(devices: Devices, file: Vec<u8>, from: Duration, speed: f64) -> Playing {
        let shared = Arc::new(Shared::default());
        shared.is_at(from);
        let (asks, asked) = mpsc::channel();
        let thread = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("yapp-voice-playing".into())
                .spawn(move || {
                    let end = run(&devices, &file, from, speed, &shared, &asked);
                    let _ = shared.end.set(end);
                })
        };
        if let Err(e) = thread {
            let _ = shared.end.set(Err(CantPlay::Speakers(e.to_string())));
        }
        Playing { shared, asks }
    }

    /// How far into the recording it is.
    pub(super) fn position(&self) -> Duration {
        Duration::from_millis(self.shared.millis.load(Ordering::Relaxed))
    }

    /// Go on `to` this far in.
    pub(super) fn seek(&self, to: Duration) {
        self.shared.is_at(to);
        // Ended already: `end` says so.
        let _ = self.asks.send(Ask::Seek(to));
    }

    pub(super) fn set_speed(&self, speed: f64) {
        let _ = self.asks.send(Ask::Speed(speed));
    }

    /// Whether any of it has come out of the speakers.
    pub(super) fn has_sounded(&self) -> bool {
        self.shared.sounds.load(Ordering::Relaxed)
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
    shared: &Shared,
    asked: &Receiver<Ask>,
) -> Result<(), CantPlay> {
    let recording = clips::read(file).map_err(|_| CantPlay::Damaged)?;
    let mut made = None;
    let opened = devices.open_speakers(|rate| {
        let (mut player, mut speakers) = Player::new(recording, rate, speed)?;
        player.seek(from)?;
        // Something to play from the first block on.
        player.decode_ahead();
        made = Some(player);
        Ok(move |out: &mut [f32], channels: usize| speakers.play(out, channels))
    });
    let speakers = opened.map_err(CantPlay::Speakers)?;
    let mut player = made.ok_or_else(|| CantPlay::Speakers("nothing plays on them".into()))?;
    while !player.is_finished() {
        if speakers.is_broken() {
            return Err(CantPlay::Speakers("the speakers stopped".into()));
        }
        player.decode_ahead();
        let position = player.position();
        shared.is_at(position);
        if position > from {
            shared.sounds.store(true, Ordering::Relaxed);
        }
        match asked.recv_timeout(TICK) {
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
            // A key held down asks often: all at once.
            Ok(first) => {
                for ask in std::iter::once(first).chain(asked.try_iter()) {
                    match ask {
                        Ask::Seek(to) => {
                            player.seek(to).map_err(CantPlay::Speakers)?;
                            from = to;
                        }
                        Ask::Speed(speed) => player.set_speed(speed),
                    }
                }
            }
        }
    }
    Ok(())
}
