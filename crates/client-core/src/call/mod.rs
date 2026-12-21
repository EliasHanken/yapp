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
//! Joining is made quicker by getting ready ahead ([`prewarm`]): when a join looks
//! likely ([`ClientHandle::prepare_voice`]), and while a join's request is on its way.

mod announce;
mod devices;
mod driver;
mod noise;
pub(crate) mod prewarm;
mod report;
mod share;
mod speaking;
mod stats;

use std::any::Any;
use std::collections::HashSet;
use std::fmt;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};

use tokio::sync::{Notify, mpsc, oneshot};
use yapp_domain::UserId;
use yapp_protocol::http::MediaEngine;

pub use devices::{
    AudioDevice, AudioDeviceId, AudioDeviceLists, AudioDevices, ChosenDevice, DeviceChoice,
    DeviceKind, DeviceSelection, find_device,
};
pub(crate) use driver::run;
pub use noise::NoiseSuppression;
pub use share::{
    PICK_WAIT, Picture, PreviewSize, ScreenShare, ShareEnd, ShareError, ShareFrame, ShareFrames,
    SharePicking, ShareSource, ShareStarted, ShareStop, ShareSupport, ShareTarget,
};
pub use stats::{
    CallQuality, CallStats, MeasuredPerson, MeasuredShare, MeasuredStats, NoiseFrames, PersonStats,
    Reception, ShareRecovery, ShareStats, ShareVideo,
};

use crate::client::ClientHandle;

/// The preference that keeps your own share hidden from your call's stage.
const HIDE_YOUR_SHARE: &str = "share.hide_your_own";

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

    /// The windows and screens there are to share now, for the app's own picker
    /// ([`SharePicking::List`]); none where the system picks ([`SharePicking::System`]).
    /// Must never capture anything or ask for a permission.
    fn share_sources(&self) -> BoxFuture<'_, Result<Vec<ShareSource>, CallError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Get ready for a call that may come soon, with `noise_suppression`, so that
    /// connecting it takes less time: start what joining needs on this device, and keep
    /// it until the returned [`Warm`] is dropped. Must never open a microphone, start
    /// capture, ask for a permission, or reach any server: it runs when the pointer
    /// merely rests on a voice room. May be called again while an earlier [`Warm`] is
    /// held, and while a call connects or is up. Engines with nothing to warm leave it
    /// (the default).
    fn prepare(&self, noise_suppression: NoiseSuppression) -> BoxFuture<'_, Warm> {
        let _ = noise_suppression;
        Box::pin(async { Warm::nothing() })
    }

    /// Join the room `pass` lets you into, publish the microphone, and play what others
    /// send. `controls` and `devices` hold from the first moment: a muted join never
    /// sends a sound, and a picked microphone is the first one opened. A device that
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
        devices: DeviceSelection,
        events: CallEvents,
    ) -> BoxFuture<'_, Result<Connected, CallError>>;
}

/// What an engine got ready ahead of a call ([`CallEngine::prepare`]). Holding it keeps
/// that ready; dropping it lets it go.
pub struct Warm(Option<Box<dyn Any + Send>>);

impl Warm {
    /// Keeps `held` until dropped.
    pub fn new(held: impl Send + 'static) -> Self {
        Warm(Some(Box::new(held)))
    }

    /// Nothing was got ready.
    pub fn nothing() -> Self {
        Warm(None)
    }
}

impl fmt::Debug for Warm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "Warm"
        } else {
            "Warm(nothing)"
        })
    }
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
    /// Start or stop sending and hearing, or change noise suppression. Takes effect at
    /// once, without reconnecting.
    fn apply(&self, controls: CallControls);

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

    /// Leave the room and release the microphone and speakers. Stops any share.
    fn hang_up(self: Box<Self>) -> BoxFuture<'static, ()>;

    /// Capture `target` and send it into the call as a screen share, in place of
    /// anything shared now. Done once it is captured and published. If the capture
    /// later stops by itself (the window closed), the engine says so with
    /// [`CallEvent::ShareEnded`]. Engines that can't share say so here (the default).
    fn share(&self, target: ShareTarget) -> BoxFuture<'static, Result<ShareStarted, CallError>> {
        let _ = target;
        Box::pin(async { Err(CallError::Share("this app can't share a screen".into())) })
    }

    /// Stop capturing and take the share out of the call. Fine if there's none, and
    /// safe while [`Call::share`] is still starting one (that one is stopped too).
    fn stop_sharing(&self) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }

    /// Receive the screen share of `identity` (the media server's name for them), now
    /// or whenever they share during this call, and hand its frames to `frames` until
    /// [`Call::unwatch`]. Others' shares are not received unless watched.
    fn watch(&self, identity: &str, frames: ShareFrames) {
        let _ = (identity, frames);
    }

    /// Stop receiving the screen share of `identity`.
    fn unwatch(&self, identity: &str) {
        let _ = identity;
    }

    /// Hand the frames of your own share, as captured, to `frames`, scaled to fit and
    /// no more often than its [`PreviewSize`] says, now and for any share started later
    /// in this call; `None`: stop. Never received back from the media server.
    fn preview(&self, preview: Option<(PreviewSize, ShareFrames)>) {
        let _ = preview;
    }
}

/// Where a call connects: a media server and a short-lived pass into one room.
#[derive(Clone, PartialEq, Eq)]
pub struct MediaPass {
    pub url: String,
    /// A credential: never logged or shown.
    pub token: String,
}

impl fmt::Debug for MediaPass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaPass")
            .field("url", &self.url)
            .field("token", &"<redacted>")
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
    /// Whether you are speaking, measured on this device as you speak (the media
    /// server's word on it comes too late for your own ring): how loud, from 0 (silent)
    /// to 1 (loudest), or `None` when you aren't. Sent when it changes. Never `Some`
    /// while muted.
    YouSpeaking(Option<f32>),
    /// The microphones and speakers there are changed (one was plugged in or out, or
    /// the system's default moved): all of them now. Client-core switches the call if
    /// that changes what it should use.
    DevicesChanged(AudioDeviceLists),
    /// What suppresses noise in the call now: the preset asked for, or a lighter one the
    /// engine fell back to (a headset capturing at a low rate, or a machine too slow).
    NoiseSuppression(NoiseSuppression),
    /// Your share stopped by itself: the window closed, or capture failed. Client-core
    /// stops it ([`Call::stop_sharing`]) and tells the server.
    ShareEnded(ShareEnd),
}

/// Someone speaking, as the engine names them: for our rooms the identity is a user id.
#[derive(Debug, Clone, PartialEq)]
pub struct HeardSpeaker {
    pub identity: String,
    /// How loud, from 0 (silent) to 1 (loudest).
    pub level: f32,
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
    /// The media server couldn't be reached, turned the pass down, or the connection
    /// failed partway.
    #[error("couldn't connect to the media server: {0}")]
    Connect(String),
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
    /// The connection dropped or failed; trying again.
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
    share_commands: OnceLock<mpsc::UnboundedSender<ShareCommand>>,
    /// The newest frame of each share watched.
    pub(crate) frames: Arc<share::FrameSlots>,
    /// What was got ready for a join ([`prewarm`]).
    pub(crate) prewarm: Arc<prewarm::Prewarm>,
}

/// What the app asks of the driver about sharing.
pub(crate) enum ShareCommand {
    Start(ShareTarget, oneshot::Sender<Result<(), ShareError>>),
    Stop(oneshot::Sender<()>),
    /// The shares you want to watch, or how your own is shown, changed.
    Follow,
}

#[derive(Debug, Default)]
struct CallsInner {
    state: CallState,
    speakers: Vec<Speaker>,
    /// As last listed; `None` until then.
    devices: Option<AudioDeviceLists>,
    /// Why the call couldn't switch the microphone, and the speakers.
    switch_failed: [Option<String>; 2],
    /// How the call is doing; `None` without one.
    stats: Option<CallStats>,
    /// Your noise suppression choice once read or set; `None` until then.
    noise_choice: Option<NoiseSuppression>,
    /// What suppresses noise in the call, as its engine says; `None` without one.
    noise_active: Option<NoiseSuppression>,
    /// Your own share.
    share: ScreenShare,
    /// Whose shares you asked to watch (see [`share::still_watchable`]).
    watching: HashSet<UserId>,
    /// How the app shows your own share now; `None` while it doesn't.
    preview: Option<PreviewSize>,
    /// Your share, on, captures this app's own windows.
    share_shows_us: bool,
    /// You hid your own share from the stage; `None` until read or set.
    hide_yours: Option<bool>,
}

impl Calls {
    /// Returns whether it changed.
    pub(crate) fn set_state(&self, state: CallState) -> bool {
        std::mem::replace(&mut self.lock().state, state) != state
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

    pub(crate) fn noise_active(&self) -> Option<NoiseSuppression> {
        self.lock().noise_active
    }

    /// Returns whether it changed.
    pub(crate) fn set_noise_active(&self, active: Option<NoiseSuppression>) -> bool {
        std::mem::replace(&mut self.lock().noise_active, active) != active
    }

    /// The engine, and where the driver hears about sharing from now on.
    pub(crate) fn set_engine(
        &self,
        engine: Arc<dyn CallEngine>,
    ) -> mpsc::UnboundedReceiver<ShareCommand> {
        let _ = self.engine.set(engine);
        let (tx, rx) = mpsc::unbounded_channel();
        let _ = self.share_commands.set(tx);
        rx
    }

    /// Hand `command` to the driver; false without one.
    fn command(&self, command: ShareCommand) -> bool {
        self.share_commands
            .get()
            .is_some_and(|commands| commands.send(command).is_ok())
    }

    /// Returns whether it changed. `started` says what a share that is on captures.
    pub(crate) fn set_share(&self, share: ScreenShare, started: ShareStarted) -> bool {
        let mut inner = self.lock();
        let shows_us = matches!(share, ScreenShare::On(_)) && started.shows_this_app;
        let changed = inner.share != share || inner.share_shows_us != shows_us;
        inner.share = share;
        inner.share_shows_us = shows_us;
        changed
    }

    pub(crate) fn share_shows_us(&self) -> bool {
        self.lock().share_shows_us
    }

    pub(crate) fn preview(&self) -> Option<PreviewSize> {
        self.lock().preview
    }

    /// Returns whether it changed.
    fn set_preview(&self, preview: Option<PreviewSize>) -> bool {
        std::mem::replace(&mut self.lock().preview, preview) != preview
    }

    pub(crate) fn share(&self) -> ScreenShare {
        self.lock().share.clone()
    }

    pub(crate) fn watching(&self) -> HashSet<UserId> {
        self.lock().watching.clone()
    }

    /// Change the shares you watch with `change`, the set locked throughout, so the app
    /// (a click) and the driver (pruning) can't undo each other. Returns what `change`
    /// returns.
    pub(crate) fn update_watching<R>(&self, change: impl FnOnce(&mut HashSet<UserId>) -> R) -> R {
        change(&mut self.lock().watching)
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

    fn lock(&self) -> std::sync::MutexGuard<'_, CallsInner> {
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

    /// Get ready to join voice soon, so that joining takes less time. Call it when a join
    /// looks likely: the pointer resting on a voice room or its Join button, or a call
    /// ringing. On this device it starts what a call needs (the call engine's audio
    /// system, the noise suppression model) and looks up the media server's address; it
    /// never opens the microphone, never asks for a permission, and sends nothing to any
    /// server. What it got ready is let go 15 s after the last call, or once a call has
    /// connected with it. Cheap to call often; does nothing while you're in voice on this
    /// device, or without a call engine. Returns once ready.
    pub async fn prepare_voice(&self) {
        if self.shared.voice.here().is_some() {
            return;
        }
        prewarm::prepare(&self.shared).await;
    }

    /// Try connecting the call again now: after the microphone couldn't be opened
    /// ([`CallState::NoDevices`]) and you've fixed that (granted permission, plugged one
    /// in, picked another), or to skip a wait between attempts.
    pub fn retry_call(&self) {
        self.shared.calls.want_retry();
    }

    /// Share `target` (a window or a screen) into your call on this device, in place of
    /// what you share now. Done once it is captured and sent; everyone in the call then
    /// sees that you share ([`crate::ClientEvent::VoiceChanged`]) and may watch it. It
    /// stops when you stop it, leave or move, the call drops, or the window closes;
    /// [`Self::screen_share`] says which ([`crate::ClientEvent::ShareChanged`]).
    pub async fn share_screen(&self, target: ShareTarget) -> Result<(), ShareError> {
        let (reply, answer) = oneshot::channel();
        if !self
            .shared
            .calls
            .command(ShareCommand::Start(target, reply))
        {
            return Err(ShareError::Failed("this app can't share a screen".into()));
        }
        answer.await.unwrap_or(Err(ShareError::Stopped))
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

    /// Stop sharing. Done once capture has stopped; fine if you weren't sharing.
    pub async fn stop_screen_share(&self) {
        let (reply, done) = oneshot::channel();
        if self.shared.calls.command(ShareCommand::Stop(reply)) {
            let _ = done.await;
        }
    }

    /// Your own share on this device: off (and why the last one stopped), starting,
    /// or on.
    pub fn screen_share(&self) -> ScreenShare {
        self.shared.calls.share()
    }

    /// Receive `user`'s screen share in your call. Watched shares send their frames
    /// ([`Self::share_frame`]); others aren't received at all. Forgotten when the share
    /// ends or they leave your call.
    pub fn watch_share(&self, user: UserId) {
        if self
            .shared
            .calls
            .update_watching(|watching| watching.insert(user))
        {
            self.shared.calls.command(ShareCommand::Follow);
        }
    }

    /// Stop receiving `user`'s screen share.
    pub fn unwatch_share(&self, user: UserId) {
        if self
            .shared
            .calls
            .update_watching(|watching| watching.remove(&user))
        {
            self.shared.calls.command(ShareCommand::Follow);
        }
    }

    /// The shares you watch now.
    pub fn watched_shares(&self) -> HashSet<UserId> {
        self.shared.calls.watching()
    }

    /// Show your own share at `size` (`None`: it isn't shown): its frames come as
    /// captured, scaled to fit, as [`Self::share_frame`] of your own id. Kept for calls
    /// to come in this run; only frames of a share that is on come.
    pub fn show_your_share(&self, size: Option<PreviewSize>) {
        if self.shared.calls.set_preview(size) {
            self.shared.calls.command(ShareCommand::Follow);
        }
    }

    /// Whether you hid your own share from your call's stage on this device.
    pub fn your_share_hidden(&self) -> bool {
        let calls = &self.shared.calls;
        if let Some(hidden) = calls.lock().hide_yours {
            return hidden;
        }
        let stored = self.shared.cache.pref(HIDE_YOUR_SHARE).ok().flatten();
        let hidden = stored.as_deref() == Some("true");
        *calls.lock().hide_yours.get_or_insert(hidden)
    }

    /// Hide your own share from your call's stage, or show it again; kept on this
    /// device.
    pub fn hide_your_share(&self, hidden: bool) {
        self.shared.calls.lock().hide_yours = Some(hidden);
        let value = if hidden { "true" } else { "false" };
        if let Err(e) = self.shared.cache.queue_pref(HIDE_YOUR_SHARE, value) {
            tracing::warn!(error = %e, "couldn't keep hiding your share");
        }
    }

    /// Whether what your share captures includes this app's own windows, so that,
    /// drawn here, it would show itself (false without a share).
    pub fn your_share_shows_this_app(&self) -> bool {
        self.shared.calls.share_shows_us()
    }

    /// The newest frame of `user`'s share, if one came since the last you took.
    /// [`crate::ClientEvent::ShareFrame`] says when one is waiting.
    pub fn share_frame(&self, user: UserId) -> Option<ShareFrame> {
        self.shared.calls.frames.take(user)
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
                    calls.update_watching(|watching| watching.retain(|_| true));
                }
            })
        };
        for user in &users {
            calls.update_watching(|watching| watching.insert(*user));
        }
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        pruning.join().unwrap();
        assert_eq!(calls.watching().len(), users.len(), "every click counted");
    }
}
