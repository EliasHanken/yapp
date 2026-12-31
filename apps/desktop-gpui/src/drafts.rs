//! Composer drafts in the desktop app: what you typed in a channel or a thread stays
//! there when you switch away and back, and across restarts (this device only). Saved
//! after a pause in typing, at once when the composer empties (as on sending) and when
//! you switch away or close the thread.

use std::collections::HashMap;
use std::time::Duration;

use gpui::Context;
use tokio::sync::{mpsc, oneshot};
use yapp_client_core::ClientHandle;
use yapp_client_core::cache::Timeline;
use yapp_client_core::composer::Composer;
use yapp_domain::ChannelId;

use crate::composer::ComposeTarget;
use crate::shell::Shell;

/// How long typing pauses before the draft is saved.
const SAVE_AFTER: Duration = Duration::from_secs(1);

/// This session's drafts, in front of the cache: a draft reads back at once, before its
/// save lands, and saves reach the cache one at a time in the order they were made.
pub(crate) struct DraftStore {
    known: HashMap<Timeline, String>,
    saves: mpsc::UnboundedSender<Save>,
}

enum Save {
    Draft(Timeline, String),
    /// Answered once every save before it has landed.
    Flush(oneshot::Sender<()>),
}

impl DraftStore {
    pub(crate) fn new(rt: &crate::job::Jobs, client: ClientHandle) -> Self {
        let (saves, mut queue) = mpsc::unbounded_channel::<Save>();
        rt.spawn(async move {
            while let Some(save) = queue.recv().await {
                match save {
                    Save::Draft(timeline, text) => {
                        if let Err(e) = client.save_draft(timeline, &text).await {
                            log::warn!("saving a draft: {e}");
                        }
                    }
                    Save::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
        DraftStore {
            known: HashMap::new(),
            saves,
        }
    }

    pub(crate) fn get(&self, client: &ClientHandle, timeline: Timeline) -> String {
        if let Some(text) = self.known.get(&timeline) {
            return text.clone();
        }
        client.draft(timeline).unwrap_or_else(|e| {
            log::warn!("reading a draft: {e}");
            String::new()
        })
    }

    pub(crate) fn put(&mut self, timeline: Timeline, text: String) {
        if self.known.get(&timeline) == Some(&text) {
            return;
        }
        self.known.insert(timeline, text.clone());
        let _ = self.saves.send(Save::Draft(timeline, text));
    }

    /// This session's drafts in `channel` and its threads, taken out: '' for one emptied.
    pub(crate) fn take_in(&mut self, channel: ChannelId) -> HashMap<Timeline, String> {
        (self.known)
            .extract_if(|timeline, _| timeline.channel() == channel)
            .collect()
    }

    /// Resolves once every draft put so far is saved (before a restart).
    pub(crate) fn flush(&self) -> oneshot::Receiver<()> {
        let (done, landed) = oneshot::channel();
        let _ = self.saves.send(Save::Flush(done));
        landed
    }

    /// The disk hangs: nothing is saved from here on, and nothing says so.
    #[cfg(test)]
    pub(crate) fn pretend_stuck(&mut self) {
        let (saves, never_read) = mpsc::unbounded_channel();
        // Dropped, it would say that nobody is there.
        std::mem::forget(never_read);
        self.saves = saves;
    }
}

/// A message taken back (Undo Send) and what has been typed since, as one draft: the
/// message first, then the newer text on its own line.
pub(crate) fn put_back(taken: &str, typed: &str) -> String {
    match typed.trim().is_empty() {
        true => taken.to_owned(),
        false => format!("{taken}\n{typed}"),
    }
}

/// What's left of a draft that's `now` once `sent` of it has gone out: what was written
/// after it, or all of it if it was changed.
pub(crate) fn left_of<'a>(now: &'a str, sent: &str) -> &'a str {
    match now.strip_prefix(sent) {
        // Not in the middle of a word: that's another word now.
        Some(since) if since.is_empty() || since.starts_with(char::is_whitespace) => {
            since.trim_start()
        }
        _ => now,
    }
}

impl Shell {
    /// Put the text of a message taken back into `timeline`'s draft: in its composer if
    /// one shows it, else in the draft kept for it. Whether it's there now: an input method in
    /// the middle of a word keeps the composer's text as it is, and `taken` is nowhere then
    /// ([`Self::put_back_unsent`] gives it to you to copy).
    #[must_use]
    pub(crate) fn put_back_draft(
        &mut self,
        timeline: Timeline,
        taken: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(composer) = self
            .composer_showing(timeline)
            .and_then(|t| self.composer_mut(t))
        {
            // With its name, if it's a command by now.
            let draft = put_back(taken, &composer.draft_text(cx));
            let input = composer.input.clone();
            input.update(cx, |c, cx| c.set_text(draft.clone(), cx));
            let went_in = input.read(cx).text() == draft;
            if went_in {
                composer.drop_command(cx);
            }
            return went_in;
        }
        let draft = put_back(taken, &self.drafts.get(&self.client, timeline));
        self.drafts.put(timeline, draft);
        true
    }

    /// Put `text` in the message box showing `timeline`, as its draft, if nothing at all is
    /// in it and you may write there. Returns which box has it now.
    pub(crate) fn put_in_empty_box(
        &mut self,
        timeline: Timeline,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Option<ComposeTarget> {
        let target = self.composer_showing(timeline)?;
        let composer = self.composer(target)?;
        let model = composer.model();
        let empty = composer.is_blank(cx)
            && model.chip().is_none()
            && model.form().is_none()
            && model.attachments().is_empty()
            && self.draft_gif(target).is_none()
            && !self.has_voice_message(timeline)
            && !self.is_sending(target);
        if !empty || !self.may_write_here() {
            return None;
        }
        // As one that's back: it isn't you typing.
        self.restore_draft(target, text.to_owned(), cx);
        if self.composer(target)?.input.read(cx).text() != text {
            return None;
        }
        self.drafts.put(timeline, text.to_owned());
        Some(target)
    }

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
            let _ = this.update(cx, |this, _| this.drafts.put(timeline, text));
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
        // Its command's name with it: the text names it when it comes back.
        let typed = self.composer.draft_text(cx);
        if let Some(from) = from {
            let (from, to) = (Timeline::Channel(from), Timeline::Channel(to));
            (self.composer.model_mut()).switch(&mut self.parked_drafts, from, to);
        } else {
            let model = Composer::resumed(&mut self.parked_drafts, Timeline::Channel(to));
            self.composer.put_model(model, cx);
        }
        self.composer.drop_command(cx);
        self.composer.only_app = None;
        // A list for what was typed there doesn't belong here.
        self.composer.stop_suggesting(cx);
        if let Some(from) = from {
            self.drafts.put(Timeline::Channel(from), typed);
        }
        let draft = self.drafts.get(&self.client, Timeline::Channel(to));
        self.restore_draft(ComposeTarget::Channel, draft, cx);
    }

    /// The thread just opened: put its draft in its composer.
    pub(crate) fn restore_thread_draft(&mut self, cx: &mut Context<Self>) {
        let Some(timeline) = self.timeline_of(ComposeTarget::Thread) else {
            return;
        };
        let draft = self.drafts.get(&self.client, timeline);
        self.restore_draft(ComposeTarget::Thread, draft, cx);
    }

    /// The thread is closing: save what's typed in its composer.
    pub(crate) fn keep_thread_draft(&mut self, cx: &mut Context<Self>) {
        let Some(timeline) = self.timeline_of(ComposeTarget::Thread) else {
            return;
        };
        self.close_form(ComposeTarget::Thread, cx);
        if let Some(panel) = self.thread.as_mut() {
            panel.composer.draft_save = None;
            let typed = panel.composer.draft_text(cx);
            self.drafts.put(timeline, typed);
        }
    }

    /// Put `draft` in `target`'s composer (a command's name in it becomes its chip as
    /// it goes in).
    fn restore_draft(&mut self, target: ComposeTarget, draft: String, cx: &mut Context<Self>) {
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        if composer.input.read(cx).text() == draft {
            return;
        }
        composer
            .input
            .update(cx, |c, cx| c.set_text(draft.clone(), cx));
        // Its change event comes later; mark it only if the text really changed (input
        // being composed with an input method keeps the text as it is).
        if composer.input.read(cx).text() == draft {
            composer.restored_draft = Some(draft);
        }
    }

    /// Save what's typed in the composers now, without waiting for a pause in typing
    /// (before a restart).
    pub(crate) fn keep_drafts_now(&mut self, cx: &mut Context<Self>) {
        self.keep_lost_edits(cx);
        if let Some(timeline) = self.timeline_of(ComposeTarget::Channel) {
            self.composer.draft_save = None;
            let typed = self.composer.draft_text(cx);
            self.drafts.put(timeline, typed);
        }
        self.keep_thread_draft(cx);
        self.keep_waiting_edits();
    }

    /// `sent` went out of `timeline`'s draft after you left it: it isn't brought back, only
    /// what was written after it.
    pub(crate) fn forget_sent(&mut self, timeline: Timeline, sent: &str) {
        let kept = self.drafts.get(&self.client, timeline);
        self.drafts.put(timeline, left_of(&kept, sent).to_owned());
    }
}

#[cfg(test)]
mod tests {
    use yapp_client_core::cache::Cache;
    use yapp_domain::{ChannelKind, Role, Seq, UserId, WorkspaceId};
    use yapp_protocol::http::{ChannelDto, WorkspaceDto};

    use super::*;

    /// A cache at `path` that knows `channel` (drafts are kept on cached channels).
    async fn cache_with(path: &std::path::Path, channel: ChannelId) {
        let cache = Cache::open(path).unwrap();
        let ws = WorkspaceId::new();
        cache
            .upsert_directory(
                vec![WorkspaceDto {
                    id: ws,
                    name: "W".into(),
                    role: Role::Member,
                    sign_up_allowed: false,
                    channels: vec![ChannelDto {
                        id: channel,
                        workspace_id: ws,
                        name: "general".into(),
                        kind: ChannelKind::Public,
                        medium: Default::default(),
                        latest_seq: Seq::ZERO,
                        last_read_seq: Seq::ZERO,
                        topic: String::new(),
                        muted: false,
                        muted_until: None,
                        slow_mode_s: 0,
                        room: None,
                        access: Default::default(),
                        repository: None,
                    }],
                    lockdown: None,
                    timed_out_until: None,
                    rules_pending: false,
                    welcome_waits: false,
                    everyone_moves: false,
                    may_start_rooms: false,
                    may_make_events: false,
                    everyone_starts_rooms: false,
                    everyone_makes_events: false,
                    link_cards_off: false,
                    youtube_cards_off: false,
                    games_off: false,
                    kept_out: Vec::new(),
                    tone: Default::default(),
                    soundboard: false,
                    standing: None,
                    sections: Vec::new(),
                    look: Default::default(),
                }],
                vec![],
            )
            .await
            .unwrap();
        cache.close().await;
    }

    #[test]
    fn the_draft_survives_the_restart() {
        // One thread: the saves run only while the test waits on something, so a flush
        // that answered early would be caught.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache.db");
        let me = UserId::new();
        let id = ChannelId::new();
        let channel = Timeline::Channel(id);
        rt.block_on(cache_with(&cache, id));

        let client = rt.block_on(ClientHandle::open_offline(&cache, me)).unwrap();
        let mut drafts = DraftStore::new(&crate::job::Jobs::on(rt.handle()), client);
        drafts.put(channel, "half a thought".to_owned());
        // "Restart to update" waits for this before quitting.
        rt.block_on(drafts.flush()).unwrap();

        // What the restarted app reads, without running anything of this one.
        assert_eq!(
            Cache::open(&cache).unwrap().draft(channel).unwrap(),
            "half a thought"
        );
    }

    #[test]
    fn a_message_taken_back_comes_first_and_newer_typing_stays() {
        assert_eq!(put_back("oops", ""), "oops");
        assert_eq!(put_back("oops", "  "), "oops");
        assert_eq!(put_back("oops", "and then"), "oops\nand then");
    }
}
