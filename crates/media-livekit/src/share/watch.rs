//! Others' shares, received only while watched (M2b decision 1: watching is on demand,
//! to save bandwidth and CPU for people who aren't looking).
//!
//! LiveKit can only stop subscribing to everything at once (`auto_subscribe`), so the
//! room subscribes to nothing by itself and this does it instead: everyone's voice as it
//! is published, as before, and a screen share once it is watched (its sound too, which
//! [`super::sound`] sees to). Nothing else: a track that isn't one of these, or isn't
//! what it says it is ([`as_it_says`]), is never asked for.
//!
//! Unwatched, a share stays subscribed but paused: the media server sends none of it,
//! and watching it again resumes it (with a keyframe) instead of subscribing anew.
//! Unsubscribing and subscribing again is what this avoids: the SDK drops the track as
//! soon as it unsubscribes, and if the media server gets both requests before it acts on
//! the first, it stays subscribed and never sends the track again, so the share never
//! comes back. The subscription ends with the share, or the call.
//!
//! Frames reach client-core as they are decoded. On macOS the decoder (VideoToolbox)
//! hands IOSurface-backed NV12 `CVPixelBuffer`s, the format GPUI's `surface` draws, and
//! they are passed on as they are ([`PixelBuffer`]), without a copy. Anything else is
//! the decoder's I420, converted to BGRA here, on the reader's task: the UI thread only
//! wraps the bytes. (A frame replaced before it is drawn was converted for nothing; a
//! share is converted only while watched.)
//!
//! How big a camera's pictures are, and how many come, is up to who sends them, and
//! nothing says they use this app. So one is scaled down to about the size it's drawn at
//! before it's converted, and no more are handed on than a camera sends ([`Drawn`]).
//!
//! On a lossy network a lost packet freezes the picture until the next keyframe, so a
//! watched share that loses packets gets repair packets (FlexFEC, [`REPAIRS`]) that
//! rebuild lost packets without asking again ([`super::repairs`]), and a picture that
//! stalls anyway asks for a keyframe within about a second ([`super::stall`]). See
//! docs/research/share-loss.md.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use futures_util::StreamExt as _;
use livekit::options::{FecProtection, FecProtectionLevel, VideoPreset};
use livekit::prelude::*;
use livekit::track::VideoQuality;
use livekit::webrtc::prelude::{BoxVideoFrame, I420Buffer, VideoBuffer, VideoFormatType};
use livekit::webrtc::stats::RtcStats;
use livekit::webrtc::video_stream::native::NativeVideoStream;
use tokio::task::JoinHandle;
use yapp_client_core::call::{Picture, ShareFrame, ShareFrames};
use yapp_protocol::share::ShareSlot;

use super::open_shares::OpenShares;
use super::repairs::Repairs;
use super::slot_of;
use super::stall::{self, Ask, Stall, Totals};
use crate::asides::is_aside;
use crate::camera::LAYERS;
use crate::capture::preview::next_due;
use crate::capture::{FrameSize, fit_within};
use crate::even::is_voice;
use crate::receiving;

/// The repair packets asked of the media server with a watched share while it loses
/// packets: a quarter of its packets at least, more when loss is high. Only that
/// watcher's own downlink carries them; the server sends them only if it has downstream
/// FlexFEC on (`rtc.flexfec.downstream_enabled`).
const REPAIRS: FecProtection = FecProtection::minimum(FecProtectionLevel::Medium);

/// How long a stalled share's subscription is paused before it resumes: resuming makes
/// the media server ask the sharer for a keyframe.
const PAUSE: std::time::Duration = std::time::Duration::from_millis(100);

/// The video watched in one call, by who sends it and from which source.
#[derive(Default)]
pub(crate) struct Watchers {
    watched: Mutex<HashMap<Key, Watch>>,
    /// Which of someone's shares that is.
    opened: OpenShares,
}

/// What is watched: someone's video of one source (their share, or their camera), so a
/// camera and a share from the same person are watched, and read, apart.
type Key = (String, Slot);

/// The sources whose video is received only while watched (LiveKit's `TrackSource` has
/// no `Hash`, so it is mapped to this to be a key).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    Share(ShareSlot),
    Camera,
}

impl Slot {
    fn of(source: TrackSource) -> Option<Slot> {
        match source {
            TrackSource::Camera => Some(Slot::Camera),
            source => slot_of(source).map(Slot::Share),
        }
    }
}

/// `identity`'s key for `source`, if its video is watchable.
fn key(identity: &str, source: TrackSource) -> Option<Key> {
    Slot::of(source).map(|slot| (identity.to_owned(), slot))
}

struct Watch {
    frames: ShareFrames,
    /// How it's drawn; `None`: as sent (a share, which has one layer).
    drawn: Option<Drawn>,
    /// Hands the share's frames on while it is received.
    reader: Option<Reader>,
}

impl Watch {
    /// The size it's drawn at, for one sent in layers.
    fn size(&self) -> Option<TrackDimension> {
        self.drawn.as_ref().map(Drawn::size)
    }
}

/// A watched share's reader ([`read`]), stopped when dropped.
struct Reader {
    task: JoinHandle<()>,
    /// Cleared once the share is unwatched: a keyframe ask then leaves it paused.
    watched: Arc<AtomicBool>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Watchers {
    pub(crate) fn new(opened: OpenShares) -> Self {
        Watchers {
            opened,
            ..Watchers::default()
        }
    }

    /// Receive `identity`'s video from `source`, now if they send it and whenever they
    /// do next: resumed if it was watched before, subscribed to if not. A share only as long
    /// as it's the same one ([`OpenShares`]).
    /// `size`: the size it's drawn at, for a simulcast track (a camera); `None` for one
    /// sent in one layer.
    pub(crate) fn watch(
        &self,
        room: &Room,
        identity: &str,
        source: TrackSource,
        size: Option<TrackDimension>,
        frames: ShareFrames,
    ) {
        let mut watched = self.lock();
        let mut watch = Watch {
            frames,
            drawn: size.map(Drawn::new),
            reader: None,
        };
        if let Some(slot) = slot_of(source) {
            self.opened.open(identity, slot);
        }
        for share in tracks_of(room, identity, source) {
            if !self.opened.lets_in(&share, identity) {
                continue;
            }
            match share.track() {
                Some(RemoteTrack::Video(video)) => {
                    watch.reader = Some(read(&video, &share, &watch));
                }
                _ => ask(&share, size),
            }
        }
        if let Some(key) = key(identity, source) {
            watched.insert(key, watch);
        }
    }

    /// Stop receiving `identity`'s video from `source`: paused, still subscribed (see
    /// the top).
    pub(crate) fn unwatch(&self, room: &Room, identity: &str, source: TrackSource) {
        let watch = key(identity, source).and_then(|key| self.lock().remove(&key));
        if let Some(reader) = watch.as_ref().and_then(|w| w.reader.as_ref()) {
            reader.watched.store(false, Ordering::SeqCst);
        }
        drop(watch);
        if let Some(slot) = slot_of(source) {
            self.opened.close(identity, slot);
        }
        for share in tracks_of(room, identity, source) {
            receiving::set(&share, false);
        }
    }

    /// `identity`'s video from `source`, watched, is drawn at `size` now: the media
    /// server switches to the layer that fits.
    pub(crate) fn resize(
        &self,
        room: &Room,
        identity: &str,
        source: TrackSource,
        size: TrackDimension,
    ) {
        let Some(key) = key(identity, source) else {
            return;
        };
        let mut watched = self.lock();
        let Some(watch) = watched.get_mut(&key) else {
            return;
        };
        if let Some(drawn) = &watch.drawn {
            drawn.resize(size);
        }
        for track in tracks_of(room, identity, source) {
            if track.is_subscribed() {
                track.update_video_dimensions(size);
            } else {
                say_layer(&track, size);
            }
        }
    }

    /// Whether `identity`'s video from `source` is watched.
    pub(crate) fn watches(&self, identity: &str, source: TrackSource) -> bool {
        key(identity, source).is_some_and(|key| self.lock().contains_key(&key))
    }

    /// Someone published a track: a voice is always heard, video received only when
    /// watched.
    pub(crate) fn published(&self, publication: &RemoteTrackPublication, by: &RemoteParticipant) {
        let (kind, source) = (publication.kind(), publication.source());
        if always_heard(publication) {
            return publication.set_subscribed(true);
        }
        let Some(key) = key(by.identity().as_str(), source) else {
            return;
        };
        if let Some(watch) = self.lock().get(&key)
            && as_it_says(kind, source)
            && self.opened.lets_in(publication, by.identity().as_str())
        {
            ask(publication, watch.size());
        }
    }

    /// Asks again for every track in `room` that was asked for and hasn't come.
    ///
    /// For after a reconnect: the SDK (0.13) tells of the tracks of a connection made anew
    /// before it sends over it, so what's asked for as they're published goes to the old
    /// one, and is lost.
    pub(crate) fn ask_again(&self, room: &Room) {
        for person in room.remote_participants().values() {
            for publication in person.track_publications().values() {
                if publication.is_desired() && !publication.is_subscribed() {
                    let key = key(person.identity().as_str(), publication.source());
                    let size = key.and_then(|key| self.lock().get(&key)?.size());
                    ask(publication, size);
                }
            }
        }
    }

    /// A track arrived: watched video's frames go to whoever watches it.
    pub(crate) fn subscribed(
        &self,
        track: &RemoteTrack,
        publication: &RemoteTrackPublication,
        by: &RemoteParticipant,
    ) {
        let (RemoteTrack::Video(video), Some(key)) =
            (track, key(by.identity().as_str(), publication.source()))
        else {
            return;
        };
        let mut watched = self.lock();
        match watched.get_mut(&key) {
            // A track that replaces one being read drops (stops) the old reader.
            Some(watch) if self.opened.lets_in(publication, by.identity().as_str()) => {
                watch.reader = Some(read(video, publication, watch));
            }
            // Unwatched while it was on its way, or the next one is watched by now.
            _ => receiving::set(publication, false),
        }
    }

    /// Watched video stopped arriving (unpublished, or unsubscribed).
    pub(crate) fn unsubscribed(
        &self,
        publication: &RemoteTrackPublication,
        by: &RemoteParticipant,
    ) {
        let Some(key) = key(by.identity().as_str(), publication.source()) else {
            return;
        };
        // Word of the last share may come when the next is open.
        if let Some(watch) = self.lock().get_mut(&key)
            && !self.opened.is_another(publication, by.identity().as_str())
        {
            watch.reader = None;
        }
    }

    /// The call is over.
    pub(crate) fn clear(&self) {
        self.lock().clear();
        self.opened.clear();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Key, Watch>> {
        self.watched.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Whether a track of `kind` is what its `source` says: sound from a microphone or of a
/// share, a picture from a camera or of a share. A picture without a source is a second share
/// ([`source_of`](super::source_of)). Both are up to whoever sends it.
pub(super) fn as_it_says(kind: TrackKind, source: TrackSource) -> bool {
    match source {
        TrackSource::Microphone | TrackSource::ScreenshareAudio => kind == TrackKind::Audio,
        TrackSource::Camera | TrackSource::Screenshare | TrackSource::Unknown => {
            kind == TrackKind::Video
        }
    }
}

/// Whether `publication` is one you hear without asking: a voice, unless it's meant for a
/// few ([`crate::asides`]).
pub(crate) fn always_heard(publication: &RemoteTrackPublication) -> bool {
    is_a_voice(publication) && !is_aside(publication)
}

/// Whether `publication` is someone's voice, whoever it's for.
pub(crate) fn is_a_voice(publication: &RemoteTrackPublication) -> bool {
    let source = publication.source();
    is_voice(source) && as_it_says(publication.kind(), source)
}

/// Hear everyone in `room` now (the room subscribes to nothing by itself).
pub(crate) fn hear_everyone(room: &Room) {
    for person in room.remote_participants().values() {
        for publication in person.track_publications().values() {
            if always_heard(publication) {
                publication.set_subscribed(true);
            }
        }
    }
}

/// Subscribe to `publication`, to be drawn at `size`; `None`: as sent.
pub(crate) fn ask(publication: &RemoteTrackPublication, size: Option<TrackDimension>) {
    if let Some(size) = size {
        say_layer(publication, size);
    }
    publication.set_subscribed(true);
}

/// Tell the media server which of `publication`'s layers fits `size`, before the track is
/// here: the SDK (0.13) says a size only after that ([`receive`]). LiveKit keeps this for the
/// subscription. It may still begin with a larger layer, if a key frame of that one comes
/// first, and goes on to this one.
fn say_layer(publication: &RemoteTrackPublication, size: TrackDimension) {
    if publication.simulcasted() {
        publication.set_video_quality(layer_for(size));
    }
}

/// The smallest of a camera's layers that fills `size`.
fn layer_for(TrackDimension(width, height): TrackDimension) -> VideoQuality {
    let fills = |layer: &VideoPreset| layer.width.min(layer.height) >= width.min(height);
    match LAYERS.iter().position(fills) {
        Some(0) => VideoQuality::Low,
        Some(1) => VideoQuality::Medium,
        _ => VideoQuality::High,
    }
}

/// `identity`'s tracks from `source` in `room`, if they are what that says.
pub(crate) fn tracks_of(
    room: &Room,
    identity: &str,
    source: TrackSource,
) -> Vec<RemoteTrackPublication> {
    room.remote_participants()
        .values()
        .filter(|p| p.identity().as_str() == identity)
        .flat_map(|p| p.track_publications().into_values())
        .filter(|p| p.source() == source && as_it_says(p.kind(), source))
        .collect()
}

/// Hand each decoded frame of `track` to `frames`, until the track ends; ask for repairs
/// while it loses packets, and for a keyframe when its picture stalls. The stream keeps
/// only the newest frame while this is busy, so a slow reader drops frames instead of
/// falling behind.
fn read(track: &RemoteVideoTrack, publication: &RemoteTrackPublication, watch: &Watch) -> Reader {
    let (frames, drawn) = (watch.frames.clone(), watch.drawn.clone());
    let mut stream = NativeVideoStream::new(track.rtc_track());
    let (track, publication) = (track.clone(), publication.clone());
    let watched = Arc::new(AtomicBool::new(true));
    let still_watched = watched.clone();
    let task = yapp_client_core::spawning::spawn(async move {
        let mut next = None;
        let mut stall = Stall::default();
        // No repairs to start with (a setting kept from an earlier subscription
        // included), and received: unwatched before, or a pause an earlier reader left,
        // it is paused on the media server.
        let mut repairs = Repairs::default();
        repair(&publication, false, drawn.as_ref());
        receive(&publication, drawn.as_ref().map(Drawn::size));
        let mut check = tokio::time::interval(stall::CHECK_EVERY);
        check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                frame = stream.next() => match frame {
                    Some(frame) => {
                        let picture = match &drawn {
                            Some(drawn) => drawn.picture(&frame, &mut next, Instant::now()),
                            None => Some(share_frame(&frame, None)),
                        };
                        if let Some(picture) = picture {
                            frames.send(picture);
                        }
                    }
                    None => return,
                },
                _ = check.tick() => {
                    let Some(totals) = totals(&track).await else { continue };
                    let now = std::time::Instant::now();
                    let ask = stall.check(now, totals);
                    let mut change =
                        repairs.check(now, totals.packets_received, totals.packets_lost);
                    // They cost more of the line, and with nothing lost they repair nothing.
                    if ask == Some(Ask::Missing) {
                        change = repairs.stalled().or(change);
                    }
                    if let Some(on) = change {
                        tracing::debug!(on, "repairs for a watched share");
                        repair(&publication, on, drawn.as_ref());
                    }
                    if let Some(why) = ask {
                        tracing::debug!(?why, "a watched share stalled: asking for a keyframe");
                        frames.stopped();
                        ask_keyframe(&publication, &still_watched, drawn.as_ref()).await;
                    }
                }
            }
        }
    });
    Reader { task, watched }
}

/// `track`'s totals as received, if its stats have them.
async fn totals(track: &RemoteVideoTrack) -> Option<Totals> {
    let stats = track.get_stats().await.ok()?;
    stats.iter().find_map(|s| match s {
        RtcStats::InboundRtp(seen) if seen.stream.kind == "video" => Some(Totals {
            frames_decoded: u64::from(seen.inbound.frames_decoded),
            bytes_received: seen.inbound.bytes_received,
            packets_received: seen.received.packets_received,
            packets_lost: seen.received.packets_lost,
        }),
        _ => None,
    })
}

/// Ask for repairs with `share`, or for none, `drawn` as it is.
///
/// The SDK sends the size it holds for the track along, and holds the one sent again as soon
/// as the sender changes anything, a mute too. So the size it's drawn at is said first, or a
/// small tile would get the largest layer.
pub(crate) fn repair(share: &RemoteTrackPublication, on: bool, drawn: Option<&Drawn>) {
    if let Some(drawn) = drawn {
        share.update_video_dimensions(drawn.size());
    }
    let fec = if on { REPAIRS } else { FecProtection::DISABLED };
    share.set_fec_protection(fec);
}

/// Pause and resume receiving `share`: the media server then asks its sharer for a
/// keyframe. libwebrtc has no call to ask for one itself, and asks only after a stall of
/// about 3 s. Not resumed if it is no longer `watched` meanwhile.
pub(crate) async fn ask_keyframe(
    share: &RemoteTrackPublication,
    watched: &AtomicBool,
    drawn: Option<&Drawn>,
) {
    let _paused = Paused::new(share, watched, drawn);
    tokio::time::sleep(PAUSE).await;
}

/// Receive `share`, and tell the media server so even if nothing changes here.
/// `set_enabled` tells it only when the track it has now changes: a track that replaced
/// a paused one (resubscribed, or reconnected) is enabled already, while the server may
/// still hold the pause. Restating the size sends the whole setting, enabled included;
/// the server keeps the repairs as they were. A camera's size is the one it's drawn at,
/// so the media server sends the layer that fits.
fn receive(share: &RemoteTrackPublication, size: Option<TrackDimension>) {
    receiving::set(share, true);
    share.update_video_dimensions(size.unwrap_or_else(|| share.dimension()));
}

/// A share's subscription paused: it resumes when this is dropped, also if the reader is
/// stopped meanwhile (the track replaced: the new track's reader resumes it too, see
/// [`receive`]), unless the share is no longer watched: then it stays paused.
struct Paused<'a> {
    share: &'a RemoteTrackPublication,
    watched: &'a AtomicBool,
    drawn: Option<&'a Drawn>,
}

impl<'a> Paused<'a> {
    fn new(
        share: &'a RemoteTrackPublication,
        watched: &'a AtomicBool,
        drawn: Option<&'a Drawn>,
    ) -> Self {
        receiving::set(share, false);
        Paused {
            share,
            watched,
            drawn,
        }
    }
}

impl Drop for Paused<'_> {
    fn drop(&mut self) {
        if self.watched.load(Ordering::SeqCst) {
            receive(self.share, self.drawn.map(Drawn::size));
        }
    }
}

/// How a watched camera is drawn; clones are the same one's.
#[derive(Clone)]
pub(crate) struct Drawn(Arc<Mutex<TrackDimension>>);

impl Drawn {
    pub(crate) fn new(size: TrackDimension) -> Self {
        Drawn(Arc::new(Mutex::new(size)))
    }

    /// The size it's drawn at, for the media server to pick a layer by.
    fn size(&self) -> TrackDimension {
        *self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn resize(&self, size: TrackDimension) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = size;
    }

    /// `frame`, decoded `now`, to draw, or nothing if it's too soon after the last: `next`
    /// is when one is due.
    fn picture(
        &self,
        frame: &BoxVideoFrame,
        next: &mut Option<Instant>,
        now: Instant,
    ) -> Option<ShareFrame> {
        if next.is_some_and(|due| now < due) {
            return None;
        }
        *next = Some(next_due(*next, now, crate::camera::FPS));
        Some(share_frame(frame, Some(self.size())))
    }
}

/// The size to scale a picture of `sent` to, to draw it over a tile of `drawn`: just big
/// enough to fill it, and never scaled up. One of an odd shape, which would have to be
/// far bigger than the tile for that, is no more than twice as long as it either way.
fn to_draw(sent: FrameSize, TrackDimension(width, height): TrackDimension) -> FrameSize {
    let fills = |drawn: u32, sent: u32| f64::from(drawn) / f64::from(sent.max(1));
    let scale = (fills(width, sent.width))
        .max(fills(height, sent.height))
        .min(1.0);
    let side = |sent: u32| (f64::from(sent) * scale).round() as u32;
    let filling = FrameSize {
        width: side(sent.width),
        height: side(sent.height),
    };
    fit_within(
        filling,
        FrameSize {
            width: width.saturating_mul(2),
            height: height.saturating_mul(2),
        },
    )
}

/// `frame` as it was decoded, or scaled down to be `drawn` so big. The decoder's own
/// buffer is handed on as it is whatever its size: the GPU scales it.
fn share_frame(frame: &BoxVideoFrame, drawn: Option<TrackDimension>) -> ShareFrame {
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
    let sent = FrameSize { width, height };
    let size = drawn.map_or(sent, |drawn| to_draw(sent, drawn));
    ShareFrame {
        width: size.width,
        height: size.height,
        picture: Picture::Bgra(Arc::new(bgra_at(buffer.as_ref(), size))),
    }
}

/// `buffer`'s pixels as BGRA, scaled to `size` first.
pub(crate) fn bgra_at(buffer: &dyn VideoBuffer, size: FrameSize) -> Vec<u8> {
    // A software decoder's frame is I420 already: `to_i420` takes a reference.
    let mut i420 = buffer.to_i420();
    match (i420.width(), i420.height()) == (size.width, size.height) {
        true => bgra(&i420),
        false => bgra(&i420.scale(size.width as i32, size.height as i32)),
    }
}

/// `buffer`'s pixels as BGRA, rows of `width * 4` bytes, top first.
fn bgra(buffer: &I420Buffer) -> Vec<u8> {
    let (width, height) = (buffer.width(), buffer.height());
    let stride = width * 4;
    let mut bgra = vec![0u8; stride as usize * height as usize];
    // libyuv's "ARGB" is B, G, R, A in memory. (Through the trait object: the method
    // is on a trait the SDK doesn't export.)
    let buffer: &dyn VideoBuffer = buffer;
    buffer.to_argb(
        VideoFormatType::ARGB,
        &mut bgra,
        stride,
        width as i32,
        height as i32,
    );
    bgra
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
        /// A picture of a video, decoded by the system (`crate::videos`).
        pub(crate) fn new(buffer: CFRetained<CVPixelBuffer>) -> PixelBuffer {
            PixelBuffer(buffer)
        }

        /// The decoder's own buffer behind `buffer`, if it has one.
        pub(crate) fn of(buffer: &dyn VideoBuffer) -> Option<PixelBuffer> {
            let raw = buffer.as_native()?.get_cv_pixel_buffer();
            let raw = NonNull::new(raw.cast::<CVPixelBuffer>())?;
            // SAFETY: a live CVPixelBuffer owned by this frame. libwebrtc doesn't add a
            // reference for us, so we take our own for as long as we keep it.
            Some(PixelBuffer(unsafe { CFRetained::retain(raw) }))
        }
    }

    impl PixelBuffer {
        /// The top `rows` rows of its luma (its first plane, Y of NV12), and the bytes
        /// from one row to the next; `None` if it can't be read.
        pub(crate) fn top_luma(&self, rows: usize) -> Option<(Vec<u8>, usize)> {
            use objc2_core_video::{
                CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
                CVPixelBufferGetHeightOfPlane, CVPixelBufferLockBaseAddress,
                CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
            };
            let buffer: &objc2_core_video::CVPixelBuffer = &self.0;
            let read_only = CVPixelBufferLockFlags::ReadOnly;
            // SAFETY: locked for reading as CoreVideo asks, and unlocked below.
            if unsafe { CVPixelBufferLockBaseAddress(buffer, read_only) } != 0 {
                return None;
            }
            let base = CVPixelBufferGetBaseAddressOfPlane(buffer, 0).cast::<u8>();
            let stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, 0);
            let rows = rows.min(CVPixelBufferGetHeightOfPlane(buffer, 0));
            let luma = (!base.is_null()).then(|| {
                // SAFETY: plane 0 holds `stride` bytes for each of its rows, and the
                // buffer stays locked (so mapped) while they are copied.
                unsafe { std::slice::from_raw_parts(base, stride * rows) }.to_vec()
            });
            // SAFETY: the lock taken above.
            unsafe { CVPixelBufferUnlockBaseAddress(buffer, read_only) };
            luma.map(|luma| (luma, stride))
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

#[cfg(test)]
mod tests {
    use livekit::webrtc::prelude::{VideoFrame, VideoRotation};

    use super::*;

    #[test]
    fn a_size_gets_the_smallest_layer_that_fills_it() {
        let layer = |width, height| layer_for(TrackDimension(width, height));
        assert_eq!(layer(56, 32), VideoQuality::Low);
        assert_eq!(layer(320, 180), VideoQuality::Low);
        assert_eq!(layer(321, 181), VideoQuality::Medium);
        assert_eq!(layer(640, 360), VideoQuality::Medium);
        assert_eq!(layer(1280, 720), VideoQuality::High);
        assert_eq!(layer(2560, 1440), VideoQuality::High);
        assert_eq!(layer(180, 320), VideoQuality::Low, "held upright");
    }

    /// A 4x2 decoded frame, all one colour.
    fn decoded(y: u8, u: u8, v: u8) -> BoxVideoFrame {
        let mut buffer = I420Buffer::new(4, 2);
        let (ys, us, vs) = buffer.data_mut();
        ys.fill(y);
        us.fill(u);
        vs.fill(v);
        VideoFrame {
            rotation: VideoRotation::VideoRotation0,
            timestamp_us: 0,
            frame_metadata: None,
            buffer: Box::new(buffer),
        }
    }

    /// macOS gives a share's decoder no new buffers once 16,384 of them are held.
    #[cfg(target_os = "macos")]
    #[test]
    #[allow(unsafe_code)] // Making a CVPixelBuffer, and handing over a reference on it.
    fn a_picture_is_let_go_while_the_thread_that_read_it_lives_on() {
        use std::ptr::NonNull;

        use livekit::webrtc::video_frame::native::NativeBuffer;
        use objc2_core_foundation::CFRetained;
        use objc2_core_video::{
            CVPixelBufferCreate, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
        };

        let mut made = std::ptr::null_mut();
        // SAFETY: `made` is writable, and the size and format are valid.
        let status = unsafe {
            let format = kCVPixelFormatType_420YpCbCr8BiPlanarFullRange;
            CVPixelBufferCreate(None, 64, 64, format, None, NonNull::from(&mut made))
        };
        assert_eq!(status, 0);
        // SAFETY: made above, with the one reference taken here.
        let made = unsafe { CFRetained::from_raw(NonNull::new(made).expect("a buffer")) };

        let held = made.retain_count();
        for _ in 0..1000 {
            let handed = CFRetained::into_raw(made.clone());
            // SAFETY: a valid CVPixelBuffer whose +1 reference we hand over.
            let frame = unsafe { NativeBuffer::from_cv_pixel_buffer(handed.as_ptr().cast()) };
            assert!(PixelBuffer::of(&frame).is_some());
        }
        assert_eq!(made.retain_count(), held, "pictures still held");
    }

    #[test]
    fn a_track_is_what_it_says_only_as_the_right_kind() {
        use TrackSource::{Camera, Microphone, Screenshare, ScreenshareAudio, Unknown};
        let of = |kind| {
            let all = [Microphone, ScreenshareAudio, Camera, Screenshare, Unknown];
            all.map(|source| as_it_says(kind, source))
        };
        assert_eq!(of(TrackKind::Audio), [true, true, false, false, false]);
        // A picture that doesn't say is a second share.
        assert_eq!(of(TrackKind::Video), [false, false, true, true, true]);
    }

    #[test]
    fn a_camera_and_a_share_from_one_person_are_watched_apart() {
        let watchers = Watchers::default();
        let watch = || Watch {
            frames: ShareFrames::new(|_| {}),
            drawn: None,
            reader: None,
        };
        let bob = "bob";
        {
            let mut watched = watchers.lock();
            for source in [TrackSource::Screenshare, TrackSource::Camera] {
                watched.insert(key("ann", source).unwrap(), watch());
            }
        }
        assert!(watchers.watches("ann", TrackSource::Screenshare));
        assert!(watchers.watches("ann", TrackSource::Camera));
        assert!(!watchers.watches(bob, TrackSource::Camera));
        watchers
            .lock()
            .remove(&key("ann", TrackSource::Screenshare).unwrap());
        assert!(!watchers.watches("ann", TrackSource::Screenshare));
        assert!(
            watchers.watches("ann", TrackSource::Camera),
            "the camera stays"
        );
    }

    #[test]
    fn a_decoded_frame_arrives_as_bgra_converted_off_the_ui_thread() {
        // Mid grey, then a full red: Y, U, V in BT.601 limited range.
        let grey = share_frame(&decoded(126, 128, 128), None);
        assert_eq!((grey.width, grey.height), (4, 2));
        let Picture::Bgra(pixels) = &grey.picture else {
            panic!("converted as it arrives, on the reader's task");
        };
        assert_eq!(pixels.len(), 4 * 2 * 4);
        for px in pixels.chunks(4) {
            assert!(px[0].abs_diff(128) <= 2 && px[1] == px[0] && px[2] == px[0]);
            assert_eq!(px[3], 255);
        }
        let Picture::Bgra(red) = share_frame(&decoded(82, 90, 240), None).picture else {
            panic!("bgra");
        };
        assert!(
            red[2] > 240 && red[1] < 10 && red[0] < 10,
            "{:?}",
            &red[..4]
        );
    }

    fn sent(width: u32, height: u32) -> BoxVideoFrame {
        VideoFrame {
            buffer: Box::new(I420Buffer::new(width, height)),
            ..decoded(0, 128, 128)
        }
    }

    #[test]
    fn a_camera_bigger_than_its_drawn_is_scaled_down_before_its_converted() {
        let drawn = Drawn::new(TrackDimension(320, 180));
        let size = |frame: &BoxVideoFrame| {
            let picture = drawn.picture(frame, &mut None, Instant::now()).unwrap();
            if let Picture::Bgra(pixels) = &picture.picture {
                assert_eq!(pixels.len() as u32, picture.width * picture.height * 4);
            }
            (picture.width, picture.height)
        };
        assert_eq!(size(&sent(3840, 2160)), (320, 180));
        assert_eq!(size(&sent(1280, 960)), (320, 240), "fills it, cropped");
        assert_eq!(size(&sent(160, 90)), (160, 90), "never scaled up");
        let (width, height) = size(&sent(4000, 40));
        assert!(
            width <= 640 && height <= 360,
            "an odd shape: {width}x{height}"
        );
        drawn.resize(TrackDimension(1280, 720));
        assert_eq!(size(&sent(3840, 2160)), (1280, 720), "drawn bigger now");
    }

    #[test]
    fn a_camera_sending_more_than_a_camera_does_is_drawn_no_more_often() {
        let drawn = Drawn::new(TrackDimension(64, 36));
        let (start, frame) = (Instant::now(), sent(64, 36));
        let shown = |fps: u32| {
            let mut next = None;
            let at = |i| start + std::time::Duration::from_secs(1) * i / fps;
            (0..fps)
                .filter(|i| drawn.picture(&frame, &mut next, at(*i)).is_some())
                .count()
        };
        assert_eq!(shown(240), 30);
        assert!(shown(30) >= 29, "a camera as it is loses none");
    }
}
