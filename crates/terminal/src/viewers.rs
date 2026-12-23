//! What viewers were left with, kept at the app's end: on a hide, a pause or a stop, and when
//! `yapp-term` is gone, the app blanks their screens by itself and doesn't wait for it.

use std::collections::VecDeque;

use crate::local::{Tell, Told};
use crate::wire::Update;

/// Whether viewers are shown anything.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Private,
    Live,
    Paused,
}

#[derive(Debug, Default)]
pub(crate) struct Viewers {
    stage: Stage,
    /// The person said yes once: until then nobody has a screen to blank.
    shared: bool,
    /// Tells that [hush](Tell::hushes) `yapp-term` was sent and hasn't answered. Until it has,
    /// what comes was sent before it heard.
    unheard: u64,
    /// The last screen's `epoch`, `n` and size.
    last: Option<(u32, u64, [u16; 2])>,
    /// To be passed on before anything else.
    due: VecDeque<Told>,
}

impl Viewers {
    /// The app is about to say this.
    pub fn tell(&mut self, tell: Tell) {
        self.shared |= tell == Tell::Share;
        self.stage = match (tell, self.stage) {
            (Tell::Share, Stage::Private) | (Tell::Resume, Stage::Paused) => Stage::Live,
            (Tell::Pause, Stage::Live) => Stage::Paused,
            (Tell::Stop, _) => Stage::Private,
            (_, stage) => stage,
        };
        if tell.hushes() {
            self.unheard += 1;
            self.blank();
        }
    }

    /// `yapp-term` answered one that hushes it.
    pub fn is_quiet(&mut self) {
        self.unheard = self.unheard.saturating_sub(1);
    }

    /// `yapp-term` is gone. If it said before that the share was over, the shell ended by
    /// itself, and its last words stay.
    pub fn is_gone(&mut self) {
        if self.stage != Stage::Private {
            self.stage = Stage::Private;
            self.blank();
        }
    }

    /// Something came for viewers; returned if they may have it.
    pub fn pass(&mut self, told: Told) -> Option<Told> {
        if self.unheard > 0 {
            return None;
        }
        let (Told::Update(packet) | Told::Fresh(packet)) = &told;
        match serde_json::from_slice(packet) {
            Ok(Update::Screen { epoch, n, size, .. }) => {
                self.last = Some((epoch, n, size));
                if self.stage == Stage::Private {
                    self.stage = Stage::Live;
                }
            }
            Ok(Update::Rows { epoch, n, .. }) => {
                if let Some(last) = &mut self.last {
                    (last.0, last.1) = (epoch, n);
                }
            }
            Ok(Update::Ended) => self.stage = Stage::Private,
            _ => {}
        }
        Some(told)
    }

    /// What goes to viewers next without `yapp-term`.
    pub fn due(&mut self) -> Option<Told> {
        self.due.pop_front()
    }

    fn blank(&mut self) {
        if !self.shared {
            return;
        }
        let screen = self.last.map(|(epoch, n, size)| Update::Screen {
            epoch,
            n,
            part: [1, 1],
            size,
            cursor: None,
            lines: Vec::new(),
            past: Vec::new(),
        });
        let state = match self.stage {
            Stage::Private => Some(Update::Ended),
            Stage::Live => None,
            Stage::Paused => Some(Update::Paused),
        };
        let packets = screen.into_iter().chain(state).flat_map(Update::packets);
        self.due = packets.map(Told::Update).collect();
    }
}
