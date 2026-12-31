//! The media server is a LiveKit. The kit connects with auto-subscribe off, publishes one track,
//! and looks at nothing else the SDK says: not who is there, and not who talks. There's no option
//! to hear anybody, and the pass wouldn't allow it.

use async_trait::async_trait;
use futures_util::FutureExt as _;
use livekit::DisconnectReason;
use livekit::options::{AudioEncoding, TrackPublishOptions};
use livekit::prelude::*;
use livekit::rtc_engine::ForLog;
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
use livekit::webrtc::native::stereo::InStereo;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use yapp_protocol::bot_voice::{SpeakPass, TRACK_NAME};

use crate::media::{Connected, Line, LineNews, Loss, Media};
use crate::sound::{CHANNELS, FRAME, Frame, RATE};

/// What the app sends a program's sound with, for music too.
const BITRATE: u64 = 128_000;

/// How much the SDK holds before it makes one wait, in ms: more than the kit is ever ahead
/// ([`crate::clock::AHEAD`]). It sends 10 ms each 10 ms from a thread of its own, and silence
/// when it has none.
const QUEUE_MS: u32 = 100;

pub(crate) struct LiveKit;

#[async_trait]
impl Media for LiveKit {
    async fn connect(&self, pass: &SpeakPass) -> Result<Connected, String> {
        let connecting = Room::connect(&pass.url, &pass.token, room_options());
        let (room, events) = connecting.await.map_err(|e| why(&e))?;
        LiveKit::send_in(room, events).await
    }
}

impl LiveKit {
    /// Begins to send into `room`, which is connected.
    async fn send_in(
        room: Room,
        events: mpsc::UnboundedReceiver<RoomEvent>,
    ) -> Result<Connected, String> {
        let me = room.local_participant();
        // Whoever gives up from here on closes it.
        let room = Open(Some(room));
        let source = NativeAudioSource::new(
            AudioSourceOptions::default(),
            RATE,
            CHANNELS as u32,
            QUEUE_MS,
        );
        let to = RtcAudioSource::Native(source.clone());
        let track = LocalAudioTrack::create_audio_track(TRACK_NAME, to);
        let line = Box::new(Sending {
            _in_stereo: track.rtc_track().send_in_stereo(),
            room,
            source,
        });
        let publishing = me.publish_track(LocalTrack::Audio(track), publish_options());
        if let Err(e) = publishing.await {
            line.close().await;
            return Err(why(&e));
        }
        let (tell, news) = mpsc::unbounded_channel();
        // Ends with the room, which ends when it's closed or dropped.
        tokio::spawn(pass_on(events, tell));
        Ok(Connected { line, news })
    }
}

/// A connection that's up. Dropping LiveKit's [`Room`] leaves it up, and coming back by itself:
/// the bot would be in a room it says it left, and nothing could reach it any more. So this
/// closes it, given up halfway or in the middle of closing too.
struct Open(Option<Room>);

impl Open {
    /// Closes it on a task of its own, which nobody can give up. Nothing if it was closed.
    fn close(&mut self) -> Option<JoinHandle<()>> {
        let room = self.0.take()?;
        let Ok(runtime) = Handle::try_current() else {
            tracing::warn!("a connection to the media server was dropped outside of tokio");
            return None;
        };
        Some(runtime.spawn(async move {
            if let Err(e) = room.close().await {
                tracing::debug!(error = %why(&e), "closing the connection to the media server");
            }
        }))
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.close();
    }
}

/// What went wrong, without what the server wrote: that may quote the pass.
fn why(e: &RoomError) -> String {
    match e {
        RoomError::Engine(e) => ForLog(e).to_string(),
        e => e.to_string(),
    }
}

/// Everything on one transport from the start, as the app has it: a slow computer would
/// otherwise list more addresses than LiveKit takes.
fn room_options() -> RoomOptions {
    let mut options = RoomOptions::default();
    options.auto_subscribe = false;
    options.rtc_config.max_bundle = true;
    options
}

/// Sent all the time, as what's quiet in music isn't a pause in speaking, and once, not twice as
/// a voice is.
fn publish_options() -> TrackPublishOptions {
    TrackPublishOptions {
        source: TrackSource::ScreenshareAudio,
        audio_encoding: Some(AudioEncoding {
            max_bitrate: BITRATE,
        }),
        dtx: false,
        red: false,
        ..Default::default()
    }
}

async fn pass_on(
    mut events: mpsc::UnboundedReceiver<RoomEvent>,
    tell: mpsc::UnboundedSender<LineNews>,
) {
    while let Some(event) = events.recv().await {
        // Never written out: one of them holds a new pass.
        let news = match event {
            RoomEvent::Reconnecting => LineNews::Down,
            RoomEvent::Reconnected => LineNews::Up,
            RoomEvent::Disconnected { reason } => LineNews::Lost(match reason {
                DisconnectReason::DuplicateIdentity => Loss::Replaced,
                DisconnectReason::ParticipantRemoved | DisconnectReason::RoomDeleted => {
                    Loss::TakenOut
                }
                _ => Loss::Broken,
            }),
            _ => continue,
        };
        // Nobody listens any more once the bot left.
        let _ = tell.send(news);
    }
}

struct Sending {
    /// While it lives, the sound goes out in stereo.
    _in_stereo: InStereo,
    room: Open,
    source: NativeAudioSource,
}

#[async_trait]
impl Line for Sending {
    fn send(&mut self, frame: &Frame) {
        let frame = AudioFrame {
            data: frame.as_slice().into(),
            sample_rate: RATE,
            num_channels: CHANNELS as u32,
            samples_per_channel: (FRAME / CHANNELS) as u32,
        };
        // It's ready at once unless its thread stood still, and then waiting wouldn't help.
        if let Some(Err(e)) = self.source.capture_frame(&frame).now_or_never() {
            tracing::debug!(error = %e, "10 ms of sound were lost");
        }
    }

    async fn close(mut self: Box<Self>) {
        if let Some(closing) = self.room.close() {
            let _ = closing.await;
        }
    }
}

#[cfg(test)]
mod tests;
