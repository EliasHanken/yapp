//! Others' shares, received only while watched (M2b decision 1: watching is on demand,
//! to save bandwidth and CPU for people who aren't looking).
//!
//! LiveKit can only stop subscribing to everything at once (`auto_subscribe`), so the
//! room subscribes to nothing by itself and this does it instead: everyone's audio as it
//! is published, as before, and a screen share only while watched.
//!
//! Frames reach client-core as they are decoded. On macOS the decoder (VideoToolbox)
//! hands IOSurface-backed NV12 `CVPixelBuffer`s, the format GPUI's `surface` draws, and
//! they are passed on as they are ([`PixelBuffer`]), without a copy. Anything else is
//! converted to BGRA here.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures_util::StreamExt as _;
use livekit::prelude::*;
use livekit::webrtc::prelude::{BoxVideoFrame, VideoFormatType};
use livekit::webrtc::video_stream::native::NativeVideoStream;
use tokio::task::JoinHandle;
use yapp_client_core::call::{Picture, ShareFrame, ShareFrames};

/// The shares watched in one call, by their sharer's identity.
#[derive(Default)]
pub(crate) struct Watchers {
    watched: Mutex<HashMap<String, Watch>>,
}

struct Watch {
    frames: ShareFrames,
    /// Hands the share's frames on while it is received.
    reader: Option<JoinHandle<()>>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(reader) = self.reader.take() {
            reader.abort();
        }
    }
}

impl Watchers {
    /// Receive `identity`'s share, now if they share and whenever they do next.
    pub(crate) fn watch(&self, room: &Room, identity: &str, frames: ShareFrames) {
        let watch = Watch {
            frames,
            reader: None,
        };
        self.lock().insert(identity.to_owned(), watch);
        for share in shares_of(room, identity) {
            share.set_subscribed(true);
        }
    }

    /// Stop receiving `identity`'s share.
    pub(crate) fn unwatch(&self, room: &Room, identity: &str) {
        self.lock().remove(identity);
        for share in shares_of(room, identity) {
            share.set_subscribed(false);
        }
    }

    /// Someone published a track: audio is always heard, a share only when watched.
    pub(crate) fn published(&self, publication: &RemoteTrackPublication, by: &RemoteParticipant) {
        if publication.kind() == TrackKind::Audio
            || (publication.source() == TrackSource::Screenshare
                && self.lock().contains_key(by.identity().as_str()))
        {
            publication.set_subscribed(true);
        }
    }

    /// A track arrived: a watched share's frames go to whoever watches it.
    pub(crate) fn subscribed(
        &self,
        track: &RemoteTrack,
        publication: &RemoteTrackPublication,
        by: &RemoteParticipant,
    ) {
        let (RemoteTrack::Video(video), TrackSource::Screenshare) = (track, publication.source())
        else {
            return;
        };
        let mut watched = self.lock();
        match watched.get_mut(by.identity().as_str()) {
            Some(watch) => {
                if let Some(old) = watch.reader.replace(read(video, watch.frames.clone())) {
                    old.abort();
                }
            }
            // Unwatched while it was on its way.
            None => publication.set_subscribed(false),
        }
    }

    /// A share stopped arriving (unpublished, or unsubscribed).
    pub(crate) fn unsubscribed(
        &self,
        publication: &RemoteTrackPublication,
        by: &RemoteParticipant,
    ) {
        if publication.source() != TrackSource::Screenshare {
            return;
        }
        if let Some(watch) = self.lock().get_mut(by.identity().as_str())
            && let Some(reader) = watch.reader.take()
        {
            reader.abort();
        }
    }

    /// The call is over.
    pub(crate) fn clear(&self) {
        self.lock().clear();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Watch>> {
        self.watched.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Hear everyone in `room` now (the room subscribes to nothing by itself).
pub(crate) fn hear_everyone(room: &Room) {
    for person in room.remote_participants().values() {
        for publication in person.track_publications().values() {
            if publication.kind() == TrackKind::Audio {
                publication.set_subscribed(true);
            }
        }
    }
}

/// `identity`'s screen shares in `room`.
fn shares_of(room: &Room, identity: &str) -> Vec<RemoteTrackPublication> {
    room.remote_participants()
        .values()
        .filter(|p| p.identity().as_str() == identity)
        .flat_map(|p| p.track_publications().into_values())
        .filter(|p| p.source() == TrackSource::Screenshare)
        .collect()
}

/// Hand each decoded frame of `track` to `frames`, until the track ends. The stream
/// keeps only the newest frame while this is busy, so a slow reader drops frames
/// instead of falling behind.
fn read(track: &RemoteVideoTrack, frames: ShareFrames) -> JoinHandle<()> {
    let mut stream = NativeVideoStream::new(track.rtc_track());
    tokio::spawn(async move {
        while let Some(frame) = stream.next().await {
            frames.send(share_frame(&frame));
        }
    })
}

fn share_frame(frame: &BoxVideoFrame) -> ShareFrame {
    let buffer = &frame.buffer;
    let (width, height) = (buffer.width(), buffer.height());
    #[cfg(target_os = "macos")]
    if let Some(pixels) = PixelBuffer::of(buffer.as_ref()) {
        return ShareFrame {
            width,
            height,
            picture: Picture::Native(Arc::new(pixels)),
        };
    }
    let stride = width * 4;
    let mut bgra = vec![0u8; stride as usize * height as usize];
    // libyuv's "ARGB" is B, G, R, A in memory.
    buffer.to_argb(
        VideoFormatType::ARGB,
        &mut bgra,
        stride,
        width as i32,
        height as i32,
    );
    ShareFrame {
        width,
        height,
        picture: Picture::Bgra(Arc::from(bgra)),
    }
}

/// A decoded frame as the decoder left it (macOS): an IOSurface-backed NV12
/// `CVPixelBuffer`, the format GPUI's `surface` element draws. Get it with
/// [`pixel_buffer`].
#[cfg(target_os = "macos")]
pub struct PixelBuffer(objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>);

#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // Taking a reference on the decoder's buffer; see each block.
mod pixel {
    use std::ptr::NonNull;

    use livekit::webrtc::prelude::VideoBuffer;
    use objc2_core_foundation::CFRetained;
    use objc2_core_video::CVPixelBuffer;

    use super::PixelBuffer;

    impl PixelBuffer {
        /// The decoder's own buffer behind `buffer`, if it has one.
        pub(super) fn of(buffer: &dyn VideoBuffer) -> Option<PixelBuffer> {
            let raw = buffer.as_native()?.get_cv_pixel_buffer();
            let raw = NonNull::new(raw.cast::<CVPixelBuffer>())?;
            // SAFETY: a live CVPixelBuffer owned by this frame. libwebrtc doesn't add a
            // reference for us, so we take our own for as long as we keep it.
            Some(PixelBuffer(unsafe { CFRetained::retain(raw) }))
        }
    }

    // SAFETY: a CVPixelBuffer is reference counted, retaining and releasing it is
    // thread safe, and nothing here writes to its pixels.
    unsafe impl Send for PixelBuffer {}
    unsafe impl Sync for PixelBuffer {}
}

/// The decoder's `CVPixelBuffer` behind `frame`, for GPUI's `surface` (macOS), if the
/// frame has one.
#[cfg(target_os = "macos")]
pub fn pixel_buffer(
    frame: &ShareFrame,
) -> Option<objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>> {
    match &frame.picture {
        Picture::Native(native) => native.downcast_ref::<PixelBuffer>().map(|p| p.0.clone()),
        Picture::Bgra(_) => None,
    }
}
