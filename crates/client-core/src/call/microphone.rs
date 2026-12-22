//! Whether your microphone is in the call you're in. A reconnect can end without it: you
//! still hear everyone, and nobody hears you. The engine brings it back by itself, a few
//! times, and the app says so meanwhile, whatever your mute button shows.

use super::{CallCommand, Calls};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// Whether your microphone is in the call, muted or not.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MicrophoneState {
    /// It is: others hear you while you aren't muted.
    #[default]
    InTheCall,
    /// The connection dropped and came back without it; it's being brought back.
    GettingBack,
    /// It couldn't be brought back. [`ClientHandle::bring_microphone_back`] tries again.
    Lost,
    /// You may not speak in this call now, so trying again is no use.
    NotAllowed,
}

impl Calls {
    pub(super) fn microphone(&self) -> MicrophoneState {
        self.lock().microphone
    }
}

pub(super) fn set(sh: &Shared, state: MicrophoneState) {
    let before = std::mem::replace(&mut sh.calls.lock().microphone, state);
    if before != state {
        let _ = sh.events.send(ClientEvent::CallChanged);
    }
}

impl ClientHandle {
    /// Whether your microphone is in your call: if not, nobody hears you, muted or not.
    /// Changes come with [`ClientEvent::CallChanged`].
    pub fn microphone_state(&self) -> MicrophoneState {
        self.shared.calls.microphone()
    }

    /// Try again to bring your microphone back into the call ([`MicrophoneState::Lost`]).
    /// The call goes on meanwhile.
    pub fn bring_microphone_back(&self) {
        self.shared.calls.command(CallCommand::BringMicrophoneBack);
    }
}
