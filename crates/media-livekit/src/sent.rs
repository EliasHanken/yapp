//! The one video of a kind this call sends (your screen, or your camera), put into the
//! room and taken out again whatever the media server calls it by then.
//!
//! After a full reconnect the SDK publishes every track anew, under a new id
//! ([`RoomEvent::LocalTrackRepublished`](livekit::prelude::RoomEvent)). So nothing here
//! goes by the id a track was first published under: what is sent is found in the room by
//! its source. While the SDK is at it, a track is out of the room and not in it again yet;
//! one taken down just then comes back afterwards, and is taken down again as it does
//! ([`Sent::republished`]).

use std::sync::{Arc, Mutex};

use livekit::options::TrackPublishOptions;
use livekit::prelude::*;

/// Your video from one source in one call: at most one at a time. Cheap to clone.
#[derive(Clone)]
pub(crate) struct Sent {
    source: TrackSource,
    /// The track that is to be in the room, by its own id, which stays the same however
    /// often it's published.
    track: Arc<Mutex<Option<String>>>,
}

impl Sent {
    pub(crate) fn new(source: TrackSource) -> Self {
        Sent {
            source,
            track: Arc::default(),
        }
    }

    /// Publish `track` into `room` as `options` say, whose source is this one's.
    pub(crate) async fn publish(
        &self,
        room: &Room,
        track: LocalVideoTrack,
        options: TrackPublishOptions,
    ) -> RoomResult<()> {
        self.set(Some(track.rtc_track().id()));
        let published = room
            .local_participant()
            .publish_track(LocalTrack::Video(track), options)
            .await;
        if published.is_err() {
            self.set(None);
        }
        published.map(drop)
    }

    /// Take the video out of `room`, now and if it's still on its way in.
    pub(crate) async fn unpublish(&self, room: &Room) {
        // First, so that one coming back after the look below is seen by `republished`.
        self.set(None);
        let publications = room.local_participant().track_publications();
        for publication in publications.values().filter(|p| p.source() == self.source) {
            take_out(room, publication).await;
        }
    }

    /// The SDK published `publication` anew: it's taken out if it isn't to be there.
    pub(crate) async fn republished(&self, room: &Room, publication: &LocalTrackPublication) {
        if publication.source() != self.source {
            return;
        }
        let track = match publication.track() {
            Some(LocalTrack::Video(track)) => track.rtc_track().id(),
            _ => return,
        };
        if self.now().as_ref() != Some(&track) {
            tracing::debug!(source = ?self.source, "came back after it was stopped");
            take_out(room, publication).await;
        }
    }

    fn set(&self, track: Option<String>) {
        *self.track.lock().unwrap_or_else(|p| p.into_inner()) = track;
    }

    fn now(&self) -> Option<String> {
        (self.track.lock())
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

async fn take_out(room: &Room, publication: &LocalTrackPublication) {
    let taken = room
        .local_participant()
        .unpublish_track(&publication.sid())
        .await;
    if let Err(e) = taken {
        tracing::debug!(error = %e, "taking a video out of the room");
    }
}
