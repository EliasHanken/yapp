//! Fetching the workspace and conversation list. Several fetches can overlap (after
//! connecting, after `directory.changed`, after joining or creating something); each
//! takes a ticket when it starts, and its result is stored only if no fetch that started
//! later has been stored, so an older list can't replace a newer one.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::api::ApiError;
use crate::engine::Shared;
use crate::error::ClientError;

/// Orders overlapping fetches of one list.
#[derive(Default)]
pub(crate) struct FetchOrder {
    started: AtomicU64,
    /// The ticket of the result stored last; held while storing, so stores don't overlap.
    stored: tokio::sync::Mutex<u64>,
}

/// When a fetch started, relative to the others.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ticket(u64);

impl FetchOrder {
    pub(crate) fn start(&self) -> Ticket {
        Ticket(self.started.fetch_add(1, Ordering::Relaxed) + 1)
    }

    /// Run `store` for the fetch `ticket` started, unless one that started later has been
    /// stored. Returns whether it ran.
    pub(crate) async fn store_if_newest<E>(
        &self,
        ticket: Ticket,
        store: impl AsyncFnOnce() -> Result<(), E>,
    ) -> Result<bool, E> {
        let mut stored = self.stored.lock().await;
        if ticket.0 < *stored {
            return Ok(false);
        }
        store().await?;
        *stored = ticket.0;
        Ok(true)
    }
}

/// Why refreshing the list failed.
pub(crate) enum DirectoryError {
    Fetch(ApiError),
    Store(ClientError),
}

impl From<DirectoryError> for ClientError {
    fn from(e: DirectoryError) -> Self {
        match e {
            DirectoryError::Fetch(e) => e.into(),
            DirectoryError::Store(e) => e,
        }
    }
}

impl Shared {
    /// Fetch the workspace and conversation list and store it (unless a fetch that
    /// started later already has been).
    pub(crate) async fn refresh_directory(&self) -> Result<(), DirectoryError> {
        let ticket = self.directory_order.start();
        let dir = self.api.workspaces().await.map_err(DirectoryError::Fetch)?;
        self.directory_order
            .store_if_newest(ticket, async || self.store_directory(dir).await)
            .await
            .map_err(DirectoryError::Store)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_older_fetch_is_not_stored_over_a_newer_one() {
        let order = FetchOrder::default();
        let (older, newer) = (order.start(), order.start());
        let ok = async || Ok::<(), ()>(());
        assert_eq!(order.store_if_newest(newer, ok).await, Ok(true));
        assert_eq!(order.store_if_newest(older, ok).await, Ok(false), "older");
        let newest = order.start();
        assert_eq!(order.store_if_newest(newest, ok).await, Ok(true));
    }
}
