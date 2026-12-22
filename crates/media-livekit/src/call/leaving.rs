//! Leaving a call's room, whatever state its tracks are in.

use livekit::prelude::Room;

use crate::taking_out::take_out;

/// Take what you send out of `room`, one track at a time, then close it.
///
/// Closing does both, but only once, and a track whose sender is gone already makes the SDK
/// (0.13) panic there. That ended the task that runs your calls, with the room still open
/// and no way to close it again. Here such a track is out of the room before it's closed.
pub(super) async fn leave(room: &Room) {
    let me = room.local_participant();
    for sid in me.track_publications().keys() {
        take_out(&me, sid).await;
    }
    if let Err(e) = room.close().await {
        tracing::debug!(error = %e, "closing the call's room");
    }
}
