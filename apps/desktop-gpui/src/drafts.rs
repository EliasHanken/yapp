//! Composer drafts in the desktop app: what you typed in a channel or a thread stays
//! there when you switch away and back, and across restarts (this device only). Saved
//! after a pause in typing, at once when the composer empties (as on sending) and when
//! you switch away or close the thread.

use std::collections::HashMap;
use std::time::Duration;

use gpui::Context;
use tokio::sync::mpsc;
use yapp_client_core::ClientHandle;
use yapp_client_core::cache::Timeline;
use yapp_domain::ChannelId;

use crate::composer::ComposeTarget;
use crate::shell::Shell;

/// How long typing pauses before the draft is saved.
const SAVE_AFTER: Duration = Duration::from_secs(1);

/// This session's drafts, in front of the cache: a draft reads back at once, before its
/// save lands, and saves reach the cache one at a time in the order they were made.
pub(crate) struct DraftStore {
    known: HashMap<Timeline, String>,
    saves: mpsc::UnboundedSender<(Timeline, String)>,
}

impl DraftStore {
    pub(crate) fn new(rt: &tokio::runtime::Handle, client: ClientHandle) -> Self {
        let (saves, mut queue) = mpsc::unbounded_channel::<(Timeline, String)>();
        rt.spawn(async move {
            while let Some((timeline, text)) = queue.recv().await {
                if let Err(e) = client.save_draft(timeline, &text).await {
                    log::warn!("saving a draft: {e}");
                }
            }
        });
        DraftStore {
            known: HashMap::new(),
            saves,
        }
    }

    fn get(&self, client: &ClientHandle, timeline: Timeline) -> String {
        if let Some(text) = self.known.get(&timeline) {
            return text.clone();
        }
        client.draft(timeline).unwrap_or_else(|e| {
            log::warn!("reading a draft: {e}");
            String::new()
        })
    }

    /// Whether `text` is what's kept as `timeline`'s draft.
    pub(crate) fn is_saved(&self, timeline: Timeline, text: &str) -> bool {
        self.known.get(&timeline).is_some_and(|known| known == text)
    }

    fn put(&mut self, timeline: Timeline, text: String) {
        if self.known.get(&timeline) == Some(&text) {
            return;
        }
        self.known.insert(timeline, text.clone());
        let _ = self.saves.send((timeline, text));
    }
}

impl Shell {
    /// `target`'s composer changed to `text`: keep it as the draft of what it writes in.
    /// Returns false if this change only put a restored draft in place (so it isn't
    /// typing).
    pub(crate) fn keep_draft(
        &mut self,
        target: ComposeTarget,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let timeline = self.timeline_of(target);
        let Some(composer) = self.composer_mut(target) else {
            return true;
        };
        if composer.restored_draft.take().is_some_and(|r| r == text) {
            return false;
        }
        let Some(timeline) = timeline else {
            return true;
        };
        if text.is_empty() {
            composer.draft_save = None;
            self.drafts.put(timeline, String::new());
            return true;
        }
        let text = text.to_owned();
        composer.draft_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, cx| {
                this.drafts.put(timeline, text);
                // "Draft saved" shows.
                cx.notify();
            });
        }));
        true
    }

    /// Leaving `from` for `to`: keep `from`'s draft (its text saved, its reply and files
    /// parked), and put `to`'s in the composer.
    pub(crate) fn swap_drafts(
        &mut self,
        from: Option<ChannelId>,
        to: ChannelId,
        cx: &mut Context<Self>,
    ) {
        // A half-filled form goes back to text first, so its question is what's kept.
        self.close_form(ComposeTarget::Channel, cx);
        self.composer.draft_save = None;
        self.composer.restored_draft = None;
        if let Some(from) = from {
            let (from, to) = (Timeline::Channel(from), Timeline::Channel(to));
            (self.composer.model_mut()).switch(&mut self.parked_drafts, from, to);
        }
        // A list for what was typed there doesn't belong here.
        self.composer.stop_suggesting(cx);
        let typed = self.composer.input.read(cx).text().to_owned();
        if let Some(from) = from {
            self.drafts.put(Timeline::Channel(from), typed.clone());
        }
        let draft = self.drafts.get(&self.client, Timeline::Channel(to));
        self.restore_draft(ComposeTarget::Channel, &typed, draft, cx);
    }

    /// The thread just opened: put its draft in its composer.
    pub(crate) fn restore_thread_draft(&mut self, cx: &mut Context<Self>) {
        let Some(timeline) = self.timeline_of(ComposeTarget::Thread) else {
            return;
        };
        let draft = self.drafts.get(&self.client, timeline);
        self.restore_draft(ComposeTarget::Thread, "", draft, cx);
    }

    /// The thread is closing: save what's typed in its composer.
    pub(crate) fn keep_thread_draft(&mut self, cx: &mut Context<Self>) {
        let Some(timeline) = self.timeline_of(ComposeTarget::Thread) else {
            return;
        };
        self.close_form(ComposeTarget::Thread, cx);
        if let Some(panel) = self.thread.as_mut() {
            panel.composer.draft_save = None;
            let typed = panel.composer.input.read(cx).text().to_owned();
            self.drafts.put(timeline, typed);
        }
    }

    /// Put `draft` in `target`'s composer, which holds `typed`.
    fn restore_draft(
        &mut self,
        target: ComposeTarget,
        typed: &str,
        draft: String,
        cx: &mut Context<Self>,
    ) {
        if draft == typed {
            return;
        }
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        composer
            .input
            .update(cx, |c, cx| c.set_text(draft.clone(), cx));
        // Its change event comes later; mark it only if the text really changed (input
        // being composed with an input method keeps the text as it is).
        if composer.input.read(cx).text() == draft {
            composer.restored_draft = Some(draft);
        }
    }

    /// `channel`'s draft was sent after you left it: forget the text saved for it, so it
    /// isn't brought back.
    pub(crate) fn forget_draft(&mut self, channel: ChannelId) {
        self.drafts.put(Timeline::Channel(channel), String::new());
    }
}
