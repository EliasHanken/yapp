//! The sound of your own share: off with every share you start, and sent only while you
//! have it on for that one. Capturing and sending it is the engine's
//! ([`super::Call::share_sound`]), which also says how that goes.

#[cfg(feature = "testing")]
use tokio::sync::mpsc;

use super::{CallCommand, Calls, ShareSlot};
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

    /// Whether the server is told that sound goes along with your share in `slot`: it's in the
    /// call now, and the server is one that knows of it. Only the first can have any.
    pub(crate) fn share_has_sound(&self, slot: ShareSlot) -> bool {
        let sound = self.own_share_sound();
        let on = sound.is_some_and(|sound| sound.state == ShareSoundState::On);
        on && !slot.is_second() && self.company.server_has_share_sound()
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
    /// starts without. `switches`: [`Self::share_switches`] as it was for what you were shown.
    /// Turning it on does nothing once the share shows something else.
    pub fn send_share_sound(&self, on: bool, switches: u64) {
        let ask = CallCommand::ShareSound(on, switches);
        self.shared.calls.command(ask);
    }
}

/// What was asked of your share and its sound, for an app's tests.
#[cfg(feature = "testing")]
#[derive(Debug)]
pub struct PretendShareSound(mpsc::UnboundedReceiver<CallCommand>);

#[cfg(feature = "testing")]
impl PretendShareSound {
    /// Whether your share was told to stop since the last look.
    pub fn was_stopped(&mut self) -> bool {
        std::iter::from_fn(|| self.0.try_recv().ok())
            .any(|asked| matches!(asked, CallCommand::Stop(..)))
    }

    /// Whether the sound you share without a picture was told to stop since the last look.
    pub fn only_sound_was_stopped(&mut self) -> bool {
        std::iter::from_fn(|| self.0.try_recv().ok())
            .any(|asked| matches!(asked, CallCommand::OnlySoundOff))
    }

    /// The next ask: on, or off.
    pub fn next_ask(&mut self) -> Option<bool> {
        loop {
            if let CallCommand::ShareSound(on, _) = self.0.try_recv().ok()? {
                return Some(on);
            }
        }
    }
}

#[cfg(feature = "testing")]
impl ClientHandle {
    /// Hears what is asked of the sound of your share from now on, without a call.
    pub fn pretend_share_sound(&self) -> PretendShareSound {
        let (asks, asked) = mpsc::unbounded_channel();
        let _ = self.shared.calls.commands.set(asks);
        PretendShareSound(asked)
    }

    /// The sound of the share you have on is `state` now.
    pub fn pretend_share_sound_is(&self, state: ShareSoundState) {
        self.shared.calls.set_own_share_sound(state);
        let _ = self.shared.events.send(crate::ClientEvent::ShareChanged);
    }
}
