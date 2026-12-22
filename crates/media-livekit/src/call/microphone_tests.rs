//! Your microphone through a full reconnect, as someone else in the call hears it: back in
//! the state you last chose, and never sent while you're muted. Against a real LiveKit;
//! skipped unless one is running (tests/calls.rs's header says how).

use std::pin::pin;
use std::time::Duration;

use yapp_client_core::call::{MicrophoneState, NoiseSuppression};
use yapp_domain::ChannelId;
use yapp_protocol::share::MediaSource;

use super::microphone::{Standing, standing};
use super::reconnect_tests::{Placed, T, Turn, livekit, pass, placed_in, turn};
use super::*;
use crate::taking_out::take_out;
use crate::{Headless, Pace};

/// As quiet as a muted microphone sounds: a tone's loudest sample is 8000.
const SILENT: u16 = 200;

/// Longer than what was said before takes to arrive and play out.
const ON_ITS_WAY: Duration = Duration::from_millis(700);

/// You, saying a steady tone, and someone listening to it.
struct Heard {
    _turn: Turn,
    you: Placed,
    listener: Placed,
    /// When the listener last heard you.
    last: Arc<Mutex<Option<Instant>>>,
}

async fn heard() -> Option<Heard> {
    let turn = turn().await;
    let channel = ChannelId::new();
    let last = Arc::new(Mutex::new(None));
    let hear = {
        let last = last.clone();
        move |_: &str, samples: &[i16]| {
            if samples.iter().any(|s| s.unsigned_abs() > SILENT) {
                *last.lock().unwrap() = Some(Instant::now());
            }
        }
    };
    let listening = Headless {
        say: Arc::new(|_, samples| samples.fill(0)),
        hear: Some(Arc::new(hear)),
        pace: Pace::default(),
    };
    let speaking = Headless {
        say: Headless::tone(440.0),
        hear: None,
        pace: Pace::default(),
    };
    let listener = placed_in(channel, listening).await?;
    let you = placed_in(channel, speaking).await?;
    let heard = Heard {
        _turn: turn,
        you,
        listener,
        last,
    };
    assert!(heard.comes_through().await, "heard to begin with");
    Some(heard)
}

impl Heard {
    fn send(&self, send: bool) {
        self.you.call.apply(CallControls {
            send,
            deafened: false,
            noise_suppression: NoiseSuppression::Off,
            even_voices: false,
        });
    }

    /// Whether you're heard soon, by something said from now on.
    async fn comes_through(&self) -> bool {
        tokio::time::sleep(ON_ITS_WAY).await;
        let from = Instant::now();
        while from.elapsed() < T {
            if self.last.lock().unwrap().is_some_and(|at| at > from) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    /// Whether nothing you say from now on is heard, for `long`.
    async fn silent_for(&self, long: Duration) -> bool {
        tokio::time::sleep(ON_ITS_WAY).await;
        let from = Instant::now();
        tokio::time::sleep(long).await;
        !self.last.lock().unwrap().is_some_and(|at| at > from)
    }

    /// Past the end of a reconnect under way.
    async fn reconnected(&mut self) {
        let over = |heard| matches!(heard, CallEvent::Reconnected).then_some(());
        self.you.hears(over).await;
    }

    /// A full reconnect that ends without your microphone, as if the SDK couldn't publish
    /// it anew: it's taken out of the room behind the call's back first.
    async fn reconnect_without_it(&self) {
        for sid in self.you.sids(TrackSource::Microphone) {
            let me = self.you.call.room.local_participant();
            me.unpublish_track(&sid).await.unwrap();
        }
        self.you.reconnect_in_full().await;
    }

    async fn lose_the_microphone(&mut self) {
        self.reconnect_without_it().await;
        self.reconnected().await;
    }

    /// What's said of the microphone from now on, up to `last`.
    async fn said_until(&mut self, last: MicrophoneState) -> Vec<MicrophoneState> {
        let mut said = Vec::new();
        while said.last() != Some(&last) {
            let of_it = |heard| match heard {
                CallEvent::Microphone(state) => Some(state),
                _ => None,
            };
            said.push(self.you.hears(of_it).await);
        }
        said.dedup();
        said
    }

    /// How many microphones of yours the server has.
    async fn carried(&self) -> usize {
        let (media, channel) = (&self.you.media, &self.you.channel);
        media.published(channel).await.unwrap().len() - 1
    }

    async fn over(self) {
        Box::new(self.you.call).hang_up().await;
        Box::new(self.listener.call).hang_up().await;
    }
}

const A_WHILE: Duration = Duration::from_secs(2);

#[tokio::test(flavor = "multi_thread")]
async fn muting_after_a_full_reconnect_silences_you() {
    let Some(mut heard) = heard().await else {
        return;
    };
    heard.you.reconnect_in_full().await;
    heard.reconnected().await;
    assert!(heard.comes_through().await, "heard again");

    heard.send(false);
    assert!(heard.silent_for(A_WHILE).await, "heard while muted");
    heard.send(true);
    assert!(heard.comes_through().await, "heard once unmuted");
    heard.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unmuting_after_a_full_reconnect_lets_you_be_heard() {
    let Some(mut heard) = heard().await else {
        return;
    };
    heard.send(false);
    heard.you.reconnect_in_full().await;
    heard.reconnected().await;
    assert!(heard.silent_for(A_WHILE).await, "still muted");

    heard.send(true);
    assert!(heard.comes_through().await, "unmuted, and not heard");
    heard.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_microphone_a_reconnect_lost_comes_back_by_itself() {
    let Some(mut heard) = heard().await else {
        return;
    };
    heard.lose_the_microphone().await;
    assert!(heard.comes_through().await, "not heard any more");
    heard.send(false);
    assert!(heard.silent_for(A_WHILE).await, "and mute still works");
    heard.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_muted_microphone_a_reconnect_lost_comes_back_muted() {
    let Some(mut heard) = heard().await else {
        return;
    };
    heard.send(false);
    heard.lose_the_microphone().await;
    heard
        .you
        .wait(|you| !you.sids(TrackSource::Microphone).is_empty())
        .await;
    assert!(heard.silent_for(A_WHILE).await, "heard while muted");
    heard.send(true);
    assert!(heard.comes_through().await, "heard once unmuted");
    heard.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mute_pressed_during_a_full_reconnect_holds() {
    let Some(mut heard) = heard().await else {
        return;
    };
    heard.you.reconnect_in_full().await;
    heard
        .you
        .wait(|you| you.call.room.connection_state() == ConnectionState::Reconnecting)
        .await;
    heard.send(false);
    heard.reconnected().await;
    assert!(heard.silent_for(A_WHILE).await, "heard while muted");
    heard.over().await;
}

/// The app never says you're back in the call before it says your microphone isn't.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_microphone_is_said_before_the_call_is_back() {
    let Some(mut heard) = heard().await else {
        return;
    };
    heard.reconnect_without_it().await;
    let first = |heard| match heard {
        CallEvent::Microphone(_) | CallEvent::Reconnected => Some(heard),
        _ => None,
    };
    let missing = CallEvent::Microphone(MicrophoneState::GettingBack);
    assert_eq!(heard.you.hears(first).await, missing);
    let back = heard.said_until(MicrophoneState::InTheCall).await;
    assert!(!back.contains(&MicrophoneState::Lost), "{back:?}");
    assert!(heard.comes_through().await);
    heard.over().await;
}

/// Connections that keep dropping while the microphone is brought back.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_microphone_comes_back_through_more_reconnects() {
    let Some(mut heard) = heard().await else {
        return;
    };
    for pause in [0, 30, 100, 300] {
        heard.lose_the_microphone().await;
        tokio::time::sleep(Duration::from_millis(pause)).await;
        heard.you.reconnect_in_full().await;
        heard.reconnected().await;
        assert!(heard.comes_through().await, "{pause} ms into it");
    }
    heard.send(false);
    assert!(heard.silent_for(A_WHILE).await, "heard while muted");
    heard.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_microphone_isnt_brought_back_into_a_call_you_left() {
    let Some(mut heard) = heard().await else {
        return;
    };
    heard.lose_the_microphone().await;
    Box::new(heard.you.call).hang_up().await;
    tokio::time::sleep(A_WHILE).await;
    let tracks = heard.you.media.published(&heard.you.channel).await.unwrap();
    assert_eq!(tracks.len(), 1, "the listener's own: {tracks:?}");
    Box::new(heard.listener.call).hang_up().await;
}

/// Leave your microphone in the call without its sender, which connections dropping in a
/// row can do and the SDK panics at when it takes the track out. Here another room had the
/// same track, and gave its sender up as it closed.
async fn lose_its_sender(you: &Placed) {
    let elsewhere = pass(&you.media, ChannelId::new(), &[MediaSource::Microphone]);
    let mut options = room_options();
    let track = LocalTrack::Audio(you.call.microphone.track().clone());
    options.publish_tracks = vec![(track, microphone_publish_options())];
    let (other, _events) = Room::connect(&elsewhere.url, &elsewhere.token, options)
        .await
        .unwrap();
    other.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_microphone_whose_sender_is_gone_doesnt_keep_you_in_the_call() {
    let Some(heard) = heard().await else {
        return;
    };
    let you = heard.you;
    lose_its_sender(&you).await;

    let room = you.call.room.clone();
    Box::new(you.call).hang_up().await;
    assert_eq!(room.connection_state(), ConnectionState::Disconnected);
    // You've told LiveKit you left; it takes you off its list a moment later.
    let until = Instant::now() + T;
    loop {
        let tracks = you.media.published(&you.channel).await.unwrap();
        if tracks.len() == 1 {
            break;
        }
        assert!(
            Instant::now() < until,
            "not only the listener's: {tracks:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Box::new(heard.listener.call).hang_up().await;
}

/// The task that brings your microphone back takes one out too, and has to outlive that.
#[tokio::test(flavor = "multi_thread")]
async fn taking_out_a_microphone_whose_sender_is_gone_ends_nothing() {
    let Some(heard) = heard().await else {
        return;
    };
    lose_its_sender(&heard.you).await;
    for sid in heard.you.sids(TrackSource::Microphone) {
        take_out(&heard.you.call.room, &sid).await;
    }
    assert!(heard.you.sids(TrackSource::Microphone).is_empty());
    heard.over().await;
}

/// The microphone published in one session and sent in the next: the SDK counts it as in
/// the room, the server doesn't have it. That's what a second full reconnect does while
/// the SDK puts the microphone back after the first.
///
/// While publishing, the SDK holds reconnects off until the server answered, and lets them
/// go first then. So a reconnect asked for meanwhile always comes in between.
async fn send_it_unasked(you: &Placed) {
    you.call.keeper.abort();
    let me = you.call.room.local_participant();
    for sid in you.sids(TrackSource::Microphone) {
        take_out(&you.call.room, &sid).await;
    }
    let track = LocalTrack::Audio(you.call.microphone.track().clone());
    let mut publishing = pin!(me.publish_track(track, microphone_publish_options()));
    tokio::select! {
        biased;
        _ = &mut publishing => panic!("published before the server answered"),
        () = std::future::ready(()) => {}
    }
    let session = me.sid();
    you.reconnect_in_full().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    publishing.await.unwrap();
    assert_ne!(me.sid(), session, "a new session");
    you.wait(|you| you.call.room.connection_state() == ConnectionState::Connected)
        .await;
    assert_eq!(you.sids(TrackSource::Microphone).len(), 1);
}

/// Look after your microphone from here on, as a call does; what's said of it.
fn keep(you: &Placed) -> (JoinHandle<()>, mpsc::UnboundedReceiver<CallEvent>) {
    let (events, said) = CallEvents::channel();
    let microphone = you.call.microphone.clone();
    microphone.look();
    let keeper = tokio::spawn(microphone.keep(you.call.room.clone(), events));
    (keeper, said)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_microphone_the_server_doesnt_have_is_put_right() {
    use MicrophoneState::{GettingBack, InTheCall};
    let Some(heard) = heard().await else {
        return;
    };
    send_it_unasked(&heard.you).await;
    assert!(
        heard.silent_for(A_WHILE).await,
        "the server doesn't have it"
    );
    assert_eq!(heard.carried().await, 0);

    let (keeper, mut said) = keep(&heard.you);
    let said = async { [said.recv().await, said.recv().await] };
    let said = tokio::time::timeout(T, said).await.expect("said");
    let states = [GettingBack, InTheCall].map(|state| Some(CallEvent::Microphone(state)));
    assert_eq!(said, states);
    assert!(heard.comes_through().await);
    assert_eq!(heard.carried().await, 1, "once");
    assert_eq!(heard.you.sids(TrackSource::Microphone).len(), 1);
    keeper.abort();
    heard.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_muted_one_the_server_doesnt_have_stays_muted_all_the_way() {
    let Some(heard) = heard().await else {
        return;
    };
    heard.send(false);
    send_it_unasked(&heard.you).await;
    assert!(heard.silent_for(Duration::ZERO).await);

    let (keeper, mut said) = keep(&heard.you);
    let back = async {
        let in_the_call = CallEvent::Microphone(MicrophoneState::InTheCall);
        while said.recv().await != Some(in_the_call.clone()) {}
    };
    let quiet_since = Instant::now();
    let never_open = async {
        let track = heard.you.call.microphone.track();
        while !track.is_enabled() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    let put_right = async {
        tokio::time::timeout(T, back).await.expect("put right");
        tokio::time::sleep(A_WHILE).await;
    };
    tokio::select! {
        () = never_open => panic!("open while muted"),
        () = put_right => {}
    }
    let last = *heard.last.lock().unwrap();
    assert!(last.is_none_or(|at| at < quiet_since), "heard while muted");
    assert_eq!(heard.carried().await, 1);

    heard.send(true);
    assert!(heard.comes_through().await, "heard once unmuted");
    keeper.abort();
    heard.over().await;
}

/// As LiveKit itself says what you may send.
#[tokio::test(flavor = "multi_thread")]
async fn without_the_right_to_speak_the_microphone_isnt_missing() {
    let Some(media) = livekit() else { return };
    for (sources, expected) in [
        (&[MediaSource::Microphone][..], Standing::Missing),
        (&[MediaSource::Camera][..], Standing::NotAllowed),
    ] {
        let pass = pass(&media, ChannelId::new(), sources);
        let (room, _events) = Room::connect(&pass.url, &pass.token, room_options())
            .await
            .unwrap();
        assert_eq!(standing(&room), expected, "{sources:?}");
        room.close().await.unwrap();
    }
}
