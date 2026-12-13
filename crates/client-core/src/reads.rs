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
