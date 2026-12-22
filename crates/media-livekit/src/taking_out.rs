//! Taking a track of yours out of a call's room.

use std::panic::AssertUnwindSafe;

use futures_util::FutureExt as _;
use livekit::prelude::{LocalParticipant, TrackSid};

/// Take the track `me` published as `sid` out of the room; nothing happens if it isn't there.
///
/// Every track goes out through here, never through `unpublish_track` itself: the SDK
/// (0.13) panics if the track's sender is gone already. Connections dropping in a row can
/// leave that behind, with one track in the room twice: taking out the one gives up the
/// sender of both. In a task that runs the call, that ended all the task does. The track is
/// out of the room either way.
pub(crate) async fn take_out(me: &LocalParticipant, sid: &TrackSid) {
    let taken = AssertUnwindSafe(me.unpublish_track(sid)).catch_unwind();
    match taken.await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => tracing::debug!(error = %e, "taking a track out of the room"),
        Err(_) => tracing::debug!("a track's sender was gone before it was taken out"),
    }
}
