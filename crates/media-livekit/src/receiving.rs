//! Whether the media server sends us someone's track.

use std::panic::{self, AssertUnwindSafe};

use std::time::Duration;

use livekit::prelude::RemoteTrackPublication;

/// How long someone just silenced is received still. Pausing a track cuts it off where it
/// is, which clicks: by now they've faded out (10 ms, once the next frame is played).
pub(crate) const FADED: Duration = Duration::from_millis(100);

/// How long after a track was paused or resumed the media server is told again
/// ([`say_again`]).
pub(crate) const SETTLED: Duration = Duration::from_millis(500);

/// Receive `publication`, or pause it. Nothing happens if it's gone: its sender may leave,
/// or reconnect, at any moment.
///
/// Every change goes through here, never through `set_enabled` itself: the SDK (0.13)
/// asked whether the track is there and then took it as if it still were, and panicked if it
/// went in between. In the task that follows the room, that ended everything the call hears
/// of. Our copy no longer does (`third_party/README.md`); the catch stays for a copy that's
/// dropped or updated without it.
pub(crate) fn set(publication: &RemoteTrackPublication, on: bool) {
    unless_gone(|| publication.set_enabled(on));
}

/// Tell the media server once more whether to send `publication`.
///
/// The SDK (0.13) sent each change in a task of its own, so of two close together the older
/// could arrive last. Our copy sends them in order (`third_party/README.md`); this stays for a
/// copy that's dropped or updated without it. It says how it stands when it's sent, not what
/// changed.
pub(crate) fn say_again(publication: &RemoteTrackPublication) {
    // The SDK's one message that carries it without a change; a voice has no dimensions.
    unless_gone(|| publication.update_video_dimensions(publication.dimension()));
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
