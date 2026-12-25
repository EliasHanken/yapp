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
        self.expect(&track);
        self.publish_expected(room, track, options).await
    }

    /// From now on `track` is the one to be in the room, once
    /// [`publish_expected`](Self::publish_expected) has put it there.
    pub(crate) fn expect(&self, track: &LocalTrack) {
        self.set(Some(Track {
            id: id_of(track),
            published: false,
        }));
    }

    /// Publish the `track` said to be expected, unless it isn't any more. Can take ten
    /// seconds; called off meanwhile, it's taken out as soon as it's in. Must run to its end.
    pub(crate) async fn publish_expected(
        &self,
        room: &Room,
        track: LocalTrack,
        options: TrackPublishOptions,
    ) -> RoomResult<()> {
        let id = id_of(&track);
        if !self.is_expected(&id) {
            return Ok(());
        }
        let published = room.local_participant().publish_track(track, options).await;
        match published {
            Ok(publication) => {
                self.is_published(&id);
                self.republished(room, &publication).await;
                Ok(())
            }
            Err(e) => {
                // Another may have taken its place.
                self.lock().take_if(|track| track.id == id);
                Err(e)
            }
        }
    }

    /// Take the track out of `room`, now and if it's still on its way in.
    pub(crate) async fn unpublish(&self, room: &Room) {
        // First, so that one coming back after the look below is seen by `republished`.
        self.forget();
        self.tidy(room).await;
    }

    /// No track is to be in the room from now on. One that is goes with
    /// [`tidy`](Self::tidy).
    pub(crate) fn forget(&self) {
        self.set(None);
    }

    /// Take out of `room` what isn't to be in it.
    pub(crate) async fn tidy(&self, room: &Room) {
        let publications = room.local_participant().track_publications();
        for publication in publications.values().filter(|p| p.source() == self.source) {
            let track = publication.track().map(|track| id_of(&track));
            if !track.is_some_and(|track| self.is_expected(&track)) {
                take_out(&room.local_participant(), &publication.sid()).await;
            }
        }
    }

    /// `publication` came into the room, or came back: it's taken out if it isn't to be there.
    pub(crate) async fn republished(&self, room: &Room, publication: &LocalTrackPublication) {
        if publication.source() != self.source {
            return;
        }
        let Some(track) = publication.track().map(|track| id_of(&track)) else {
            return;
        };
        if !self.is_expected(&track) {
            tracing::debug!(source = ?self.source, "came into the room after it was stopped");
            take_out(&room.local_participant(), &publication.sid()).await;
        }
    }

    /// Whether the track should be in `room` and isn't, the SDK having failed to publish it
    /// anew. Asked once a reconnect is over; false while another is going on.
    pub(crate) fn is_lost(&self, room: &Room) -> bool {
        let to_be_there = self.lock().as_ref().is_some_and(|t| t.published);
        to_be_there && !self.is_there(room) && room.connection_state() == ConnectionState::Connected
    }

    /// Whether `room` has one from this source.
    pub(crate) fn is_there(&self, room: &Room) -> bool {
        let publications = room.local_participant().track_publications();
        publications.values().any(|p| p.source() == self.source)
    }

    /// Whether the track is in the room, as far as the SDK said.
    pub(crate) fn is_in(&self) -> bool {
        self.lock().as_ref().is_some_and(|t| t.published)
    }

    /// Whether a track is to be in the room, there already or on its way.
    pub(crate) fn is_wanted(&self) -> bool {
        self.lock().is_some()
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

    fn is_expected(&self, id: &str) -> bool {
        self.lock().as_ref().is_some_and(|track| track.id == id)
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
