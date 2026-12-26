//! The sound of your own share, sent as a track of its own beside the picture: only once
//! you turn it on for the share you have on, and until you turn it off or the share ends.
//! Captured apart from the picture ([`crate::capture::sound`]), which goes on whatever
//! happens to it.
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
use tokio::task::JoinHandle;
use yapp_client_core::call::{CallEvent, CallEvents, CaptureEnd, ShareSoundState};

use crate::announcing::Announcing;
use crate::capture::Capture;
use crate::capture::sound::{SoundOut, SoundSource};
use crate::rights::allowed;
use crate::sent::Sent;
use crate::taking_out::UNTIL_GONE;

/// Opus's ceiling for it, in bits per second: music in stereo, as LiveKit's own
/// `MUSIC_HIGH_QUALITY_STEREO` has it.
const BITRATE: u64 = 128_000;

/// The sound of your share in one call. Cheap to clone.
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
    fn fall_silent(&mut self) {
        self.turn += 1;
        self.playing = None;
        self.in_stereo = None;
    }
}

/// The sound captured now.
struct Playing {
    source: NativeAudioSource,
    _feeding: Feeding,
    /// Dropping it stops capturing.
    _capture: Capture,
}

struct Feeding(JoinHandle<()>);

impl Drop for Feeding {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl OwnSound {
    /// How it goes is said to `events` ([`CallEvent::ShareSound`]).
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

    /// A share is on whose sound is `sound`, if it can have any. It's off until
    /// [`turn_on`](Self::turn_on).
    pub(crate) fn offer(&self, sound: Option<Arc<dyn SoundSource>>) {
        let mut now = self.lock();
        now.fall_silent();
        now.offered = sound;
        self.sent.forget();
        if now.offered.is_some() {
            // Whatever was last said was of the share before.
            self.say(&now, ShareSoundState::Off);
        }
    }

    /// Capture the sound of the share there is now, and send it into `room`. Nothing waits for
    /// that: the share can be stopped meanwhile.
    pub(crate) fn turn_on(&self, room: Arc<Room>) {
        let (source, turn) = {
            let mut now = self.lock();
            let Some(source) = now.offered.clone().filter(|_| now.playing.is_none()) else {
                return;
            };
            now.turn += 1;
            (source, now.turn)
        };
        let this = self.clone();
        yapp_client_core::spawning::spawn(async move {
            let (ended_in, ended_for) = (room.clone(), this.clone());
            let runtime = Handle::current();
            let (out, audio, feeding) = SoundOut::new(move |why| {
                let (this, room) = (ended_for.clone(), ended_in.clone());
                runtime.spawn(async move { this.ended(&room, turn, why).await });
            });
            let feeding = Feeding(feeding);
            // The system may take its time: not on an async worker.
            let started = tokio::task::spawn_blocking(move || source.start(out)).await;
            let why = match started {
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
                    });
                    drop(now);
                    return this.follow_rights(&room);
                }
                Ok(Err(e)) => e.to_string(),
                Err(e) => format!("starting it stopped: {e}"),
            };
            this.ended(&room, turn, CaptureEnd::Failed(why)).await;
        });
    }

    /// Stop capturing it, and take it out of `room`. The share goes on.
    pub(crate) fn turn_off(&self, room: Arc<Room>) {
        {
            let mut now = self.lock();
            now.fall_silent();
            self.sent.forget();
            self.say(&now, ShareSoundState::Off);
        }
        let sent = self.sent.clone();
        yapp_client_core::spawning::spawn(async move { sent.tidy(&room).await });
    }

    /// The share is over, and its sound with it.
    pub(super) async fn stop(&self, room: &Room) {
        self.fall_silent();
        self.sent.tidy(room).await;
    }

    /// As [`stop`](Self::stop), without telling the room.
    pub(crate) fn fall_silent(&self) {
        self.offer(None);
    }

    /// Capture stopped by itself, or never started, in that `turn`.
    async fn ended(&self, room: &Room, turn: u64, why: CaptureEnd) {
        {
            let mut now = self.lock();
            if now.turn != turn {
                return;
            }
            tracing::info!(?why, "the sound of the share ended by itself");
            now.fall_silent();
            self.sent.forget();
            let state = match why {
                CaptureEnd::Failed(why) => ShareSoundState::Failed(why),
                CaptureEnd::Stopped | CaptureEnd::SourceClosed => ShareSoundState::Off,
            };
            self.say(&now, state);
        }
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
        let sent = self.sent.clone();
        yapp_client_core::spawning::spawn(async move { sent.tidy(&room).await });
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
            self.say(&now, ShareSoundState::NotAllowed);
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
            let track = LocalAudioTrack::create_audio_track("screen_audio", source);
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
                    this.say(&now, ShareSoundState::On);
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

    /// `now`: how it stands doesn't change while it's said.
    fn say(&self, _now: &MutexGuard<'_, Now>, state: ShareSoundState) {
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
