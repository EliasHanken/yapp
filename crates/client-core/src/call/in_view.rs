//! Whether the screen you watch in your call stays in sight while you read something else,
//! on this device.

use super::Calls;
use crate::client::ClientHandle;

const KEY: &str = "voice.keep_call_in_view";
const ON: &str = "on";
const OFF: &str = "off";

impl Calls {
    fn keeps_in_view(&self) -> Option<bool> {
        self.lock().keeps_in_view
    }

    fn set_keeps_in_view(&self, on: bool) {
        self.lock().keeps_in_view = Some(on);
    }

    /// Keeps the choice as read from the preferences, unless one was set meanwhile.
    fn remember_keeps_in_view(&self, on: bool) -> bool {
        *self.lock().keeps_in_view.get_or_insert(on)
    }
}

impl ClientHandle {
    /// On until you turn it off. Read once and then kept in memory: the app asks each time it
    /// draws.
    pub fn keeps_call_in_view(&self) -> bool {
        let calls = &self.shared.calls;
        if let Some(on) = calls.keeps_in_view() {
            return on;
        }
        let kept = self.shared.cache.pref(KEY).ok().flatten();
        calls.remember_keeps_in_view(kept.as_deref() != Some(OFF))
    }

    /// From now on, and kept on this device.
    pub fn set_keeps_call_in_view(&self, on: bool) {
        self.shared.calls.set_keeps_in_view(on);
        let value = if on { ON } else { OFF };
        if let Err(e) = self.shared.cache.queue_pref(KEY, value) {
            tracing::warn!(error = %e, "couldn't keep whether the call stays in view");
        }
    }

    /// The preferences say this, unknown to what was read of them before: for tests of when
    /// they're read.
    #[cfg(feature = "testing")]
    pub async fn pretend_kept_call_in_view(&self, on: bool) {
        let value = if on { ON } else { OFF };
        let kept = self.shared.cache.set_pref(KEY, value).await;
        kept.expect("kept");
    }
}
