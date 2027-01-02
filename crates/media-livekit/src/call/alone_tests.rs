//! Strong's large model rests while nobody else is in the room, and only then.
//! Against a real LiveKit; skipped unless one is running (tests/calls.rs's header says how).

use std::time::Duration;

use yapp_client_core::call::NoiseSuppression;
use yapp_domain::ChannelId;

use super::reconnect_tests::{T, placed_in, turn};
use super::voices_tests::someone;
use super::*;
use crate::noise::Running;
use crate::{Headless, Pace};

/// Waits until `call`'s noise suppression runs as `wanted`.
async fn until(call: &LiveKitCall, wanted: Running, when: &str) {
    let deadline = Instant::now() + T;
    while call.noise.running() != wanted {
        let running = call.noise.running();
        assert!(Instant::now() < deadline, "{when}: {running:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn strongs_large_model_rests_until_somebody_comes_and_again_once_they_left() {
    let _turn = turn().await;
    let channel = ChannelId::new();
    let audio = Headless {
        say: Headless::tone(440.0),
        hear: None,
        pace: Pace::Queued,
    };
    let Some(placed) = placed_in(channel, audio.clone()).await else {
        return;
    };
    placed.call.noise.apply(NoiseSuppression::Strong);
    until(&placed.call, Running::Resting, "nobody else is there").await;

    let ada = someone(&placed.media, channel).await;
    until(&placed.call, Running::Dfn3, "Ada came").await;

    // Who joins a call with people in it never rests.
    let second = placed_in(channel, audio).await.unwrap();
    second.call.noise.apply(NoiseSuppression::Strong);
    until(&second.call, Running::Dfn3, "two are there already").await;
    second.call.room.close().await.ok();

    ada.close().await.ok();
    until(&placed.call, Running::Resting, "everyone left").await;
    placed.call.room.close().await.ok();
}
