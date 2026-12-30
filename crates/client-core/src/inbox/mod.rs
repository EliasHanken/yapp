//! Activity (`inbox.v1`, docs/plans/2026-12-22-activity-inbox.md), which the apps call "For
//! you": one list of everything that needs you, in every workspace.
//!
//! The server keeps the mentions and replies; one-to-one conversations, requests, due
//! reminders, reports, followed threads and mentions in docs ([`doc_mentions`]) have homes of
//! their own, and are added here ([`merge`]). Nothing is in the list twice.
//!
//! The list opens at once from the cache, also offline. What you finish or put back shows
//! at once, is kept in the cache until the server took it, and goes there on its own when
//! there's a connection. If another device said the opposite meanwhile, whichever reached
//! the server last holds, on both. Answering finishes too: here as soon as it's queued.
//!
//! Read it with [`ClientHandle::inbox`], again on each [`ClientEvent::InboxChanged`]. A
//! server without `inbox.v1` is asked nothing, and the list stays empty.

mod board;
mod doc_mentions;
mod hidden;
mod merge;
mod rows;
mod sync;
#[cfg(test)]
pub(crate) mod testing;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use yapp_domain::{ChannelId, DocCommentId, DocId, DocMentionId, MessageId, Seq, WorkspaceId};

pub(crate) use board::watch;
use board::{Board, Look};
use doc_mentions::DocMentions;
use hidden::HiddenReports;
pub use rows::{Inbox, InboxAbout, InboxKey, InboxPlace, InboxPlaceKind, InboxRow, InboxUndo};
use sync::Syncing;
pub(crate) use sync::run;

use crate::cache::Cache;
use crate::client::{ClientEvent, ClientHandle, ConnectionState};
use crate::engine::Shared;
use crate::error::{ClientError, Result};

/// The preference that says the server had Activity when last heard from, so its list
/// shows before connecting.
const ON: &str = "inbox";
/// The preference that holds the reports rows you hid.
const HIDDEN_REPORTS: &str = "inbox_hidden_reports";

/// Everything held of Activity.
pub(crate) struct InboxState {
    /// The server has it, as of the last connection (or the one before the app started).
    on: AtomicBool,
    /// Whether the list was put together since the app started.
    loaded: AtomicBool,
    board: Mutex<Board>,
    shown: Mutex<Arc<Inbox>>,
    hidden: Mutex<HiddenReports>,
    doc_mentions: Mutex<DocMentions>,
    /// Which connection this is, so its first read of the lists isn't put off.
    connection: AtomicU64,
    /// The server's list of messages, and what you changed in it.
    sync: Syncing,
    /// The same of mentions in docs.
    doc_sync: Syncing,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl InboxState {
    pub(crate) fn restored(cache: &Cache) -> Self {
        let pref = |key| {
            cache.pref(key).unwrap_or_else(|e| {
                tracing::debug!(error = %e, key, "reading a preference failed");
                None
            })
        };
        let hidden = pref(HIDDEN_REPORTS).and_then(|json| serde_json::from_str(&json).ok());
        InboxState {
            on: AtomicBool::new(pref(ON).as_deref() == Some("on")),
            loaded: AtomicBool::default(),
            board: Mutex::default(),
            shown: Mutex::default(),
            hidden: Mutex::new(hidden.unwrap_or_default()),
            doc_mentions: Mutex::new(DocMentions::restored(cache)),
            connection: AtomicU64::default(),
            sync: Syncing::default(),
            doc_sync: Syncing::default(),
        }
    }

    pub(crate) fn is_on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    fn board(&self) -> MutexGuard<'_, Board> {
        lock(&self.board)
    }

    fn hidden(&self) -> MutexGuard<'_, HiddenReports> {
        lock(&self.hidden)
    }

    fn docs(&self) -> MutexGuard<'_, DocMentions> {
        lock(&self.doc_mentions)
    }

    /// Show `inbox`; returns whether that's news: it differs from what was shown, or is
    /// the first.
    fn show(&self, inbox: Inbox) -> bool {
        let mut shown = lock(&self.shown);
        let first = !self.loaded.load(Ordering::Acquire);
        let changed = first || **shown != inbox;
        if changed {
            *shown = Arc::new(inbox);
        }
        // Only now: whoever finds it loaded takes what's shown.
        self.loaded.store(true, Ordering::Release);
        changed
    }

    fn connection(&self) -> u64 {
        self.connection.load(Ordering::Acquire)
    }

    /// The server's list may have changed: read it soon.
    pub(crate) fn want_read(&self) {
        self.sync.want_read();
    }

    /// Its list of mentions in docs may have: read that soon, if it has one.
    pub(crate) fn want_doc_mentions(&self) {
        self.doc_sync.want_read();
    }

    /// Changes that waited for something here may go now.
    pub(crate) fn try_again(&self) {
        self.sync.wake();
        self.doc_sync.wake();
    }

    /// A message of yours arrived, failed or was taken back: something put back before or
    /// after answering with it may go now.
    pub(crate) fn answer_settled(&self) {
        self.sync.wake();
    }
}

/// After `ready`: note whether the server has Activity (`has`), and have its lists read,
/// or forget what's held of them.
pub(crate) fn connected(sh: &Arc<Shared>, has: bool) {
    let had = sh.inbox.on.swap(has, Ordering::Relaxed);
    if has {
        sh.inbox.connection.fetch_add(1, Ordering::AcqRel);
        sh.inbox.want_read();
    }
    match has && sh.server_doc_comments.load(Ordering::Relaxed) {
        true => sh.inbox.want_doc_mentions(),
        false => sh.forget_doc_mentions(),
    }
    if had == has {
        return;
    }
    if let Err(e) = sh.cache.queue_pref(ON, if has { "on" } else { "off" }) {
        tracing::debug!(error = %e, "noting whether the server has Activity failed");
    }
    if has {
        sh.look_at_inbox(Look::everything());
        return;
    }
    if sh.inbox.show(Inbox::default()) {
        let _ = sh.events.send(ClientEvent::InboxChanged);
    }
    let sh = sh.clone();
    crate::spawning::spawn(async move {
        if let Err(e) = sh.cache.forget_inbox().await {
            tracing::debug!(error = %e, "forgetting what needs you failed");
        }
    });
}

impl Shared {
    pub(crate) fn workspaces_with_hidden_reports(&self) -> Vec<WorkspaceId> {
        self.inbox.hidden().workspaces()
    }

    /// Reports waiting in `workspace` went from `before` (unknown just after connecting)
    /// to `open`: a new one shows the row you hid. Call before saying so.
    pub(crate) fn hidden_reports_told(
        &self,
        workspace: WorkspaceId,
        before: Option<u32>,
        open: u32,
    ) {
        let mut hidden = self.inbox.hidden();
        if hidden.told(workspace, before, open)
            && let Err(e) = self.store_hidden_reports(&hidden)
        {
            tracing::debug!(error = %e, "noting a hidden reports row failed");
        }
    }

    fn store_hidden_reports(&self, hidden: &HiddenReports) -> Result<()> {
        let json = serde_json::to_string(hidden)
            .map_err(|e| ClientError::Corrupt(format!("encoding hidden reports: {e}")))?;
        self.cache.queue_pref(HIDDEN_REPORTS, &json)
    }

    /// What a message sent at once in the thread under `root` says of how far you had
    /// read it: the last reply held here. Nothing outside a thread, or to a server
    /// without Activity, which refuses the field.
    pub(crate) fn thread_read_seq(&self, root: Option<MessageId>) -> Result<Option<Seq>> {
        (root.filter(|_| self.inbox.is_on()))
            .map(|root| self.cache.thread_held_to(root))
            .transpose()
    }
}

impl ClientHandle {
    /// Whether the server has Activity (`inbox.v1`), as of the last connection, kept
    /// while the app is closed: show it only then.
    pub fn server_has_inbox(&self) -> bool {
        self.shared.inbox.is_on()
    }

    fn need_inbox(&self) -> Result<()> {
        match self.server_has_inbox() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// A change is kept here first and sent when it can be, so it's refused here.
    fn may_change_inbox(&self) -> Result<()> {
        self.ensure_not_trying_out()?;
        self.need_inbox()
    }

    /// [`Self::inbox`], if it was put together since the app started: `None` for the
    /// moment before that, as reading it all from the cache isn't for a render. A
    /// [`ClientEvent::InboxChanged`] says when it's there, also if it's empty.
    pub fn inbox_if_ready(&self) -> Option<Arc<Inbox>> {
        let sh = &self.shared;
        let ready = sh.offline || !sh.inbox.is_on() || sh.inbox.loaded.load(Ordering::Acquire);
        ready.then(|| self.inbox())
    }

    /// Pretend the server has Activity and lists `items`, or (`None`) that it has none,
    /// for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub async fn pretend_inbox(
        &self,
        items: Option<Vec<yapp_protocol::inbox::InboxItemDto>>,
    ) -> Result<()> {
        let sh = &self.shared;
        sh.inbox.on.store(items.is_some(), Ordering::Relaxed);
        let (items, now) = (items.unwrap_or_default(), sh.cache.inbox_stamp()?);
        sh.cache
            .replace_inbox(items, Default::default(), now)
            .await?;
        sh.look_at_inbox(Look::everything());
        let _ = sh.events.send(ClientEvent::InboxChanged);
        Ok(())
    }

    /// Pretend the server has comments in docs and lists `mentions`, for an app's tests with
    /// an offline client that has Activity ([`Self::pretend_inbox`]).
    #[cfg(feature = "testing")]
    pub fn pretend_doc_mentions(&self, mentions: Vec<yapp_protocol::docs_comments::DocMentionDto>) {
        let sh = &self.shared;
        sh.server_doc_comments.store(true, Ordering::Relaxed);
        sh.hold_doc_mentions(mentions);
    }

    /// Everything that needs you, as held here. Cheap but for the first time, which
    /// reads the cache if nothing did yet: see [`Self::inbox_if_ready`] for a render.
    /// Empty on a server without Activity.
    pub fn inbox(&self) -> Arc<Inbox> {
        let sh = &self.shared;
        // An offline handle has no task that keeps it up.
        if sh.offline || !sh.inbox.loaded.load(Ordering::Acquire) {
            sh.look_at_inbox(Look::everything());
        }
        lock(&sh.inbox.shown).clone()
    }

    /// Finish these mentions and replies (`done`), or put them back. Shown when this
    /// returns, on this device; on the server, so on your others, as soon as there's a
    /// connection. If the server refuses, they go back to how it has them.
    pub async fn set_inbox_done(&self, messages: &[MessageId], done: bool) -> Result<()> {
        self.may_change_inbox()?;
        let sh = &self.shared;
        sh.cache.change_inbox(messages.to_vec(), done).await?;
        sh.look_at_inbox(Look::items());
        sh.inbox.sync.wake();
        Ok(())
    }

    /// The same for the mentions and replies among `rows`, also mentions in docs. Other rows
    /// are finished in their own way ([`Self::finish_inbox_row`]), and left as they are.
    pub async fn set_inbox_rows_done(&self, rows: &[InboxKey], done: bool) -> Result<()> {
        self.may_change_inbox()?;
        let (mut messages, mut docs) = (Vec::new(), Vec::<DocMentionId>::new());
        for row in rows {
            match row {
                InboxKey::Message(id) => messages.push(*id),
                InboxKey::DocMention(id) => docs.push(*id),
                _ => {}
            }
        }
        // Messages first, as that waits for the disk and may fail: the list never shows half.
        if !messages.is_empty() {
            self.set_inbox_done(&messages, done).await?;
        }
        if !docs.is_empty() {
            self.shared.change_doc_mentions(&docs, done)?;
        }
        Ok(())
    }

    /// You looked at the page `doc` (`thread` is `None`), or at that thread of its comments:
    /// where you're mentioned there is seen, on this device. Cheap if nothing is.
    pub fn saw_doc_mentions(&self, doc: DocId, thread: Option<DocCommentId>) {
        self.shared.saw_doc_mentions(doc, thread);
    }

    /// Read where you're mentioned in docs again, on a server that has that: do it where the
    /// list is shown. The server says when there's a new one, but not when you lose the page of
    /// one, or see it again.
    pub async fn refresh_doc_mentions(&self) -> Result<()> {
        if self.server_has_inbox() && self.server_has_doc_comments() {
            self.shared.read_doc_mentions().await?;
        }
        Ok(())
    }

    /// How many of those changes the server hasn't taken yet.
    pub fn inbox_changes_waiting(&self) -> Result<u32> {
        let docs = self.shared.inbox.docs().waiting();
        let messages = self.shared.cache.inbox_changes_waiting()?;
        Ok(messages.saturating_add(u32::try_from(docs).unwrap_or(u32::MAX)))
    }

    /// Finish the row `key` in the way its kind is finished: a mention or reply is done,
    /// a due reminder cleared, an event's put away, a conversation or thread read, a reports row hidden on
    /// this device until a new report comes. Clearing a reminder needs a connection
    /// ([`InboxRow::done_needs_connection`]); the rest works offline. Requests are
    /// answered, not finished: they're refused here. The list shows it when this returns.
    ///
    /// Returns how to take it back, if it can be: not a reminder, whose time has passed,
    /// nor a thread, which can't be marked unread; a conversation only while connected.
    pub async fn finish_inbox_row(&self, key: InboxKey) -> Result<Option<InboxUndo>> {
        self.may_change_inbox()?;
        let inbox = self.inbox();
        let Some(row) = inbox.row(key) else {
            return Ok(None);
        };
        match &row.about {
            InboxAbout::Message(_) | InboxAbout::DocMention { .. } => {
                let rows = vec![key];
                self.set_inbox_rows_done(&rows, true).await?;
                Ok(Some(InboxUndo::Items(rows)))
            }
            InboxAbout::Reminder { reminder, item } => {
                let message = &reminder.message;
                self.clear_reminder(message.channel_id, message.id).await?;
                self.shared.look_at_inbox(Look::reminders());
                if let Some(item) = item {
                    self.set_inbox_done(&[item.message.id], true).await?;
                }
                Ok(None)
            }
            InboxAbout::Event { event, item } => {
                self.put_event_reminder_away(event).await?;
                self.shared.look_at_inbox(Look::events());
                if let Some(item) = item {
                    self.set_inbox_done(&[item.message.id], true).await?;
                }
                Ok(None)
            }
            InboxAbout::Conversation { channel, .. } => {
                let undo = self.unread_again(*channel)?;
                self.mark_read(*channel).await?;
                (self.shared).look_at_inbox(Look::channel(*channel, false));
                Ok(undo)
            }
            InboxAbout::Thread { root, .. } => {
                if let Some(place) = &row.place {
                    self.read_thread(place.channel, *root).await?;
                    (self.shared).look_at_inbox(Look::channel(place.channel, true));
                }
                Ok(None)
            }
            InboxAbout::Reports {
                workspace, open, ..
            } => {
                self.change_hidden_reports(|hidden| hidden.hide(*workspace, *open))?;
                Ok(Some(InboxUndo::Reports(*workspace)))
            }
            InboxAbout::MessageRequest { .. }
            | InboxAbout::FriendRequest { .. }
            | InboxAbout::Requests { .. } => Err(ClientError::Refused(
                "Accept or decline it on the Requests page.".into(),
            )),
        }
    }

    /// Take back what finished a row, as [`Self::finish_inbox_row`] said how. The list
    /// shows it when this returns.
    pub async fn undo_inbox_done(&self, undo: InboxUndo) -> Result<()> {
        self.may_change_inbox()?;
        match undo {
            InboxUndo::Items(rows) => self.set_inbox_rows_done(&rows, false).await,
            InboxUndo::Conversation { channel, from } => {
                self.mark_unread(channel, from).await?;
                (self.shared).look_at_inbox(Look::channel(channel, false));
                Ok(())
            }
            InboxUndo::Reports(workspace) => {
                self.change_hidden_reports(|hidden| hidden.show(workspace))
            }
        }
    }

    /// How to have `channel` unread again from where it is now, if that can be done.
    fn unread_again(&self, channel: ChannelId) -> Result<Option<InboxUndo>> {
        let can = self.server_has_mark_unread() && self.connection() == ConnectionState::Online;
        let first_unread = Seq::try_from(self.read_up_to(channel)?.get() + 1).ok();
        Ok(first_unread
            .filter(|_| can)
            .map(|from| InboxUndo::Conversation { channel, from }))
    }

    fn change_hidden_reports(&self, change: impl FnOnce(&mut HiddenReports)) -> Result<()> {
        let sh = &self.shared;
        {
            let mut hidden = sh.inbox.hidden();
            change(&mut hidden);
            sh.store_hidden_reports(&hidden)?;
        }
        sh.look_at_inbox(Look::reports());
        Ok(())
    }

    /// Read every source from the server now, for a tool that can't wait to be told.
    /// Needs a connection.
    pub async fn refresh_inbox(&self) -> Result<()> {
        self.need_inbox()?;
        let sh = &self.shared;
        sh.read_inbox().await?;
        sh.refresh_blocks().await?;
        if self.server_has_dm_requests() {
            sh.refresh_dm_requests().await?;
        }
        if self.server_has_friends() {
            sh.refresh_friends().await?;
        }
        if self.server_has_reminders() {
            sh.refresh_reminders().await?;
        }
        if self.server_has_thread_follows() {
            sh.refresh_followed().await?;
            for (channel, root) in sh.cache.threads_behind(sh.user.id)? {
                // One that can't be read now is caught up later, as always.
                if let Err(e) = crate::threads::catch_up(sh, channel, root).await {
                    tracing::debug!(error = %e, %root, "catching a thread up failed");
                }
            }
        }
        // The rest is there without them, and they're asked for again anyway.
        if let Err(e) = self.refresh_doc_mentions().await {
            tracing::debug!(error = %e, "reading mentions in docs failed");
        }
        sh.look_at_inbox(Look::everything());
        Ok(())
    }
}
