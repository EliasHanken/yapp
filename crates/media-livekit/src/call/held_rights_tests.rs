//! Muted for everyone in the middle of a reconnect that ends on a new connection, which the
//! media server goes by an older pass for: you aren't heard there, and the call ends for a
//! fresh pass to say what holds. Against a real LiveKit; skipped unless one is running
//! (tests/calls.rs's header says how).

use std::time::Duration;

use livekit::SimulateScenario;
use yapp_protocol::share::MediaSource;
use yapp_protocol::share::ShareSlot;
use yapp_server::media::livekit::LiveKit;
use yapp_server::media::{MaySend, MediaBackend as _, Occupant};

use super::microphone_tests::{Heard, heard_through};
use super::reconnect_tests::{Placed, T};
use super::relay::Relay;
use super::share_sound_tests::{self as shares, DRAWN, DRAWN_AT, MUTED, SHARING};
use super::*;
use crate::rights::allowed;

/// Longer than what was sent before takes to arrive and play out.
const ON_ITS_WAY: Duration = Duration::from_millis(700);

/// Longer than a new connection takes to be heard on.
const A_WHILE: Duration = Duration::from_secs(4);

/// From now on `call` may send `sources` alone, and its app knows.
async fn lets_send(media: &LiveKit, call: &LiveKitCall, room: &str, sources: &[MediaSource]) {
    let me = call.room.local_participant();
    let before = me.permission();
    let who = Occupant {
        room: room.to_owned(),
        identity: me.identity().to_string(),
    };
    let may = MaySend {
        sources: sources.to_vec(),
        data: false,
    };
    let there = media.restrict(&who, &may).await.unwrap();
    assert!(there.is_some(), "in the room");
    let told = async {
        while me.permission() == before {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    tokio::time::timeout(T, told).await.expect("told");
}

async fn reconnects(call: &LiveKitCall) {
    let how = SimulateScenario::SignalReconnect;
    call.room.simulate_scenario(how).await.unwrap();
}

/// How the reconnect under way ends.
async fn over(said: &mut mpsc::UnboundedReceiver<CallEvent>) -> CallEvent {
    let over = async {
        while let Some(event) = said.recv().await {
            if matches!(event, CallEvent::Reconnected | CallEvent::Ended(_)) {
                return event;
            }
        }
        panic!("the call fell silent");
    };
    tokio::time::timeout(T, over).await.expect("over")
}

/// `call`, in `room`, loses its connection, is muted for everyone while it picks it up
/// again, and then loses that one too. Returns when it was muted, and how that ended.
async fn muted_between_two_connections(
    (media, room): (&LiveKit, &str),
    call: &LiveKitCall,
    said: &mut mpsc::UnboundedReceiver<CallEvent>,
    relay: &Relay,
    source: TrackSource,
) -> (Instant, CallEvent) {
    while said.try_recv().is_ok() {}
    let me = call.room.local_participant();
    let before = me.sid();
    reconnects(call).await;
    lets_send(media, call, room, &MUTED).await;
    let muted = Instant::now();
    relay.cut();
    let end = over(said).await;
    // What makes it this case, and not a mute that simply holds.
    assert_ne!(me.sid(), before, "on a new connection");
    assert!(allowed(&me, source), "which goes by the older pass");
    tokio::time::sleep(A_WHILE).await;
    (muted, end)
}

const FOR_A_FRESH_PASS: CallEvent = CallEvent::Ended(CallEnd::Lost);

#[tokio::test(flavor = "multi_thread")]
async fn muted_during_a_reconnect_your_microphone_isnt_heard_after_it() {
    let Some(relay) = Relay::start().await else {
        return;
    };
    let Some(mut heard) = heard_through(Some(&relay.url)).await else {
        return;
    };
    let you = &mut heard.you;
    let (server, call) = ((&you.media, you.channel.as_str()), &you.call);
    let source = TrackSource::Microphone;
    let (muted, end) =
        muted_between_two_connections(server, call, &mut you.heard, &relay, source).await;
    let quiet = |heard: &Heard| {
        let last = *heard.last.lock().unwrap();
        last.is_none_or(|at| at < muted + ON_ITS_WAY)
    };
    assert!(quiet(&heard), "heard");
    assert_eq!(end, FOR_A_FRESH_PASS);
    // Whatever is pressed before this call is hung up.
    heard.send(true);
    heard.you.call.bring_microphone_back();
    tokio::time::sleep(A_WHILE).await;
    assert!(quiet(&heard), "opened by a press");
    heard.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn muted_during_a_reconnect_your_shares_sound_isnt_heard_after_it() {
    let Some(relay) = Relay::start().await else {
        return;
    };
    let Some(heard) = shares::Heard::in_a_call(true, false).await else {
        return;
    };
    let (bo, mut said) = shares::shares_through(&heard, &SHARING, Some(&relay.url)).await;
    let who = bo.room.local_participant().identity().to_string();
    heard.you.set_share_volume(&who, ShareVolume::FULL);
    heard
        .you
        .watch(&who, ShareSlot::First, ShareFrames::new(|_| {}));
    heard.shares.comes_to_hear(DRAWN, DRAWN_AT).await;
    let room = heard.channel.to_string();
    let server = (&heard.media, room.as_str());
    let source = TrackSource::ScreenshareAudio;
    let (muted, end) = muted_between_two_connections(server, &bo, &mut said, &relay, source).await;
    let last = heard.shares.last_loud();
    assert!(last.is_none_or(|at| at < muted + ON_ITS_WAY), "heard");
    assert_eq!(end, FOR_A_FRESH_PASS);
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

/// Muted for everyone, until the app has taken your microphone out of the room and has the
/// pass that says so.
async fn muted(you: &Placed) {
    lets_send(&you.media, &you.call, &you.channel, &MUTED).await;
    let out = |you: &Placed| you.sids(TrackSource::Microphone).is_empty();
    you.wait(out).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
}

/// The mute ends while the connection is away: once the same one is back, you're heard.
#[tokio::test(flavor = "multi_thread")]
async fn a_mute_that_ends_during_a_reconnect_is_over_after_it() {
    let Some(mut heard) = heard_through(None).await else {
        return;
    };
    let you = &mut heard.you;
    muted(you).await;
    while you.heard.try_recv().is_ok() {}
    reconnects(&you.call).await;
    lets_send(&you.media, &you.call, &you.channel, &SHARING).await;
    assert_eq!(over(&mut you.heard).await, CallEvent::Reconnected);
    assert!(heard.comes_through().await, "heard again");
    heard.over().await;
}

/// On a new one the pass still says you're muted: a fresh one is asked for that too.
#[tokio::test(flavor = "multi_thread")]
async fn a_mute_that_ends_before_a_new_connection_doesnt_stay_with_you() {
    let Some(relay) = Relay::start().await else {
        return;
    };
    let Some(mut heard) = heard_through(Some(&relay.url)).await else {
        return;
    };
    let you = &mut heard.you;
    muted(you).await;
    while you.heard.try_recv().is_ok() {}
    reconnects(&you.call).await;
    lets_send(&you.media, &you.call, &you.channel, &SHARING).await;
    relay.cut();
    assert_eq!(over(&mut you.heard).await, FOR_A_FRESH_PASS);
    let me = you.call.room.local_participant();
    assert!(!allowed(&me, TrackSource::Microphone), "by the pass");
    heard.over().await;
}
