//! Composer drafts in the desktop app: what you typed in a channel stays there when you
//! switch away and back, and across restarts (this device only). Saved after a pause in
//! typing, at once when the composer empties (as on sending) and when you switch away.

use std::collections::HashMap;
use std::time::Duration;

use gpui::Context;
use tokio::sync::mpsc;
use yapp_client_core::ClientHandle;
use yapp_domain::ChannelId;

use crate::shell::Shell;

/// How long typing pauses before the draft is saved.
const SAVE_AFTER: Duration = Duration::from_secs(1);

/// This session's drafts, in front of the cache: a draft reads back at once, before its
/// save lands, and saves reach the cache one at a time in the order they were made.
pub(crate) struct DraftStore {
    known: HashMap<ChannelId, String>,
    saves: mpsc::UnboundedSender<(ChannelId, String)>,
}

impl DraftStore {
    pub(crate) fn new(rt: &tokio::runtime::Handle, client: ClientHandle) -> Self {
        let (saves, mut queue) = mpsc::unbounded_channel::<(ChannelId, String)>();
        rt.spawn(async move {
            while let Some((channel, text)) = queue.recv().await {
                if let Err(e) = client.save_draft(channel, &text).await {
                    log::warn!("saving a draft: {e}");
                }
            }
        });
        DraftStore {
            known: HashMap::new(),
            saves,
        }
    }

    fn get(&self, client: &ClientHandle, channel: ChannelId) -> String {
        if let Some(text) = self.known.get(&channel) {
            return text.clone();
        }
        client.draft(channel).unwrap_or_else(|e| {
            log::warn!("reading a draft: {e}");
            String::new()
        })
    }

    fn put(&mut self, channel: ChannelId, text: String) {
        if self.known.get(&channel) == Some(&text) {
            return;
        }
        self.known.insert(channel, text.clone());
        let _ = self.saves.send((channel, text));
    }
}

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
            self.drafts.put(channel, String::new());
            return true;
        }
        let text = text.to_owned();
        self._draft_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, _| this.drafts.put(channel, text));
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
        self.restored_draft = None;
        let typed = self.composer.input.read(cx).text().to_owned();
        if let Some(from) = from {
            self.drafts.put(from, typed.clone());
        }
        let draft = self.drafts.get(&self.client, to);
        if draft == typed {
            return;
        }
        self.composer
            .input
            .update(cx, |c, cx| c.set_text(draft.clone(), cx));
        // Its change event comes later; mark it only if the text really changed (input
        // being composed with an input method keeps the text as it is).
        if self.composer.input.read(cx).text() == draft {
            self.restored_draft = Some(draft);
        }
    }

    /// `channel`'s draft was sent after you left it: forget the text saved for it, so it
    /// isn't brought back.
    pub(crate) fn forget_draft(&mut self, channel: ChannelId) {
        self.drafts.put(channel, String::new());
    }
}
