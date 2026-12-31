//! A track of yours can be taken out of the room by one thread just as another has published
//! it, as when the right to speak goes at that moment. Whoever published it goes on: for
//! your microphone, that's what would bring it back.
//!
//! Skipped unless a LiveKit is running; see tests/calls.rs's header. In a file of its own
//! as it listens to the process's log.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::{Mutex, mpsc};
use std::thread;

use livekit::options::TrackPublishOptions;
use livekit::prelude::*;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::prelude::{AudioSourceOptions, RtcAudioSource};
use log::{LevelFilter, Log, Metadata, Record};
use support::{T, livekit};
use time::OffsetDateTime;
use tokio::runtime::Handle;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::share::MediaSource;
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{MediaBackend as _, Pass};

type Once = Mutex<Option<Box<dyn FnOnce() + Send>>>;

/// What happens the next time the SDK says that a track is published, or isn't any more: on
/// the thread that says it, which goes on afterwards.
struct Meanwhile {
    published: Once,
    unpublished: Once,
}

static MEANWHILE: Meanwhile = Meanwhile {
    published: Mutex::new(None),
    unpublished: Mutex::new(None),
};

impl Log for Meanwhile {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target() == "livekit::room"
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let said = record.args().to_string();
        let once = if said.starts_with("local track published") {
            &self.published
        } else if said.starts_with("local track unpublished") {
            &self.unpublished
        } else {
            return;
        };
        let happens = once.lock().unwrap().take();
        if let Some(happens) = happens {
            happens();
        }
    }

    fn flush(&self) {}
}

fn next(once: &Once, happens: impl FnOnce() + Send + 'static) {
    *once.lock().unwrap() = Some(Box::new(happens));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whoever_published_it_goes_on() {
    let Some(env) = livekit() else { return };
    log::set_logger(&MEANWHILE).unwrap();
    log::set_max_level(LevelFilter::Debug);
    let config = LiveKitConfig {
        public_url: env.url,
        api_url: env.api_url,
        api_key: env.key,
        api_secret: ApiSecret::new(env.secret),
    };
    let now = OffsetDateTime::now_utc();
    let pass = LiveKit::new(config).unwrap().admit(&Pass {
        user: UserId::new(),
        channel: ChannelId::new(),
        not_before: now,
        expires_at: now + time::Duration::minutes(5),
        sources: vec![MediaSource::Microphone],
    });
    let (room, _events) = Room::connect(&pass.url, &pass.token, RoomOptions::default())
        .await
        .unwrap();
    let me = room.local_participant();

    let taking_out = taking_out(&me);
    next(&MEANWHILE.published, move || {
        thread::spawn(taking_out).join().unwrap();
    });
    let whole = publishes(&me).await;

    // Its sender is gone, and the publication still has the track.
    let taking_out = self::taking_out(&me);
    let (half, is_half) = mpsc::channel();
    let (go_on, goes_on) = mpsc::channel::<()>();
    let (taker, taken) = mpsc::channel();
    next(&MEANWHILE.unpublished, move || {
        half.send(()).unwrap();
        goes_on.recv_timeout(T).unwrap();
    });
    next(&MEANWHILE.published, move || {
        taker.send(thread::spawn(taking_out)).unwrap();
        is_half.recv_timeout(T).unwrap();
    });
    let half = publishes(&me).await;
    go_on.send(()).unwrap();
    taken.recv_timeout(T).unwrap().join().unwrap();

    assert!(whole && half, "taken out: {whole}, halfway out: {half}");
    assert!(me.track_publications().is_empty());
    assert!(publishes(&me).await, "and the next one");
    assert_eq!(me.track_publications().len(), 1);
    room.close().await.unwrap();
}

/// Takes everything of `me` out of the room, from a thread of its own.
fn taking_out(me: &LocalParticipant) -> impl FnOnce() + Send + 'static {
    let (me, runtime) = (me.clone(), Handle::current());
    move || {
        for sid in me.track_publications().keys() {
            runtime.block_on(me.unpublish_track(sid)).unwrap();
        }
    }
}

/// Whether whoever publishes another track of `me` lives on.
async fn publishes(me: &LocalParticipant) -> bool {
    let options = AudioSourceOptions::default();
    let source = RtcAudioSource::Native(NativeAudioSource::new(options, 48_000, 1, 1000));
    let track = LocalAudioTrack::create_audio_track("microphone", source);
    let options = TrackPublishOptions {
        source: TrackSource::Microphone,
        ..TrackPublishOptions::default()
    };
    let me = me.clone();
    let publishing = tokio::spawn(async move {
        let track = LocalTrack::Audio(track);
        me.publish_track(track, options).await.unwrap();
    });
    publishing.await.is_ok()
}
