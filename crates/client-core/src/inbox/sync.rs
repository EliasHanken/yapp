//! Activity and the server: its list is read when something changed, at most once a
//! second, and what you finished or put back goes there as soon as there's a connection.
//! Both take turns, so the list read after connecting always comes first. Mentions in docs
//! are a list of their own, kept the same way beside it: if one can't be read, the other is.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::sync::{Mutex, MutexGuard, Notify};
use tokio::time::Instant;
use yapp_protocol::inbox::{InboxKind, InboxResponse, SetInboxDoneRequest};

use super::InboxState;
use super::board::Look;
use super::rows::InboxKey;
use crate::api::ApiError;
use crate::client::{ClientEvent, ConnectionState};
use crate::engine::Shared;
use crate::error::{ClientError, Result};

/// The list is read at most this often, however many changes the server tells of.
const READ_EVERY: Duration = Duration::from_secs(1);
/// Changes are sent at most this often: what you finish quickly after each other goes
/// together, as a server counts each request as one of your small changes (60 a minute).
const SEND_EVERY: Duration = Duration::from_secs(2);
/// Most pages of a list read: twice what a server keeps for one person.
const MAX_PAGES: usize = 10;
const RETRY_FIRST: Duration = Duration::from_millis(500);
const RETRY_CAP: Duration = Duration::from_secs(30);

pub(super) enum Failed {
    Api(ApiError),
    Store(ClientError),
}

impl From<ApiError> for Failed {
    fn from(e: ApiError) -> Self {
        Failed::Api(e)
    }
}

impl From<ClientError> for Failed {
    fn from(e: ClientError) -> Self {
        Failed::Store(e)
    }
}

impl From<Failed> for ClientError {
    fn from(e: Failed) -> Self {
        match e {
            Failed::Api(e) => e.into(),
            Failed::Store(e) => e,
        }
    }
}

/// Whether the server refused for good, and trying again changes nothing.
pub(super) fn is_final(e: &ApiError) -> bool {
    let may_pass = matches!(
        e,
        ApiError::Status {
            status: 401 | 408 | 429,
            ..
        }
    );
    e.is_refusal() && !may_pass
}

/// How a list of the server's is kept up.
#[derive(Default)]
pub(super) struct Syncing {
    read_wanted: AtomicBool,
    /// Something to read or send.
    wake: Notify,
    /// One read of the list at a time.
    reading: Mutex<()>,
}

impl Syncing {
    pub(super) fn want_read(&self) {
        self.read_wanted.store(true, Ordering::Release);
        self.wake();
    }

    pub(super) fn wake(&self) {
        self.wake.notify_one();
    }

    pub(super) async fn one_at_a_time(&self) -> MutexGuard<'_, ()> {
        self.reading.lock().await
    }
}

/// Which list of the server's.
#[derive(Debug, Clone, Copy)]
enum List {
    Messages,
    DocMentions,
}

impl List {
    fn syncing(self, inbox: &InboxState) -> &Syncing {
        match self {
            List::Messages => &inbox.sync,
            List::DocMentions => &inbox.doc_sync,
        }
    }

    fn is_on(self, sh: &Shared) -> bool {
        let has = match self {
            List::Messages => true,
            List::DocMentions => sh.server_doc_comments.load(Ordering::Relaxed),
        };
        has && sh.inbox.is_on()
    }

    async fn read(self, sh: &Shared) -> Result<(), Failed> {
        match self {
            List::Messages => sh.read_inbox_once().await,
            List::DocMentions => Ok(sh.read_doc_mentions().await?),
        }
    }

    /// Returns whether there was anything to send.
    async fn send(self, sh: &Shared) -> Result<bool, Failed> {
        match self {
            List::Messages => sh.send_inbox_changes().await,
            List::DocMentions => sh.send_doc_mention().await,
        }
    }
}

/// What the task did, or waits for.
enum Turn {
    /// Something: see what's next.
    Did,
    /// Nothing before this, unless something new comes.
    Wait(Duration),
    /// Nothing to do.
    Idle,
}

/// Where a list stands on this connection.
struct Progress {
    list: List,
    connection: u64,
    /// When the list was last read; `None` until it was on this connection.
    read_at: Option<Instant>,
    /// When changes last went.
    sent_at: Option<Instant>,
    failures: u32,
    not_before: Option<Instant>,
}

pub(crate) async fn run(sh: Arc<Shared>) {
    tokio::join!(
        keep_up(&sh, List::Messages),
        keep_up(&sh, List::DocMentions)
    );
}

async fn keep_up(sh: &Shared, list: List) {
    let mut state = sh.state.subscribe();
    let mut progress = Progress::of(list, 0);
    loop {
        let online = *state.borrow_and_update() == ConnectionState::Online;
        let turn = match online && list.is_on(sh) {
            true => tokio::select! {
                turn = progress.turn(sh) => turn,
                () = sh.cancel.cancelled() => return,
            },
            false => Turn::Idle,
        };
        let waited = async {
            match turn {
                Turn::Did => {}
                Turn::Wait(time) => tokio::time::sleep(time).await,
                Turn::Idle => std::future::pending().await,
            }
        };
        tokio::select! {
            () = waited => {}
            () = list.syncing(&sh.inbox).wake.notified() => {}
            changed = state.changed() => if changed.is_err() { return },
            () = sh.cancel.cancelled() => return,
        }
    }
}

impl Progress {
    fn of(list: List, connection: u64) -> Self {
        Progress {
            list,
            connection,
            read_at: None,
            sent_at: None,
            failures: 0,
            not_before: None,
        }
    }

    async fn turn(&mut self, sh: &Shared) -> Turn {
        let connection = sh.inbox.connection();
        if self.connection != connection {
            *self = Progress::of(self.list, connection);
        }
        let syncing = self.list.syncing(&sh.inbox);
        let now = Instant::now();
        if let Some(until) = self.not_before.filter(|until| *until > now) {
            return Turn::Wait(until - now);
        }
        let read_due = self.read_at.map_or(now, |at| at + READ_EVERY);
        let send_due = self.sent_at.map_or(now, |at| at + SEND_EVERY);
        let read_wanted = syncing.read_wanted.load(Ordering::Acquire);
        let done = if read_wanted && read_due <= now {
            // A change told of from now on asks for another.
            syncing.read_wanted.store(false, Ordering::Release);
            let read = self.list.read(sh).await;
            match read {
                Ok(()) => self.read_at = Some(now),
                Err(_) => syncing.want_read(),
            }
            read.map(|()| Turn::Did)
        } else if send_due <= now {
            let sent = self.list.send(sh).await;
            if let Ok(true) = sent {
                self.sent_at = Some(now);
            }
            sent.map(|sent| match (sent, read_wanted) {
                (true, _) => Turn::Did,
                (false, true) => Turn::Wait(read_due - now),
                (false, false) => Turn::Idle,
            })
        } else {
            let next = if read_wanted {
                read_due.min(send_due)
            } else {
                send_due
            };
            Ok(Turn::Wait(next - now))
        };
        match done {
            Ok(turn) => {
                self.failures = 0;
                turn
            }
            Err(e) => {
                let wait = self.failed(e);
                self.not_before = Some(now + wait);
                Turn::Wait(wait)
            }
        }
    }

    /// How long to wait after `e`.
    fn failed(&mut self, e: Failed) -> Duration {
        if let Failed::Api(ApiError::Status {
            status: 429,
            retry_after_s,
            ..
        }) = e
        {
            return Duration::from_secs(retry_after_s.unwrap_or(1).max(1));
        }
        let e = ClientError::from(e);
        tracing::debug!(error = %e, failures = self.failures, "syncing what needs you failed");
        let wait = RETRY_FIRST.saturating_mul(1 << self.failures.min(8));
        self.failures = self.failures.saturating_add(1);
        wait.min(RETRY_CAP)
    }
}

impl Shared {
    /// Read the server's list and hold it.
    pub(crate) async fn read_inbox(&self) -> Result<()> {
        Ok(self.read_inbox_once().await?)
    }

    async fn read_inbox_once(&self) -> Result<(), Failed> {
        let _one = self.inbox.sync.one_at_a_time().await;
        let began = self.cache.inbox_stamp()?;
        let (mut items, mut done) = (Vec::new(), HashSet::new());
        let mut before: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let query: Vec<_> = before.take().map(|b| ("before", b)).into_iter().collect();
            let page: InboxResponse = self.api.get_json_query("/v1/inbox", &query).await?;
            // Why some need you, only a newer app knows: they're left out.
            items.extend((page.items.into_iter()).filter(|i| i.kind != InboxKind::Unknown));
            done.extend(page.done);
            before = page.next_cursor;
            if before.is_none() {
                break;
            }
        }
        let replaced = self.cache.replace_inbox(items, done, began).await?;
        if replaced.changed {
            self.look_at_inbox(Look::items());
        }
        // Something changed here while it was on its way: read again, in its turn.
        if replaced.stale {
            self.inbox.want_read();
        }
        Ok(())
    }

    /// Send what you finished or put back, one request's worth. Returns whether there
    /// was any.
    async fn send_inbox_changes(&self) -> Result<bool, Failed> {
        // They wait while you try out a role; stopping wakes this.
        if self.api.trying_out().is_on() {
            return Ok(false);
        }
        let Some(changes) = self.cache.next_inbox_changes()? else {
            return Ok(false);
        };
        let request = SetInboxDoneRequest {
            message_ids: changes.messages.clone(),
            done: changes.done,
        };
        let put = reqwest::Method::PUT;
        let taken = match self.api.send_json(put, "/v1/inbox/done", &request).await {
            Ok(_) => true,
            // Refused for good: the server's list says how things are.
            Err(e) if is_final(&e) => {
                tracing::warn!(error = %e, "the server refused a change to what needs you");
                false
            }
            Err(e) => return Err(e.into()),
        };
        let (messages, done) = (changes.messages.clone(), changes.done);
        self.cache.settle_inbox_changes(changes, taken).await?;
        self.look_at_inbox(Look::items());
        if !taken {
            let rows = messages.into_iter().map(InboxKey::Message).collect();
            let refused = ClientEvent::InboxChangeRefused { rows, done };
            let _ = self.events.send(refused);
        }
        self.inbox.want_read();
        Ok(true)
    }
}
