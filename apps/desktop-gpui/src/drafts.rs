//! Composer drafts in the desktop app: what you typed in a channel stays there when you
//! switch away and back, and across restarts (this device only). Saved after a pause in
//! typing, at once when the composer empties (as on sending) and when you switch away.

use std::time::Duration;

use gpui::Context;
use yapp_domain::ChannelId;

use crate::shell::Shell;

/// How long typing pauses before the draft is saved.
const SAVE_AFTER: Duration = Duration::from_secs(1);

impl Shell {
    /// The composer changed to `text`: keep it as the open channel's draft. Returns
    /// false if this change only put a restored draft in place (so it isn't typing).
    pub(crate) fn keep_draft(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if self.restored_draft.take().is_some_and(|r| r == text) {
            return false;
        }
        let Some(channel) = self.channel else {
            return true;
        };
        if text.is_empty() {
            self._draft_save = None;
            self.save_draft(channel, String::new());
            return true;
        }
        let text = text.to_owned();
        self._draft_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, _| this.save_draft(channel, text));
        }));
        true
    }

    /// Leaving `from` for `to`: save what's typed for `from`, and put `to`'s draft in the
    /// composer.
    pub(crate) fn swap_drafts(
        &mut self,
        from: Option<ChannelId>,
        to: ChannelId,
        cx: &mut Context<Self>,
    ) {
        self._draft_save = None;
        let typed = self.composer.read(cx).text().to_owned();
        if let Some(from) = from {
            self.save_draft(from, typed.clone());
        }
        let draft = self.client.draft(to).unwrap_or_else(|e| {
            log::warn!("reading a draft: {e}");
            String::new()
        });
        if draft != typed {
            self.restored_draft = Some(draft.clone());
            self.composer.update(cx, |c, cx| c.set_text(draft, cx));
        }
    }

    fn save_draft(&self, channel: ChannelId, text: String) {
        let client = self.client.clone();
        self.rt.spawn(async move {
            if let Err(e) = client.save_draft(channel, &text).await {
                log::warn!("saving a draft: {e}");
            }
        });
    }
}
