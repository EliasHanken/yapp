//! Sending crash reports (`crash_reports.v1`, beta slice 8): the device's waiting
//! reports go to the server you're signed in to, as the exact bytes the person can see,
//! and only with their consent. The store and its consent live in `yapp-crash`.

use std::sync::atomic::Ordering;

use yapp_crash::store::{Consent, Pending, Store};

use crate::api::{Api, ApiError};
use crate::client::ClientHandle;

/// What became of one report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// Taken: deleted from the device.
    Sent,
    /// Refused for good (`400`, `413`): deleted, since it will never be taken.
    Refused,
    /// Kept for later: no server that takes reports, rate limited, or offline.
    Waiting,
}

impl ClientHandle {
    /// Whether the server takes crash reports (`crash_reports.v1`), as of the last
    /// connection: send only then.
    pub fn server_takes_crash_reports(&self) -> bool {
        self.shared.server_crash_reports.load(Ordering::Relaxed)
    }

    /// Send `pending`, which the person chose to send, and delete it once taken or
    /// refused for good.
    pub async fn send_crash_report(&self, store: &Store, pending: &Pending) -> Delivery {
        if !self.server_takes_crash_reports() {
            return Delivery::Waiting;
        }
        let delivery = match self.shared.api.crash_report(pending.bytes.clone()).await {
            Ok(()) => Delivery::Sent,
            Err(ApiError::Status {
                status: 400 | 413, ..
            }) => Delivery::Refused,
            Err(_) => Delivery::Waiting,
        };
        if delivery != Delivery::Waiting {
            store.remove(pending);
        }
        delivery
    }

    /// With `always` chosen, send every waiting report, oldest first, stopping at the
    /// first that must wait. With `ask` or `never`, nothing is sent.
    pub async fn send_waiting_crash_reports(&self, store: &Store) -> Vec<Delivery> {
        let mut done = Vec::new();
        if store.consent() != Consent::Always || !self.server_takes_crash_reports() {
            return done;
        }
        for pending in store.pending(std::time::SystemTime::now()) {
            let delivery = self.send_crash_report(store, &pending).await;
            done.push(delivery);
            if delivery == Delivery::Waiting {
                break;
            }
        }
        done
    }
}

impl Api {
    /// `POST /v1/crash-reports` with `body` as it is: the bytes the person was shown.
    async fn crash_report(&self, body: Vec<u8>) -> Result<(), ApiError> {
        self.post_json_bytes("/v1/crash-reports", body).await
    }
}
