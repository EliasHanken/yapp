//! Saying that the line you set for your microphone keeps you silent: you talk, and
//! nobody hears it. It's said until you move the line, put it away or leave the call, and
//! once put away not again in that call.

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;

/// Whether to say it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum LineHint {
    #[default]
    No,
    Yes,
    /// Not again in this call.
    PutAway,
}

impl LineHint {
    /// Another line, or none: it may let you by.
    pub(super) fn line_moved(&mut self) {
        if *self == LineHint::Yes {
            *self = LineHint::No;
        }
    }
}

/// Your engine found that you talk and the line lets none of it by.
pub(super) fn keeps_you_silent(sh: &Shared) {
    change(sh, |hint| match hint {
        LineHint::No => LineHint::Yes,
        said => said,
    });
}

/// You're in no call any more.
pub(super) fn call_ended(sh: &Shared) {
    change(sh, |_| LineHint::No);
}

fn change(sh: &Shared, to: impl FnOnce(LineHint) -> LineHint) {
    let mut inner = sh.calls.lock();
    let before = inner.line_hint;
    inner.line_hint = to(before);
    let changed = inner.line_hint != before;
    drop(inner);
    if changed {
        let _ = sh.events.send(ClientEvent::CallChanged);
    }
}

impl ClientHandle {
    /// Whether to say that you talk in your call and the line you set
    /// ([`Self::input_sensitivity`]) lets none of it by. Changes come with
    /// [`ClientEvent::CallChanged`] and [`ClientEvent::InputSensitivityChanged`].
    pub fn line_keeps_you_silent(&self) -> bool {
        self.shared.calls.lock().line_hint == LineHint::Yes
    }

    /// Don't say so again in this call.
    pub fn put_away_line_hint(&self) {
        change(&self.shared, |_| LineHint::PutAway);
    }
}
