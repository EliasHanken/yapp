//! Activity (`inbox.v1`, docs/plans/2026-12-22-activity-inbox.md): one list of everything
//! that needs you, in every workspace.
//!
//! The server keeps the mentions and replies; one-to-one conversations, requests, due
//! reminders, reports and followed threads have homes of their own, and are added here
//! ([`merge`]). Nothing is in the list twice.
//!
//! The list opens at once from the cache, also offline. What you finish or put back shows
//! at once, is kept in the cache until the server took it, and goes there on its own when
//! there's a connection. If another device said the opposite meanwhile, whichever reached
//! the server last holds, on both. Answering finishes too: here as soon as it's queued.
//!
//! Read it with [`ClientHandle::inbox`], again on each [`ClientEvent::InboxChanged`]. A
//! server without `inbox.v1` is asked nothing, and the list stays empty.

mod board;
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

use tokio::sync::Notify;
use yapp_domain::{ChannelId, MessageId, Seq, WorkspaceId};

pub(crate) use board::watch;
use board::{Board, Look};
use hidden::HiddenReports;
pub use rows::{Inbox, InboxAbout, InboxKey, InboxPlace, InboxPlaceKind, InboxRow, InboxUndo};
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
    /// Which connection this is, so its first read of the list isn't put off.
    connection: AtomicU64,
    read_wanted: AtomicBool,
    /// Something to read or send.
    wake: Notify,
    /// One read of the list at a time.
    reading: tokio::sync::Mutex<()>,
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
            connection: AtomicU64::default(),
            read_wanted: AtomicBool::default(),
            wake: Notify::new(),
            reading: tokio::sync::Mutex::default(),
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

    fn read_wanted(&self) -> bool {
        self.read_wanted.load(Ordering::Acquire)
    }

    /// A read begins: a change told of from now on asks for another.
    fn read_begins(&self) {
        self.read_wanted.store(false, Ordering::Release);
    }

    /// The server's list may have changed: read it soon.
    pub(crate) fn want_read(&self) {
        self.read_wanted.store(true, Ordering::Release);
        self.wake.notify_one();
    }

    /// Changes that waited for something here may go now.
    pub(crate) fn try_again(&self) {
        self.wake.notify_one();
    }

    /// A message of yours arrived, failed or was taken back: something put back before or
    /// after answering with it may go now.
    pub(crate) fn answer_settled(&self) {
        self.wake.notify_one();
    }
}

/// After `ready`: note whether the server has Activity (`has`), and have its list read,
/// or forget what's held of it.
pub(crate) fn connected(sh: &Arc<Shared>, has: bool) {
    let had = sh.inbox.on.swap(has, Ordering::Relaxed);
    if has {
        sh.inbox.connection.fetch_add(1, Ordering::AcqRel);
        sh.inbox.want_read();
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
        sh.inbox.wake.notify_one();
        Ok(())
    }

    /// How many of those changes the server hasn't taken yet.
    pub fn inbox_changes_waiting(&self) -> Result<u32> {
        self.shared.cache.inbox_changes_waiting()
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
            InboxAbout::Message(item) => {
                let items = vec![item.message.id];
                self.set_inbox_done(&items, true).await?;
                Ok(Some(InboxUndo::Items(items)))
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
            InboxUndo::Items(items) => self.set_inbox_done(&items, false).await,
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
        sh.look_at_inbox(Look::everything());
        Ok(())
    }
}
