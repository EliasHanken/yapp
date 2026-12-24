//! What the media server lets you send into a call's room. It changes while you're in it: a
//! mute for everyone takes away the microphone and the sound of your share.

use livekit::prelude::*;

/// Whether the server lets `me` send `source`, as far as it said.
pub(crate) fn allowed(me: &LocalParticipant, source: TrackSource) -> bool {
    me.permission().is_none_or(|may| {
        let sources = may.can_publish_sources().map(TrackSource::from);
        may_send(source, may.can_publish, sources)
    })
}

/// Whether someone may send `source` who may publish at all, or not, and `sources`; none
/// named: all of them.
pub(crate) fn may_send(
    source: TrackSource,
    can_publish: bool,
    sources: impl Iterator<Item = TrackSource>,
) -> bool {
    let mut sources = sources.peekable();
    can_publish && (sources.peek().is_none() || sources.any(|s| s == source))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_may_speak() {
        use TrackSource::{Camera, Microphone};
        let may =
            |can_publish, sources: &[_]| may_send(Microphone, can_publish, sources.iter().copied());
        assert!(may(true, &[]));
        assert!(may(true, &[Camera, Microphone]));
        assert!(!may(true, &[Camera]), "a camera only");
        assert!(!may(false, &[]));
    }
}
