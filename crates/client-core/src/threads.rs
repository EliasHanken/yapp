//! Catching threads up (ADR-0015, threads plan slice 3). Replies only in a thread aren't
//! replayed on reconnect; their summaries are, and a summary that counts more replies
//! than the cache holds leaves a hole at the thread's end (`Cache::thread_hole`). It is
//! filled when the thread is opened, and soon after for the thread the app shows and
//! for threads you're in, by the hole filler (`engine::hole_filler`) from [`CatchUp`]:
//! threads are queued when their summary arrives behind and when a connection starts,
//! not found by scanning on every tick.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, MessageId, Seq};
use yapp_protocol::http::{MessageDto, ThreadPageResponse};

use crate::api::{PAGE_LIMIT, Page};
use crate::cache::Timeline;
use crate::engine::Shared;
use crate::error::{ClientError, Result};

/// Most threads caught up per tick of the hole filler, the one shown included.
pub(crate) const THREADS_PER_TICK: usize = 8;
/// How long a thread that failed to catch up waits before the next try; it doubles
/// with each failure, up to [`LAST_RETRY`].
const FIRST_RETRY: Duration = Duration::from_secs(2);
const LAST_RETRY: Duration = Duration::from_secs(5 * 60);

/// The threads to catch up without being opened: the one shown, and those you're in
/// that are behind, in the order they were found. Each tick takes a few
/// ([`THREADS_PER_TICK`]), the shown one first; a thread that fails backs off, and one
/// gone or no longer readable waits for the next connection.
#[derive(Default)]
pub(crate) struct CatchUp {
    shown: Option<(ChannelId, MessageId)>,
    queue: VecDeque<(ChannelId, MessageId)>,
    queued: HashSet<MessageId>,
    failing: HashMap<MessageId, Failing>,
}

struct Failing {
    failures: u32,
    retry_at: Instant,
    /// Gone or forbidden: not retried until the next connection.
    stopped: bool,
}

impl CatchUp {
    /// The thread the app shows, if any.
    pub(crate) fn show(&mut self, thread: Option<(ChannelId, MessageId)>) {
        self.shown = thread;
    }

    pub(crate) fn shown(&self) -> Option<(ChannelId, MessageId)> {
        self.shown
    }

    /// Catch `thread` up when its turn comes (it's behind and yours).
    pub(crate) fn want(&mut self, thread: (ChannelId, MessageId)) {
        if self.queued.insert(thread.1) {
            self.queue.push_back(thread);
        }
    }

    /// The threads to catch up at `now`: the one shown first if it's behind
    /// (`shown_behind`), then those queued, skipping any backing off; at most
    /// [`THREADS_PER_TICK`].
    pub(crate) fn next(&self, shown_behind: bool, now: Instant) -> Vec<(ChannelId, MessageId)> {
        let shown = self.shown.filter(|_| shown_behind);
        shown
            .into_iter()
            .chain(self.queue.iter().copied().filter(|t| Some(*t) != shown))
            .filter(|(_, root)| self.ready(*root, now))
            .take(THREADS_PER_TICK)
            .collect()
    }

    fn ready(&self, root: MessageId, now: Instant) -> bool {
        self.failing
            .get(&root)
            .is_none_or(|f| !f.stopped && f.retry_at <= now)
    }

    /// The thread under `root` is caught up (or no longer behind).
    pub(crate) fn caught_up(&mut self, root: MessageId) {
        if self.queued.remove(&root) {
            self.queue.retain(|(_, r)| *r != root);
        }
        self.failing.remove(&root);
    }

    /// Catching the thread under `root` up failed at `now`; `gone` if the server says it
    /// is gone or not yours to read. Returns true the first time, to say so once.
    pub(crate) fn failed(&mut self, root: MessageId, gone: bool, now: Instant) -> bool {
        let f = self.failing.entry(root).or_insert(Failing {
            failures: 0,
            retry_at: now,
            stopped: false,
        });
        f.failures += 1;
        f.stopped |= gone;
        let wait = FIRST_RETRY
            .saturating_mul(1 << (f.failures - 1).min(16))
            .min(LAST_RETRY);
        f.retry_at = now + wait;
        f.failures == 1
    }

    /// A new connection: threads that failed are tried again.
    pub(crate) fn resync(&mut self) {
        self.failing.clear();
    }
}

/// When a connection starts: queue the threads behind that you're in.
pub(crate) fn on_connect(sh: &Shared) {
    let behind = sh.cache.threads_behind(sh.user.id).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "reading the threads behind failed");
        Vec::new()
    });
    let mut due = sh.lock_catch_up();
    due.resync();
    for thread in behind {
        due.want(thread);
    }
}

/// A summary arrived: if it's ahead of the cache and the thread is yours, queue it.
pub(crate) fn summary_arrived(sh: &Shared, channel: ChannelId, root: MessageId) {
    match sh.cache.behind_and_yours(root, sh.user.id) {
        Ok(true) => sh.lock_catch_up().want((channel, root)),
        Ok(false) => {}
        Err(e) => tracing::warn!(error = %e, "reading a thread's cursor failed"),
    }
}

/// One tick's worth of catching threads up (see [`CatchUp`]).
pub(crate) async fn catch_up_due(sh: &Shared) {
    let shown = sh.lock_catch_up().shown();
    let shown_behind = shown.is_some_and(|(_, root)| behind(sh, root));
    let batch = sh.lock_catch_up().next(shown_behind, Instant::now());
    for (channel, root) in batch {
        let result = catch_up(sh, channel, root).await;
        let mut due = sh.lock_catch_up();
        match result {
            // A hole the server can't fill (its replies are gone) waits, as a failure.
            Ok(_) if behind(sh, root) => {
                due.failed(root, false, Instant::now());
            }
            Ok(_) => due.caught_up(root),
            Err(e) => {
                let gone = matches!(e, ClientError::NotFound | ClientError::Forbidden);
                if due.failed(root, gone, Instant::now()) {
                    tracing::warn!(error = %e, %root, "catching a thread up failed");
                } else {
                    tracing::debug!(error = %e, %root, "catching a thread up failed again");
                }
            }
        }
    }
}

fn behind(sh: &Shared, root: MessageId) -> bool {
    sh.cache.thread_hole(root).is_ok_and(|hole| hole.is_some())
}

/// Fetch what the cache lacks of the thread under `root` (a message in `channel`), and
/// anything newer than its summary says: the replies after those held without gaps, a
/// page at a time, or, with none held or more than a page missing, the newest page
/// (older replies then load on scrolling up). Returns how many replies arrived.
pub(crate) async fn catch_up(sh: &Shared, channel: ChannelId, root: MessageId) -> Result<usize> {
    let from = match sh.cache.thread_cursor(root)? {
        Some((held, last))
            if held.get() > 0 && last.get() - held.get() <= i64::from(PAGE_LIMIT) =>
        {
            held
        }
        _ => {
            let page = sh.api.thread_page(channel, root, Page::Latest).await?;
            let n = page.messages.len();
            let timeline = Timeline::Thread { channel, root };
            let delta = sh
                .cache
                .adopt_latest_page(timeline, with_root(page))
                .await?;
            sh.applied(&delta);
            return Ok(n);
        }
    };
    let mut after = from;
    let mut arrived = 0;
    loop {
        let page = sh
            .api
            .thread_page(channel, root, Page::After(after))
            .await?;
        let more = page.has_more;
        let newest = page.messages.iter().filter_map(|m| m.thread_seq).max();
        arrived += page.messages.len();
        let delta = sh.cache.apply_messages(with_root(page)).await?;
        sh.applied(&delta);
        match newest {
            Some(newest) if more => after = newest,
            _ => return Ok(arrived),
        }
    }
}

/// Fetch the page of replies before the newest run held in the thread under `root`.
/// Returns how many arrived (0 once the thread's start is held).
pub(crate) async fn load_older(sh: &Shared, channel: ChannelId, root: MessageId) -> Result<usize> {
    let Some(before) = sh.cache.thread_older_cursor(root)? else {
        return Ok(0);
    };
    let page = sh
        .api
        .thread_page(channel, root, Page::Before(before))
        .await?;
    let n = page.messages.len();
    let delta = sh.cache.apply_messages(with_root(page)).await?;
    sh.applied(&delta);
    Ok(n)
}

/// Fetch the page of replies after `end` in the thread under `root`.
pub(crate) async fn load_after(
    sh: &Shared,
    channel: ChannelId,
    root: MessageId,
    end: Seq,
) -> Result<()> {
    let page = sh.api.thread_page(channel, root, Page::After(end)).await?;
    let delta = sh.cache.apply_messages(with_root(page)).await?;
    sh.applied(&delta);
    Ok(())
}

/// A page's replies, and its root last: the root carries the thread's summary.
fn with_root(page: ThreadPageResponse) -> Vec<MessageDto> {
    let mut messages = page.messages;
    messages.push(page.root);
    messages
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn thread() -> (ChannelId, MessageId) {
        (ChannelId::new(), MessageId::new())
    }

    #[test]
    fn the_shown_thread_goes_first_and_a_tick_stays_within_the_cap() {
        let mut due = CatchUp::default();
        let behind: Vec<_> = (0..200).map(|_| thread()).collect();
        for t in &behind {
            due.want(*t);
        }
        let shown = thread();
        due.show(Some(shown));
        let now = Instant::now();

        let batch = due.next(true, now);
        assert_eq!(batch.len(), THREADS_PER_TICK);
        assert_eq!(batch[0], shown, "the thread on screen first");
        assert_eq!(batch[1..], behind[..THREADS_PER_TICK - 1], "then in order");

        // Caught up, they leave the queue; the rest follow, a tick's worth at a time.
        for t in &batch {
            due.caught_up(t.1);
        }
        let next = due.next(false, now);
        assert_eq!(next, behind[THREADS_PER_TICK - 1..2 * THREADS_PER_TICK - 1]);
    }

    #[test]
    fn a_thread_wanted_twice_is_caught_up_once() {
        let mut due = CatchUp::default();
        let t = thread();
        due.want(t);
        due.want(t);
        due.show(Some(t));
        assert_eq!(due.next(true, Instant::now()), [t]);
    }

    #[test]
    fn a_failing_thread_backs_off_exponentially_up_to_a_cap() {
        let mut due = CatchUp::default();
        let t = thread();
        due.want(t);
        let mut now = Instant::now();
        assert!(
            due.failed(t.1, false, now),
            "the first failure is worth a warning"
        );
        let mut wait = FIRST_RETRY;
        for _ in 0..12 {
            assert!(
                due.next(false, now + wait - Duration::from_millis(1))
                    .is_empty()
            );
            now += wait;
            assert_eq!(due.next(false, now), [t], "due again after {wait:?}");
            assert!(!due.failed(t.1, false, now), "warned once");
            wait = (wait * 2).min(LAST_RETRY);
        }
        assert_eq!(wait, LAST_RETRY, "it stops growing");
        // Catching it up forgets the failures.
        due.caught_up(t.1);
        due.want(t);
        assert_eq!(due.next(false, now), [t]);
    }

    #[test]
    fn a_thread_gone_or_forbidden_waits_for_the_next_connection() {
        let mut due = CatchUp::default();
        let (gone, shown) = (thread(), thread());
        due.want(gone);
        due.show(Some(shown));
        let now = Instant::now();
        due.failed(gone.1, true, now);
        due.failed(shown.1, true, now);
        let later = now + 10 * LAST_RETRY;
        assert!(due.next(true, later).is_empty(), "not retried");
        due.resync();
        assert_eq!(due.next(true, later), [shown, gone]);
    }
}
