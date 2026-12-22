//! Your microphone in one call: sent or muted as you last chose, whatever happens to the
//! connection.
//!
//! After a full reconnect the SDK publishes every track anew, under a new publication, and
//! the one from before does nothing any more. So nothing here goes by a publication: the
//! track itself is muted, which the SDK tells whichever publication carries it then.

use std::sync::{Arc, Mutex};

use livekit::prelude::LocalAudioTrack;

/// Cheap to clone.
#[derive(Clone)]
pub(super) struct Microphone {
    track: LocalAudioTrack,
    /// Whether it should send, as last applied. Held while carrying that out, so nothing
    /// that finishes late can undo a mute.
    sending: Arc<Mutex<bool>>,
}

impl Microphone {
    /// `track`, muted from here on unless it's to `send`.
    pub(super) fn new(track: LocalAudioTrack, send: bool) -> Self {
        let microphone = Microphone {
            track,
            sending: Arc::new(Mutex::new(send)),
        };
        microphone.send(send);
        microphone
    }

    pub(super) fn send(&self, send: bool) {
        self.with_sending(|sending| {
            *sending = send;
            self.carry_out(send);
        });
    }

    /// Runs `f` with whether it should send, which doesn't change meanwhile.
    pub(super) fn with_sending<R>(&self, f: impl FnOnce(&mut bool) -> R) -> R {
        f(&mut self.sending.lock().unwrap_or_else(|p| p.into_inner()))
    }

    fn carry_out(&self, send: bool) {
        if send {
            self.track.unmute();
        } else {
            self.track.mute();
            // Muting a muted track does nothing, and publishing may have enabled this one
            // just as it was muted.
            self.track.disable();
        }
    }

    /// It was published anew: it sends only if it should by now.
    pub(super) fn republished(&self) {
        self.with_sending(|sending| self.carry_out(*sending));
    }
}
