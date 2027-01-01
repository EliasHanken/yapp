//! Screen sharing in a LiveKit call (M2b slice 2): your shares, each published as a track of
//! its own ([`Sharer`], [`source_of`]), and others' received only while watched
//! ([`watch`]), with their sound ([`sound`]). Yours is sent without, unless you turn it on for
//! that share ([`own_sound`]).
//!
//! How a share is encoded, and why: [`encoding`].

#[cfg(target_os = "windows")]
pub(crate) mod chip;
mod encoding;
pub(crate) mod open_shares;
mod own_sound;
mod repairs;
mod resting;
mod sizing;
pub(crate) mod sound;
mod stall;
mod steps;
pub(crate) mod watch;

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, MutexGuard, PoisonError};
use std::time::Duration;

use livekit::options::{TrackPublishOptions, VideoEncoding};
use livekit::prelude::*;
use livekit::webrtc::rtp_parameters::DegradationPreference;
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
use tokio::sync::Mutex;
use yapp_client_core::call::{
    CallError, CallEvent, CallEvents, CaptureEnd, ShareStarted, ShareTarget,
};
use yapp_protocol::share::ShareSlot;

use crate::awake::DisplayAwake;
use crate::capture::sound::SoundSource;
use crate::capture::{
    Came, Capture, CaptureError, FrameOut, OpenSource, Preview, ScreenSource, Told, Turn, Turns,
};
use crate::sent::Sent;
pub(crate) use encoding::CODEC;
use encoding::ScreenEncoding;
pub(crate) use encoding::Sends;
pub use encoding::ShareSize;
use open_shares::ShareKey;
pub(crate) use own_sound::OwnSound;
use resting::Resting;
use sizing::{Shown, Sizing};
#[cfg(target_os = "macos")]
pub use watch::{PixelBuffer, pixel_buffer};

/// The source LiveKit knows your share in `slot` by.
///
/// A second has none: an app from before it receives every `screen_share` of someone it
/// watches, so two would both be fetched and drawn over each other, and what has no source
/// nobody asks for. Our server lets only those who may share send one.
pub(crate) fn source_of(slot: ShareSlot) -> TrackSource {
    match slot {
        ShareSlot::First => TrackSource::Screenshare,
        ShareSlot::Second => TrackSource::Unknown,
    }
}

/// Which of someone's shares a track from `source` is, if any: the other way round.
pub(crate) fn slot_of(source: TrackSource) -> Option<ShareSlot> {
    ShareSlot::BOTH
        .into_iter()
        .find(|slot| source_of(*slot) == source)
}

/// Your share in one [`ShareSlot`] in one call: at most one at a time.
pub(crate) struct Sharer {
    /// How it may be sent at most: how it is, is its [`Shown`]'s.
    sends: Sends,
    /// How many lines of it somebody watching can use, as the server last said.
    lines: Arc<AtomicU32>,
    screens: Arc<dyn ScreenSource>,
    events: CallEvents,
    /// Held while starting, switching or stopping, so those run one at a time and in order.
    busy: Arc<Mutex<()>>,
    /// Held while the picture's track goes into the room, [`Self::busy`] too. Once a stop has
    /// it, nothing of what it called off is there, or gets there.
    entering: Arc<Mutex<()>>,
    /// The share that is up.
    now: Up,
    /// Counts what's asked for, so that a later word calls off what is still on its way.
    asked: Arc<AtomicU64>,
    /// The share's tracks, as they're in the room.
    pub(crate) sent: SentShare,
    /// Where your share is drawn for you, for each capture in this call.
    pub(crate) preview: Preview,
}

/// The share that is up, if one is. Never waited for: a stop ends the capture at once, even
/// while the system's picker is open for a switch.
#[derive(Clone, Default)]
struct Up(Arc<std::sync::Mutex<Option<Published>>>);

impl Up {
    fn lock(&self) -> MutexGuard<'_, Option<Published>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Stop capturing. Returns whether there was a share.
    fn end(&self) -> bool {
        let up = self.lock().take();
        if let Some(up) = &up {
            up.turns.end();
        }
        up.is_some()
    }

    /// Whoever waits for what a switch is to show looks whether that is still wanted.
    fn look_again(&self) {
        if let Some(up) = &*self.lock() {
            up.turns.look_again();
        }
    }
}

/// The tracks of your share.
#[derive(Clone)]
pub(crate) struct SentShare {
    pub(crate) picture: Sent,
    /// Only a first share can have one.
    sound: Option<OwnSound>,
}

impl SentShare {
    /// Nothing of the share is heard from here on. Its track goes with [`Self::unpublish`]. A
    /// program's sound goes on.
    fn fall_silent(&self) {
        if let Some(sound) = &self.sound {
            drop(sound.offer(None));
        }
    }

    /// Take the share out of `room`.
    async fn unpublish(&self, room: &Room) {
        self.fall_silent();
        self.picture.forget();
        self.tidy(room).await;
    }

    /// Take out of `room` what isn't to be in it.
    async fn tidy(&self, room: &Room) {
        let sound = async {
            if let Some(sound) = &self.sound {
                sound.sent().tidy(room).await;
            }
        };
        tokio::join!(self.picture.tidy(room), sound);
    }
}

/// A share that is up.
struct Published {
    /// Dropping it stops capturing.
    capture: Capture,
    shown: Shown,
    _resting: Resting,
    _sizing: Option<Sizing>,
    _awake: Awake,
    /// The track's.
    source: NativeVideoSource,
    /// Whose frames go into it.
    turns: Turns,
}

/// Held for as long as you share something.
pub(crate) struct Awake {
    /// Holds App Nap off.
    #[cfg(target_os = "macos")]
    _app: crate::capture::mac::KeepAwake,
    /// Or the screen would go off while you only talk or watch, and that ends the share.
    _display: DisplayAwake,
}

impl Awake {
    /// `doing` what, as in "You're sharing your screen": shown where the system lists what
    /// keeps it awake.
    fn new(doing: &str) -> Self {
        Awake {
            #[cfg(target_os = "macos")]
            _app: crate::capture::mac::KeepAwake::new(doing),
            _display: DisplayAwake::new(&format!("You're {doing}")),
        }
    }
}

impl Sharer {
    /// Each share of it goes as `sends` says. `sound`: where its sound goes, if it can have any.
    pub(crate) fn new(
        sends: Sends,
        screens: Arc<dyn ScreenSource>,
        sound: Option<OwnSound>,
        events: CallEvents,
    ) -> Self {
        Sharer {
            sends,
            lines: Arc::default(),
            screens,
            sent: SentShare {
                picture: Sent::new(source_of(sends.slot)),
                sound,
            },
            events,
            busy: Arc::default(),
            entering: Arc::default(),
            now: Up::default(),
            asked: Arc::default(),
            preview: Preview::default(),
        }
    }

    /// Nobody who watches can use more than `lines` of it, now and for its next shares.
    pub(crate) fn up_to(&self, lines: u32) {
        self.lines.store(lines, Ordering::SeqCst);
    }

    /// Share `target` into `room`, a whole screen without this app if `hide_app`, in place
    /// of what is shared now. Runs to the end even
    /// if the caller stops waiting, so a stop that follows finds it finished.
    pub(crate) fn share(
        &self,
        room: Arc<Room>,
        target: ShareTarget,
        hide_app: bool,
    ) -> impl Future<Output = Result<ShareStarted, CallError>> + Send + 'static {
        let (sends, lines) = (self.sends, self.lines.clone());
        let (busy, entering, now, screens, events, asked, preview, sent) = (
            self.busy.clone(),
            self.entering.clone(),
            self.now.clone(),
            self.screens.clone(),
            self.events.clone(),
            self.asked.clone(),
            self.preview.clone(),
            self.sent.clone(),
        );
        // Numbered now, not once the lock is had: a stop (or another share) asked for
        // after this one, while it still waits behind an earlier one, calls it off.
        let share = self.ask();
        let starting = yapp_client_core::spawning::spawn(async move {
            let _busy = busy.lock().await;
            if now.end() {
                sent.unpublish(&room).await;
            }
            let wanted = {
                let asked = asked.clone();
                move || asked.load(Ordering::SeqCst) == share
            };
            if !wanted() {
                return Err(CallError::ShareCancelled);
            }
            let what = (sends, target, hide_app);
            // Another than the last, for whoever had that one open.
            let key = ShareKey::random();
            let into = (&room, &sent, &*entering, &key);
            let (published, started, sound) =
                publish(into, screens, what, lines, preview, events, wanted.clone()).await?;
            {
                // Dropped after the lock.
                let _before;
                let mut now = now.lock();
                // Under the lock: whoever calls it off from here on finds it there.
                if wanted() {
                    published.turns.is_up();
                    _before = sent.sound.as_ref().map(|own| own.offer_of(key, sound));
                    *now = Some(published);
                    return Ok(started);
                }
                published.turns.end();
            }
            // The call closed while this started (`drop_share` couldn't reach it), or it was
            // called off: a stop has taken it out by now.
            sent.unpublish(&room).await;
            Err(CallError::ShareCancelled)
        });
        async move {
            starting
                .await
                .map_err(|e| CallError::Share(format!("starting the share stopped: {e}")))?
        }
    }

    /// Share `target` instead of what's shared now, on the same track: who watches goes on
    /// watching. What's shared now goes on until the first picture of `target`, and stays if
    /// there comes none. Said with [`CallEvent::ShareSwitched`], in line with what else is said
    /// of the share. Dropping the future calls it off.
    pub(crate) fn switch(
        &self,
        room: Arc<Room>,
        target: ShareTarget,
        hide_app: bool,
    ) -> impl Future<Output = Result<(), CallError>> + Send + 'static {
        let slot = self.sends.slot;
        let (busy, now, screens, events, asked, preview, sent) = (
            self.busy.clone(),
            self.now.clone(),
            self.screens.clone(),
            self.events.clone(),
            self.asked.clone(),
            self.preview.clone(),
            self.sent.clone(),
        );
        let switch = self.ask();
        let called_off = CallOff {
            asked: asked.clone(),
            now: now.clone(),
            number: switch,
        };
        let switching = yapp_client_core::spawning::spawn(async move {
            let _busy = busy.lock().await;
            let wanted = move || asked.load(Ordering::SeqCst) == switch;
            let on = (now.lock().as_ref())
                .map(|up| (up.source.clone(), up.turns.clone(), up.shown.sends()));
            let Some((source, turns, sends)) = on.filter(|_| wanted()) else {
                return Err(CallError::ShareCancelled);
            };
            let opened = open(screens, target, hide_app, Arc::new(wanted.clone())).await?;
            let (mut started, sound) = started(&*opened, &sent);
            let (turn, full) = (turns.next(wanted.clone()), opened.size());
            let out = frames_to(source, sends, &*opened, preview, turn.clone(), &events);
            let starting = start(opened, out.clone(), wanted);
            tokio::pin!(starting);
            // Its first picture may be out long before the system says that it started.
            let answered = tokio::select! {
                biased;
                answer = &mut starting => Some(answer),
                () = is_shown(&turn) => None,
            };
            let answered = match answered {
                None => None,
                Some(answer) => match takes_over(&turn, answer, FIRST_PICTURE).await {
                    TookOver::Shown(capture) => Some(Ok(capture)),
                    TookOver::Lost(why) => Some(Err(why)),
                    TookOver::Not(why) => {
                        let Some(end) = turns.ended_meanwhile() else {
                            return Err(why);
                        };
                        // Neither is left.
                        events.send(CallEvent::ShareEnded(slot, end));
                        return Err(CallError::ShareCancelled);
                    }
                },
            };
            let (before, silenced, told) = {
                // Held until the sound is the new one's: a stop comes before all of this, or
                // after it.
                let mut now = now.lock();
                let Some(up) = now.as_mut() else {
                    return Err(CallError::ShareCancelled);
                };
                let before = std::mem::replace(&mut up.capture, Capture::new(()));
                up.shown.switch(out.clone(), full);
                let mut silenced = None;
                let told = turn.tell(|| {
                    started.shows_this_app = out.this_app_is_shown();
                    // The sound is off after each switch, whatever it was of. Before it's said,
                    // or it could be asked for too early.
                    silenced = sent.sound.as_ref().map(|own| own.offer_next(sound));
                    events.send(CallEvent::ShareSwitched(slot, target, started));
                });
                (before, silenced, told)
            };
            // Only now that nothing is locked: pictures and Stop go on while the system stops them.
            // The sound first, or it would go on for as long as the picture takes.
            drop((silenced, before));
            if let Told::Ended(why) = &told {
                events.send(CallEvent::ShareEnded(slot, why.clone()));
            }
            if let Some(own) = &sent.sound {
                own.sent().tidy(&room).await;
            }
            if told == Told::Over {
                return Err(CallError::ShareCancelled);
            }
            tracing::info!(?slot, "sharing something else");
            let answer = match answered {
                Some(answer) => answer,
                None => starting.await,
            };
            match answer {
                Ok(capture) => {
                    let mut now = now.lock();
                    // Stopped meanwhile: it ends here.
                    let up = now.as_mut().ok_or(CallError::ShareCancelled)?;
                    up.capture = capture;
                    Ok(())
                }
                Err(why) => {
                    // Its picture stands still for everyone, and the one before is gone.
                    if now.end() {
                        sent.fall_silent();
                        let failed = CaptureEnd::Failed(why.to_string());
                        events.send(CallEvent::ShareEnded(slot, failed));
                        sent.unpublish(&room).await;
                    }
                    Err(why)
                }
            }
        });
        async move {
            let _called_off = called_off;
            switching
                .await
                .map_err(|e| CallError::Share(format!("switching the share stopped: {e}")))?
        }
    }

    /// Something is asked for, and has this number: what was on its way before is called off.
    fn ask(&self) -> u64 {
        let number = self.asked.fetch_add(1, Ordering::SeqCst) + 1;
        self.now.look_again();
        number
    }

    /// Stop the share, if there is one, also while it's starting. Done once it's out of the room
    /// for good. The system may take longer to say that a capture started, and ends it then:
    /// that isn't waited for, but by the next share.
    pub(crate) fn stop(&self, room: Arc<Room>) -> impl Future<Output = ()> + Send + 'static {
        let (entering, sent) = (self.entering.clone(), self.sent.clone());
        // Counted before waiting for the lock: a share still starting, or switching, holds it
        // (perhaps with the system's picker open), and sees from this that it was called off.
        self.ask();
        // Capturing stops first, and at once, the sound too, then the tracks go.
        self.now.end();
        self.sent.fall_silent();
        // Now, so that the track of a share asked for next is never taken for this one's.
        self.sent.picture.forget();
        let stopping = yapp_client_core::spawning::spawn(async move {
            // Whatever is on its way there may wait for the system still: it finds the share
            // gone.
            sent.tidy(&room).await;
            // One going in just now takes itself out.
            drop(entering.lock().await);
        });
        async move {
            let _ = stopping.await;
        }
    }

    /// Send the sound of the program `id` into `room`, without a picture.
    pub(crate) fn share_program(
        &self,
        room: Arc<Room>,
        id: u64,
    ) -> impl Future<Output = Result<(), CallError>> + Send + 'static {
        let source = self.screens.program_sound(id);
        let sound = self.sent.sound.as_ref();
        let starting = (sound.zip(source)).map(|(sound, source)| sound.share_program(room, source));
        async move {
            match starting {
                Some(starting) => starting.await,
                None => Err(CallError::Share("its sound can't be shared".into())),
            }
        }
    }

    /// Stop capturing at once, without telling the room (it is closing).
    pub(crate) fn drop_share(&self) {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if let Some(sound) = &self.sent.sound {
            sound.fall_silent();
        }
        self.now.end();
    }
}

/// How long a switch waits for the first picture of what was picked. A window or screen gives
/// one at once, however still it is; a minimized window may give none.
const FIRST_PICTURE: Duration = Duration::from_secs(5);

/// Dropped, it calls off the switch `number`, unless something else was asked for since.
struct CallOff {
    asked: Arc<AtomicU64>,
    now: Up,
    number: u64,
}

impl Drop for CallOff {
    fn drop(&mut self) {
        let (from, to) = (self.number, self.number + 1);
        let _ = (self.asked).compare_exchange(from, to, Ordering::SeqCst, Ordering::SeqCst);
        self.now.look_again();
    }
}

/// Whether what was to take over did.
enum TookOver {
    /// It's shown to everyone, and captured.
    Shown(Capture),
    /// It never is, and what was shown goes on.
    Not(CallError),
    /// Everyone saw a picture of it, and no more come.
    Lost(CallError),
}

/// Wait until everyone saw the first picture of `turn`, if they ever do.
async fn is_shown(turn: &Turn) {
    if turn.comes().await != Came::Shown {
        std::future::pending().await
    }
}

/// Wait up to `limit` for the first picture of `turn`, whose `capture` started or didn't. Past
/// that it's given up, unless everyone saw it by then: then it counts.
async fn takes_over(turn: &Turn, capture: Result<Capture, CallError>, limit: Duration) -> TookOver {
    let (capture, why) = match capture {
        Err(e) => (None, e),
        Ok(capture) => {
            let why = match tokio::time::timeout(limit, turn.comes()).await {
                Ok(Came::Shown) => return TookOver::Shown(capture),
                Ok(Came::Over | Came::CalledOff) => CallError::ShareCancelled,
                Ok(Came::Ended(why)) => CallError::Share(ended_early(why)),
                Err(_) => CallError::Share("no picture of it came".into()),
            };
            (Some(capture), why)
        }
    };
    match (turn.give_up(), capture) {
        (true, _) => TookOver::Not(why),
        (false, Some(capture)) => TookOver::Shown(capture),
        (false, None) => TookOver::Lost(why),
    }
}

/// Why it ended before anyone saw it.
fn ended_early(why: CaptureEnd) -> String {
    match why {
        CaptureEnd::SourceClosed => CaptureError::NotFound.to_string(),
        CaptureEnd::Stopped => "it was stopped outside YAPP".into(),
        CaptureEnd::Failed(why) => why,
    }
}

/// Find `target` in `screens`, a whole screen without this app if `hide_app`.
async fn open(
    screens: Arc<dyn ScreenSource>,
    target: ShareTarget,
    hide_app: bool,
    wanted: Arc<impl Fn() -> bool + Send + Sync + 'static>,
) -> Result<Box<dyn OpenSource>, CallError> {
    // Finding a window asks the window server: not on an async worker.
    let still_wanted = wanted.clone();
    let opened =
        tokio::task::spawn_blocking(move || screens.open(target, hide_app, &*still_wanted))
            .await
            .map_err(|e| CallError::Share(format!("finding it stopped: {e}")))?
            .map_err(capture_error)?;
    // The system picker may have been open for minutes.
    match wanted() {
        true => Ok(opened),
        false => Err(capture_error(CaptureError::Cancelled)),
    }
}

/// Find `target`, publish its track as the share `key`, then start capturing into it, each
/// frame offered to `preview` too. What happens to it is said to `events`. `entering` is
/// held while it goes into the room.
async fn publish(
    (room, sent, entering, key): (&Arc<Room>, &SentShare, &Mutex<()>, &ShareKey),
    screens: Arc<dyn ScreenSource>,
    (most, target, hide_app): (Sends, ShareTarget, bool),
    lines: Arc<AtomicU32>,
    preview: Preview,
    events: CallEvents,
    wanted: impl Fn() -> bool + Clone + Send + Sync + 'static,
) -> Result<(Published, ShareStarted, Option<Arc<dyn SoundSource>>), CallError> {
    // Nobody watches yet.
    let (slot, sends) = (most.slot, most.up_to(ShareSize::Smooth));
    #[cfg(target_os = "windows")]
    chip::offer();
    let opened = open(screens, target, hide_app, Arc::new(wanted.clone())).await?;
    let (started, sound) = started(&*opened, sent);
    let encoding = encoding_of(sends, &*opened);
    let resolution = VideoResolution {
        width: encoding.width,
        height: encoding.height,
    };
    // `true`: screen content, which libwebrtc encodes for sharpness over motion.
    let source = NativeVideoSource::new(resolution, true);
    let name = key.track(match slot {
        ShareSlot::First => "screen",
        ShareSlot::Second => "screen-2",
    });
    let track = LocalVideoTrack::create_video_track(&name, RtcVideoSource::Native(source.clone()));
    let (sending, sized) = (track.clone(), track.clone());
    // The media server has the track's only layer paused while nobody watches.
    let watched = move || sending.publishing_layers().iter().any(|layer| layer.active);
    {
        let _entering = entering.lock().await;
        let track = LocalTrack::Video(track);
        sent.picture.expect(&track);
        // Looked at only now: a stop from here on finds it expected, and calls that off.
        if !wanted() {
            sent.picture.forget();
            return Err(CallError::ShareCancelled);
        }
        sent.picture
            .publish_expected(room, track, publish_options(slot, encoding))
            .await
            .map_err(|e| CallError::Share(format!("couldn't send the share: {e}")))?;
    }
    let turns = Turns::default();
    let turn = turns.first(wanted.clone());
    let out = frames_to(source.clone(), sends, &*opened, preview, turn, &events);
    let shown = Shown::new(sends, out.clone(), opened.size());
    let capture = match start(opened, out, wanted).await {
        Ok(capture) => capture,
        Err(e) => {
            sent.unpublish(room).await;
            return Err(e);
        }
    };
    tracing::info!(
        ?slot,
        width = encoding.width,
        height = encoding.height,
        max_bitrate = encoding.max_bitrate,
        "sharing"
    );
    let most = match slot {
        ShareSlot::First => most.allowed(),
        ShareSlot::Second => ShareSize::Smooth,
    };
    let fps = {
        let shown = shown.clone();
        move || shown.fps()
    };
    let published = Published {
        _resting: Resting::new(turns.clone(), fps, watched),
        _sizing: Sizing::new(most, shown.clone(), sized, lines),
        shown,
        capture,
        _awake: Awake::new("sharing your screen in a call"),
        source,
        turns,
    };
    Ok((published, started, sound))
}

/// What the call hears of `opened`, and its sound, if the share can have one.
fn started(
    opened: &dyn OpenSource,
    sent: &SentShare,
) -> (ShareStarted, Option<Arc<dyn SoundSource>>) {
    let sound = opened.sound().filter(|_| sent.sound.is_some());
    let started = ShareStarted {
        shows_this_app: opened.shows_this_app(),
        leaves_app_out: opened.leaves_app_out(),
        may_show_new_windows: opened.may_show_new_windows(),
        sound: sound.as_ref().map(|sound| sound.of.clone()),
    };
    (started, sound.map(|sound| sound.source))
}

fn encoding_of(sends: Sends, opened: &dyn OpenSource) -> ScreenEncoding {
    let size = opened.size();
    sends.encoding(size.width, size.height)
}

/// Where the frames of `opened` go: into `source`, at its own size, when it's its `turn`.
fn frames_to(
    source: NativeVideoSource,
    sends: Sends,
    opened: &dyn OpenSource,
    preview: Preview,
    turn: Turn,
    events: &CallEvents,
) -> FrameOut {
    let (slot, encoding) = (sends.slot, encoding_of(sends, opened));
    let (ends, says) = (turn.clone(), turn.clone());
    let (ended_to, shows_to) = (events.clone(), events.clone());
    // Only of the one shown: a stopped one's capture may say something late.
    let ended = move |why| {
        ends.ended(why, |why| ended_to.send(CallEvent::ShareEnded(slot, why)));
    };
    let shows_us = move |shows| {
        says.say(|| shows_to.send(CallEvent::ShareShowsThisApp(slot, shows)));
    };
    FrameOut::new(source, encoding.size(), ended)
        .at_most(encoding.max_fps as u32)
        .with_preview(preview)
        .with_own_windows(opened.shows_this_app(), shows_us)
        .in_turn(turn)
}

/// Start capturing `opened` into `out`.
async fn start(
    opened: Box<dyn OpenSource>,
    out: FrameOut,
    wanted: impl Fn() -> bool + Send + Sync + 'static,
) -> Result<Capture, CallError> {
    // It waits for ScreenCaptureKit's answer: not on an async worker.
    tokio::task::spawn_blocking(move || start_if_wanted(opened, out, &wanted))
        .await
        .map_err(|e| CallError::Share(format!("starting capture stopped: {e}")))?
        .map_err(capture_error)
}

/// Start capturing `opened` into `out`, unless the share was called off meanwhile (the
/// call ended). On macOS nothing is then captured, not even for a moment (macOS shows
/// that it records the screen). On Windows and Linux the capturer already ran while
/// opening, to learn the size from a first frame, so the system's capture border can
/// show from the pick; calling off here only means no frame is sent.
fn start_if_wanted(
    opened: Box<dyn OpenSource>,
    out: FrameOut,
    wanted: &dyn Fn() -> bool,
) -> Result<Capture, CaptureError> {
    if !wanted() {
        return Err(CaptureError::Cancelled);
    }
    opened.start(out)
}

/// How a share is published (see [`encoding`] for why).
fn publish_options(slot: ShareSlot, encoding: ScreenEncoding) -> TrackPublishOptions {
    TrackPublishOptions {
        source: source_of(slot),
        video_codec: CODEC,
        video_encoding: Some(VideoEncoding {
            max_bitrate: encoding.max_bitrate,
            max_framerate: encoding.max_fps,
        }),
        simulcast: false,
        degradation_preference: Some(DegradationPreference::MaintainResolution),
        ..Default::default()
    }
}

fn capture_error(e: CaptureError) -> CallError {
    match e {
        CaptureError::Cancelled => CallError::ShareCancelled,
        e => CallError::Share(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::capture::FrameSize;
    use crate::capture::test_screens::NotesHiding;

    /// Longer than anything here takes.
    const T: Duration = Duration::from_secs(20);

    /// A source that only notes whether it was started.
    struct Fake(Arc<AtomicBool>);

    impl OpenSource for Fake {
        fn size(&self) -> FrameSize {
            FrameSize {
                width: 640,
                height: 360,
            }
        }

        fn shows_this_app(&self) -> bool {
            false
        }

        fn start(self: Box<Self>, _: FrameOut) -> Result<Capture, CaptureError> {
            self.0.store(true, Ordering::SeqCst);
            Ok(Capture::new(()))
        }
    }

    #[tokio::test]
    async fn a_share_called_off_while_starting_never_captures() {
        let resolution = VideoResolution {
            width: 640,
            height: 360,
        };
        let out = || {
            let size = FrameSize {
                width: 640,
                height: 360,
            };
            FrameOut::new(
                NativeVideoSource::new(resolution.clone(), true),
                size,
                |_| {},
            )
        };
        let started = Arc::new(AtomicBool::new(false));
        let called_off = start_if_wanted(Box::new(Fake(started.clone())), out(), &|| false);
        assert_eq!(called_off.err(), Some(CaptureError::Cancelled));
        assert!(!started.load(Ordering::SeqCst), "nothing captured");
        start_if_wanted(Box::new(Fake(started.clone())), out(), &|| true).unwrap();
        assert!(started.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn the_source_is_told_whether_to_hide_this_app() {
        for hide_app in [true, false] {
            let screens = Arc::new(NotesHiding::default());
            let target = ShareTarget::Screen(1);
            let opened = open(screens.clone(), target, hide_app, Arc::new(|| true)).await;
            assert!(opened.is_ok());
            assert_eq!(screens.told(), [(target, hide_app)]);
        }
    }

    /// A capture that notes whether it runs.
    fn capture() -> (Capture, std::sync::Weak<()>) {
        let runs = Arc::new(());
        let noted = Arc::downgrade(&runs);
        (Capture::new(runs), noted)
    }

    #[tokio::test]
    async fn past_the_limit_it_is_given_up_and_never_shown() {
        let turns = Turns::default();
        let (old, new) = (turns.first(|| true), turns.next(|| true));
        let (started, runs) = capture();
        let took = takes_over(&new, Ok(started), Duration::ZERO).await;
        assert!(matches!(took, TookOver::Not(CallError::Share(_))));
        assert!(runs.upgrade().is_none(), "nor captured");
        new.picture(|| panic!("the person was told it failed"));
        let mut goes_on = false;
        old.picture(|| {
            goes_on = true;
            (true, None)
        });
        assert!(goes_on);
    }

    #[tokio::test]
    async fn seen_by_everyone_at_the_limit_it_counts() {
        let turns = Turns::default();
        let (_old, new) = (turns.first(|| true), turns.next(|| true));
        new.picture(|| (true, None));
        let (started, runs) = capture();
        let took = takes_over(&new, Ok(started), Duration::ZERO).await;
        assert!(matches!(&took, TookOver::Shown(_)));
        assert!(runs.upgrade().is_some(), "and is captured on");
    }

    #[tokio::test]
    async fn one_that_fails_to_start_is_given_up_unless_everyone_saw_it() {
        let failed = || Err(CallError::Share("it broke".into()));
        let turns = Turns::default();
        let (_old, new) = (turns.first(|| true), turns.next(|| true));
        let took = takes_over(&new, failed(), T).await;
        assert!(matches!(took, TookOver::Not(_)));
        new.picture(|| panic!("the person was told it failed"));

        let seen = turns.next(|| true);
        seen.picture(|| (true, None));
        let took = takes_over(&seen, failed(), T).await;
        assert!(matches!(took, TookOver::Lost(_)), "nothing captures it");
    }

    /// Cancelled, and stopped: right away, and nothing of it comes after.
    #[tokio::test]
    async fn one_called_off_is_not_waited_for() {
        for stops in [false, true] {
            let turns = Turns::default();
            let _old = turns.first(|| true);
            let asked = Arc::new(AtomicU64::new(1));
            let still = asked.clone();
            let new = turns.next(move || still.load(Ordering::SeqCst) == 1);
            let waiting = tokio::spawn({
                let (new, started) = (new.clone(), capture().0);
                async move { takes_over(&new, Ok(started), T).await }
            });
            tokio::task::yield_now().await;
            asked.store(2, Ordering::SeqCst);
            match stops {
                true => turns.end(),
                false => turns.look_again(),
            }
            let took = tokio::time::timeout(T / 2, waiting).await.unwrap().unwrap();
            assert!(matches!(took, TookOver::Not(CallError::ShareCancelled)));
            new.picture(|| panic!("called off"));
        }
    }

    #[test]
    fn a_picker_closed_without_a_choice_is_called_off_not_failed() {
        assert!(matches!(
            capture_error(CaptureError::Cancelled),
            CallError::ShareCancelled
        ));
        assert!(matches!(
            capture_error(CaptureError::NotFound),
            CallError::Share(why) if why.contains("isn't there")
        ));
    }

    #[test]
    fn a_share_is_published_as_one_h264_layer_that_keeps_its_resolution() {
        let sends = Sends {
            slot: ShareSlot::First,
            size: ShareSize::Smooth,
            most_bitrate: Some(8_000_000),
        };
        let options = publish_options(sends.slot, sends.encoding(1920, 1080));
        assert_eq!(options.source, TrackSource::Screenshare);
        assert!(matches!(
            options.video_codec,
            livekit::options::VideoCodec::H264
        ));
        assert!(!options.simulcast);
        assert_eq!(
            options.degradation_preference,
            Some(DegradationPreference::MaintainResolution)
        );
        let encoding = options.video_encoding.unwrap();
        assert_eq!(encoding.max_framerate, 60.0);
        assert_eq!(encoding.max_bitrate, 8_000_000, "what the server allows");
    }
}
