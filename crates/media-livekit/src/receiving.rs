//! Whether the media server sends us someone's track.

use std::panic::{self, AssertUnwindSafe};

use livekit::prelude::RemoteTrackPublication;

/// Receive `publication`, or pause it. Nothing happens if it's gone: its sender may leave,
/// or reconnect, at any moment.
///
/// Every change goes through here, never through `set_enabled` itself: the SDK (0.13)
/// asks whether the track is there and then takes it as if it still were, and panics if it
/// went in between. In the task that follows the room, that ended everything the call hears
/// of.
pub(crate) fn set(publication: &RemoteTrackPublication, on: bool) {
    unless_gone(|| publication.set_enabled(on));
}

fn unless_gone(change: impl FnOnce()) {
    if panic::catch_unwind(AssertUnwindSafe(change)).is_err() {
        tracing::debug!("a track went just as it was to be paused or received");
    }
}

#[cfg(test)]
mod tests {
    use super::unless_gone;

    #[test]
    fn a_track_that_goes_meanwhile_ends_nothing() {
        unless_gone(|| panic!("as the SDK does"));
        let mut changed = false;
        unless_gone(|| changed = true);
        assert!(changed);
    }
}
