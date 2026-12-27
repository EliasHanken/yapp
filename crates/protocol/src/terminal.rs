//! Terminals shared in a call (feature `terminal.v1`,
//! docs/plans/2026-12-22-terminal-sharing.md): who shares one, and who watches it. What is
//! on it never comes here: the sharer's app sends that through the call's media server.
//!
//! - `PUT /v1/voice/terminal`: you share a terminal from the device in the call; the
//!   answer is the share ([`TerminalShareDto`]). Send nothing before it. An error means
//!   that nothing may be sent, whatever was so before: a share that went on is over. Of
//!   requests that cross, the one sent last decides.
//! - `PUT /v1/voice/terminal/shares/{share_id}`: you go on with that share, asked whenever
//!   the app connected to the media server anew. Send nothing until it's answered. It
//!   never begins a share: `not_found` if that one is over. An error ends it, as above.
//! - `DELETE /v1/voice/terminal`: you stopped.
//! - `PUT /v1/voice/terminal/watching` ([`WatchTerminalRequest`]): you watch theirs from the
//!   device in the call.
//!   Sent again it asks for a fresh screen, at most every [`FRESH_EVERY_S`] seconds, and
//!   less often if you keep asking: `rate_limited` says how long to wait.
//!   `forbidden` if they don't show it to you.
//! - `DELETE /v1/voice/terminal/watching` ([`WatchTerminalRequest`]): you stopped watching
//!   theirs.
//! - `DELETE /v1/voice/terminal/watchers` ([`RemoveWatcherRequest`]): they no longer watch
//!   yours, and can't again until you start a new share. `not_found` for someone who isn't in
//!   the room.
//!
//! The last three came with `terminal.watching.v1`. Before it, and still for the apps that
//! know only them, the person's id stood in the address, which a proxy may log: `PUT` and
//! `DELETE /v1/voice/terminal/{user_id}/watch` and
//! `DELETE /v1/voice/terminal/watchers/{user_id}`, which do the same.
//!
//! The sharer's app addresses each packet to those in the last `terminal.watchers` and to
//! nobody else, and sends nothing while it has no connection to the server. Both the
//! sharer's and a watcher's device need one that speaks this feature: when it goes, so
//! does the share, or their place among the watchers.
//!
//! A viewer's app takes packets only from someone whose voice state says that they share a
//! terminal, and only while it watches it. It clears the screen when the state no longer
//! says so or names another share, on `terminal.unwatched`, and when its own connection to
//! the server is gone, as it couldn't be told then.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{TerminalId, UserId};

/// Terminals shared at once in one call.
pub const MAX_TERMINALS: usize = 4;

/// The least time between two fresh screens for one viewer, in seconds.
pub const FRESH_EVERY_S: u64 = 2;

/// Someone in a call shares a terminal: which share, and since when. Shared again after
/// stopping, it's another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalShareDto {
    pub id: TerminalId,
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
}

/// `PUT` and `DELETE /v1/voice/terminal/watching`: whose terminal you watch, or no longer do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchTerminalRequest {
    pub user_id: UserId,
}

/// `DELETE /v1/voice/terminal/watchers`: who no longer watches yours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveWatcherRequest {
    pub user_id: UserId,
}
