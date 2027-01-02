//! Audio calls (M2a slice 3a): the voice seat this device holds becomes a connection to
//! its media room, with the microphone published and others heard.
//!
//! The media server sits behind a port, [`CallEngine`], so client-core never links a
//! WebRTC stack: an app hands one in ([`crate::ClientConfig::call_engine`]); without
//! one, voice works as before, silently. The adapter for LiveKit (ADR-0009) is the
//! `yapp-media-livekit` crate. [`driver`] makes the call follow the seat, your mute and
//! deafen choice, push-to-talk, and the microphone and speakers you pick ([`devices`]).
//! While a call is up it is sampled for how it's doing ([`stats`]), which a person can
//! copy as a report for a bug ([`ClientHandle::call_report`]).
//!
//! Screen sharing (M2b) rides on the call ([`share`]): you share a window or a screen
//! into it, and watch others' shares on demand. What the server shows others of your
//! share is kept in step with it ([`announce`]).
//!
//! Camera (camera plan slice 3) rides on it too ([`camera`]): your camera, told to the
//! server before it's published, and others' cameras received without a click, bounded
//! to what the app draws.
//!
//! A shared terminal rides on it as packets of text ([`terminals`]).
//!
//! Each person's delay (fast voice slice 2a) comes from the call's samples and the round
//! trips the others' apps report through the server ([`delay`]).
//!
//! The app can make the call quiet on this device for a while ([`quiet`]).

mod announce;
mod app_in_shares;
mod arranged;
pub(crate) mod aside;
mod backgrounds;
mod camera;
mod camera_ask;
mod camera_hold;
mod camera_preview;
mod camera_settings;
mod chat_place;
pub(crate) mod company;
mod cut_off;
mod delay;
mod devices;
mod direct;
mod driver;
mod effects;
mod even_voices;
mod in_view;
mod listening;
mod microphone;
mod narrow;
mod noise;
pub(crate) mod one_call;
mod only_sound;
mod own_pictures;
mod own_share_sound;
mod own_voice;
pub(crate) mod person_volume;
#[cfg(feature = "testing")]
mod pretend;
mod quiet;
mod quieter_shares;
pub(crate) mod ready;
mod report;
pub(crate) mod share;
mod share_volume;
mod sound;
mod speaking;
mod stats;
pub(crate) mod terminals;
mod voice_places;
pub(crate) mod went_on_with;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use time::OffsetDateTime;
use tokio::sync::{Notify, broadcast, mpsc, oneshot};
use yapp_domain::{ChannelId, ChannelUse, UserId};
use yapp_protocol::direct_calls::DirectOffer;
use yapp_protocol::http::MediaEngine;
use yapp_protocol::share::{ShareDto, ShareSlot};

pub use app_in_shares::AppInShare;
pub use arranged::{ArrangedRooms, ArrangedTile, TileKind};
pub use aside::{Aside, AsideError, AsideWay, ShutsTheRoom, TalkingAside};
pub use backgrounds::{
    BackgroundError, MAX_BACKGROUND_BYTES, MAX_BACKGROUND_SIDE, background_thumbnail,
};
pub use camera::{
    CameraError, CameraStop, CameraView, CamerasApart, MAX_CAMERAS, MAX_LARGE, SelfView, TileSize,
    TileSizes, YourCamera, sizes_asked,
};
use camera_ask::CameraAsk;
pub use camera_hold::{CameraClosed, CameraHold};
pub use camera_preview::{
    CameraPreview, OpenCamera, PreviewEnd, PreviewNews, PreviewOf, PreviewRequest,
};
pub use camera_settings::{Camera, CameraQuality, CameraSettings, CameraSetup, ChosenCamera};
pub use chat_place::ChatPlace;
pub(crate) use delay::received_pings;
pub use delay::{CallPath, DelayPart, PersonDelay, VoiceDelays, delay_of};
pub use devices::{
    AudioDevice, AudioDeviceId, AudioDeviceLists, AudioDevices, ChosenDevice, DeviceChoice,
    DeviceConnection, DeviceKind, DeviceSelection, DulledHeadset, PlaysOn, find_device,
};
pub use direct::{DirectNews, DirectTry, DirectWay};
pub(crate) use direct::{DirectWord, SeatAsked, known as direct_calls_known, signal::Signal};
pub(crate) use driver::{deafened, run};
pub use effects::{
    BACKGROUND_SIZE, BackgroundPicture, BlurStrength, BuiltinBackground, CameraEffect,
    CameraEffectFallback, CameraFinder, CameraFinding, CameraLook, EffectSettings,
};
pub use microphone::MicrophoneState;
pub use noise::{NoiseFallback, NoiseSuppression, NoiseSuppressionState};
pub use one_call::{JoinPress, OneCall};
use only_sound::OnlySoundAsk;
pub use only_sound::{OnlySound, OnlySoundNews, OnlySoundSupport, ProgramSound, Unheard};
pub use own_pictures::{MOST_PICTURES, OwnPicture, PictureId, PictureKind};
#[cfg(feature = "testing")]
pub use own_share_sound::PretendShareSound;
pub use own_share_sound::{OwnShareSound, ShareSoundState, SoundOf};
pub use own_voice::{OwnVoice, TakenVoice, Withheld};
use person_volume::Choices;
pub(crate) use person_volume::heard_at;
pub use person_volume::{PersonVolume, PersonVolumes};
#[cfg(feature = "testing")]
pub use pretend::PretendCall;
pub use quiet::{CallQuiet, QuietCall};
use share::{Asks, ShareAsk, YourShare};
pub use share::{
    CaptureEnd, PICK_WAIT, Picture, PreviewSize, ScreenShare, ShareError, ShareFrame, ShareFrames,
    ShareId, SharePicking, ShareSource, ShareStarted, ShareStop, ShareSupport, ShareTarget,
};
pub use share_volume::ShareVolume;
pub use sound::{SoundRoute, SoundToPlay, StopSound};
pub use stats::{
    CallContact, CallQuality, CallStats, MeasuredPerson, MeasuredShare, MeasuredStats, NoiseFrames,
    PersonStats, Reception, ShareRecovery, ShareStats, ShareVideo,
};
#[cfg(feature = "testing")]
pub use terminals::PretendAnswers;
pub use terminals::{PacketLine, TerminalStop, TerminalWatch, YourTerminal};

use crate::client::ClientHandle;

/// The preference that keeps your own share hidden from your call's stage.
const HIDE_YOUR_SHARE: &str = "share.hide_your_own";
/// The same for your own terminal.
const HIDE_YOUR_TERMINAL: &str = "terminal.hide_your_own";
/// The preference for how much of the window your call's stage takes.
const STAGE_SHARE: &str = "stage.share_of_window";
/// Where you want the chat of your call.
const CHAT_PLACE: &str = "stage.chat_place";
/// How you arranged the tiles, by room.
const ARRANGED: &str = "stage.arranged";

/// A future an adapter returns; boxed so that adapters can sit behind `dyn`.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Connects calls on one kind of media server. Apps hand one to client-core, which
/// decides when to connect, to what, and what to send.
pub trait CallEngine: Send + Sync + fmt::Debug {
    /// The media server this engine speaks to; passes for any other kind aren't tried.
    fn kind(&self) -> MediaEngine;

    /// The microphones and speakers there are now. Must not open them: listing happens
    /// outside calls too, and must never start the microphone or ask for permission.
    fn audio_devices(&self) -> BoxFuture<'_, Result<AudioDeviceLists, CallError>>;

    /// What this device can share, and how the person picks it. Must be quick and never
    /// ask the OS for a permission. Engines that can't share say so (the default).
    fn share_support(&self) -> ShareSupport {
        ShareSupport::unavailable("This app can't share a screen.")
    }

    /// Whether this engine can send a camera ([`Call::start_camera`]). Must be quick and
    /// never open a camera or ask the OS for a permission. False by default.
    fn has_camera(&self) -> bool {
        false
    }

    /// Have the system ask the person whether this app may use the camera, if it asks
    /// and hasn't yet, and wait for the answer, however long that takes:
    /// [`CallError::CameraDenied`] if not. Client-core calls it only when the person
    /// turns their camera or its preview on, before anything else is done about it. It
    /// never opens a camera, and neither [`Call::start_camera`] nor a preview may ask.
    /// Fine by default, for engines whose system doesn't ask.
    fn allow_camera(&self) -> BoxFuture<'static, Result<(), CallError>> {
        Box::pin(async { Ok(()) })
    }

    /// The cameras there are now. Must never open one or ask for a permission. None by
    /// default.
    fn cameras(&self) -> BoxFuture<'static, Result<Vec<Camera>, CallError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Open a camera for the person alone, as `request` says, and hand its pictures over
    /// with the look done to them, from the first on. No call, and no way for a picture
    /// to leave this device. Done once it's open; given up on before that, no camera
    /// stays open. Client-core has asked the person first ([`Self::allow_camera`]).
    fn preview_camera(
        &self,
        request: PreviewRequest,
    ) -> BoxFuture<'static, Result<Box<dyn OpenCamera>, CallError>> {
        let _ = request;
        Box::pin(async { Err(CallError::Camera("this app has no camera".into())) })
    }

    /// The windows and screens there are to share now, for the app's own picker
    /// ([`SharePicking::List`]); none where the system picks ([`SharePicking::System`]).
    /// Must never capture anything or ask for a permission.
    fn share_sources(&self) -> BoxFuture<'_, Result<Vec<ShareSource>, CallError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Whether the sound of one program can be shared here ([`Call::share_only_sound`]). Must
    /// be quick, look at no program and never ask the OS for a permission. Engines that can't
    /// say so (the default).
    fn only_sound_support(&self) -> OnlySoundSupport {
        OnlySoundSupport::NotHere("This app can't share sound.".into())
    }

    /// The programs that play a sound now, never this app itself. Client-core asks only when
    /// the person opens the list. Must never capture anything or ask for a permission. None by
    /// default.
    fn program_sounds(&self) -> BoxFuture<'_, Result<Vec<ProgramSound>, CallError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Do ahead what the first call in a run would otherwise wait for. Client-core asks once,
    /// a while after you came online. Must not touch a device (not even list them), ask for a
    /// permission, or send anything to anyone. Nothing by default.
    fn get_ready(&self) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }

    /// You've just asked for a seat, and the call will likely be on the media server at
    /// `url`: the engine may open the connection the call will want, as long as it sends
    /// nothing over it. Only a hint, from the last pass: the call may go elsewhere, or not
    /// come at all, and must come up all the same if the connection doesn't. `None`: no call
    /// comes, so let go of it. Must return at once. Nothing by default.
    fn expect_call(&self, url: Option<&str>) {
        let _ = url;
    }

    /// Join the room `pass` lets you into, publish the microphone, and play what others
    /// send. `controls`, `people` and `devices` hold from the first moment: a muted join
    /// never sends a sound, someone muted for you is never heard, and a picked microphone
    /// is the first one opened. `people` has whoever isn't as loud as usual. A device that
    /// can't be used doesn't fail the call: [`Connected`] says which, and the call uses
    /// what it can (a picked device that is gone gives way to the system default). What
    /// happens to the call afterwards arrives on `events` until it ends; that includes
    /// [`CallEvent::DevicesChanged`] whenever the devices there are change, and
    /// [`CallEvent::NoiseSuppression`] once the call knows what suppresses noise in it,
    /// and whenever that changes.
    fn connect(
        &self,
        pass: MediaPass,
        controls: CallControls,
        people: PersonVolumes,
        devices: DeviceSelection,
        events: CallEvents,
    ) -> BoxFuture<'_, Result<Connected, CallError>>;
}

/// A call that came up, and whether each of the devices asked for is the one it uses.
pub struct Connected {
    pub call: Box<dyn Call>,
    pub input: Result<(), CallError>,
    pub output: Result<(), CallError>,
}

/// A connected call. Dropping it without [`Call::hang_up`] may leave the media server
/// thinking you're there until it notices you've gone.
pub trait Call: Send {
    /// Start or stop sending and hearing, change noise suppression, or even voices out
    /// or not. Takes effect at once, without reconnecting.
    fn apply(&self, controls: CallControls);

    /// Play `sound` with the voices, made as loud as every other sound and a little under
    /// them, in place of one still playing; it ends with the call. The file is anyone's: one
    /// that isn't a sound, or is longer than [`LONGEST`], is refused. Done once it plays, or
    /// says that it doesn't here ([`SoundRoute::Speakers`]).
    ///
    /// [`LONGEST`]: yapp_protocol::soundboard::LONGEST
    fn play_sound(&self, sound: SoundToPlay) -> BoxFuture<'static, Result<SoundRoute, CallError>> {
        let _ = sound;
        Box::pin(async { Err(CallError::Sound("this app plays no sounds in calls".into())) })
    }

    /// Switch the microphone or the speakers to `device` (`None`: the system default)
    /// without reconnecting. On an error the call keeps the device it had. May run long
    /// (the sound card restarts) and is given up on after a while; an engine must make
    /// sure that a switch finishing late, after a mute or a hang-up, leaves the
    /// microphone as those left it.
    fn use_device(
        &self,
        kind: DeviceKind,
        device: Option<ChosenDevice>,
    ) -> BoxFuture<'static, Result<(), CallError>>;

    /// The call's numbers now. Asked about once a second while the call is up, so it
    /// must be cheap and never block; what it can't measure is `None`, not zero. Rates
    /// cover the time since it was last asked.
    fn stats(&self) -> BoxFuture<'static, Result<MeasuredStats, CallError>>;

    /// Bring the microphone back into the call now, if it isn't in it
    /// ([`CallEvent::Microphone`] says how that goes). Fine if it is.
    fn bring_microphone_back(&self) {}

    /// Direct connections beside this call, if the engine makes them. None by default.
    fn direct(&self) -> Option<Arc<dyn DirectWay>> {
        None
    }

    /// The way to send packets of a terminal ([`terminals`]) to people in the call. What
    /// others send comes as [`CallEvent::Packet`]. `None` where the engine can't (the
    /// default).
    fn packets(&self) -> Option<Arc<dyn PacketLine>> {
        None
    }

    /// Leave the room and release the microphone and speakers. Stops any share, and ends
    /// any direct connection.
    fn hang_up(self: Box<Self>) -> BoxFuture<'static, ()>;

    /// Capture `target` and send it into the call as the screen share in `slot`, in place of
    /// anything shared there now; the other goes on. Only the first has sound. With
    /// `hide_app` this app's own windows are left out of a whole screen, where the system
    /// can; [`ShareStarted`] says whether they are. Done once it is captured and published.
    /// If the capture later stops by itself (the window closed), the engine says so with
    /// [`CallEvent::ShareEnded`]. Engines that can't share say so here (the default).
    fn share(
        &self,
        slot: ShareSlot,
        target: ShareTarget,
        hide_app: bool,
    ) -> BoxFuture<'static, Result<ShareStarted, CallError>> {
        let _ = (slot, target, hide_app);
        Box::pin(async { Err(CallError::Share("this app can't share a screen".into())) })
    }

    /// Capture `target` in place of what is shared in `slot` now, without a break: what is
    /// shared goes on until the first picture of `target`, and those who watch go on watching.
    /// If there comes none, it goes on as it was, and why is the answer. The change itself is
    /// said with [`CallEvent::ShareSwitched`], so that it has its place among the other events
    /// of the share. The sound is off after it. Dropping the future calls it off.
    fn switch_share(
        &self,
        slot: ShareSlot,
        target: ShareTarget,
        hide_app: bool,
    ) -> BoxFuture<'static, Result<(), CallError>> {
        let _ = (slot, target, hide_app);
        Box::pin(async { Err(CallError::Share("this app can't switch a share".into())) })
    }

    /// Stop capturing and take the share in `slot` out of the call. Fine if there's none,
    /// and safe while [`Call::share`] is still starting it (that one is stopped too).
    fn stop_sharing(&self, slot: ShareSlot) -> BoxFuture<'static, ()> {
        let _ = slot;
        Box::pin(async {})
    }

    /// Capture the sound of the first share, which is on, and send it beside the picture, or stop
    /// that. Every share starts without, and one that can have it says so
    /// ([`ShareStarted::sound`]). How it goes comes as [`CallEvent::ShareSound`]; the
    /// picture goes on either way. `switched`: how many times the share came to show something
    /// else ([`CallEvent::ShareSwitched`]) before this was asked for. If it did once more since,
    /// nothing is captured: that's another sound.
    fn share_sound(&self, on: bool, switched: u64) {
        let _ = (on, switched);
    }

    /// Whom you talk aside to, who else is in the call, and whether you hold the key. While
    /// you do nobody but those chosen gets a word of you, by any way: rather nobody at all.
    /// The engine says how it stands with [`CallEvent::Aside`].
    fn talk_aside(&self, aside: Aside) {
        let _ = aside;
    }

    /// Does at once what [`Self::talk_aside`] with the key held does to the room: it hears
    /// nothing of you from the moment this returns. Called wherever the key goes down, as
    /// what's told by `talk_aside` may come a moment later. That always comes, and holds.
    fn shuts_the_room(&self) -> ShutsTheRoom {
        Arc::new(|| {})
    }

    /// The way to your own voice in this call, for something on this computer that isn't the call
    /// ([`OwnVoice`]). `None` where the engine can't (the default).
    fn own_voice(&self) -> Option<Arc<dyn OwnVoice>> {
        None
    }

    /// Those who talk aside to you now, by the media server's names for them: hear what they
    /// say aside, and of nobody else. Nobody, until it's said.
    fn hear_asides(&self, of: HashSet<String>) {
        let _ = of;
    }

    /// Whether to look whose voices don't come, and say so ([`CallEvent::Unheard`]). It
    /// doesn't, until it's told to.
    fn look_for_unheard(&self, on: bool) {
        let _ = on;
    }

    /// Whether our server says you may not speak in the call. The microphone is off then
    /// anyway ([`CallControls::send`]); this keeps the sound of your shares out of the call
    /// too, whatever the media server would let you send, and until it's said otherwise.
    fn hold_back(&self, held: bool) {
        let _ = held;
    }

    /// Receive the screen share of `identity` (the media server's name for them) in `slot`,
    /// now or whenever they share there during this call, and hand its frames to `frames` until
    /// [`Call::unwatch`]. The first's sound, if it has any, plays meanwhile, unless you're
    /// deafened. Others' shares are not received unless watched, nor heard.
    fn watch(&self, identity: &str, slot: ShareSlot, frames: ShareFrames) {
        let _ = (identity, slot, frames);
    }

    /// Stop receiving the screen share of `identity` in `slot`.
    fn unwatch(&self, identity: &str, slot: ShareSlot) {
        let _ = (identity, slot);
    }

    /// Play the voice of `identity` (the media server's name for them) at `volume`, now
    /// and whenever they're in this call: after [`CallControls::even_voices`], which
    /// would undo it otherwise. Silent, they aren't received either. The usual until
    /// told.
    fn set_person_volume(&self, identity: &str, volume: PersonVolume) {
        let _ = (identity, volume);
    }

    /// Play the sound of the shares of `identity` at `volume`, now and later in this
    /// call. Said before they're watched, and as it changes.
    fn set_share_volume(&self, identity: &str, volume: ShareVolume) {
        let _ = (identity, volume);
    }

    /// Play the sound `to` shares without a picture (their name on the media server), now or
    /// once it comes, this loud: nobody else's, and with `None` nobody's. Others' aren't
    /// received at all.
    fn listen(&self, to: Option<(&str, ShareVolume)>) {
        let _ = to;
    }

    /// Capture the sound of the program `id` and send it into the call without a picture, in
    /// place of any sent so before. Done once it's captured; the server was told first. How
    /// it goes from there comes as [`CallEvent::OnlySound`]. Engines that can't say so here
    /// (the default).
    fn share_only_sound(&self, id: u64) -> BoxFuture<'static, Result<(), CallError>> {
        let _ = id;
        Box::pin(async { Err(CallError::Share("this app can't share sound".into())) })
    }

    /// Stop capturing it and take it out of the call. Fine if there's none, and safe while
    /// [`Call::share_only_sound`] is still starting one (that one is stopped too).
    fn stop_only_sound(&self) {}

    /// Open the camera `setup` says and publish it into the call. A picked camera that
    /// isn't there is an error; no other opens in its place. Done once it is captured and
    /// published; client-core has told the server first. If the camera later stops by
    /// itself, the engine says so with [`CallEvent::CameraEnded`]. Engines without a
    /// camera say so here (the default).
    fn start_camera(&self, setup: CameraSetup) -> BoxFuture<'static, Result<(), CallError>> {
        let _ = setup;
        Box::pin(async { Err(CallError::Camera("this app can't send a camera".into())) })
    }

    /// Take the camera out of the call and close it. From the moment this is called none
    /// of its pictures is sent. Done once it is closed and can't open any more, however
    /// long that takes: until then the app doesn't say it's off. Fine if there's none, and
    /// safe while [`Call::start_camera`] is still starting one (that one is stopped too).
    fn stop_camera(&self) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }

    /// Receive the camera of `identity` at `size` (the media server sends the smallest
    /// layer that fills it), now or whenever they turn it on during this call, and hand
    /// its frames to `frames` until [`Call::unwatch_camera`]. Others' cameras aren't
    /// received unless watched.
    fn watch_camera(&self, identity: &str, size: TileSize, frames: ShareFrames) {
        let _ = (identity, size, frames);
    }

    /// The camera of `identity`, watched, is drawn at `size` now.
    fn resize_camera(&self, identity: &str, size: TileSize) {
        let _ = (identity, size);
    }

    /// Stop receiving the camera of `identity`: paused, so the media server sends none.
    fn unwatch_camera(&self, identity: &str) {
        let _ = identity;
    }

    /// Hand the frames of your own camera, as sent, to `frames`, as
    /// [`Call::preview`] does for your share; `None`: stop.
    fn camera_preview(&self, preview: Option<(SelfView, ShareFrames)>) {
        let _ = preview;
    }

    /// What to do to your camera's frames before they're sent, now and for cameras
    /// turned on later in this call. Until told, an engine sends strong blur
    /// ([`CameraLook::default`]): never the picture as captured unless asked.
    fn set_camera_look(&self, look: CameraLook) {
        let _ = look;
    }

    /// Hand the frames of your own share in `slot`, as captured, to `frames`, scaled to fit and
    /// no more often than its [`PreviewSize`] says, now and for any started there
    /// later in this call; `None`: stop. Never received back from the media server.
    fn preview(&self, slot: ShareSlot, preview: Option<(PreviewSize, ShareFrames)>) {
        let _ = (slot, preview);
    }

    /// Nobody who watches your first share can use more than `lines` of it, now and for any
    /// started later in this call: send no more. Until this is said, that's 1080.
    fn share_up_to(&self, lines: u32) {
        let _ = lines;
    }
}

/// Where a call connects: a media server and a short-lived pass into one room.
#[derive(Clone, PartialEq, Eq)]
pub struct MediaPass {
    pub url: String,
    /// A credential: never logged or shown.
    pub token: String,
    /// Whether it lets you send your microphone. If not (timed out, say), the call is for
    /// listening: a media server refuses to connect someone who offers one all the same.
    pub microphone: bool,
    /// The most kilobits a second each screen you share may use, as whoever runs the server
    /// set it. `None`: an older server, which doesn't say.
    pub share_max_kbps: Option<u32>,
}

impl fmt::Debug for MediaPass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaPass")
            .field("url", &self.url)
            .field("token", &"<redacted>")
            .field("microphone", &self.microphone)
            .field("share_max_kbps", &self.share_max_kbps)
            .finish()
    }
}

/// What a call does with your microphone and speakers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallControls {
    /// Send the microphone. Off is a muted track, not a torn-down one, so it comes
    /// back quickly (push-to-talk depends on that).
    pub send: bool,
    /// Hear nobody: others' audio is neither played nor fetched.
    pub deafened: bool,
    /// How much noise to take out of what the microphone sends.
    pub noise_suppression: NoiseSuppression,
    /// Make each person equally loud as they're played. Voices only: never the sound of
    /// a shared screen.
    pub even_voices: bool,
    /// Turn the sound of others' shares down while someone you hear talks.
    pub quieter_shares: bool,
    /// Play each voice from a place of its own, to the left or the right: you want it, and
    /// you're on headphones ([`PlaysOn`]). Else everyone is in the middle.
    pub voice_places: bool,
}

/// Why a call ended without us hanging up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallEnd {
    /// The media server took us out (our server asked it to, or the room closed).
    Removed,
    /// The same account connected to the room from somewhere else.
    Replaced,
    /// The connection dropped and the engine's own attempts to get it back failed.
    Lost,
}

/// Something that happened to a call, from its engine.
#[derive(Debug, Clone, PartialEq)]
pub enum CallEvent {
    /// The connection dropped; the engine is getting it back by itself.
    Reconnecting,
    Reconnected,
    /// The call is over. Client-core connects again with a fresh pass if the seat is
    /// still this device's.
    Ended(CallEnd),
    /// The others speaking now, by the media server's name for them. Not you: see
    /// [`CallEvent::YouSpeaking`].
    Speakers(Vec<HeardSpeaker>),
    /// How the others' connections to the media server are, by its word: all of them, as that
    /// changes. It comes some seconds late.
    Connections(Vec<HeardConnection>),
    /// Whether you are speaking, measured on this device as you speak (the media
    /// server's word on it comes too late for your own ring): how loud, from 0 (silent)
    /// to 1 (loudest), or `None` when you aren't. Sent when it changes. Never `Some`
    /// while muted.
    YouSpeaking(Option<f32>),
    /// Whether your microphone is in the call, as that changes. It is when the call
    /// connects; a reconnect may lose it.
    Microphone(MicrophoneState),
    /// The microphones and speakers there are changed (one was plugged in or out, or
    /// the system's default moved): all of them now. Client-core switches the call if
    /// that changes what it should use.
    DevicesChanged(AudioDeviceLists),
    /// The engine restarted a device by itself (its format changed under the call), and
    /// that failed: why, in words the app can show. `Ok` only after an `Err`, once the
    /// device works again. Client-core shows it ([`DeviceChoice::restart_failed`]); the
    /// call stays up.
    DeviceRestarted(DeviceKind, Result<(), String>),
    /// What suppresses noise in the call now: the preset asked for, or a lighter one the
    /// engine fell back to, and why (`fallback`; `None` while the preset runs).
    NoiseSuppression {
        running: NoiseSuppression,
        fallback: Option<NoiseFallback>,
    },
    /// Your share there stopped by itself: the window closed, or capture failed. Client-core
    /// stops it ([`Call::stop_sharing`]) and tells the server.
    ShareEnded(ShareSlot, CaptureEnd),
    /// Whether the sound of your share is sent, as that changes ([`Call::share_sound`]).
    ShareSound(ShareSoundState),
    /// How the sound you share without a picture goes ([`Call::share_only_sound`]).
    OnlySound(OnlySoundNews),
    /// Whether what your share there captures includes this app's own windows, as that changes
    /// ([`ShareStarted::shows_this_app`] is how it began).
    ShareShowsThisApp(ShareSlot, bool),
    /// Your share there is of something else now ([`Call::switch_share`]): what, and what it
    /// captures. What is said of a share after this is of that one.
    ShareSwitched(ShareSlot, ShareTarget, ShareStarted),
    /// Your camera stopped by itself: unplugged, or capture failed. Client-core turns it
    /// off ([`Call::stop_camera`]) and tells the server.
    CameraEnded(CaptureEnd),
    /// Why your camera's effect isn't running as chosen (`None`: it is again), as it
    /// changes. Your camera stays on.
    CameraEffect(Option<CameraEffectFallback>),
    /// How that effect goes: when finding you changes hands, and every few seconds.
    CameraFinding(CameraFinding),
    /// What became of the direct connection of that try ([`Call::direct`]).
    Direct(DirectTry, DirectNews),
    /// How it stands with talking aside ([`Call::talk_aside`]), as that changes.
    Aside(AsideWay),
    /// Whose voices you should hear and don't get, as that changes, by the media server's
    /// name for them. Why isn't known: they keep it from you, or the connection is bad.
    Unheard(Vec<String>),
    /// A packet of a terminal that `from` shares, by the media server's own word for who
    /// sent it ([`PacketLine`]).
    Packet {
        from: String,
        packet: Arc<Vec<u8>>,
    },
}

/// Someone speaking, as the engine names them: for our rooms the identity is a user id.
#[derive(Debug, Clone, PartialEq)]
pub struct HeardSpeaker {
    pub identity: String,
    /// How loud, from 0 (silent) to 1 (loudest).
    pub level: f32,
}

/// How someone's connection is, as the engine names them: for our rooms the identity is a
/// user id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeardConnection {
    pub identity: String,
    pub quality: CallQuality,
}

/// Where an engine reports a call's events. Cheap to clone; sending after the call is
/// over goes nowhere.
#[derive(Debug, Clone)]
pub struct CallEvents(mpsc::UnboundedSender<CallEvent>);

impl CallEvents {
    /// A sender and the receiver its events arrive on (for tests of an engine).
    pub fn channel() -> (CallEvents, mpsc::UnboundedReceiver<CallEvent>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (CallEvents(tx), rx)
    }

    pub fn send(&self, event: CallEvent) {
        let _ = self.0.send(event);
    }
}

/// An engine couldn't connect a call. Client-core tries again with a fresh pass, except
/// after [`CallError::Devices`] ([`CallState::NoDevices`]).
#[derive(Debug, thiserror::Error)]
pub enum CallError {
    /// The media server couldn't be reached, or the connection failed partway.
    #[error("couldn't connect to the media server: {0}")]
    Connect(String),
    /// The media server is there and turned the pass down: another may do.
    #[error("the media server refused the pass: {0}")]
    PassRefused(String),
    /// The microphone or speakers couldn't be opened.
    #[error("couldn't open the microphone or speakers: {0}")]
    Devices(String),
    /// That device change takes effect only after restarting the app (LiveKit on
    /// Windows can't go back to the system default once a device was picked).
    #[error("this takes effect after restarting YAPP")]
    RestartNeeded,
    /// The call's numbers couldn't be read.
    #[error("couldn't measure the call: {0}")]
    Stats(String),
    /// A screen couldn't be shared: capture or publishing failed, or the engine can't.
    #[error("{0}")]
    Share(String),
    /// Sharing was called off before it started: the person closed the system's picker
    /// without a choice, or the call ended meanwhile.
    #[error("sharing was called off")]
    ShareCancelled,
    /// The camera couldn't be sent: opening or publishing failed, or the engine can't.
    #[error("{0}")]
    Camera(String),
    /// No direct connection came of it; the call goes on without.
    #[error("couldn't connect directly: {0}")]
    Direct(String),
    /// A soundboard's sound couldn't be played.
    #[error("{0}")]
    Sound(String),
    /// The system doesn't let this app use the camera.
    #[error("this app may not use the camera")]
    CameraDenied,
    /// A packet of a terminal couldn't be sent.
    #[error("couldn't send a packet: {0}")]
    Packet(String),
}

/// The audio connection for the voice seat this device holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CallState {
    /// No seat here, or this app has no call engine.
    #[default]
    Idle,
    Connecting,
    /// Connected: sending (unless muted) and hearing (unless deafened).
    Connected,
    /// The connection dropped or failed, or nothing comes over it any more; trying again.
    Reconnecting,
    /// You hold a seat but there's no audio for it: the server has no media service,
    /// or one this app can't speak to. Checked again now and then.
    Unavailable,
    /// The microphone or speakers couldn't be opened: no permission, none there, or
    /// taken. Not tried again by itself (each try would reopen the devices, and could
    /// ask for permission again); joining again or [`ClientHandle::retry_call`] does,
    /// once something changed. Slice 3b shows this and offers the fix.
    NoDevices,
}

/// Someone speaking in your call now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Speaker {
    pub user: UserId,
    /// How loud, from 0 (silent) to 1 (loudest).
    pub level: f32,
}

/// The call's state, who is speaking, and the devices there are, for the UI.
#[derive(Debug, Default)]
pub(crate) struct Calls {
    inner: Mutex<CallsInner>,
    /// Asks the driver to try connecting now, whatever it was waiting for.
    retry: Notify,
    /// The app's engine, if it gave one; set once at start.
    engine: OnceLock<Arc<dyn CallEngine>>,
    /// Asks the driver to start or stop sharing; set with the engine.
    commands: OnceLock<mpsc::UnboundedSender<CallCommand>>,
    /// The newest frame of each share watched.
    pub(crate) frames: Arc<share::FrameSlots<ShareId>>,
    /// Which of them your line can't carry in a large size.
    pub(crate) narrow: Arc<narrow::NarrowLines>,
    /// The newest frame of each camera received, yours included while shown.
    pub(crate) camera_frames: Arc<share::FrameSlots<UserId>>,
    /// Each person's delay in the call, and what it's worked out from.
    pub(crate) delays: delay::Delays,
    /// Who watches whose share in it.
    pub(crate) company: company::Company,
    /// Terminals shared in the call.
    pub(crate) terminals: terminals::Terminals,
    /// What all clients of the app share, so that one of them has a call; set once at start.
    one_call: OnceLock<OneCall>,
    /// What direct connections wait for.
    calling_off: direct::CallingOff,
    /// How many offers of a direct connection came by the gateway. Held while the driver is
    /// told what the server said, so it hears that in the order it was judged by.
    direct_offers: Mutex<u64>,
    /// Where the next call will likely be.
    last_server: ready::LastServer,
    /// What the app is shown of talking aside.
    aside: Mutex<aside::AsideShown>,
    /// The server knows talking aside, as of the last connection.
    pub(crate) server_asides: AtomicBool,
    /// The key for talking aside, as of this moment: the driver may be busy connecting.
    pub(crate) aside_key: aside::Key,
    /// What the key does by itself, before the driver hears of it.
    pub(crate) at_once: aside::AtOnce,
    /// Asking a bot aloud.
    pub(crate) asks: crate::ask::Asks,
}

/// What the app asks of the driver.
pub(crate) enum CallCommand {
    Start(ShareAsk, oneshot::Sender<Result<(), ShareError>>),
    Stop(ShareSlot, oneshot::Sender<()>),
    /// Send the sound of your share too, as it was after that many
    /// [switches](ClientHandle::share_switches), or not.
    ShareSound(bool, u64),
    OnlySoundOn(OnlySoundAsk),
    OnlySoundOff,
    /// The shares you want to watch, how your own is shown, or how cameras are
    /// drawn, changed.
    Follow,
    CameraOn(CameraAsk, oneshot::Sender<Result<(), CameraError>>),
    CameraOff(oneshot::Sender<()>),
    BringMicrophoneBack,
    Direct(DirectWord),
    Aside(aside::AsideWord),
    /// Play it, if that's no later than this.
    PlaySound(SoundToPlay, tokio::time::Instant),
}

#[derive(Debug, Default)]
struct CallsInner {
    state: CallState,
    /// The room of the call that is up.
    up_in: Option<ChannelId>,
    speakers: Vec<Speaker>,
    /// Whether your microphone is in the call.
    microphone: MicrophoneState,
    /// As last listed; `None` until then.
    devices: Option<AudioDeviceLists>,
    /// Whether [`Self::devices`] are pretended, which no listing replaces.
    #[cfg(feature = "testing")]
    devices_pretended: bool,
    /// Why the call couldn't switch the microphone, and the speakers.
    switch_failed: [Option<String>; 2],
    /// Why the engine couldn't restart the microphone, and the speakers.
    restart_failed: [Option<String>; 2],
    /// How the call is doing; `None` without one.
    stats: Option<CallStats>,
    /// Your noise suppression choice once read or set; `None` until then.
    noise_choice: Option<NoiseSuppression>,
    /// What suppresses noise in the call and why, as its engine says; `None` without one.
    noise: Option<NoiseSuppressionState>,
    /// Whether everyone is made equally loud, once read or set; `None` until then.
    even_voices: Option<bool>,
    /// Whether shares get quieter while people talk, likewise.
    quieter_shares: Option<bool>,
    /// Whether voices may come from places of their own, likewise.
    voice_places: Option<bool>,
    /// Whether this app is left out of a whole screen you share, likewise.
    hides_app_in_shares: Option<bool>,
    /// Whether a share you watch stays in view while you read, likewise.
    keeps_in_view: Option<bool>,
    /// How loud you chose people to be, once read; `None` until then.
    person_volumes: Option<Arc<Choices>>,
    /// Your own shares, by [`ShareSlot::index`].
    your_shares: [YourShare; 2],
    /// The sound of the first, if it's on and can have any.
    own_share_sound: Option<OwnShareSound>,
    /// The sound you share without a picture.
    only_sound: OnlySound,
    /// Since when others see it, as the server last said.
    only_sound_since: Option<OffsetDateTime>,
    /// The sound you asked to listen to.
    listening: Option<listening::Listening>,
    /// The shares you asked to watch (see [`share::still_watchable`]), in the stay counted next.
    watching: share::Watching,
    watching_in: u64,
    /// How many lines of others' shares you can use as you show them, where that's more than
    /// 1080.
    shown_up_to: HashMap<ShareId, u32>,
    /// The same of those in windows of their own.
    apart_up_to: HashMap<ShareId, u32>,
    /// How loud each person's shares play, once read or set.
    share_volumes: HashMap<UserId, ShareVolume>,
    /// What of yours you hid from the stage, by its preference, once read or set.
    hidden: HashMap<&'static str, bool>,
    /// Your own camera.
    camera: YourCamera,
    /// Counts asking for it and taking that back ([`camera_ask`]).
    camera_asks: u64,
    /// How the app draws others' cameras.
    camera_view: CameraView,
    /// Whose cameras it draws in windows of their own, and how big.
    cameras_apart: CamerasApart,
    /// How the app shows your own camera now; `None` while it doesn't.
    camera_preview: Option<PreviewSize>,
    /// Whose cameras are received now.
    cameras: HashSet<UserId>,
    /// Your choices about cameras once read or set; `None` until then.
    camera_settings: Option<CameraSettings>,
    /// Your camera effect once read or set; `None` until then.
    effect_choice: Option<CameraEffect>,
    /// What was behind you when this account last went on camera, once read or set
    /// ([`went_on_with`]).
    went_on_with: Option<String>,
    /// What goes with it once read or set; `None` until then.
    effect_settings: Option<EffectSettings>,
    /// Moves with every choice and import of a background ([`effects::revision`]).
    effect_rev: u64,
    /// Why your camera's effect isn't running as chosen, as its engine says.
    effect_fallback: Option<CameraEffectFallback>,
    /// How the effect goes, as its engine said last.
    camera_finding: Option<CameraFinding>,
}

impl CallsInner {
    fn yours(&self, slot: ShareSlot) -> &YourShare {
        &self.your_shares[slot.index()]
    }

    fn yours_mut(&mut self, slot: ShareSlot) -> &mut YourShare {
        &mut self.your_shares[slot.index()]
    }
}

impl Calls {
    pub(crate) fn state(&self) -> CallState {
        self.lock().state
    }

    /// Returns whether it changed.
    pub(crate) fn set_state(&self, state: CallState) -> bool {
        std::mem::replace(&mut self.lock().state, state) != state
    }

    pub(crate) fn set_up_in(&self, room: Option<ChannelId>) {
        self.lock().up_in = room;
    }

    /// The room of the call that is up: connected, or getting its connection back by
    /// itself. A call that stopped isn't, though another may be on its way.
    pub(crate) fn up_in(&self) -> Option<ChannelId> {
        self.lock().up_in
    }

    /// Returns whether it changed.
    pub(crate) fn set_speakers(&self, speakers: Vec<Speaker>) -> bool {
        let mut inner = self.lock();
        let changed = inner.speakers != speakers;
        inner.speakers = speakers;
        changed
    }

    /// Returns whether they changed.
    pub(crate) fn set_device_lists(&self, lists: AudioDeviceLists) -> bool {
        let mut inner = self.lock();
        #[cfg(feature = "testing")]
        if inner.devices_pretended {
            return false;
        }
        let changed = inner.devices.as_ref() != Some(&lists);
        inner.devices = Some(lists);
        changed
    }

    pub(crate) fn device_lists(&self) -> Option<AudioDeviceLists> {
        self.lock().devices.clone()
    }

    /// Returns whether it changed.
    pub(crate) fn set_switch_failed(&self, kind: DeviceKind, why: Option<String>) -> bool {
        let mut inner = self.lock();
        let slot = &mut inner.switch_failed[kind as usize];
        std::mem::replace(slot, why.clone()) != why
    }

    pub(crate) fn switch_failed(&self, kind: DeviceKind) -> Option<String> {
        self.lock().switch_failed[kind as usize].clone()
    }

    /// Returns whether it changed.
    pub(crate) fn set_restart_failed(&self, kind: DeviceKind, why: Option<String>) -> bool {
        let mut inner = self.lock();
        let slot = &mut inner.restart_failed[kind as usize];
        std::mem::replace(slot, why.clone()) != why
    }

    pub(crate) fn restart_failed(&self, kind: DeviceKind) -> Option<String> {
        self.lock().restart_failed[kind as usize].clone()
    }

    /// Returns whether they changed.
    pub(crate) fn set_stats(&self, stats: Option<CallStats>) -> bool {
        let mut inner = self.lock();
        let changed = inner.stats != stats;
        inner.stats = stats;
        changed
    }

    pub(crate) fn stats(&self) -> Option<CallStats> {
        self.lock().stats.clone()
    }

    pub(crate) fn noise_choice(&self) -> Option<NoiseSuppression> {
        self.lock().noise_choice
    }

    pub(crate) fn set_noise_choice(&self, choice: NoiseSuppression) {
        self.lock().noise_choice = Some(choice);
    }

    /// Keeps `choice` as read from the preferences, unless one was set meanwhile.
    pub(crate) fn remember_noise_choice(&self, choice: NoiseSuppression) {
        self.lock().noise_choice.get_or_insert(choice);
    }

    pub(crate) fn noise_state(&self) -> Option<NoiseSuppressionState> {
        self.lock().noise
    }

    /// What runs and why it's a fallback, if it is (`None`: no call). Returns whether
    /// that changed.
    pub(crate) fn set_noise_state(&self, state: Option<NoiseSuppressionState>) -> bool {
        let mut inner = self.lock();
        let changed = inner.noise != state;
        inner.noise = state;
        changed
    }

    pub(crate) fn even_voices(&self) -> Option<bool> {
        self.lock().even_voices
    }

    pub(crate) fn set_even_voices(&self, on: bool) {
        self.lock().even_voices = Some(on);
    }

    /// Keeps the choice as read from the preferences, unless one was set meanwhile.
    pub(crate) fn remember_even_voices(&self, on: bool) {
        self.lock().even_voices.get_or_insert(on);
    }

    pub(crate) fn quieter_shares(&self) -> Option<bool> {
        self.lock().quieter_shares
    }

    pub(crate) fn set_quieter_shares(&self, on: bool) {
        self.lock().quieter_shares = Some(on);
    }

    /// Keeps the choice as read from the preferences, unless one was set meanwhile.
    pub(crate) fn remember_quieter_shares(&self, on: bool) {
        self.lock().quieter_shares.get_or_insert(on);
    }

    pub(crate) fn voice_places(&self) -> Option<bool> {
        self.lock().voice_places
    }

    pub(crate) fn set_voice_places(&self, on: bool) {
        self.lock().voice_places = Some(on);
    }

    /// Keeps the choice as read from the preferences, unless one was set meanwhile.
    pub(crate) fn remember_voice_places(&self, on: bool) {
        self.lock().voice_places.get_or_insert(on);
    }

    pub(crate) fn person_volumes(&self) -> Option<Arc<Choices>> {
        self.lock().person_volumes.clone()
    }

    /// Changes how loud you chose people to be, one change at a time.
    pub(crate) fn change_person_volumes<T>(&self, change: impl FnOnce(&mut Choices) -> T) -> T {
        let mut inner = self.lock();
        change(Arc::make_mut(inner.person_volumes.get_or_insert_default()))
    }

    /// Keeps `choices` as read from the preferences, unless some were made meanwhile.
    /// Returns those that stand.
    pub(crate) fn remember_person_volumes(&self, choices: Arc<Choices>) -> Arc<Choices> {
        let mut inner = self.lock();
        inner.person_volumes.get_or_insert(choices).clone()
    }

    pub(crate) fn share_volume(&self, user: UserId) -> Option<ShareVolume> {
        self.lock().share_volumes.get(&user).copied()
    }

    pub(crate) fn set_share_volume(&self, user: UserId, volume: ShareVolume) {
        self.lock().share_volumes.insert(user, volume);
    }

    /// Keeps `volume` as read from the preferences, unless one was set meanwhile. Returns
    /// the one that stands.
    pub(crate) fn remember_share_volume(&self, user: UserId, volume: ShareVolume) -> ShareVolume {
        *self.lock().share_volumes.entry(user).or_insert(volume)
    }

    /// The engine, and where the driver hears about sharing from now on.
    pub(crate) fn set_engine(
        &self,
        engine: Arc<dyn CallEngine>,
    ) -> mpsc::UnboundedReceiver<CallCommand> {
        let _ = self.engine.set(engine);
        let (tx, rx) = mpsc::unbounded_channel();
        let _ = self.commands.set(tx);
        rx
    }

    pub(crate) fn share_one_call(&self, one_call: OneCall) {
        let _ = self.one_call.set(one_call);
    }

    pub(crate) fn one_call(&self) -> &OneCall {
        self.one_call.get_or_init(OneCall::default)
    }

    /// Have the call that is up play `sound`, by `latest`; without one, nothing plays.
    pub(crate) fn play_sound(&self, sound: SoundToPlay, latest: tokio::time::Instant) {
        self.command(CallCommand::PlaySound(sound, latest));
    }

    /// Hand `command` to the driver; false without one.
    fn command(&self, command: CallCommand) -> bool {
        self.commands
            .get()
            .is_some_and(|commands| commands.send(command).is_ok())
    }

    /// The server said this of `room`'s call by the gateway.
    pub(crate) fn direct_said(&self, room: ChannelId, direct: DirectOffer) {
        let mut offers = self.lock_offers();
        if direct == DirectOffer::Offered {
            *offers += 1;
        }
        self.direct_word(DirectWord::Said(room, direct));
    }

    /// The server answered with a seat in `room`, and `direct`: who else is in it is known
    /// now, and whether the call may be direct. It was `asked` for then
    /// ([`Self::seat_asked`]).
    pub(crate) fn direct_with_seat(
        &self,
        room: ChannelId,
        direct: Option<DirectOffer>,
        asked: SeatAsked,
    ) {
        let now = self.lock_offers();
        match direct::said_by_answer(direct, *now != asked.offers) {
            Some(DirectOffer::Offered) => {
                self.direct_word(DirectWord::OfferedWithSeat(room, asked.at));
            }
            Some(direct) => self.direct_word(DirectWord::Said(room, direct)),
            None => {}
        }
    }

    /// A seat is about to be asked for: what its answer is judged by.
    pub(crate) fn seat_asked(&self) -> SeatAsked {
        SeatAsked {
            at: tokio::time::Instant::now(),
            offers: *self.lock_offers(),
        }
    }

    fn lock_offers(&self) -> MutexGuard<'_, u64> {
        self.direct_offers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Tell the driver, if there is one.
    pub(crate) fn direct_word(&self, word: DirectWord) {
        self.command(CallCommand::Direct(word));
    }

    /// Returns whether it changed. `started` says what a share that is on captures.
    pub(crate) fn set_share(
        &self,
        slot: ShareSlot,
        share: ScreenShare,
        started: ShareStarted,
    ) -> bool {
        let mut inner = self.lock();
        let started = match share {
            ScreenShare::On(_) => started,
            _ => ShareStarted::default(),
        };
        let mut changed = false;
        // The second has none.
        if slot == ShareSlot::First {
            let sound = started.sound.clone().map(|of| OwnShareSound {
                of,
                state: ShareSoundState::Off,
            });
            changed = inner.own_share_sound != sound;
            inner.own_share_sound = sound;
        }
        let yours = inner.yours_mut(slot);
        changed |= yours.share != share || yours.started != started;
        if share.target().is_none() {
            yours.since = None;
        }
        changed |= yours.switching.take().is_some();
        if matches!(
            (&yours.share, &share),
            (ScreenShare::On(_), ScreenShare::On(_))
        ) {
            yours.switches += 1;
        }
        yours.share = share;
        yours.started = started;
        changed
    }

    /// Your share there is to be of something else soon, or not after all.
    pub(crate) fn set_switching(&self, slot: ShareSlot, to: Option<ShareTarget>) {
        self.lock().yours_mut(slot).switching = to;
    }

    /// Others last saw your share in `slot` on since then, if it's on.
    pub(crate) fn share_seen_since(&self, slot: ShareSlot, since: OffsetDateTime) {
        let mut inner = self.lock();
        let yours = inner.yours_mut(slot);
        // Others may still see the last one, while the next is on here already.
        if yours.share.target().is_some() && yours.over != Some(since) {
            yours.since = Some(since);
        }
    }

    /// Your share in `slot` that others see on since then has stopped.
    pub(crate) fn share_is_over(&self, slot: ShareSlot, since: OffsetDateTime) {
        self.lock().yours_mut(slot).over = Some(since);
    }

    /// Your share in `slot` as others saw it last, if it's still the same one: switching to another
    /// window doesn't make it a new one, stopping and starting does.
    pub(crate) fn share_going_on(&self, slot: ShareSlot) -> Option<ShareDto> {
        let sound = self.share_has_sound(slot);
        let inner = self.lock();
        let yours = inner.yours(slot);
        let kind = yours.share.target()?.kind();
        yours.since.map(|since| ShareDto { kind, since, sound })
    }

    /// As [`Self::set_share`], for the share that is on: its sound stays as it is.
    pub(crate) fn set_share_shows_us(&self, slot: ShareSlot, shows: bool) -> bool {
        let mut inner = self.lock();
        let shown = &mut inner.yours_mut(slot).started.shows_this_app;
        std::mem::replace(shown, shows) != shows
    }

    pub(crate) fn share_started(&self, slot: ShareSlot) -> ShareStarted {
        self.lock().yours(slot).started.clone()
    }

    pub(crate) fn preview(&self, slot: ShareSlot) -> Option<PreviewSize> {
        self.lock().yours(slot).preview
    }

    /// How many lines of the share `of` you can use, if more than 1080: what you show, as far as
    /// your line carries it.
    pub(crate) fn shown_up_to(&self, of: ShareId) -> Option<u32> {
        if self.narrow.gave_up(of) {
            return None;
        }
        let state = self.lock();
        let (here, apart) = (state.shown_up_to.get(&of), state.apart_up_to.get(&of));
        here.max(apart).copied()
    }

    /// Returns whether it changed.
    fn set_preview(&self, slot: ShareSlot, preview: Option<PreviewSize>) -> bool {
        std::mem::replace(&mut self.lock().yours_mut(slot).preview, preview) != preview
    }

    /// Returns whether it changed.
    pub(crate) fn set_camera(&self, camera: YourCamera) -> bool {
        let mut inner = self.lock();
        let changed = inner.camera != camera;
        inner.camera = camera;
        changed
    }

    pub(crate) fn camera_view(&self) -> CameraView {
        self.lock().camera_view.clone()
    }

    pub(crate) fn cameras_apart(&self) -> CamerasApart {
        self.lock().cameras_apart.clone()
    }

    pub(crate) fn camera_preview(&self) -> Option<PreviewSize> {
        self.lock().camera_preview
    }

    /// Returns whether it changed.
    pub(crate) fn set_received_cameras(&self, cameras: HashSet<UserId>) -> bool {
        let mut inner = self.lock();
        let changed = inner.cameras != cameras;
        inner.cameras = cameras;
        changed
    }

    pub(crate) fn share(&self, slot: ShareSlot) -> ScreenShare {
        self.lock().yours(slot).share.clone()
    }

    /// The shares you watch in this `stay`.
    fn watching(&self, stay: u64) -> HashSet<ShareId> {
        let state = self.lock();
        let watching = (state.watching_in == stay).then(|| state.watching.keys().copied());
        watching.into_iter().flatten().collect()
    }

    /// Change the shares you watch in this `stay` ([`crate::voice::Voices::stay`]) with `change`,
    /// the set locked throughout, so the app (a click) and the driver (pruning) can't undo each
    /// other. Those of an earlier stay are over, and a change meant for one changes nothing.
    /// Returns what `change` returns.
    pub(crate) fn update_watching<R>(
        &self,
        stay: u64,
        change: impl FnOnce(&mut share::Watching) -> R,
    ) -> R {
        let mut state = self.lock();
        if stay < state.watching_in {
            return change(&mut share::Watching::new());
        }
        if stay > state.watching_in {
            state.watching_in = stay;
            state.watching.clear();
        }
        change(&mut state.watching)
    }

    pub(crate) fn engine(&self) -> Option<&Arc<dyn CallEngine>> {
        self.engine.get()
    }

    pub(crate) fn want_retry(&self) {
        self.retry.notify_one();
    }

    pub(crate) async fn retry_wanted(&self) {
        self.retry.notified().await;
    }

    pub(crate) fn aside(&self) -> MutexGuard<'_, aside::AsideShown> {
        self.aside.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn lock(&self) -> MutexGuard<'_, CallsInner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl ClientHandle {
    /// The audio connection for your seat on this device. Changes come with
    /// [`crate::ClientEvent::CallChanged`].
    pub fn call_state(&self) -> CallState {
        self.shared.calls.lock().state
    }

    /// Who is speaking in your call now, loudest first; empty outside a call. Someone
    /// who stops still shows for a moment (0.3 s), so rings don't flicker between words;
    /// someone muted never shows. Changes come with
    /// [`crate::ClientEvent::SpeakingChanged`].
    pub fn speakers(&self) -> Vec<Speaker> {
        self.shared.calls.lock().speakers.clone()
    }

    /// Pretend these are the microphones and speakers there are, for an app's tests:
    /// from now on, whatever the engine lists.
    #[cfg(feature = "testing")]
    pub fn pretend_audio_devices(&self, lists: AudioDeviceLists) {
        let mut inner = self.shared.calls.lock();
        inner.devices = Some(lists);
        inner.devices_pretended = true;
    }

    /// Pretend these people speak in your call now, for an app's tests without one.
    #[cfg(feature = "testing")]
    pub fn pretend_speakers(&self, speakers: Vec<Speaker>) {
        self.shared.calls.set_speakers(speakers);
    }

    /// Try connecting the call again now: after the microphone couldn't be opened
    /// ([`CallState::NoDevices`]) and you've fixed that (granted permission, plugged one
    /// in, picked another), or to skip a wait between attempts.
    pub fn retry_call(&self) {
        self.shared.calls.want_retry();
    }

    /// Whether you may do `what` in the call you're in on this device, as far as roles go:
    /// true without one, where something else says no.
    pub fn may_here(&self, what: ChannelUse) -> bool {
        let here = self.shared.voice.here();
        here.is_none_or(|room| self.may_use(room, what))
    }

    /// Share `target` (a window or a screen) into your call on this device, in place of
    /// what you share now. Done once it is captured and sent; everyone in the call then
    /// sees that you share ([`crate::ClientEvent::VoiceChanged`]) and may watch it. It
    /// stops when you stop it, leave or move, the call drops, or the window closes;
    /// [`Self::screen_share`] says which ([`crate::ClientEvent::ShareChanged`]).
    ///
    /// Asked for when this is called, not once the future is awaited, so that
    /// [`Self::stop_screen_share`] called next always comes after it.
    pub fn share_screen(
        &self,
        target: ShareTarget,
    ) -> impl Future<Output = Result<(), ShareError>> + Send + use<> {
        self.start_share(ShareSlot::First, target)
    }

    /// As [`Self::share_screen`], in `slot`: the share you have in the other goes on. A second
    /// one needs a server that knows of it ([`Self::may_share_two`]), and goes without sound.
    /// What one shows can't be shared in the other too ([`ShareError::AlreadyShared`]).
    pub fn start_share(
        &self,
        slot: ShareSlot,
        target: ShareTarget,
    ) -> impl Future<Output = Result<(), ShareError>> + Send + use<> {
        let asked = self.ask_to_share(slot, target, Asks::Start);
        async move { asked?.await.unwrap_or(Err(ShareError::Stopped)) }
    }

    /// Whether you can have two shares on at once here, as of the last connection.
    pub fn may_share_two(&self) -> bool {
        self.shared.calls.company.server_has_second_share()
    }

    fn ask_to_share(
        &self,
        slot: ShareSlot,
        target: ShareTarget,
        asks: Asks,
    ) -> Result<oneshot::Receiver<Result<(), ShareError>>, ShareError> {
        (self.ensure_not_trying_out()).map_err(|_| ShareError::TryingOut)?;
        if !self.may_here(ChannelUse::Share) {
            return Err(ShareError::NotAllowed);
        }
        if slot.is_second() && !self.may_share_two() {
            return Err(ShareError::OneOnly);
        }
        let calls = &self.shared.calls;
        let (reply, answer) = oneshot::channel();
        if !calls.command(CallCommand::Start(
            calls.share_ask(slot, target, asks),
            reply,
        )) {
            return Err(ShareError::Failed("this app can't share a screen".into()));
        }
        Ok(answer)
    }

    /// Show `target` in your share in `slot` instead of what it shows now. Those who watch go
    /// on watching, and see what was there until the first picture of `target`; if it can't be
    /// shared, or nothing is picked, they go on seeing that. Its sound is off afterwards, and
    /// whether this app is left out of it is decided anew ([`Self::app_in_share`]). Only a
    /// share that is on can be switched: this never starts one.
    pub fn switch_share(
        &self,
        slot: ShareSlot,
        target: ShareTarget,
    ) -> impl Future<Output = Result<(), ShareError>> + Send + use<> {
        let asked = self.ask_to_share(slot, target, Asks::Switch);
        async move { asked?.await.unwrap_or(Err(ShareError::Stopped)) }
    }

    /// What your share in `slot` is about to show instead ([`Self::switch_share`]), if
    /// something is on its way or being picked. Changes come with
    /// [`crate::ClientEvent::ShareChanged`].
    pub fn switching_share(&self, slot: ShareSlot) -> Option<ShareTarget> {
        self.shared.calls.lock().yours(slot).switching
    }

    /// How many times a share of yours in `slot` came to show something else. What it shows
    /// may read the same before and after ([`ShareTarget::SystemPicker`]), so only this tells
    /// whether a switch came.
    pub fn share_switches(&self, slot: ShareSlot) -> u64 {
        self.shared.calls.lock().yours(slot).switches
    }

    /// What this device can share, and how the person picks it (from the app's call
    /// engine; without one, nothing).
    pub fn share_support(&self) -> ShareSupport {
        match self.shared.calls.engine() {
            Some(engine) => engine.share_support(),
            None => ShareSupport::unavailable("This app can't share a screen."),
        }
    }

    /// The windows and screens there are to share now, for the app's own picker. Empty
    /// where the system picks, or without a call engine.
    pub async fn share_sources(&self) -> Result<Vec<ShareSource>, ShareError> {
        let Some(engine) = self.shared.calls.engine().cloned() else {
            return Ok(Vec::new());
        };
        engine
            .share_sources()
            .await
            .map_err(|e| ShareError::Failed(e.to_string()))
    }

    /// Stop sharing, or take back asking for it, wherever that got to; fine if you did
    /// neither. No share starts any more from when this is called. The future returned is
    /// done once capture has stopped and the server took the share back. It waits at most
    /// 5 seconds for the server, and not at all while that's known to be out of reach: the
    /// server then hears of the stop as soon as it can, before any other share of yours.
    pub fn stop_screen_share(&self) -> impl Future<Output = ()> + Send + use<> {
        self.stop_share(ShareSlot::First)
    }

    /// As [`Self::stop_screen_share`], the one in `slot`; the other goes on.
    pub fn stop_share(&self, slot: ShareSlot) -> impl Future<Output = ()> + Send + use<> {
        self.shared.calls.take_back_share(slot);
        let (reply, done) = oneshot::channel();
        let told = (self.shared.calls).command(CallCommand::Stop(slot, reply));
        let client = self.clone();
        async move {
            if told {
                let _ = done.await;
            }
            client
                .until(|c| c.your_share(slot) != ScreenShare::Stopping)
                .await;
        }
    }

    /// Your own share on this device: off (and why the last one stopped), starting,
    /// or on.
    pub fn screen_share(&self) -> ScreenShare {
        self.your_share(ShareSlot::First)
    }

    /// As [`Self::screen_share`], the one in `slot`.
    pub fn your_share(&self, slot: ShareSlot) -> ScreenShare {
        self.shared.calls.share(slot)
    }

    /// Receive the share `of` as it's on now in your call. Watched shares send their frames
    /// ([`Self::share_frame`]) and are heard ([`Self::share_volume`]); others aren't
    /// received at all. Forgotten when the share ends or they leave your call: their next
    /// one is another share, to open anew. Where the server can say it
    /// ([`Self::says_who_watches`]), everyone in the call reads that you watch, from before
    /// the first frame until you stop. Someone you've blocked isn't watched: blocking
    /// them closes it, and unblocking them doesn't open it again.
    pub fn watch_share(&self, of: impl Into<ShareId>) {
        let (sh, of) = (&self.shared, of.into());
        if sh.blocks.contains(of.user) {
            return;
        }
        let (here, stay) = sh.voice.here_now();
        let shown = here.and_then(|room| {
            let people = sh.voice.in_channel(room);
            people.into_iter().find(|seat| seat.user_id == of.user)
        });
        let since = shown
            .and_then(|seat| seat.share(of.slot))
            .map(|share| share.since);
        let opened = |watching: &mut share::Watching| watching.insert(of, since) != Some(since);
        if sh.calls.update_watching(stay, opened) {
            sh.calls.narrow.forget(of);
            sh.calls.command(CallCommand::Follow);
        }
    }

    /// Stop receiving the share `of`.
    pub fn unwatch_share(&self, of: impl Into<ShareId>) {
        let (sh, of) = (&self.shared, of.into());
        let closed = |watching: &mut share::Watching| watching.remove(&of).is_some();
        if sh.calls.update_watching(sh.voice.stay(), closed) {
            sh.calls.command(CallCommand::Follow);
        }
    }

    /// The shares you watch now.
    pub fn watched_shares(&self) -> HashSet<ShareId> {
        self.shared.calls.watching(self.shared.voice.stay())
    }

    /// Show your own share at `size` (`None`: it isn't shown): its frames come as
    /// captured, scaled to fit, as [`Self::share_frame`] of your own id. Kept for calls
    /// to come in this run; only frames of a share that is on come.
    pub fn show_your_share(&self, size: Option<PreviewSize>) {
        self.show_share(ShareSlot::First, size);
    }

    /// The shares of others that you show, and how large, in pixels; those you leave out aren't
    /// in sight. Whoever shares sends a picture as large as somebody can use, so this is told
    /// to the server with the shares you watch.
    pub fn show_their_shares(&self, shown: impl IntoIterator<Item = (ShareId, TileSize)>) {
        self.show_shares_in(|state| &mut state.shown_up_to, shown);
    }

    /// The same of shares in windows of their own, whatever [`Self::show_their_shares`] says.
    pub fn show_their_shares_apart(&self, shown: impl IntoIterator<Item = (ShareId, TileSize)>) {
        self.show_shares_in(|state| &mut state.apart_up_to, shown);
    }

    fn show_shares_in(
        &self,
        place: fn(&mut CallsInner) -> &mut HashMap<ShareId, u32>,
        shown: impl IntoIterator<Item = (ShareId, TileSize)>,
    ) {
        let up_to = |(of, size)| Some((of, share::lines_of_use(size)?));
        let shown: HashMap<_, _> = shown.into_iter().filter_map(up_to).collect();
        let calls = &self.shared.calls;
        let changed = {
            let mut state = calls.lock();
            let before = std::mem::replace(place(&mut state), shown.clone());
            before != shown
        };
        if changed {
            calls.command(CallCommand::Follow);
        }
    }

    /// How many lines of the share `of` the server hears you can use, if more than 1080.
    #[cfg(feature = "testing")]
    pub fn their_share_up_to(&self, of: impl Into<ShareId>) -> Option<u32> {
        self.shared.calls.shown_up_to(of.into())
    }

    /// As [`Self::show_your_share`], the one in `slot`.
    pub fn show_share(&self, slot: ShareSlot, size: Option<PreviewSize>) {
        if self.shared.calls.set_preview(slot, size) {
            self.shared.calls.command(CallCommand::Follow);
        }
    }

    /// Whether you hid your own share from your call's stage on this device.
    pub fn your_share_hidden(&self) -> bool {
        self.is_hidden(HIDE_YOUR_SHARE)
    }

    /// Hide your own share from your call's stage, or show it again; kept on this
    /// device.
    pub fn hide_your_share(&self, hidden: bool) {
        self.keep_hidden(HIDE_YOUR_SHARE, hidden);
    }

    /// Whether you hid your own terminal from your call's stage on this device.
    pub fn your_terminal_hidden(&self) -> bool {
        self.is_hidden(HIDE_YOUR_TERMINAL)
    }

    /// Hide your own terminal from your call's stage, or show it again; kept on this
    /// device. Others see it all the same.
    pub fn hide_your_terminal(&self, hidden: bool) {
        self.keep_hidden(HIDE_YOUR_TERMINAL, hidden);
    }

    /// Whether what the preference `what` is about is hidden from you.
    fn is_hidden(&self, what: &'static str) -> bool {
        let calls = &self.shared.calls;
        if let Some(hidden) = calls.lock().hidden.get(what) {
            return *hidden;
        }
        let stored = self.shared.cache.pref(what).ok().flatten();
        let hidden = stored.as_deref() == Some("true");
        *calls.lock().hidden.entry(what).or_insert(hidden)
    }

    fn keep_hidden(&self, what: &'static str, hidden: bool) {
        self.shared.calls.lock().hidden.insert(what, hidden);
        let value = if hidden { "true" } else { "false" };
        if let Err(e) = self.shared.cache.queue_pref(what, value) {
            tracing::warn!(error = %e, what, "couldn't keep what you hide");
        }
    }

    /// How much of the window's height your call's stage takes on this device, if you
    /// dragged its edge.
    pub fn stage_share(&self) -> Option<f32> {
        let stored = self.shared.cache.pref(STAGE_SHARE).ok().flatten()?;
        stored.parse().ok().filter(|share: &f32| share.is_finite())
    }

    /// Keep how much of the window's height the stage takes; on this device.
    pub fn keep_stage_share(&self, share: f32) {
        if let Err(e) = (self.shared.cache).queue_pref(STAGE_SHARE, &share.to_string()) {
            tracing::warn!(error = %e, "couldn't keep the stage's height");
        }
    }

    /// Where you want the chat of your call on this device, if you chose. For when the app
    /// starts: a new choice takes a moment to be written.
    pub fn chat_place(&self) -> Option<ChatPlace> {
        let stored = self.shared.cache.pref(CHAT_PLACE).ok().flatten()?;
        ChatPlace::ALL
            .into_iter()
            .find(|place| place.stored() == stored)
    }

    /// Keep where you want the chat of your call; on this device.
    pub fn keep_chat_place(&self, place: ChatPlace) {
        if let Err(e) = (self.shared.cache).queue_pref(CHAT_PLACE, place.stored()) {
            tracing::warn!(error = %e, "couldn't keep where the chat is");
        }
    }

    /// How you arranged the tiles of your calls on this device, by room. For when the app
    /// starts, as [`Self::chat_place`].
    pub fn arranged_rooms(&self) -> ArrangedRooms {
        let stored = self.shared.cache.pref(ARRANGED).ok().flatten();
        let read = stored.map(|stored| serde_json::from_str(&stored));
        read.and_then(|rooms| {
            rooms
                .inspect_err(|e| tracing::warn!(error = %e, "couldn't read how the tiles stood"))
                .ok()
        })
        .unwrap_or_default()
    }

    /// Keep how you arranged them; on this device.
    pub fn keep_arranged_rooms(&self, rooms: &ArrangedRooms) {
        let kept = serde_json::to_string(rooms)
            .map_err(|e| e.to_string())
            .and_then(|json| {
                let cache = &self.shared.cache;
                cache.queue_pref(ARRANGED, &json).map_err(|e| e.to_string())
            });
        if let Err(error) = kept {
            tracing::warn!(error, "couldn't keep how the tiles stand");
        }
    }

    /// Whether what your share in `slot` captures includes this app's own windows, so that,
    /// drawn here, it would show itself (false without a share).
    pub fn your_share_shows_this_app(&self, slot: ShareSlot) -> bool {
        self.shared.calls.share_started(slot).shows_this_app
    }

    /// Whether those watching a share of yours may see a window this app opens now (false without
    /// a share).
    pub fn your_share_may_show_new_windows(&self) -> bool {
        ShareSlot::BOTH.into_iter().any(|slot| {
            let started = self.shared.calls.share_started(slot);
            started.shows_this_app || started.may_show_new_windows
        })
    }

    /// The newest frame of the share `of`, if one came since the last you took.
    /// [`crate::ClientEvent::ShareFrame`] says when one is waiting.
    pub fn share_frame(&self, of: impl Into<ShareId>) -> Option<ShareFrame> {
        self.shared.calls.frames.take(of.into())
    }

    /// Whether this app and this server can carry a camera (the server names
    /// `camera.v1`, as of the last connection).
    pub fn camera_available(&self) -> bool {
        let server = self
            .shared
            .server_camera
            .load(std::sync::atomic::Ordering::Relaxed);
        server && self.shared.calls.engine().is_some_and(|e| e.has_camera())
    }

    /// Turn your camera on in your call on this device: the server is told first (it
    /// may refuse with [`CameraError::Full`]), then the camera opens and is sent.
    /// Everyone in the call then sees it on ([`crate::ClientEvent::VoiceChanged`]).
    /// Only ever from the person's own action: nothing turns it on by itself.
    ///
    /// Asked for when this is called, not once the future is awaited, so that
    /// [`Self::stop_camera`] called next always comes after it. The camera shows as
    /// [`YourCamera::Starting`] from then on. A preview open now closes by itself, and the
    /// camera opens after that.
    pub fn start_camera(&self) -> impl Future<Output = Result<(), CameraError>> + Send + use<> {
        let asked = self.ask_for_camera(camera_settings::settings(&self.shared).setup());
        async move { asked?.await.unwrap_or(Err(CameraError::Stopped)) }
    }

    /// As [`Self::start_camera`], with the very camera a preview showed in the picture `of`,
    /// whatever the system's default is by now. From then on no preview comes first
    /// ([`Self::camera_previews_first`]) until something else is behind you.
    pub fn start_camera_as_shown(
        &self,
        of: &PreviewOf,
    ) -> impl Future<Output = Result<(), CameraError>> + Send + use<> {
        went_on_with::went_on(&self.shared);
        self.change_camera_settings(|settings| settings.previewed = true);
        let asked = self.ask_for_camera(of.setup());
        async move { asked?.await.unwrap_or(Err(CameraError::Stopped)) }
    }

    fn ask_for_camera(
        &self,
        setup: CameraSetup,
    ) -> Result<oneshot::Receiver<Result<(), CameraError>>, CameraError> {
        (self.ensure_not_trying_out()).map_err(|_| CameraError::TryingOut)?;
        if !self.camera_available() {
            return Err(CameraError::Unavailable);
        }
        if !self.may_here(ChannelUse::Camera) {
            return Err(CameraError::NotAllowed);
        }
        let sh = &self.shared;
        let (ask, changed) = sh.calls.ask_for_camera(sh.voice.here(), setup);
        if changed {
            let _ = sh.events.send(crate::ClientEvent::CameraChanged);
        }
        let (reply, answer) = oneshot::channel();
        if !sh.calls.command(CallCommand::CameraOn(ask, reply)) {
            if sh.calls.settle_camera_ask(YourCamera::Off) {
                let _ = sh.events.send(crate::ClientEvent::CameraChanged);
            }
            return Err(CameraError::Unavailable);
        }
        Ok(answer)
    }

    /// Turn your camera off, or take back asking for it, wherever that got to. Done from
    /// when this is called: the camera is out of the call, the server is told, and none
    /// opens any more. The future returned is done once the camera is closed too
    /// ([`YourCamera::Stopping`] until then).
    pub fn stop_camera(&self) -> impl Future<Output = ()> + Send + use<> {
        self.shared.calls.take_back_camera();
        let (reply, done) = oneshot::channel();
        let told = self.shared.calls.command(CallCommand::CameraOff(reply));
        let client = self.clone();
        async move {
            if told {
                let _ = done.await;
            }
            client.until(|c| c.camera() != YourCamera::Stopping).await;
        }
    }

    /// Wait until `done`, looking again whenever something changed.
    async fn until(&self, done: impl Fn(&Self) -> bool) {
        let mut events = self.shared.events.subscribe();
        while !done(self) {
            if let Err(broadcast::error::RecvError::Closed) = events.recv().await {
                return;
            }
        }
    }

    /// Your own camera on this device ([`crate::ClientEvent::CameraChanged`]).
    pub fn camera(&self) -> YourCamera {
        self.shared.calls.lock().camera.clone()
    }

    /// Say how the app draws others' cameras now: what's received follows it
    /// ([`CameraView`]). Kept for calls to come in this run; [`CameraView::Hidden`] until
    /// said.
    pub fn show_cameras(&self, view: CameraView) {
        let changed = {
            let mut inner = self.shared.calls.lock();
            let changed = inner.camera_view != view;
            inner.camera_view = view;
            changed
        };
        if changed {
            self.shared.calls.command(CallCommand::Follow);
        }
    }

    /// Say whose cameras the app draws in windows of their own now, and how big each is
    /// there in pixels: they are received at that size whatever [`Self::show_cameras`]
    /// says, also while the main window draws nothing. Nobody is received twice for it.
    /// Kept until said again; nobody until said.
    pub fn show_cameras_apart(&self, apart: CamerasApart) {
        let changed = {
            let mut inner = self.shared.calls.lock();
            let changed = inner.cameras_apart != apart;
            inner.cameras_apart = apart;
            changed
        };
        if changed {
            self.shared.calls.command(CallCommand::Follow);
        }
    }

    /// Whose cameras are received now: the rest of those with their camera on show
    /// their avatar ([`crate::ClientEvent::CamerasChanged`]).
    pub fn received_cameras(&self) -> HashSet<UserId> {
        self.shared.calls.lock().cameras.clone()
    }

    /// Show your own camera at `size` (`None`: it isn't shown): its frames come as
    /// sent, mirrored for you unless you chose not ([`CameraSettings::mirror`]), as
    /// [`Self::camera_frame`] of your own id, never received back.
    pub fn show_your_camera(&self, size: Option<PreviewSize>) {
        let changed = {
            let mut inner = self.shared.calls.lock();
            std::mem::replace(&mut inner.camera_preview, size) != size
        };
        if changed {
            self.shared.calls.command(CallCommand::Follow);
        }
    }

    /// The newest frame of `user`'s camera, if one came since the last you took.
    /// [`crate::ClientEvent::CameraFrame`] says when one is waiting.
    pub fn camera_frame(&self, user: UserId) -> Option<ShareFrame> {
        self.shared.calls.camera_frames.take(user)
    }

    /// Whether `user` is speaking in your call now.
    pub fn is_speaking(&self, user: UserId) -> bool {
        self.shared
            .calls
            .lock()
            .speakers
            .iter()
            .any(|s| s.user == user)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answer with your seat, from before they had theirs, and the offer after come in at
    /// the same time: whichever is judged first, the offer stands.
    #[test]
    fn an_answer_without_an_offer_never_ends_one_that_came_after_it() {
        let room = ChannelId::new();
        for _ in 0..20_000 {
            let calls = Calls::default();
            let (tx, mut heard) = mpsc::unbounded_channel();
            calls.commands.set(tx).unwrap();
            let asked = calls.seat_asked();
            // Woken at the same time isn't close enough.
            let there = std::sync::atomic::AtomicU8::new(0);
            let both = || {
                there.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                while there.load(std::sync::atomic::Ordering::SeqCst) < 2 {
                    std::thread::yield_now();
                }
            };
            std::thread::scope(|threads| {
                threads.spawn(|| {
                    both();
                    calls.direct_said(room, DirectOffer::Offered);
                });
                both();
                calls.direct_with_seat(room, None, asked);
            });
            let last = std::iter::from_fn(|| heard.try_recv().ok()).last();
            let offered = |word: &_| {
                matches!(
                    word,
                    CallCommand::Direct(DirectWord::Said(_, DirectOffer::Offered))
                )
            };
            assert!(last.as_ref().is_some_and(offered), "ended by the answer");
        }
    }

    #[test]
    fn a_watch_asked_for_while_the_driver_prunes_is_never_lost() {
        let calls = Arc::new(Calls::default());
        let users: Vec<UserId> = (0..2000).map(|_| UserId::new()).collect();
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // The driver, pruning nothing, over and over.
        let pruning = {
            let (calls, done) = (calls.clone(), done.clone());
            std::thread::spawn(move || {
                while !done.load(std::sync::atomic::Ordering::SeqCst) {
                    calls.update_watching(0, |watching| watching.retain(|_, _| true));
                }
            })
        };
        for user in &users {
            calls.update_watching(0, |watching| watching.insert((*user).into(), None));
        }
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        pruning.join().unwrap();
        assert_eq!(calls.watching(0).len(), users.len(), "every click counted");
    }
}
