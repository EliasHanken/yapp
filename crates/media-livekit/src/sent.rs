//! The one track of a kind this call sends beside your microphone (your screen, its sound,
//! or your camera), put into the room and taken out again whatever the media server calls
//! it by then.
//!
//! After a full reconnect the SDK publishes every track anew, under a new id
//! ([`RoomEvent::LocalTrackRepublished`](livekit::prelude::RoomEvent)). So nothing here
//! goes by the id a track was first published under: what is sent is found in the room by
//! its source. While the SDK is at it, a track is out of the room and not in it again yet;
//! one taken down just then comes back afterwards, and is taken down again as it does
//! ([`Sent::republished`]). One the SDK couldn't publish again is told apart once the
//! reconnect is over ([`Sent::is_lost`]), as nothing else says so.

use std::sync::{Arc, Mutex, MutexGuard};

use livekit::options::TrackPublishOptions;
use livekit::prelude::*;

use crate::taking_out::take_out;

/// Your track from one source in one call: at most one at a time. Cheap to clone.
#[derive(Clone)]
pub(crate) struct Sent {
    source: TrackSource,
    track: Arc<Mutex<Option<Track>>>,
}

/// The track that is to be in the room.
struct Track {
    /// Its own id, which stays the same however often it's published.
    id: String,
    /// It was in the room once: from then on it only leaves by itself.
    published: bool,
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
        track: LocalTrack,
        options: TrackPublishOptions,
    ) -> RoomResult<()> {
        let id = id_of(&track);
        self.set(Some(Track {
            id: id.clone(),
            published: false,
        }));
        let published = room.local_participant().publish_track(track, options).await;
        match &published {
            Ok(_) => self.is_published(&id),
            Err(_) => self.set(None),
        }
        published.map(drop)
    }

    /// Take the track out of `room`, now and if it's still on its way in.
    pub(crate) async fn unpublish(&self, room: &Room) {
        // First, so that one coming back after the look below is seen by `republished`.
        self.set(None);
        let publications = room.local_participant().track_publications();
        for publication in publications.values().filter(|p| p.source() == self.source) {
            take_out(&room.local_participant(), &publication.sid()).await;
        }
    }

    /// The SDK published `publication` anew: it's taken out if it isn't to be there.
    pub(crate) async fn republished(&self, room: &Room, publication: &LocalTrackPublication) {
        if publication.source() != self.source {
            return;
        }
        let Some(track) = publication.track().map(|track| id_of(&track)) else {
            return;
        };
        if self.now().is_none_or(|now| now != track) {
            tracing::debug!(source = ?self.source, "came back after it was stopped");
            take_out(&room.local_participant(), &publication.sid()).await;
        }
    }

    /// Whether the track should be in `room` and isn't, the SDK having failed to publish it
    /// anew. Asked once a reconnect is over; false while another is going on.
    pub(crate) fn is_lost(&self, room: &Room) -> bool {
        let to_be_there = self.lock().as_ref().is_some_and(|t| t.published);
        let there = || {
            let publications = room.local_participant().track_publications();
            publications.values().any(|p| p.source() == self.source)
        };
        to_be_there && !there() && room.connection_state() == ConnectionState::Connected
    }

    pub(crate) fn source(&self) -> TrackSource {
        self.source
    }

    fn set(&self, track: Option<Track>) {
        *self.lock() = track;
    }

    /// The track `id` is in the room, unless another took its place meanwhile.
    fn is_published(&self, id: &str) {
        if let Some(track) = self.lock().as_mut().filter(|t| t.id == id) {
            track.published = true;
        }
    }

    fn now(&self) -> Option<String> {
        self.lock().as_ref().map(|t| t.id.clone())
    }

    fn lock(&self) -> MutexGuard<'_, Option<Track>> {
        self.track.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// The track's own id, which stays the same however often it's published.
fn id_of(track: &LocalTrack) -> String {
    match track {
        LocalTrack::Audio(track) => track.rtc_track().id(),
        LocalTrack::Video(track) => track.rtc_track().id(),
    }
}
