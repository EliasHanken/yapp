//! Your own terminal as those who watch it see it, for its tile on your stage: built from
//! the very packets that leave for them, what `yapp-term` hid left out too. It never leaves
//! this device, is there with nobody watching, and is gone the moment you no longer share.

use yapp_terminal::{Took, View};

use super::TerminalWatch;

/// What goes out, as a viewer would have it.
#[derive(Debug)]
pub(super) struct Yours {
    state: TerminalWatch,
    view: View,
    /// The app was told of a change and hasn't looked since.
    told: bool,
}

impl Default for Yours {
    fn default() -> Yours {
        Yours {
            state: TerminalWatch::Opening,
            view: View::default(),
            told: false,
        }
    }
}

/// What has to be done about a packet.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct News {
    /// The app hasn't been told of a change yet.
    pub tell: bool,
    /// Something is missing: a full screen has to be asked for.
    pub ask: bool,
}

impl Yours {
    pub(super) fn state(&self) -> TerminalWatch {
        self.state
    }

    pub(super) fn read<R>(&mut self, read: impl FnOnce(&View) -> R) -> R {
        self.told = false;
        read(&self.view)
    }

    /// Takes a packet on its way out.
    pub(super) fn take(&mut self, packet: &[u8]) -> News {
        if self.state == TerminalWatch::Unreadable {
            return News::default();
        }
        let ask = match self.view.take(packet) {
            Took::Current => {
                self.state = TerminalWatch::Live;
                false
            }
            Took::Waiting => false,
            Took::Gap => {
                self.state = TerminalWatch::CatchingUp;
                true
            }
            Took::Bad => {
                tracing::warn!("your terminal sent what isn't a screen");
                self.state = TerminalWatch::Unreadable;
                self.view = View::default();
                false
            }
        };
        let tell = !std::mem::replace(&mut self.told, true);
        News { tell, ask }
    }
}
