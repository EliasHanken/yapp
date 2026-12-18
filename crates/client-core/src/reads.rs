//! Sending read marks to the server (M1 slice 6). Marks are applied to the cache at
//! once and sent here in batches; one that fails is sent again after reconnecting, when
//! the directory refresh finds the cache read further than the server.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use yapp_domain::{ChannelId, Seq};

use crate::api::ApiError;
use crate::engine::Shared;

/// How long to gather marks before sending: reading a busy channel moves the mark with
/// every message, and the server only needs the latest.
const BATCH_DELAY: Duration = Duration::from_millis(750);

/// Marks waiting to be sent, newest per channel.
#[derive(Default)]
pub(crate) struct PendingReads(std::sync::Mutex<BTreeMap<ChannelId, Seq>>);

impl PendingReads {
    pub(crate) fn add(&self, channel: ChannelId, seq: Seq) {
        let mut map = self.lock();
        let entry = map.entry(channel).or_insert(seq);
        *entry = (*entry).max(seq);
    }

    /// A Mark unread to `seq`: a read of `channel` still waiting goes no further, so
    /// sent after it, it can't undo it.
    pub(crate) fn no_further_than(&self, channel: ChannelId, seq: Seq) {
        if let Some(waiting) = self.lock().get_mut(&channel) {
            *waiting = (*waiting).min(seq);
        }
    }

    /// Mark unread of `channel` back to `back` by `put` (the server call): a read of it
    /// still waiting goes no further, once the server took it. Call holding
    /// `reads_turn`, so no batch goes out between.
    pub(crate) async fn moved_back<E>(
        &self,
        channel: ChannelId,
        back: Seq,
        put: impl std::future::Future<Output = Result<(), E>>,
    ) -> Result<(), E> {
        put.await?;
        self.no_further_than(channel, back);
        Ok(())
    }

    fn take(&self) -> BTreeMap<ChannelId, Seq> {
        std::mem::take(&mut *self.lock())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<ChannelId, Seq>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub(crate) async fn read_sync_loop(sh: Arc<Shared>) {
    loop {
        tokio::select! {
            () = sh.reads_wake.notified() => {}
            () = sh.cancel.cancelled() => return,
        }
        tokio::select! {
            () = tokio::time::sleep(BATCH_DELAY) => {}
            () = sh.cancel.cancelled() => return,
        }
        // A Mark unread waits for the batch taken here, or this batch for it.
        let _turn = sh.reads_turn.lock().await;
        for (channel, seq) in sh.pending_reads.take() {
            match sh.api.mark_read(channel, seq).await {
                Ok(()) => {}
                // Gone or no longer readable: nothing to tell.
                Err(ApiError::Status { status: 404, .. }) => {}
                // Offline or failing: the next connection's directory refresh resends it.
                Err(e) => tracing::debug!(error = %e, "sending a read mark failed"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_waiting_goes_no_further_than_a_mark_unread_after_it() {
        let (here, there) = (ChannelId::new(), ChannelId::new());
        let seq = |n| Seq::try_from(n).unwrap();
        let pending = PendingReads::default();
        pending.add(here, seq(9));
        pending.add(there, seq(9));
        pending.no_further_than(here, seq(4));
        pending.no_further_than(ChannelId::new(), seq(1));
        let sent = pending.take();
        assert_eq!(sent.get(&here), Some(&seq(4)), "after it: no further");
        assert_eq!(sent.get(&there), Some(&seq(9)), "another channel's stays");
        assert_eq!(sent.len(), 2, "nothing waiting gets no read");
    }

    #[tokio::test]
    async fn a_failed_mark_unread_leaves_the_read_waiting_as_it_was() {
        let here = ChannelId::new();
        let seq = |n| Seq::try_from(n).unwrap();
        let pending = PendingReads::default();
        pending.add(here, seq(9));
        let failed = pending
            .moved_back(here, seq(4), async { Err::<(), _>("offline") })
            .await;
        assert_eq!(failed, Err("offline"));
        assert_eq!(pending.take().get(&here), Some(&seq(9)), "your read stands");

        pending.add(here, seq(9));
        let done = pending
            .moved_back(here, seq(4), async { Ok::<_, ()>(()) })
            .await;
        assert_eq!(done, Ok(()));
        assert_eq!(
            pending.take().get(&here),
            Some(&seq(4)),
            "taken: no further"
        );
    }
}
