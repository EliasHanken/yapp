//! Leaving a call and joining it again at once, as a real LiveKit takes it. What the server
//! does about it is in `apps/server/src/media/livekit.rs`, tested there without one.
//!
//! Skipped unless a LiveKit is running; see tests/calls.rs's header. In a file of its own
//! because it joins many rooms at once, which other tests would feel.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use livekit::prelude::*;
use support::livekit;
use time::OffsetDateTime;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::task::JoinSet;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::share::MediaSource;
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{Credential, MediaBackend as _, Occupant, Pass};

const AT_ONCE: u32 = 8;
/// LiveKit takes up to three to tell someone they're taken out.
const LONG_ENOUGH: Duration = Duration::from_secs(4);

/// Each in a room of their own, leaving at another moment of being taken out for it:
/// sometimes in the very one LiveKit is asked. All get in at their first try, and stay in.
#[tokio::test(flavor = "multi_thread")]
async fn whoever_leaves_and_joins_again_at_once_stays_in() {
    let Some(env) = livekit() else { return };
    let config = LiveKitConfig {
        public_url: env.url,
        api_url: env.api_url,
        api_key: env.key,
        api_secret: ApiSecret::new(env.secret),
    };
    let media = Arc::new(LiveKit::new(config).unwrap());
    let mut all = JoinSet::new();
    for n in 0..AT_ONCE {
        all.spawn(leave_and_join(
            media.clone(),
            Duration::from_micros(100) * n,
        ));
    }
    while let Some(one) = all.join_next().await {
        one.unwrap();
    }
}

/// Someone is taken out `later` than they begin to leave by themselves.
async fn leave_and_join(media: Arc<LiveKit>, later: Duration) {
    let (user, channel) = (UserId::new(), ChannelId::new());
    let who = Occupant::of(user, channel);
    let pass = |not_before| {
        media.admit(&Pass {
            user,
            channel,
            not_before,
            expires_at: not_before + time::Duration::minutes(5),
            sources: vec![MediaSource::Microphone],
        })
    };
    let first = pass(OffsetDateTime::now_utc());
    let (there, _events) = connect(&first, 3).await.expect("in");
    tokio::time::sleep(Duration::from_millis(500)).await;

    let leaves = tokio::spawn(async move { there.close().await });
    tokio::time::sleep(later).await;
    let (removes, back) = tokio::join!(media.evict(&who), async {
        // The seat ended, and there's a new one.
        tokio::time::sleep(Duration::from_millis(5)).await;
        connect(&pass(media.passes_from(&who).await), 0).await
    });
    removes.unwrap();
    let (back, _events) = back.expect("in at the first try");
    leaves.await.unwrap().ok();
    assert!(
        connect(&first, 0).await.is_err(),
        "the pass from before is void"
    );
    tokio::time::sleep(LONG_ENOUGH).await;
    let state = back.connection_state();
    assert_eq!(state, ConnectionState::Connected, "nobody took them out");
    back.close().await.ok();
}

/// Tries again `retries` times: several connecting at once can keep a busy computer from it.
async fn connect(
    pass: &Credential,
    retries: u32,
) -> RoomResult<(Room, UnboundedReceiver<RoomEvent>)> {
    let mut options = RoomOptions::default();
    options.join_retries = retries;
    Room::connect(&pass.url, &pass.token, options).await
}
