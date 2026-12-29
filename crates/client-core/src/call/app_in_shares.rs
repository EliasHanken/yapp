//! This app in what you share: whether its own windows are left out of a whole screen, kept
//! per device, and whether others can see them in a share that is on. Leaving them out is
//! the engine's ([`super::Call::share`]). The choice goes for shares started after it; one
//! that is on stays as it began, and says so.

use yapp_protocol::share::ShareSlot;

use super::{Calls, ScreenShare, ShareStarted};
use crate::client::ClientHandle;
use crate::engine::Shared;

/// The preference that keeps the choice.
const PREF: &str = "share.hide_app";
const ON: &str = "on";
const OFF: &str = "off";

/// Whether those who watch a share of yours can see this app in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppInShare {
    /// They can, or it can't be told that they can't.
    Seen,
    /// It was left out of the screen you share.
    LeftOut,
}

impl ShareStarted {
    /// `None` for a window that isn't known to be this app's: there's nothing to leave out.
    pub fn app_in_share(&self) -> Option<AppInShare> {
        match (self.shows_this_app, self.leaves_app_out) {
            (true, _) => Some(AppInShare::Seen),
            (false, true) => Some(AppInShare::LeftOut),
            (false, false) => None,
        }
    }
}

impl Calls {
    fn hides_app_in_shares(&self) -> Option<bool> {
        self.lock().hides_app_in_shares
    }

    fn set_hides_app_in_shares(&self, on: bool) {
        self.lock().hides_app_in_shares = Some(on);
    }

    /// Keeps the choice as read from the preferences, unless one was set meanwhile.
    fn remember_hides_app_in_shares(&self, on: bool) -> bool {
        *self.lock().hides_app_in_shares.get_or_insert(on)
    }
}

impl ClientHandle {
    /// Whether this app's own windows are left out of a whole screen you share from this
    /// device (on until you change it), where the system can
    /// ([`super::ShareSupport::leaves_app_out`]).
    pub fn hides_app_in_shares(&self) -> bool {
        chosen(&self.shared)
    }

    /// Leave this app's own windows out of a whole screen, or have them in it: kept on this
    /// device. For your next share; one that is on stays as it is ([`Self::app_in_your_shares`]).
    pub fn set_hides_app_in_shares(&self, on: bool) {
        let sh = &self.shared;
        sh.calls.set_hides_app_in_shares(on);
        if let Err(e) = sh.cache.queue_pref(PREF, if on { ON } else { OFF }) {
            tracing::warn!(error = %e, "couldn't keep whether this app is hidden in shares");
        }
    }

    /// Whether others can see this app in the share you have on in `slot`: as it is
    /// captured, whatever is chosen for the next. `None` without one that is on, and for a
    /// window that isn't known to be this app's. Changes come with
    /// [`crate::ClientEvent::ShareChanged`].
    pub fn app_in_share(&self, slot: ShareSlot) -> Option<AppInShare> {
        let calls = &self.shared.calls;
        let on = matches!(calls.share(slot), ScreenShare::On(_));
        on.then(|| calls.share_started(slot).app_in_share())?
    }

    /// As [`Self::app_in_share`], of all you share now: seen in one of two, it's seen.
    pub fn app_in_your_shares(&self) -> Option<AppInShare> {
        (ShareSlot::BOTH.into_iter())
            .filter_map(|slot| self.app_in_share(slot))
            .reduce(|one, other| match (one, other) {
                (AppInShare::LeftOut, AppInShare::LeftOut) => AppInShare::LeftOut,
                _ => AppInShare::Seen,
            })
    }
}

/// Your choice, as set this run or kept from an earlier one.
pub(crate) fn chosen(sh: &Shared) -> bool {
    if let Some(on) = sh.calls.hides_app_in_shares() {
        return on;
    }
    let stored = sh.cache.pref(PREF).ok().flatten();
    // Hidden unless turned off, also when the choice can't be read.
    let on = stored.as_deref() != Some(OFF);
    sh.calls.remember_hides_app_in_shares(on)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn others_dont_see_the_app_only_where_it_was_left_out_and_stays_out() {
        let of = |shows_this_app, leaves_app_out| {
            let started = ShareStarted {
                shows_this_app,
                leaves_app_out,
                ..ShareStarted::default()
            };
            started.app_in_share()
        };
        assert_eq!(of(false, true), Some(AppInShare::LeftOut));
        assert_eq!(of(true, false), Some(AppInShare::Seen));
        assert_eq!(
            of(true, true),
            Some(AppInShare::Seen),
            "asked for, and the system didn't"
        );
        assert_eq!(of(false, false), None, "a window says nothing of it");
    }
}
