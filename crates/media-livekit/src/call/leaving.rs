//! Leaving a call's room, whatever state its tracks are in.

use std::panic::AssertUnwindSafe;

use futures_util::FutureExt as _;
use livekit::prelude::Room;

/// Take what you send out of `room`, one track at a time, then close it.
///
/// Closing does both, but only once: the SDK (0.13) panics as it unpublishes a track whose
/// sender is gone already, which connections dropping in a row can leave behind. That
/// ended the task that runs your calls, with the room still open and no way to close it
/// again. Here such a track is out of the room before it's closed.
pub(super) async fn leave(room: &Room) {
    let me = room.local_participant();
    for sid in me.track_publications().keys() {
        let out = AssertUnwindSafe(me.unpublish_track(sid)).catch_unwind();
        if out.await.is_err() {
            tracing::debug!("a track's sender was gone before it was taken out of the room");
        }
    }
    if let Err(e) = room.close().await {
        tracing::debug!(error = %e, "closing the call's room");
    }
}
