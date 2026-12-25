//! Playing a video, on a thread of its own. It stops when the [`Playing`] is dropped.
//!
//! While its sound plays, a call doesn't hear you. So it always ends, whatever happens to
//! that thread or to the speakers, and however slowly they go: see [`EndsAnyhow`] and
//! [`Playing::mind`]. And what makes it sound waits for [`Playing::go`], so that the call can
//! be made quiet first.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::watch;
use yapp_client_core::call::ShareFrame;
use yapp_media_livekit::videos::{Decoder, Frame, Player, Refused, Sound};

use super::film::{Film, Source};
use super::turns::Turns;
use crate::voice_message::devices::{Devices, Open, WaitsFor};
use crate::voice_message::patience::Patience;

/// Nothing shown or heard for this long, getting it ready included, and it's given up.
const STUCK_AFTER: Duration = Duration::from_secs(5);
/// How much longer than it says it is it may take: its pictures can end a little late.
const LATE: Duration = Duration::from_millis(500);
/// Its time stands still whenever there's nothing to hear yet. If all of that makes it take
/// this much longer than twice what was left of it, it's given up.
const LAGS: Duration = Duration::from_secs(10);
/// No sound for this long, and a call hears you again until there's more. Shorter pauses,
/// as between two sentences, would only have your microphone go on and off.
const QUIET_FOR: Duration = Duration::from_secs(1);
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
            Refused::Failed(why) => CantShow::Failed(why.into()),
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

struct Shared {
    place: Mutex<Place>,
    /// How often a picture was shown or sound was taken.
    moved: AtomicU64,
    /// Nobody watches any more: not another sound, even from speakers that open only now.
    stopped: AtomicBool,
    muted: AtomicBool,
    /// It has none, as is known once it's opened.
    has_no_sound: AtomicBool,
    /// How long it is, as is known then too.
    length: OnceLock<Duration>,
    /// Why it's played without its sound.
    no_speakers: OnceLock<String>,
    /// Set once: it played to its end, or why it couldn't.
    end: OnceLock<Result<(), CantShow>>,
}

/// How far into the video it is.
struct Place {
    at: Duration,
    /// Whether the speakers play something other than silence there, or are about to.
    sounds: bool,
    /// How many jumps were asked for: where it is before it made them all is no news.
    jumps: u64,
}

impl Shared {
    fn new(start: Start) -> Shared {
        Shared {
            place: Mutex::new(Place {
                at: start.from,
                // Until it's known: rather a moment of quiet than a sound in the call.
                sounds: true,
                jumps: 0,
            }),
            moved: AtomicU64::default(),
            stopped: AtomicBool::default(),
            muted: AtomicBool::new(start.muted),
            has_no_sound: AtomicBool::new(start.still),
            length: OnceLock::default(),
            no_speakers: OnceLock::default(),
            end: OnceLock::default(),
        }
    }

    fn place(&self) -> MutexGuard<'_, Place> {
        // Nothing here holds an invariant a panic midway could break.
        self.place.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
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
    muted: bool,
    waiting: Waiting,
    devices: Devices,
    /// Runs out while nothing happens.
    patience: Patience,
    /// Where it began or last jumped to, and what runs out from then on.
    from: Duration,
    in_all: Patience,
}

/// What [`Playing::go`] does.
#[derive(Default)]
struct Waiting {
    thread: Option<Box<dyn FnOnce() + Send>>,
    jump: Option<Duration>,
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Relaxed);
    }
}

impl Playing {
    /// It begins with [`Self::go`].
    pub(super) fn new(
        devices: Devices,
        source: Arc<Source>,
        start: Start,
        turns: Arc<Turns>,
    ) -> (Playing, Pictures) {
        let shared = Arc::new(Shared::new(start));
        let (jumps, asked) = mpsc::channel();
        let (show, pictures) = watch::channel(None);
        let thread = {
            let (devices, shared) = (devices.clone(), shared.clone());
            move || {
                let _ends = EndsAnyhow(shared.clone());
                let stage = Stage {
                    shared: &shared,
                    show,
                    asked,
                };
                let end = match turns.take(&shared.stopped) {
                    Ok(Some(_turn)) => match start.still {
                        true => stage.look(&source, start.from),
                        false => stage.play(&devices, &source, start.from),
                    },
                    // Nobody waits for it any more.
                    Ok(None) => Ok(()),
                    Err(why) => Err(why),
                };
                let _ = shared.end.set(end);
            }
        };
        let playing = Playing {
            shared,
            jumps,
            muted: start.muted,
            waiting: Waiting {
                thread: Some(Box::new(thread)),
                jump: None,
            },
            devices,
            patience: Patience::new(Instant::now()),
            from: start.from,
            in_all: Patience::new(Instant::now()),
        };
        (playing, pictures)
    }

    /// Do what was asked since the last time. [`Self::sounds`] says before whether it will.
    pub(super) fn go(&mut self) {
        self.shared.muted.store(self.muted, Ordering::Relaxed);
        if let Some(to) = self.waiting.jump.take() {
            // Ended already: `end` says so.
            let _ = self.jumps.send(to);
        }
        if let Some(thread) = self.waiting.thread.take() {
            let begun = std::thread::Builder::new()
                .name("yapp-video-playing".into())
                .spawn(thread);
            if let Err(e) = begun {
                let _ = self.shared.end.set(Err(CantShow::Failed(e.to_string())));
            }
        }
    }

    /// Look at it now and then while it plays: it ends if nothing happens, or if that takes
    /// far longer than the video.
    pub(super) fn mind(&mut self, now: Instant) {
        let moved = self.shared.moved.load(Ordering::Relaxed);
        let stuck_after = self.devices.patience(WaitsFor::Speakers, STUCK_AFTER);
        let hangs = self.patience.is_over(moved, stuck_after, now);
        let lags = self.shared.length.get().is_some_and(|length| {
            let left = length.saturating_sub(self.from);
            let limit = self.devices.patience(WaitsFor::End, left * 2 + LAGS);
            self.in_all.is_over(0, limit, now)
        });
        let why = match (hangs, lags) {
            (true, _) => "nothing of it came",
            (_, true) => "it plays far too slowly",
            _ => return,
        };
        // Ended by itself just now: that stands.
        if self
            .shared
            .end
            .set(Err(CantShow::Failed(why.into())))
            .is_ok()
        {
            log::warn!("a video is given up: {why}");
        }
    }

    pub(super) fn position(&self) -> Duration {
        self.shared.place().at
    }

    /// Go on `to` this far in, after [`Self::go`].
    pub(super) fn seek(&mut self, to: Duration) {
        // One that waits still is asked for once.
        let is_another = self.waiting.jump.replace(to).is_none();
        self.from = to;
        self.in_all.restart();
        let mut place = self.shared.place();
        (place.at, place.sounds) = (to, true);
        place.jumps += u64::from(is_another);
    }

    /// Its sound off, or on again, after [`Self::go`].
    pub(super) fn mute(&mut self, muted: bool) {
        self.muted = muted;
    }

    /// Whether the speakers play something of it, or are about to.
    pub(super) fn sounds(&self) -> bool {
        self.shared.place().sounds
            && !self.muted
            && !self.shared.has_no_sound.load(Ordering::Relaxed)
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
        self.shared.moved();
        let film = source.film()?;
        if let Some(frame) = open(&film, self.shared, at, None)?.frame()? {
            self.show.send_replace(Some(frame.picture));
        }
        Ok(())
    }

    fn play(&self, devices: &Devices, source: &Source, from: Duration) -> Result<(), CantShow> {
        self.shared.moved();
        let film = source.film()?;
        // Before the speakers are opened for nothing.
        if self.shared.is_stopped() {
            return Ok(());
        }
        if !film.has_sound() {
            self.shared.has_no_sound.store(true, Ordering::Relaxed);
        }
        self.shared.moved();
        let _ = self.shared.length.set(film.length());
        let over = film.length() + LATE;
        let (mut player, mut speakers) = match film.has_sound() {
            true => self.with_sound(devices, &film, from)?,
            false => (silent(&film, self.shared, from)?, None),
        };
        let (mut at, mut jumps) = (from, 0);
        // Since when there's no sound to come.
        let mut quiet_since = None;
        loop {
            if speakers.as_ref().is_some_and(Open::is_broken) {
                speakers = None;
                let at = player.position(Instant::now());
                // Its decoder first: there's never more than one.
                drop(player);
                player = silent(&film, self.shared, at)?;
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
            }
            let sounds = match player.sounds_soon() {
                true => {
                    quiet_since = None;
                    true
                }
                false => now.duration_since(*quiet_since.get_or_insert(now)) < QUIET_FOR,
            };
            let mut place = self.shared.place();
            if place.jumps == jumps {
                (place.at, place.sounds) = (position, sounds);
            }
            drop(place);
            // A picture can say it's due long after the end.
            if player.is_finished(now) || position >= over {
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
                    (at, quiet_since) = (to, None);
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
            let (source, stops) = (film.clone(), self.shared.clone());
            let opens = Box::new(move |from| open(&source, &stops, from, Some(rate)));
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
                if shared.is_stopped() {
                    speakers.stop();
                }
                speakers.mute(shared.muted.load(Ordering::Relaxed));
                speakers.play(out, channels)
            })
        });
        match (made, opened) {
            (Some(Err(refused)), _) => Err(refused.into()),
            (Some(Ok(player)), Ok(speakers)) => Ok((player, Some(speakers))),
            (made, opened) => {
                drop(made);
                let why = opened
                    .err()
                    .unwrap_or_else(|| "nothing plays on them".into());
                let _ = self.shared.no_speakers.set(why);
                Ok((silent(film, self.shared, from)?, None))
            }
        }
    }
}

fn silent(film: &Arc<Film>, shared: &Arc<Shared>, from: Duration) -> Result<Player, Refused> {
    let (film, shared) = (film.clone(), shared.clone());
    Player::silent(Box::new(move |from| open(&film, &shared, from, None)), from)
}

fn open(
    film: &Film,
    shared: &Arc<Shared>,
    from: Duration,
    rate: Option<u32>,
) -> Result<Box<dyn Decoder>, Refused> {
    let from = from.min(film.length().saturating_sub(LAST));
    let decoder = match shared.is_stopped() {
        true => None,
        false => Some(film.open(from, rate)?),
    };
    Ok(Box::new(WhileWatched {
        shared: shared.clone(),
        decoder,
    }))
}

/// A decoder that has no more as soon as nobody watches.
struct WhileWatched {
    shared: Arc<Shared>,
    decoder: Option<Box<dyn Decoder>>,
}

impl WhileWatched {
    fn decoder(&mut self) -> Option<&mut Box<dyn Decoder>> {
        self.decoder.as_mut().filter(|_| !self.shared.is_stopped())
    }
}

impl Decoder for WhileWatched {
    fn frame(&mut self) -> Result<Option<Frame>, Refused> {
        self.decoder().map_or(Ok(None), |decoder| decoder.frame())
    }

    fn sound(&mut self) -> Result<Option<Sound>, Refused> {
        self.decoder().map_or(Ok(None), |decoder| decoder.sound())
    }

    fn goes_on(&self) -> bool {
        self.decoder.as_ref().is_some_and(|d| d.goes_on())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice_message::pretend::Pretend;

    const LENGTH: Duration = Duration::from_secs(24);

    /// Something always happens, only far too slowly: the call would hear nobody for as long.
    #[test]
    fn one_that_lags_ends_long_before_it_is_played() {
        let devices = Devices {
            input: None,
            output: None,
            preset: yapp_client_core::call::NoiseSuppression::Off,
            pretend: Some(Pretend::Slow),
        };
        let start = Start {
            from: Duration::ZERO,
            muted: false,
            still: false,
        };
        let source = Arc::new(Source::new(std::env::current_exe().expect("a file")));
        let (mut playing, _pictures) = Playing::new(devices, source, start, Arc::default());
        playing.go();
        while playing.shared.length.get().is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut now = Instant::now();
        let mut plays_for = |playing: &mut Playing, time: Duration| {
            let until = now + time;
            while now < until {
                now += Duration::from_millis(100);
                playing.shared.moved();
                playing.mind(now);
            }
        };
        plays_for(&mut playing, LENGTH * 2);
        assert_eq!(playing.end(), None);
        // From a jump on it's what's left then that counts.
        playing.seek(LENGTH / 2);
        playing.go();
        plays_for(&mut playing, LENGTH);
        assert_eq!(playing.end(), None);
        plays_for(&mut playing, LAGS + Duration::from_secs(1));
        assert!(matches!(playing.end(), Some(Err(CantShow::Failed(_)))));
        assert!(playing.shared.place().at < LENGTH, "not at its end");
    }
}
