//! A connection that takes nothing new any more, through a real LiveKit; skipped unless one
//! is running (tests/calls.rs's header says how).
//!
//! The SDK gets there by a race too rare to wait for. Here the server's answer to one offer
//! gets lost on the way, by a [`Relay`] in between, which comes to the same: what's sent
//! already goes on, as that doesn't pass through here, and nothing new is ever offered.

use std::time::Duration;

use yapp_client_core::call::MicrophoneState;

use super::microphone::{Microphone, On, Turn};
use super::microphone_tests::{Heard, heard_through};
use super::reconnect_tests::{T, Video};
use super::relay::Relay;
use super::*;
use crate::taking_out::take_out;

impl Heard {
    /// The connection takes nothing new any more, and your microphone is out of the room.
    async fn jams_without_the_microphone(&self, relay: &Relay) {
        relay.jam();
        self.the_microphone_goes_and_comes().await;
    }

    /// It's published anew, by an offer after the one that takes it out.
    async fn the_microphone_goes_and_comes(&self) {
        for sid in self.you.sids(TrackSource::Microphone) {
            take_out(&self.you.call.room.local_participant(), &sid).await;
        }
        self.you.call.bring_microphone_back();
    }

    /// What has been said so far.
    fn said(&mut self) -> Vec<CallEvent> {
        std::iter::from_fn(|| self.you.heard.try_recv().ok()).collect()
    }
}

/// A call that has been heard, and what its signalling goes through.
async fn through_a_relay() -> Option<(Heard, Relay)> {
    let relay = Relay::start().await?;
    let heard = heard_through(Some(&relay.url)).await?;
    Some((heard, relay))
}

fn reconnects(said: &[CallEvent]) -> usize {
    let of_it = |said: &&CallEvent| **said == CallEvent::Reconnecting;
    said.iter().filter(of_it).count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_microphone_a_stuck_connection_doesnt_send_is_heard_again() {
    let Some((mut heard, relay)) = through_a_relay().await else {
        return;
    };
    heard.jams_without_the_microphone(&relay).await;
    let (back, jammed) = (
        CallEvent::Microphone(MicrophoneState::InTheCall),
        Instant::now(),
    );
    let mut said = Vec::new();
    while !said.contains(&back) && jammed.elapsed() < T {
        tokio::time::sleep(Duration::from_millis(50)).await;
        said.extend(heard.said());
    }
    let missing = CallEvent::Microphone(MicrophoneState::GettingBack);
    assert!(said.contains(&missing) && said.contains(&back), "{said:?}");
    assert!(heard.comes_through().await);
    said.extend(heard.said());
    assert_eq!(reconnects(&said), 1);
    heard.over().await;
}

/// Nobody misses it while the room isn't to hear you, and a reconnect is a gap in what you
/// hear. Once it is again, `open` says so.
async fn a_stuck_connection_is_left_alone_meanwhile(
    shut: impl Fn(&Microphone),
    open: impl Fn(&Microphone),
) {
    let Some((mut heard, relay)) = through_a_relay().await else {
        return;
    };
    shut(&heard.you.call.microphone);
    heard.jams_without_the_microphone(&relay).await;
    // Longer than it takes to find out, and to try the other way first.
    tokio::time::sleep(Duration::from_secs(9)).await;
    assert_eq!(reconnects(&heard.said()), 0);

    open(&heard.you.call.microphone);
    assert!(heard.comes_through().await);
    assert_eq!(reconnects(&heard.said()), 1);
    heard.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stuck_connection_is_left_alone_while_youre_muted() {
    a_stuck_connection_is_left_alone_meanwhile(|it| it.send(false), |it| it.send(true)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stuck_connection_is_left_alone_while_you_talk_aside() {
    let aside = |it: &Microphone| it.take_turn(Turn::silent(On::Aside));
    a_stuck_connection_is_left_alone_meanwhile(aside, Microphone::room_hears).await;
}

/// A muted track has its line all the same, in a new connection too. If libwebrtc didn't
/// count it, every muted person would be taken for stuck.
#[tokio::test(flavor = "multi_thread")]
async fn a_muted_microphone_that_works_is_left_alone() {
    let Some(mut heard) = heard_through(None).await else {
        return;
    };
    let track = |heard: &Heard| heard.you.call.microphone.track().rtc_track().id();
    let before = track(&heard);
    heard.send(false);
    heard.you.reconnect_in_full().await;
    // Longer than it takes to find one stuck.
    tokio::time::sleep(Duration::from_secs(9)).await;
    assert_eq!(track(&heard), before, "not published anew by us");

    heard.send(true);
    assert!(heard.comes_through().await);
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(track(&heard), before);
    assert_eq!(reconnects(&heard.said()), 1, "only the one asked for here");
    heard.over().await;
}

/// The wait before another full reconnect is long enough for a slow server to answer after
/// all, and then people hear you.
#[tokio::test(flavor = "multi_thread")]
async fn a_line_that_comes_late_calls_the_reconnect_off() {
    let Some((mut heard, relay)) = through_a_relay().await else {
        return;
    };
    heard.you.call.microphone.fresh_starts.made_one();
    relay.hold(true);
    heard.the_microphone_goes_and_comes().await;
    let session = heard.you.call.room.local_participant().sid();
    // It's found stuck after about 5 s, and waits 10 s from then on.
    heard
        .you
        .wait(|you| you.call.microphone.fresh_starts.is_stuck(&session))
        .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    relay.hold(false);
    assert!(heard.comes_through().await);

    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(reconnects(&heard.said()), 0);
    assert!(heard.comes_through().await);
    heard.over().await;
}

/// The queue is the connection's, so everything new in it is stuck.
#[tokio::test(flavor = "multi_thread")]
async fn a_camera_and_a_share_in_a_stuck_connection_come_with_the_new_one() {
    let Some((heard, relay)) = through_a_relay().await else {
        return;
    };
    heard.jams_without_the_microphone(&relay).await;
    for video in [Video::Camera, Video::Share] {
        video.start(&heard.you.call).await;
        assert!(!heard.you.carried(video.name()).await, "stuck: {video:?}");
    }
    for video in [Video::Camera, Video::Share] {
        assert!(
            heard.you.comes_to_carry(video.name(), true).await,
            "{video:?}"
        );
    }
    assert!(heard.comes_through().await);
    heard.over().await;
}
