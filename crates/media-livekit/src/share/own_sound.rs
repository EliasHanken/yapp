//! The sound of your own share, sent as a track of its own beside the picture: only once
//! you turn it on for the share you have on, and until you turn it off or the share ends.
//! Captured apart from the picture ([`crate::capture::sound`]), which goes on whatever
//! happens to it.
//!
//! Or the sound of a program without a picture ([`OwnSound::share_program`]), which no screen
//! share begins or ends. One person has one sound: either takes the other's place.
//!
//! It goes out only while you may speak in the room, which both our server
//! ([`OwnSound::hold_back`]) and the media server have to allow. A mute for everyone takes it out, by the
//! server's doing, and the SDK (0.13) still counts it as published; so it's taken out here
//! too, and a new track of the same sound goes in once you may again, as the microphone's
//! does ([`crate::call`]).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use livekit::options::{AudioEncoding, TrackPublishOptions};
use livekit::prelude::*;
use livekit::webrtc::audio_source::RtcAudioSource;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::native::stereo::InStereo;
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use yapp_client_core::call::{
    CallError, CallEvent, CallEvents, CaptureEnd, OnlySoundNews, ShareSoundState, Unheard,
};

use crate::announcing::Announcing;
use crate::capture::Capture;
use crate::capture::sound::{SoundOut, SoundSource};
use crate::rights::allowed;
use crate::sent::Sent;
use crate::share::Awake;
use crate::share::open_shares::ShareKey;
use crate::share::sound::Kind;
use crate::taking_out::UNTIL_GONE;

/// Opus's ceiling for it, in bits per second: music in stereo, as LiveKit's own
/// `MUSIC_HIGH_QUALITY_STEREO` has it.
const BITRATE: u64 = 128_000;

/// Hears whether the capture of a program's sound started.
type Started = oneshot::Sender<Result<(), CallError>>;

/// The sound you share in one call. Cheap to clone.
#[derive(Clone)]
pub(crate) struct OwnSound {
    sent: Sent,
    pub(crate) announcing: Announcing,
    events: CallEvents,
    /// Held while deciding what goes into the room and while saying how it stands, so that a
    /// sound which has ended never goes in after it was taken out, nor is said to be on.
    now: Arc<Mutex<Now>>,
}

#[derive(Default)]
struct Now {
    /// The sound the share that is on can have.
    offered: Option<Arc<dyn SoundSource>>,
    /// Which share that is, for the name of its track.
    share: ShareKey,
    /// Which sound is captured, or is to be.
    kind: Kind,
    /// How often the share came to show something else since it started: a word about the sound
    /// of one before doesn't count for this one's.
    switched: u64,
    /// Counts turning it on and off, so that a capture which starts late, or ends late,
    /// counts only for the time it was started for.
    turn: u64,
    playing: Option<Playing>,
    /// Keeps the track that was put in last in stereo.
    in_stereo: Option<InStereo>,
    /// Our server says you may not speak in the call.
    held_back: bool,
}

impl Now {
    /// Nothing is captured from here on.
    fn fall_silent(&mut self) -> Silenced {
        self.turn += 1;
        self.in_stereo = None;
        Silenced(self.playing.take())
    }

    /// The sound of the share is captured now.
    fn is_shares_on(&self) -> bool {
        self.kind == Kind::Screen && self.playing.is_some()
    }
}

/// What was captured until now, if anything was. Dropping it asks the system to stop, which may
/// wait for a callback of its own that wants a lock of ours: so never while one is held.
#[must_use = "dropped once nothing is locked"]
#[derive(Default)]
pub(crate) struct Silenced(#[allow(dead_code)] Option<Playing>);

/// The sound captured now.
struct Playing {
    source: NativeAudioSource,
    _feeding: Feeding,
    /// Dropping it stops capturing.
    _capture: Capture,
    /// For a program's sound; a share has its own.
    _awake: Option<Awake>,
}

struct Feeding(JoinHandle<()>);

impl Drop for Feeding {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl OwnSound {
    /// How it goes is said to `events` ([`CallEvent::ShareSound`], [`CallEvent::OnlySound`]).
    pub(crate) fn new(events: CallEvents) -> Self {
        OwnSound {
            sent: Sent::new(TrackSource::ScreenshareAudio),
            announcing: Announcing::default(),
            events,
            now: Arc::default(),
        }
    }

    pub(crate) fn sent(&self) -> &Sent {
        &self.sent
    }

    /// A share is on whose sound is `sound`, if it can have any, or none is on any more. It's
    /// off until [`turn_on`](Self::turn_on). A program's sound goes on.
    pub(crate) fn offer(&self, sound: Option<Arc<dyn SoundSource>>) -> Silenced {
        self.offer_after(sound, |now| now.switched = 0)
    }

    /// As [`offer`](Self::offer), of the `share` that is on now.
    pub(crate) fn offer_of(
        &self,
        share: ShareKey,
        sound: Option<Arc<dyn SoundSource>>,
    ) -> Silenced {
        self.offer_after(sound, |now| (now.switched, now.share) = (0, share))
    }

    /// The share shows something else now, whose sound is `sound`.
    pub(crate) fn offer_next(&self, sound: Option<Arc<dyn SoundSource>>) -> Silenced {
        self.offer_after(sound, |now| now.switched += 1)
    }

    fn offer_after(
        &self,
        sound: Option<Arc<dyn SoundSource>>,
        which: impl FnOnce(&mut Now),
    ) -> Silenced {
        let mut now = self.lock();
        which(&mut now);
        let before = self.silence(&mut now, Kind::Screen);
        now.offered = sound;
        if now.offered.is_some() {
            // Whatever was last said was of the share before.
            self.say_of_share(&now, ShareSoundState::Off);
        }
        before
    }

    /// Capture the sound of the share there is now, and send it into `room`, in place of a
    /// program's. Nothing waits for that: the share can be stopped meanwhile. Not if it
    /// `switched` more often than whoever asks knows.
    pub(crate) fn turn_on(&self, room: Arc<Room>, switched: u64) {
        let (source, (turn, before)) = {
            let mut now = self.lock();
            if now.switched != switched {
                tracing::info!("the sound of what was shared before isn't turned on");
                return;
            }
            let Some(source) = now.offered.clone().filter(|_| !now.is_shares_on()) else {
                return;
            };
            (source, self.begin(&mut now, Kind::Screen))
        };
        drop(before);
        self.capture(room, source, turn, None);
    }

    /// Capture `source`, the sound of a program, and send it into `room` without a picture, in
    /// place of any other sound of yours. Done once it's captured.
    pub(crate) fn share_program(
        &self,
        room: Arc<Room>,
        source: Arc<dyn SoundSource>,
    ) -> impl Future<Output = Result<(), CallError>> + Send + 'static {
        let (turn, before) = self.begin(&mut self.lock(), Kind::Program);
        drop(before);
        let (started, starts) = oneshot::channel();
        self.capture(room, source, turn, Some(started));
        // Stopped before it started, nobody says.
        async move { starts.await.unwrap_or(Err(CallError::ShareCancelled)) }
    }

    /// Stop capturing a program's sound, and take it out of `room`.
    pub(crate) fn stop_program(&self, room: Arc<Room>) {
        let before = self.silence(&mut self.lock(), Kind::Program);
        drop(before);
        self.tidy(room);
    }

    /// Whatever was captured is over. Returns the turn of the sound of that `kind`, which
    /// comes now, and what was captured.
    fn begin(&self, now: &mut Now, kind: Kind) -> (u64, Silenced) {
        let before = self.silence(now, now.kind);
        now.kind = kind;
        (now.turn, before)
    }

    /// Nothing is captured any more, if that was a sound of that `kind`.
    fn silence(&self, now: &mut Now, kind: Kind) -> Silenced {
        if now.kind != kind {
            return Silenced::default();
        }
        self.sent.forget();
        now.fall_silent()
    }

    /// Start capturing `source` for that `turn`. A program's `started` hears whether it did.
    fn capture(
        &self,
        room: Arc<Room>,
        source: Arc<dyn SoundSource>,
        turn: u64,
        started: Option<Started>,
    ) {
        // One it takes the place of may be in the room still.
        self.tidy(room.clone());
        let this = self.clone();
        yapp_client_core::spawning::spawn(async move {
            let (ended_in, ended_for) = (room.clone(), this.clone());
            let runtime = Handle::current();
            let (out, audio, feeding) = SoundOut::new(move |why| {
                let (this, room) = (ended_for.clone(), ended_in.clone());
                runtime.spawn(async move { this.ended(&room, turn, why).await });
            });
            let feeding = Feeding(feeding);
            let unheard_for = this.clone();
            let out = out.with_unheard(move |why| unheard_for.unheard(turn, why));
            // The system may take its time: not on an async worker.
            let capture = tokio::task::spawn_blocking(move || source.start(out)).await;
            let why = match capture {
                Ok(Ok(capture)) => {
                    let mut now = this.lock();
                    // Turned off meanwhile: what was started ends here.
                    if now.turn != turn {
                        return;
                    }
                    now.playing = Some(Playing {
                        source: audio,
                        _feeding: feeding,
                        _capture: capture,
                        _awake: (started.is_some())
                            .then(|| Awake::new("sharing a program's sound in a call")),
                    });
                    drop(now);
                    this.follow_rights(&room);
                    if let Some(started) = started {
                        let _ = started.send(Ok(()));
                    }
                    return;
                }
                Ok(Err(e)) => e.to_string(),
                Err(e) => format!("starting it stopped: {e}"),
            };
            match started {
                // Whoever waits for it hears why, and nobody else: there was nothing to end.
                Some(started) => {
                    let _ = started.send(Err(CallError::Share(why)));
                }
                None => this.ended(&room, turn, CaptureEnd::Failed(why)).await,
            }
        });
    }

    /// Stop capturing the share's, and take it out of `room`. The share goes on.
    pub(crate) fn turn_off(&self, room: Arc<Room>) {
        let before = {
            let mut now = self.lock();
            let before = self.silence(&mut now, Kind::Screen);
            self.say_of_share(&now, ShareSoundState::Off);
            before
        };
        drop(before);
        self.tidy(room);
    }

    /// The call is over: nothing is captured any more, a program's sound neither. The room
    /// isn't told.
    pub(crate) fn fall_silent(&self) {
        drop(self.offer(None));
        let program = self.silence(&mut self.lock(), Kind::Program);
        drop(program);
    }

    /// Take out of `room` what isn't to be in it.
    fn tidy(&self, room: Arc<Room>) {
        let sent = self.sent.clone();
        yapp_client_core::spawning::spawn(async move { sent.tidy(&room).await });
    }

    /// Why there is nothing to hear of a program's sound changed, in that `turn`.
    fn unheard(&self, turn: u64, why: Option<Unheard>) {
        let now = self.lock();
        if now.turn == turn && now.kind == Kind::Program {
            let news = CallEvent::OnlySound(OnlySoundNews::Unheard(why));
            self.events.send(news);
        }
    }

    /// Capture stopped by itself, or never started, in that `turn`.
    async fn ended(&self, room: &Room, turn: u64, why: CaptureEnd) {
        let before = {
            let mut now = self.lock();
            if now.turn != turn {
                return;
            }
            tracing::info!(?why, kind = ?now.kind, "the sound you share ended by itself");
            let before = now.fall_silent();
            self.sent.forget();
            match (now.kind, why) {
                (Kind::Program, why) => {
                    let ended = CallEvent::OnlySound(OnlySoundNews::Ended(why));
                    self.events.send(ended);
                }
                (Kind::Screen, CaptureEnd::Failed(why)) => {
                    self.say_of_share(&now, ShareSoundState::Failed(why));
                }
                (Kind::Screen, CaptureEnd::Stopped | CaptureEnd::SourceClosed) => {
                    self.say_of_share(&now, ShareSoundState::Off);
                }
            }
            before
        };
        drop(before);
        self.sent.tidy(room).await;
    }

    /// What you may send into `room` changed: whether you `may` send this, as it was said
    /// then. By now that may have changed again, but then this is called again.
    pub(crate) async fn rights_changed(&self, room: &Arc<Room>, may: bool) {
        match may && !self.is_held_back() {
            true => self.put_in(room),
            false => {
                self.wait_for_rights();
                self.sent.tidy(room).await;
            }
        }
    }

    /// Our server says you may not speak in the call, or that you may again. The media
    /// server is told too, and either is enough to keep it out of `room`.
    pub(crate) fn hold_back(&self, room: Arc<Room>, held: bool) {
        self.lock().held_back = held;
        self.follow_rights(&room);
        self.tidy(room);
    }

    /// A reconnect is over: put it back if it was left out of `room`, and take it out if it
    /// came back but isn't to be there.
    pub(crate) async fn reconnected(&self, room: &Arc<Room>) {
        if self.sent.is_lost(room) {
            self.sent.forget();
        }
        self.follow_rights(room);
        self.sent.tidy(room).await;
    }

    /// The media server may never have been told of it: have it taken out of `room`, and
    /// announced again.
    pub(crate) fn announce_anew(&self, room: Arc<Room>) {
        if !self.sent.is_wanted() {
            return;
        }
        self.sent.forget();
        let this = self.clone();
        yapp_client_core::spawning::spawn(async move {
            this.sent.tidy(&room).await;
            tokio::time::sleep(UNTIL_GONE).await;
            this.follow_rights(&room);
        });
    }

    /// Nothing of it goes into the room until you may send it again.
    fn wait_for_rights(&self) {
        let now = self.lock();
        self.sent.forget();
        if now.playing.is_some() {
            self.say_sent(&now, false);
        }
    }

    /// Send what's captured now into `room`, if you may.
    fn follow_rights(&self, room: &Arc<Room>) {
        let let_in = allowed(&room.local_participant(), self.sent.source());
        match let_in && !self.is_held_back() {
            true => self.put_in(room),
            false => self.wait_for_rights(),
        }
    }

    /// Put what's captured into `room`, if anything is and it isn't in it or on its way.
    fn put_in(&self, room: &Arc<Room>) {
        let (track, turn) = {
            let mut now = self.lock();
            let free = !now.held_back && !self.sent.is_wanted();
            let Some(playing) = now.playing.as_ref().filter(|_| free) else {
                return;
            };
            // A new one each time: the server takes one it dropped no more.
            let source = RtcAudioSource::Native(playing.source.clone());
            let name = match now.kind {
                Kind::Screen => now.share.track(now.kind.track()),
                Kind::Program => now.kind.track().to_owned(),
            };
            let track = LocalAudioTrack::create_audio_track(&name, source);
            now.in_stereo = Some(track.rtc_track().send_in_stereo());
            let track = LocalTrack::Audio(track);
            self.sent.expect(&track);
            (track, now.turn)
        };
        let (room, this) = (room.clone(), self.clone());
        // Not ended with the share: only when it's done is it known what to take out.
        yapp_client_core::spawning::spawn(async move {
            let announced = this.announcing.begin();
            let published = this
                .sent
                .publish_expected(&room, track, publish_options())
                .await;
            drop(announced);
            let Err(e) = published else {
                let now = this.lock();
                if now.turn == turn && this.sent.is_in() {
                    this.say_sent(&now, true);
                }
                return;
            };
            tracing::warn!("sharing without sound: {e}");
            let may = allowed(&room.local_participant(), this.sent.source());
            let up = room.connection_state() == ConnectionState::Connected;
            // Not over otherwise: once you may, or a reconnect that is going on is over, it's
            // tried again, if it isn't being already.
            if may && up && !this.sent.is_wanted() {
                let why = CaptureEnd::Failed("the call didn't take it".into());
                this.ended(&room, turn, why).await;
            }
        });
    }

    fn is_held_back(&self) -> bool {
        self.lock().held_back
    }

    /// What's captured is `sent` now, or it isn't as you may not speak.
    fn say_sent(&self, now: &MutexGuard<'_, Now>, sent: bool) {
        match (now.kind, sent) {
            (Kind::Program, sent) => {
                let news = CallEvent::OnlySound(OnlySoundNews::Silenced(!sent));
                self.events.send(news);
            }
            (Kind::Screen, true) => self.say_of_share(now, ShareSoundState::On),
            (Kind::Screen, false) => self.say_of_share(now, ShareSoundState::NotAllowed),
        }
    }

    /// `now`: how it stands doesn't change while it's said.
    fn say_of_share(&self, _now: &MutexGuard<'_, Now>, state: ShareSoundState) {
        self.events.send(CallEvent::ShareSound(state));
    }

    fn lock(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Sent all the time: what's quiet in a film or a game isn't a pause in speaking. Nor is each
/// packet sent twice, as a voice's is: that would double what music takes.
fn publish_options() -> TrackPublishOptions {
    TrackPublishOptions {
        source: TrackSource::ScreenshareAudio,
        audio_encoding: Some(AudioEncoding {
            max_bitrate: BITRATE,
        }),
        dtx: false,
        red: false,
        ..Default::default()
    }
}
