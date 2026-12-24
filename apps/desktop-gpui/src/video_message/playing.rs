//! Playing a video, on a thread of its own. It stops when the [`Playing`] is dropped.
//!
//! While its sound plays, a call doesn't hear you. So it always ends, whatever happens to
//! that thread or to the speakers: see [`EndsAnyhow`] and [`Patience`].

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::watch;
use yapp_client_core::call::ShareFrame;
use yapp_media_livekit::videos::{Player, Refused};

use super::film::{Film, Source};
use crate::voice_message::devices::{Devices, Open};
use crate::voice_message::patience::Patience;

/// Nothing shown or heard for this long, getting it ready included, and it's given up.
const STUCK_AFTER: Duration = Duration::from_secs(5);
/// How long the speakers stay open once it's stopped, for its last sound to fade out.
const FADES_OUT: Duration = Duration::from_millis(50);
/// A jump to its very end shows what's there: the last this much.
const LAST: Duration = Duration::from_millis(100);

/// Why it doesn't play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CantShow {
    /// It's no video, or not a whole one.
    Damaged,
    /// Nothing on this computer decodes it.
    NotHere,
    /// Something else, which may pass.
    Failed(String),
}

impl From<Refused> for CantShow {
    fn from(refused: Refused) -> CantShow {
        log::warn!("a video doesn't play: {refused}");
        match refused {
            Refused::Damaged(_) => CantShow::Damaged,
            Refused::Here(_) => CantShow::NotHere,
        }
    }
}

/// How a video is to be played.
#[derive(Debug, Clone, Copy)]
pub(super) struct Start {
    pub(super) from: Duration,
    pub(super) muted: bool,
    /// Only the picture there, and that's it.
    pub(super) still: bool,
}

#[derive(Default)]
struct Shared {
    place: Mutex<Place>,
    /// How often a picture was shown or sound was taken.
    moved: AtomicU64,
    /// Nobody watches any more: not another sound, even from speakers that open only now.
    stopped: AtomicBool,
    muted: AtomicBool,
    /// Whether it sounds, known before the speakers open.
    has_sound: OnceLock<bool>,
    /// Why it's played without its sound.
    no_speakers: OnceLock<String>,
    /// Set once: it played to its end, or why it couldn't.
    end: OnceLock<Result<(), CantShow>>,
}

/// How far into the video it is.
#[derive(Default)]
struct Place {
    at: Duration,
    /// How many jumps were asked for: where it is before it made them all is no news.
    jumps: u64,
}

impl Shared {
    fn place(&self) -> MutexGuard<'_, Place> {
        // Nothing here holds an invariant a panic midway could break.
        self.place.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn moved(&self) {
        self.moved.fetch_add(1, Ordering::Relaxed);
    }
}

/// Says that it ended when its thread does, also if that panicked.
struct EndsAnyhow(Arc<Shared>);

impl Drop for EndsAnyhow {
    fn drop(&mut self) {
        // Said already, unless it panicked.
        let _ = (self.0.end).set(Err(CantShow::Failed("something went wrong".into())));
    }
}

/// The newest picture, for whoever draws it.
pub(super) type Pictures = watch::Receiver<Option<ShareFrame>>;

pub(super) struct Playing {
    shared: Arc<Shared>,
    /// Places to jump to. Closed as this is dropped, which ends the thread.
    jumps: Sender<Duration>,
    patience: Patience,
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Relaxed);
    }
}

impl Playing {
    pub(super) fn start(
        devices: Devices,
        source: Arc<Source>,
        start: Start,
    ) -> (Playing, Pictures) {
        let shared = Arc::new(Shared::default());
        shared.place().at = start.from;
        shared.muted.store(start.muted, Ordering::Relaxed);
        if start.still {
            let _ = shared.has_sound.set(false);
        }
        let (jumps, asked) = mpsc::channel();
        let (show, pictures) = watch::channel(None);
        let thread = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("yapp-video-playing".into())
                .spawn(move || {
                    let _ends = EndsAnyhow(shared.clone());
                    let stage = Stage {
                        shared: &shared,
                        show,
                        asked,
                    };
                    let end = match start.still {
                        true => stage.look(&source, start.from),
                        false => stage.play(&devices, &source, start.from),
                    };
                    let _ = shared.end.set(end);
                })
        };
        if let Err(e) = thread {
            let _ = shared.end.set(Err(CantShow::Failed(e.to_string())));
        }
        let playing = Playing {
            shared,
            jumps,
            patience: Patience::new(Instant::now()),
        };
        (playing, pictures)
    }

    /// Look at it now and then while it plays: it ends if nothing happens.
    pub(super) fn mind(&mut self, now: Instant) {
        let moved = self.shared.moved.load(Ordering::Relaxed);
        if self.patience.is_over(moved, STUCK_AFTER, now) {
            let why = CantShow::Failed("nothing of it came".into());
            // Ended by itself just now: that stands.
            if self.shared.end.set(Err(why)).is_ok() {
                log::warn!("playing a video hangs: given up");
            }
        }
    }

    pub(super) fn position(&self) -> Duration {
        self.shared.place().at
    }

    /// Go on `to` this far in.
    pub(super) fn seek(&self, to: Duration) {
        let mut place = self.shared.place();
        (place.at, place.jumps) = (to, place.jumps + 1);
        drop(place);
        // Ended already: `end` says so.
        let _ = self.jumps.send(to);
    }

    pub(super) fn mute(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    /// Whether the speakers play it, or are about to.
    pub(super) fn sounds(&self) -> bool {
        // Until it's known: rather a moment of quiet than a sound in the call.
        let has_sound = self.shared.has_sound.get().copied().unwrap_or(true);
        has_sound
            && !self.shared.muted.load(Ordering::Relaxed)
            && self.shared.no_speakers.get().is_none()
    }

    /// Why it plays without its sound, if it does.
    pub(super) fn no_speakers(&self) -> Option<&str> {
        self.shared.no_speakers.get().map(String::as_str)
    }

    /// How it ended, once it has.
    pub(super) fn end(&self) -> Option<&Result<(), CantShow>> {
        self.shared.end.get()
    }
}

/// The thread's side.
struct Stage<'a> {
    shared: &'a Arc<Shared>,
    show: watch::Sender<Option<ShareFrame>>,
    asked: Receiver<Duration>,
}

impl Stage<'_> {
    /// Show the picture `at` this far in.
    fn look(&self, source: &Source, at: Duration) -> Result<(), CantShow> {
        let film = source.film()?;
        if let Some(frame) = open(&film, at, None)?.frame()? {
            self.show.send_replace(Some(frame.picture));
        }
        Ok(())
    }

    fn play(&self, devices: &Devices, source: &Source, from: Duration) -> Result<(), CantShow> {
        let film = source.film()?;
        let _ = self.shared.has_sound.set(film.has_sound());
        self.shared.moved();
        let (mut player, mut speakers) = match film.has_sound() {
            true => self.with_sound(devices, &film, from)?,
            false => (silent(&film, from)?, None),
        };
        let (mut at, mut jumps) = (from, 0);
        loop {
            if speakers.as_ref().is_some_and(Open::is_broken) {
                speakers = None;
                player = silent(&film, player.position(Instant::now()))?;
                let _ = (self.shared.no_speakers).set("the speakers stopped".into());
            }
            player.decode_ahead()?;
            let now = Instant::now();
            if let Some(frame) = player.due(now) {
                self.show.send_replace(Some(frame.picture));
                self.shared.moved();
            }
            let position = player.position(now);
            if position != at {
                at = position;
                self.shared.moved();
                let mut place = self.shared.place();
                if place.jumps == jumps {
                    place.at = position;
                }
            }
            if player.is_finished(now) {
                return Ok(());
            }
            let rest = player.rests_for(now).max(Duration::from_millis(1));
            match self.asked.recv_timeout(rest) {
                Err(RecvTimeoutError::Disconnected) => {
                    if speakers.is_some() {
                        std::thread::sleep(FADES_OUT);
                    }
                    return Ok(());
                }
                Err(RecvTimeoutError::Timeout) => {}
                // A key held down asks often: only the last counts.
                Ok(first) => {
                    let mut to = first;
                    jumps += 1;
                    for next in self.asked.try_iter() {
                        to = next;
                        jumps += 1;
                    }
                    player.seek(to)?;
                    at = to;
                }
            }
        }
    }

    /// Plays on the speakers, or if they can't be used without its sound.
    fn with_sound(
        &self,
        devices: &Devices,
        film: &Arc<Film>,
        from: Duration,
    ) -> Result<(Player, Option<Open>), CantShow> {
        let mut made = None;
        let opened = devices.open_speakers(|rate| {
            let source = film.clone();
            let opens = Box::new(move |from| open(&source, from, Some(rate)));
            let mut speakers = match Player::new(opens, from, rate) {
                Ok((mut player, speakers)) => {
                    // Something to play from the first block on.
                    made = Some(player.decode_ahead().map(|()| player));
                    speakers
                }
                Err(e) => {
                    made = Some(Err(e));
                    return Err("there's nothing to play".to_owned());
                }
            };
            let shared = self.shared.clone();
            Ok(move |out: &mut [f32], channels: usize| {
                if shared.stopped.load(Ordering::Relaxed) {
                    speakers.stop();
                }
                speakers.mute(shared.muted.load(Ordering::Relaxed));
                speakers.play(out, channels)
            })
        });
        match (made, opened) {
            (Some(Err(refused)), _) => Err(refused.into()),
            (Some(Ok(player)), Ok(speakers)) => Ok((player, Some(speakers))),
            (_, opened) => {
                let why = opened
                    .err()
                    .unwrap_or_else(|| "nothing plays on them".into());
                let _ = self.shared.no_speakers.set(why);
                Ok((silent(film, from)?, None))
            }
        }
    }
}

fn silent(film: &Arc<Film>, from: Duration) -> Result<Player, Refused> {
    let film = film.clone();
    Player::silent(Box::new(move |from| open(&film, from, None)), from)
}

fn open(
    film: &Film,
    from: Duration,
    rate: Option<u32>,
) -> Result<Box<dyn yapp_media_livekit::videos::Decoder>, Refused> {
    film.open(from.min(film.length().saturating_sub(LAST)), rate)
}
