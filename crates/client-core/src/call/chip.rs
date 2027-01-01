//! Whether the computer's graphics chip may encode what you share, kept for the whole app on this
//! device. How, and on which chips, is the engine's ([`super::CallEngine::shares_on_chip`]).

use crate::client::ClientHandle;
use crate::engine::Shared;

/// The preference that keeps the choice.
pub(crate) const PREF: &str = "share.chip";
const AUTOMATIC: &str = "automatic";
const OFF: &str = "off";

impl ClientHandle {
    /// Whether there's a choice here ([`Self::shares_on_chip`]).
    pub fn can_share_on_chip(&self) -> bool {
        let engine = self.shared.calls.engine();
        engine.is_some_and(|engine| engine.can_share_on_chip())
    }

    /// Whether the graphics chip encodes what you share where it's good at it (on until you
    /// change it), or never.
    pub fn shares_on_chip(&self) -> bool {
        chosen(&self.shared)
    }

    /// Let it, or never: kept on this device. Never goes at once, for a share that is on too.
    pub fn set_shares_on_chip(&self, on: bool) {
        let sh = &self.shared;
        sh.calls.lock().shares_on_chip = Some(on);
        if let Some(engine) = sh.calls.engine() {
            engine.shares_on_chip(on);
        }
        if let Err(e) = (sh.cache).queue_pref(PREF, if on { AUTOMATIC } else { OFF }) {
            tracing::warn!(error = %e, "couldn't keep whether the graphics chip may encode shares");
        }
    }
}

/// Your choice, as set this run or kept from an earlier one.
fn chosen(sh: &Shared) -> bool {
    if let Some(on) = sh.calls.lock().shares_on_chip {
        return on;
    }
    let stored = sh.cache.pref(PREF).ok().flatten();
    // Automatic unless turned off, whatever else a newer app may have written.
    let on = stored.as_deref() != Some(OFF);
    *sh.calls.lock().shares_on_chip.get_or_insert(on)
}

/// Tell the engine, before a share starts.
pub(crate) fn tell(sh: &Shared) {
    if let Some(engine) = sh.calls.engine() {
        engine.shares_on_chip(chosen(sh));
    }
}
