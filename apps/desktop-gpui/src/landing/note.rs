//! The note about what was just sent, "Sending" with its Undo, stands where the words fly. So it
//! comes once they've landed. What it offers works before that, by its key.

use std::time::{Duration, Instant};

use gpui::Context;

use super::{Landing, Landings, Leaving};
use crate::motion::{self, Moving};
use crate::shell::Shell;

/// How long a row that isn't there yet is waited for.
const SOON: Duration = Duration::from_millis(300);
/// How often it's looked at whether anything still flies.
const LOOKS: Duration = Duration::from_millis(16);

/// A note that waits, or comes.
pub(super) struct Note {
    id: u64,
    comes: Option<Moving>,
}

impl Leaving {
    fn is_soon_there(&self, now: Instant) -> bool {
        !self.files && now.saturating_duration_since(self.since) < SOON
    }
}

impl Landing {
    /// Whether it's far enough from its place for the eye to see it fly.
    fn flies(&self, now: Instant) -> bool {
        self.way.flies.at(now) < 0.99 && self.way.flies.moves(now)
    }
}

impl Landings {
    /// Whether words are on their way, or about to be.
    pub(super) fn in_the_air(&self, now: Instant) -> bool {
        self.leaving.iter().any(|words| words.is_soon_there(now))
            || self.landed.iter().any(|(_, landing)| landing.flies(now))
    }

    /// How much of the note `id` is seen, and whether that changes.
    pub(crate) fn note_seen(&self, id: u64, now: Instant) -> (f32, bool) {
        match self.note.as_ref().filter(|note| note.id == id) {
            None => (1.0, false),
            Some(Note { comes: None, .. }) => (0.0, false),
            Some(Note {
                comes: Some(comes), ..
            }) => (comes.at(now).clamp(0.0, 1.0), comes.moves(now)),
        }
    }

    /// The note `id` comes now if nothing flies any more. Whether it still waits.
    fn note_waits(&mut self, id: u64, now: Instant) -> bool {
        let waits = self.in_the_air(now);
        let note = self.note.as_mut().filter(|note| note.id == id);
        let Some(note) = note else { return false };
        if !waits {
            let mut comes = Moving::share(0.0, now);
            comes.go(1.0, motion::LET_GO, now);
            note.comes = Some(comes);
        }
        waits
    }
}

impl Shell {
    /// The note showing is about words that are on their way: it waits for them.
    pub(crate) fn note_after_the_words(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let Some(id) = self.toasts.id().filter(|_| self.landings.in_the_air(now)) else {
            return;
        };
        self.landings.note = Some(Note { id, comes: None });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOKS).await;
                let waits = this.update(cx, |this, cx| {
                    let now = cx.background_executor().now();
                    let waits = this.landings.note_waits(id, now);
                    if !waits {
                        cx.notify();
                    }
                    waits
                });
                if !waits.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }
}
