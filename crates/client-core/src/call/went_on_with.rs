//! What was behind you when this account last went on camera. With anything else behind you now,
//! you see yourself before others do.
//!
//! The effect is the whole app's ([`crate::app_settings`]), so another account on this computer
//! may have changed it. This is the account's own, so nobody's room shows by surprise.

use super::effects::chosen;
use super::{CameraEffect, YourCamera, camera_settings, effects};
use crate::client::ClientHandle;
use crate::engine::Shared;

/// The preference that keeps it, as the effect is kept; [`NEVER`] before the first time.
const PREF: &str = "video.went_on_with";
const NEVER: &str = "";

impl ClientHandle {
    /// Whether turning your camera on is to show you your picture first: always if you chose
    /// that, and else unless this account last went on camera with the effect there is now.
    pub fn camera_previews_first(&self) -> bool {
        let sh = &self.shared;
        camera_settings::settings(sh).preview_first || with(sh) != chosen(sh).name()
    }

    /// As if you had turned your camera on from the preview before.
    #[doc(hidden)]
    pub fn pretend_previewed(&self) {
        went_on(&self.shared);
    }
}

/// You go on camera with what you chose, which you see.
pub(super) fn went_on(sh: &Shared) {
    keep(sh, chosen(sh).name());
}

/// `effect` was chosen: if your camera is on, that's what's behind you now.
pub(super) fn chose(sh: &Shared, effect: CameraEffect) {
    let on = sh.calls.lock().camera == YourCamera::On;
    if on {
        keep(sh, effect.name());
    }
}

fn keep(sh: &Shared, effect: String) {
    if let Err(e) = sh.cache.queue_pref(PREF, &effect) {
        tracing::warn!(error = %e, "couldn't keep what you went on camera with");
    }
    sh.calls.lock().went_on_with = Some(effect);
}

/// What it was, as set this run or kept from an earlier one. An older YAPP didn't keep it: then
/// it's that account's own effect, if it had its preview. Asked as the account opens, as what
/// an older one finds there ([`camera_settings`]) is written with the app's later.
pub(crate) fn with(sh: &Shared) -> String {
    if let Some(effect) = &sh.calls.lock().went_on_with {
        return effect.clone();
    }
    if let Some(effect) = sh.cache.pref(PREF).ok().flatten() {
        return (sh.calls.lock().went_on_with).get_or_insert(effect).clone();
    }
    let effect = match camera_settings::account_previewed(sh) {
        true => effects::account_name(sh),
        false => NEVER.into(),
    };
    keep(sh, effect.clone());
    effect
}
