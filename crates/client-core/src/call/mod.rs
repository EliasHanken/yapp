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

mod devices;
mod driver;
mod noise;
mod report;
mod speaking;
mod stats;

use std::fmt;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};

use tokio::sync::{Notify, mpsc};
use yapp_domain::UserId;
use yapp_protocol::http::MediaEngine;

pub use devices::{
    AudioDevice, AudioDeviceId, AudioDeviceLists, AudioDevices, ChosenDevice, DeviceChoice,
    DeviceKind, DeviceSelection, find_device,
};
pub(crate) use driver::run;
pub use noise::NoiseSuppression;
pub use stats::{CallQuality, CallStats, MeasuredPerson, MeasuredStats, PersonStats, Reception};

use crate::client::ClientHandle;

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

    /// Leave the room and release the microphone and speakers.
    fn hang_up(self: Box<Self>) -> BoxFuture<'static, ()>;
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

    pub(crate) fn set_engine(&self, engine: Arc<dyn CallEngine>) {
        let _ = self.engine.set(engine);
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

    /// Try connecting the call again now: after the microphone couldn't be opened
    /// ([`CallState::NoDevices`]) and you've fixed that (granted permission, plugged one
    /// in, picked another), or to skip a wait between attempts.
    pub fn retry_call(&self) {
        self.shared.calls.want_retry();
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
