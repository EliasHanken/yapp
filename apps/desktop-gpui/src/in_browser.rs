//! A passkey page open in the person's browser while YAPP waits for what it hands back:
//! adding one (Settings › Account) and signing in with one. Its address is a secret while
//! it lasts: opened, never shown.

use gpui::App;
use tokio::task::AbortHandle;

/// What's shown meanwhile.
pub(crate) const IN_BROWSER: &str = "Finish in your browser, then come back here. If it says \
    something didn't work, cancel and try again.";

/// The page, and what waits for it. Dropped (cancelled, or what showed it closed), the
/// app stops listening, so nothing happens that nobody sees here.
pub(crate) struct InBrowser {
    address: String,
    waiting: AbortHandle,
}

impl InBrowser {
    /// Open `address`, which `waiting` waits for.
    pub(crate) fn open(address: String, waiting: AbortHandle, cx: &App) -> InBrowser {
        let page = InBrowser { address, waiting };
        page.open_again(cx);
        page
    }

    /// Open it again, if the browser didn't or it was closed.
    pub(crate) fn open_again(&self, cx: &App) {
        cx.open_url(&self.address);
    }
}

impl Drop for InBrowser {
    fn drop(&mut self) {
        self.waiting.abort();
    }
}
