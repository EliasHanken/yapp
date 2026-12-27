//! What a connection carries changes by an offer and its answer: each voice, share and
//! camera that comes or goes. The SDK makes one offer at a time, and must never come to
//! rest with one still wanted: then nobody who comes later is heard or seen, for good.
//!
//! Skipped unless a LiveKit is running; see tests/calls.rs's header. In a file of its own
//! as it listens to the process's log.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::hint::spin_loop;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use livekit::rtc_engine::{EngineOptions, RtcEngine};
use log::{LevelFilter, Log, Metadata, Record};
use support::{T, livekit};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::share::MediaSource;
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{MediaBackend as _, Pass};

/// Upstream comes to rest within the first few.
const ROUNDS: u64 = 200;

/// Says when the SDK is about to be done with an offer and its answer, and holds it up there
/// for a moment.
struct AboutToRest {
    times: AtomicU64,
    /// In nanoseconds.
    held_up: AtomicU64,
}

static ABOUT_TO_REST: AboutToRest = AboutToRest {
    times: AtomicU64::new(0),
    held_up: AtomicU64::new(0),
};

impl Log for AboutToRest {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target().ends_with("rtc_session")
    }

    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata())
            && record.args().as_str() == Some("negotiation completed")
        {
            let held_up = Duration::from_nanos(self.held_up.load(Ordering::Relaxed));
            let since = Instant::now();
            self.times.fetch_add(1, Ordering::Release);
            while since.elapsed() < held_up {
                spin_loop();
            }
        }
    }

    fn flush(&self) {}
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_offer_wanted_as_the_last_is_done_is_made() {
    let Some(env) = livekit() else { return };
    log::set_logger(&ABOUT_TO_REST).unwrap();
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
    let mut options = EngineOptions {
        single_peer_connection: true,
        ..EngineOptions::default()
    };
    options.signal_options.single_peer_connection = true;
    let (engine, _joined, _events, _) =
        RtcEngine::connect(&pass.url, &pass.token, options, None, &[])
            .await
            .unwrap();
    let session = engine.session();
    // The one of joining, if it isn't done yet.
    tokio::time::sleep(Duration::from_millis(500)).await;

    let times = || ABOUT_TO_REST.times.load(Ordering::Acquire);
    for round in 0..ROUNDS {
        ABOUT_TO_REST
            .held_up
            .store(round % 20 * 250, Ordering::Relaxed);
        let before = times();
        session.publisher_negotiation_needed();
        done(round, || times() > before);
        let before = times();
        session.publisher_negotiation_needed();
        done(round, || times() > before);
        // At rest, so that the next round begins anew.
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    engine
        .close(livekit::DisconnectReason::ClientInitiated)
        .await;
}

/// Meets the moment, so it doesn't sleep.
fn done(round: u64, is_done: impl Fn() -> bool) {
    let since = Instant::now();
    while !is_done() {
        assert!(
            since.elapsed() < T,
            "no offer is made any more, round {round}"
        );
        spin_loop();
    }
}
