//! The sound of your own share: off with every share you start, and sent only while you
//! have it on for that one. Capturing and sending it is the engine's
//! ([`super::Call::share_sound`]), which also says how that goes.

use super::{CallCommand, Calls};
use crate::client::ClientHandle;

/// What the sound that can go with a share is the sound of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundOf {
    /// The app whose window is shared, by its name if the system says it. All of it,
    /// whichever of its windows is shared: macOS gives no less.
    App(Option<String>),
    /// Everything this computer plays, but for this app.
    Computer,
}

/// Whether the sound of your share is sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ShareSoundState {
    #[default]
    Off,
    /// Asked for, and not in the call yet.
    Starting,
    On,
    /// You may not speak in the call now (muted for everyone), so nothing of it is sent. It
    /// goes on by itself once you may.
    NotAllowed,
    /// It couldn't be captured or sent, or stopped by itself: why. It's off.
    Failed(String),
}

/// The sound of a share that is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnShareSound {
    pub of: SoundOf,
    pub state: ShareSoundState,
}

impl Calls {
    pub(super) fn own_share_sound(&self) -> Option<OwnShareSound> {
        self.lock().own_share_sound.clone()
    }

    /// Returns whether it changed: nothing does without a share that has a sound.
    pub(super) fn set_own_share_sound(&self, state: ShareSoundState) -> bool {
        match &mut self.lock().own_share_sound {
            Some(sound) => std::mem::replace(&mut sound.state, state.clone()) != state,
            None => false,
        }
    }
}

impl ClientHandle {
    /// The sound of your share: whose it is, and whether it's sent. `None` without a share,
    /// and for one that goes without: this device can't send any yet
    /// ([`super::ShareSupport::system_audio`]), or it's this app's own window. Changes come with
    /// [`crate::ClientEvent::ShareChanged`].
    pub fn your_share_sound(&self) -> Option<OwnShareSound> {
        self.shared.calls.own_share_sound()
    }

    /// Send the sound of the share you have on now too, or stop only that. Your next share
    /// starts without.
    pub fn send_share_sound(&self, on: bool) {
        self.shared.calls.command(CallCommand::ShareSound(on));
    }
}
