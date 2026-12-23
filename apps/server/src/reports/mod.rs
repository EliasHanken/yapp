//! Reports (beta slice 5a, docs/plans/2026-12-17-beta-slice5.md): anyone reports a
//! message they can read, or a person they share a workspace with, to that workspace's
//! moderators or to the server's admins. Moderators see the message as it was when
//! reported (its snapshot, kept until 90 days after the report closes) and act on it.
//! How a workspace looks is always for the server's admins, who can take that look away
//! ([`crate::looks`]).
//! A message report is shown only to moderators who can read its channel, or, when none
//! can, to the admins and the owner.
//! The reporter learns nothing more; a report about something you can't read is
//! `NotFound`, so reports can't probe.

mod http;
mod store;

pub use http::{
    counts_on_connect, file_report, instance_reports, resolve_report, tell_role_changed,
    workspace_reports,
};
pub use store::{KEEP_CLOSED, sweep_snapshots};

/// How often expired snapshots are swept.
const SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Sweep expired snapshots now and then every hour, until shutdown.
pub fn spawn_sweeper(state: crate::app::AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(SWEEP_EVERY);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            match sweep_snapshots(&state.pool, time::OffsetDateTime::now_utc()).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(swept = n, "forgot reported messages' snapshots"),
                Err(e) => tracing::warn!(error = %e, "sweeping report snapshots failed"),
            }
        }
    });
}
