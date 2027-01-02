//! Your microphone through a full reconnect, as someone else in the call hears it: back in
//! the state you last chose, and never sent while you're muted. Against a real LiveKit;
//! skipped unless one is running (tests/calls.rs's header says how).

use std::collections::HashSet;
use std::future::poll_fn;
use std::pin::{Pin, pin};
use std::task::Poll;
use std::time::Duration;

use livekit::SimulateScenario;
use yapp_client_core::call::{MicrophoneState, NoiseSuppression};
use yapp_domain::ChannelId;
use yapp_protocol::share::MediaSource;

use super::microphone::{Standing, Told, standing};
use super::reconnect_tests::{
    Placed, T, Turn, livekit, pass, placed_in, placed_through, placed_with, turn,
};
use super::relay::Relay;
use super::*;
use crate::reception::Unanswered;
use crate::rights::allowed;
use crate::taking_out::take_out;
use crate::{Headless, Pace};

/// As quiet as a muted microphone sounds: a tone's loudest sample is 8000.
const SILENT: u16 = 200;

/// Longer than what was said before takes to arrive and play out.
const ON_ITS_WAY: Duration = Duration::from_millis(700);

/// You, saying a steady tone, and someone listening to it.
pub(super) struct Heard {
    _turn: Turn,
    pub(super) you: Placed,
    listener: Placed,
    /// When the listener last heard you.
    pub(super) last: Arc<Mutex<Option<Instant>>>,
}

async fn heard() -> Option<Heard> {
    heard_through(None).await
}

/// The same, with what's between you and LiveKit's signalling.
async fn heard_with_relay() -> Option<(Heard, Relay)> {
    let relay = Relay::start().await?;
    let heard = heard_through(Some(&relay.url)).await?;
    Some((heard, relay))
}

/// You're in the call with LiveKit's signalling at `url`, if that's not where it is.
pub(super) async fn heard_through(url: Option<&str>) -> Option<Heard> {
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
    let you = placed_through(url, channel, speaking).await?;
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
    async fn may_send(&self, sources: &[MediaSource]) {
        self.you.may_send(sources).await;
    }

    pub(super) fn send(&self, send: bool) {
        self.apply(send, false);
    }

    fn apply(&self, send: bool, deafened: bool) {
        self.you.call.apply(CallControls {
            send,
            deafened,
            noise_suppression: NoiseSuppression::Off,
            even_voices: false,
            quieter_shares: false,
            voice_places: false,
        });
    }

    /// Whether you're heard soon, by something said from now on.
    pub(super) async fn comes_through(&self) -> bool {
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

    /// Whether nothing you say from now on is heard, for `long`, once what's on its way has
    /// played: however long a busy machine takes for that, but it ends.
    async fn silent_for(&self, long: Duration) -> bool {
        tokio::time::sleep(ON_ITS_WAY).await;
        let until = Instant::now() + T;
        let last = || *self.last.lock().unwrap();
        while last().is_some_and(|at| at.elapsed() < ON_ITS_WAY) {
            if Instant::now() > until {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let from = Instant::now();
        tokio::time::sleep(long).await;
        !last().is_some_and(|at| at > from)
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

    pub(super) async fn over(self) {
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

/// Nobody hears you then, says the app: nor does who is connected directly.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_microphone_isnt_sent_directly_either() {
    let Some(mut heard) = heard().await else {
        return;
    };
    let direct = heard.you.call.direct.clone();
    assert!(direct.sends());
    heard.reconnect_without_it().await;
    heard.said_until(MicrophoneState::GettingBack).await;
    assert!(!direct.sends(), "while it's brought back");
    heard.said_until(MicrophoneState::InTheCall).await;
    assert!(direct.sends(), "back");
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
    let track = LocalTrack::Audio(you.call.microphone.track());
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
    let me = heard.you.call.room.local_participant();
    for sid in heard.you.sids(TrackSource::Microphone) {
        take_out(&me, &sid).await;
    }
    assert!(heard.you.sids(TrackSource::Microphone).is_empty());
    heard.over().await;
}

/// The microphone announced in one session and sent in the next. That's what a second full
/// reconnect does while the SDK puts the microphone back after the first. Once the reconnect
/// is over, the publishing waits for `first`.
///
/// Nobody looks after the microphone meanwhile, and `you` are in the call through `relay`.
///
/// Each step waits until the one before is known to be done, as none may overtake another:
/// 1. The server has seen the microphone go. It's published again as the same track, and
///    the server answers for that only then. The SDK says that it goes from a task of its
///    own, and can't while a reconnect waits.
/// 2. It's asked for, and the server's answer held back: it isn't published before 3.
/// 3. A reconnect is in line for when the answer is there: the SDK has it wait until then,
///    and go before what is left of the publishing.
/// 4. The answer comes, and the reconnect has begun. It can't end yet, or the publishing
///    could go on unseen: no new connection is let through.
/// 5. The reconnect is over, for the room too: the SDK has looked for what it is to publish
///    again itself, and found nothing.
///
/// Only one limit is left, which is the SDK's: the answer has to come within ten seconds.
pub(super) async fn publish_across_a_reconnect(
    you: &Placed,
    relay: &Relay,
    first: impl Future<Output = ()>,
) -> LocalTrackPublication {
    you.call.keeper.abort();
    you.wait(|you| you.call.keeper.is_finished()).await;
    let room = &you.call.room;
    let me = room.local_participant();
    let session = me.sid();
    for sid in you.sids(TrackSource::Microphone) {
        take_out(&me, &sid).await;
    }
    you.no_microphone_is_carried().await;

    relay.hold_announced(0);
    relay.shut(true);
    let track = LocalTrack::Audio(you.call.microphone.track());
    let mut publishing = pin!(me.publish_track(track.clone(), microphone_publish_options()));
    let reconnecting = async {
        you.reconnect_in_full().await;
        a_reconnect_is_in_line(&me, &track).await;
        relay.let_announced(usize::MAX);
        you.wait(|_| room.connection_state() == ConnectionState::Reconnecting)
            .await;
    };
    tokio::select! {
        // The publishing first: it has asked before anything else happens.
        biased;
        early = &mut publishing => panic!("published before the reconnect: {early:?}"),
        () = reconnecting => {}
    }
    relay.shut(false);
    you.wait(|_| room.connection_state() == ConnectionState::Connected)
        .await;
    assert_ne!(me.sid(), session, "a new session");
    first.await;
    publishing.await.unwrap()
}

/// Wait until a reconnect waits for its turn, while `track` is being published and the server
/// hasn't answered. To publish it once more is refused at once, unless something is in line:
/// then that would wait too. So one look tells, however slow the machine.
pub(super) async fn a_reconnect_is_in_line(me: &LocalParticipant, track: &LocalTrack) {
    let in_line = async {
        loop {
            let again = pin!(me.publish_track(track.clone(), microphone_publish_options()));
            // Or tokio may have it wait only because this task did much already.
            let mut again = tokio::task::unconstrained(again);
            match poll_fn(|cx| Poll::Ready(Pin::new(&mut again).poll(cx))).await {
                Poll::Pending => return,
                Poll::Ready(Err(_)) => tokio::task::yield_now().await,
                Poll::Ready(Ok(_)) => panic!("published twice"),
            }
        }
    };
    let in_line = tokio::time::timeout(T, in_line).await;
    in_line.expect("a reconnect waits");
}

/// The microphone sent, and never announced: the SDK counts it as in the room, the server
/// doesn't have it. Nobody looks after it from then on, to have a look at it.
pub(super) async fn send_it_unasked(you: &Placed, relay: &Relay) {
    you.call.keeper.abort();
    you.wait(|you| you.call.keeper.is_finished()).await;
    let me = you.call.room.local_participant();
    for sid in you.sids(TrackSource::Microphone) {
        take_out(&me, &sid).await;
    }
    you.no_microphone_is_carried().await;
    relay.keep_the_next_to_yourself();
    let track = LocalTrack::Audio(you.call.microphone.track());
    (me.publish_track(track, microphone_publish_options()).await).unwrap();
    assert_eq!(you.sids(TrackSource::Microphone).len(), 1);
}

/// Upstream's SDK sends it over the new connection without a word, and the server drops it,
/// or gives it the place of the next sound that's announced.
#[tokio::test(flavor = "multi_thread")]
async fn announced_just_before_a_reconnect_its_announced_in_the_new_connection_too() {
    let Some((heard, relay)) = heard_with_relay().await else {
        return;
    };
    publish_across_a_reconnect(&heard.you, &relay, std::future::ready(())).await;
    assert!(heard.comes_through().await, "with nobody to put it right");
    assert_eq!(heard.carried().await, 1);
    assert_eq!(heard.you.sids(TrackSource::Microphone).len(), 1);
    heard.over().await;
}

/// Look after your microphone from here on, as a call does; what's said of it.
pub(super) fn keep(you: &Placed) -> (JoinHandle<()>, mpsc::UnboundedReceiver<CallEvent>) {
    let (events, said) = CallEvents::channel();
    let microphone = you.call.microphone.clone();
    microphone.look();
    let keeper = tokio::spawn(microphone.keep(you.call.room.clone(), events));
    (keeper, said)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_microphone_the_server_doesnt_have_is_put_right() {
    use MicrophoneState::{GettingBack, InTheCall};
    let Some((heard, relay)) = heard_with_relay().await else {
        return;
    };
    send_it_unasked(&heard.you, &relay).await;
    assert!(
        heard.silent_for(A_WHILE).await,
        "the server doesn't have it"
    );
    assert_eq!(heard.carried().await, 0);

    let mut tracks = HashSet::from([heard.you.call.microphone.track().rtc_track().id()]);
    let (keeper, mut said) = keep(&heard.you);
    until(&mut said, GettingBack).await;
    tokio::select! {
        () = until(&mut said, InTheCall) => {}
        () = async {
            loop {
                tracks.insert(heard.you.call.microphone.track().rtc_track().id());
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        } => {}
    }
    // One try is enough unless the server is slow to have it; then there's another.
    assert!(tracks.len() >= 2, "a new one in its place: {tracks:?}");
    assert!(heard.comes_through().await);
    assert_eq!(heard.carried().await, 1, "once");
    assert_eq!(heard.you.sids(TrackSource::Microphone).len(), 1);
    keeper.abort();
    heard.over().await;
}

/// Two reconnects can have the SDK put back the microphone that was there before, once the
/// app has put another in its place: that one goes out again, and is silent until then.
#[tokio::test(flavor = "multi_thread")]
async fn a_microphone_put_back_late_isnt_there_twice() {
    let Some(mut heard) = heard().await else {
        return;
    };
    let before = heard.you.call.microphone.track();
    heard.lose_the_microphone().await;
    heard.said_until(MicrophoneState::InTheCall).await;
    let room = heard.you.call.room.clone();
    let me = room.local_participant();
    let late = LocalTrack::Audio(before.clone());
    let late = me.publish_track(late, microphone_publish_options()).await;
    assert_eq!(heard.you.sids(TrackSource::Microphone).len(), 2);
    assert!(!before.is_enabled(), "closed for good");
    let microphone = heard.you.call.microphone.clone();
    microphone.republished(&room, &late.unwrap()).await;
    assert_eq!(heard.you.sids(TrackSource::Microphone).len(), 1);
    assert!(heard.comes_through().await, "the one in its place");
    assert_eq!(heard.carried().await, 1);
    heard.over().await;
}

/// Puts your microphone back into the room as the SDK does after a reconnect, once the
/// server has seen the one before go: until then it answers nothing about the same track.
async fn put_back_by_the_sdk(you: &Placed) {
    you.no_microphone_is_carried().await;
    let (microphone, room) = (&you.call.microphone, &you.call.room);
    let track = LocalTrack::Audio(microphone.track());
    let me = room.local_participant();
    let back = me.publish_track(track, microphone_publish_options()).await;
    // As the call does when the SDK says so.
    microphone.republished(room, &back.unwrap()).await;
}

/// The SDK puts the microphone back while it's being announced anew: `during` the look that
/// takes it out, or before the next one. Talking aside waits until that's done, so it has to
/// be some time.
async fn put_back_while_its_announced_anew(during: bool) {
    let Some(heard) = heard().await else {
        return;
    };
    let you = &heard.you;
    let (microphone, room) = (&you.call.microphone, &you.call.room);
    you.call.keeper.abort();
    you.wait(|you| you.call.keeper.is_finished()).await;
    microphone.announce_anew();
    let mut look = Box::pin(microphone.stands(room));
    if during {
        // From then on the look goes on only once it's polled again, however long that takes.
        tokio::select! {
            biased;
            () = you.wait(|you| you.sids(TrackSource::Microphone).is_empty()) => {}
            found = &mut look => panic!("found {found:?} before anyone looked"),
        }
        put_back_by_the_sdk(you).await;
    }
    assert_eq!((&mut look).await, Standing::Missing, "taken out");
    drop(look);
    if !during {
        put_back_by_the_sdk(you).await;
    }
    let (keeper, _said) = keep(you);
    you.wait(|you| you.call.microphone.is_announced(&you.call.room) == Told::Yes)
        .await;
    assert!(heard.comes_through().await);
    assert_eq!(heard.carried().await, 1, "once");
    keeper.abort();
    heard.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn put_back_while_its_announced_anew_that_still_ends() {
    put_back_while_its_announced_anew(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn put_back_just_before_its_published_anew_that_still_ends() {
    put_back_while_its_announced_anew(false).await;
}

/// The reconnect is over before the SDK has put the microphone back, so the app does too:
/// one of the two stays, and it's one the server receives.
#[tokio::test(flavor = "multi_thread")]
async fn put_back_by_the_app_and_the_sdk_at_once_its_there_once() {
    let Some((heard, relay)) = heard_with_relay().await else {
        return;
    };
    let mut kept = None;
    let of_the_app = async {
        kept = Some(keep(&heard.you));
        let there = |you: &Placed| !you.sids(TrackSource::Microphone).is_empty();
        heard.you.wait(there).await;
    };
    let late = publish_across_a_reconnect(&heard.you, &relay, of_the_app).await;
    let (keeper, mut said) = kept.expect("kept");
    let call = &heard.you.call;
    // As the call does when the SDK says it has put it back.
    call.microphone.republished(&call.room, &late).await;
    until(&mut said, MicrophoneState::InTheCall).await;
    heard
        .you
        .wait(|you| you.sids(TrackSource::Microphone).len() == 1)
        .await;
    assert!(heard.comes_through().await);
    assert_eq!(heard.carried().await, 1, "once");
    heard.send(false);
    assert!(heard.silent_for(A_WHILE).await, "heard while muted");
    keeper.abort();
    heard.over().await;
}

/// Counted almost to the end when the connection drops: a moment without a report in the
/// next one would make out that a microphone that works isn't received.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_connection_is_counted_anew() {
    let Some(mut heard) = heard().await else {
        return;
    };
    heard.you.call.keeper.abort();
    for again in [
        SimulateScenario::SignalReconnect,
        SimulateScenario::FullReconnect,
    ] {
        let unanswered = heard.you.call.microphone.unanswered.clone();
        *unanswered.lock().unwrap() = Unanswered::almost();
        let room = &heard.you.call.room;
        room.simulate_scenario(again).await.unwrap();
        heard.reconnected().await;
        assert_eq!(*unanswered.lock().unwrap(), Unanswered::default());
    }
    assert!(heard.comes_through().await);
    heard.over().await;
}

/// Wait until `state` is said.
async fn until(said: &mut mpsc::UnboundedReceiver<CallEvent>, state: MicrophoneState) {
    let state = CallEvent::Microphone(state);
    let saying = async { while said.recv().await.expect("said") != state {} };
    (tokio::time::timeout(T, saying).await).unwrap_or_else(|_| panic!("never said: {state:?}"));
}

/// Closed by you, muted or `deafened`, before a microphone the server doesn't have is put
/// right, or `during` that: it isn't open for a moment, and you're heard once it is again.
async fn stays_closed_while_put_right(deafened: bool, during: bool) {
    let Some((heard, relay)) = heard_with_relay().await else {
        return;
    };
    send_it_unasked(&heard.you, &relay).await;
    let (keeper, mut said) = keep(&heard.you);
    if during {
        until(&mut said, MicrophoneState::GettingBack).await;
    }
    heard.apply(false, deafened);
    let closed = Instant::now();
    let never_open = async {
        while !heard.you.call.microphone.track().is_enabled() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    let put_right = async {
        until(&mut said, MicrophoneState::InTheCall).await;
        tokio::time::sleep(A_WHILE).await;
        // A slow server may need another try, which takes the last one out first.
        while heard.carried().await != 1 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        () = never_open => panic!("open, though closed by you"),
        put_right = tokio::time::timeout(2 * T, put_right) => put_right.expect("carried once"),
    }
    let last = *heard.last.lock().unwrap();
    assert!(last.is_none_or(|at| at < closed), "heard");

    heard.send(true);
    assert!(heard.comes_through().await, "heard once open again");
    keeper.abort();
    heard.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_muted_one_the_server_doesnt_have_stays_muted_all_the_way() {
    stays_closed_while_put_right(false, false).await;
    stays_closed_while_put_right(false, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn deafened_a_microphone_the_server_doesnt_have_stays_closed() {
    stays_closed_while_put_right(true, false).await;
    stays_closed_while_put_right(true, true).await;
}

/// Left with `sources` by the server before a microphone it doesn't have is put right, or
/// `during` that: it's neither heard nor in the room, until you may speak again.
async fn stays_out_while_put_right(sources: &[MediaSource], during: bool) {
    let Some((heard, relay)) = heard_with_relay().await else {
        return;
    };
    send_it_unasked(&heard.you, &relay).await;
    let (keeper, mut said) = keep(&heard.you);
    if during {
        until(&mut said, MicrophoneState::GettingBack).await;
    }
    heard.may_send(sources).await;
    let silenced = Instant::now();
    until(&mut said, MicrophoneState::NotAllowed).await;
    let watched = Instant::now();
    while watched.elapsed() < A_WHILE {
        let mine = heard.you.sids(TrackSource::Microphone);
        assert!(mine.is_empty(), "back without the right: {mine:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(heard.carried().await, 0);
    let last = *heard.last.lock().unwrap();
    assert!(last.is_none_or(|at| at < silenced), "heard");
    keeper.abort();
    heard.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn muted_for_everyone_a_microphone_the_server_doesnt_have_stays_out() {
    let muted = [MediaSource::ScreenShare, MediaSource::Camera];
    stays_out_while_put_right(&muted, false).await;
    stays_out_while_put_right(&muted, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn timed_out_a_microphone_the_server_doesnt_have_stays_out() {
    stays_out_while_put_right(&[], false).await;
    stays_out_while_put_right(&[], true).await;
}

/// A right to speak taken away and given back while you're in the call, as a mute for
/// everyone does: the track is published again, and sends only what it should by then.
#[tokio::test(flavor = "multi_thread")]
async fn a_right_to_speak_given_back_brings_the_microphone_back() {
    let Some(mut heard) = heard().await else {
        return;
    };
    heard.may_send(&[MediaSource::Camera]).await;
    heard.said_until(MicrophoneState::NotAllowed).await;
    assert!(heard.silent_for(A_WHILE).await, "heard without the right");
    heard.send(false);
    heard.may_send(&[MediaSource::Microphone]).await;
    heard.said_until(MicrophoneState::InTheCall).await;
    assert!(heard.silent_for(A_WHILE).await, "heard while muted");
    heard.send(true);
    assert!(heard.comes_through().await, "not heard once unmuted");
    heard.over().await;
}

/// Taken away and given back before the app hears of either: by the time it looks, you may
/// speak, but the server dropped the track in between.
#[tokio::test(flavor = "multi_thread")]
async fn a_right_taken_away_and_back_at_once_still_brings_the_microphone_back() {
    let Some(heard) = heard().await else {
        return;
    };
    let call = &heard.you.call;
    call.follower.abort();
    let me = call.room.local_participant();
    let mut said = Vec::new();
    for sources in [&[MediaSource::Camera][..], &[MediaSource::Microphone][..]] {
        let before = me.permission();
        heard.may_send(sources).await;
        heard.you.wait(|_| me.permission() != before).await;
        said.push(allowed(&me, TrackSource::Microphone));
    }
    assert!(heard.silent_for(A_WHILE).await, "the server dropped it");
    for may_speak in said {
        call.microphone.rights_changed(&call.room, may_speak).await;
    }
    assert!(heard.comes_through().await, "not heard any more");
    heard.over().await;
}

/// Taken away while the microphone is being published, whenever in between that is: a
/// track the server dropped is never taken for one that's heard. Told of a track that no
/// sound came for, LiveKit (1.14) takes it no more in that session; given back, you're
/// heard all the same, as it's a new one then.
#[tokio::test(flavor = "multi_thread")]
async fn a_right_taken_away_while_publishing_leaves_no_dead_microphone() {
    for after in [0, 5, 20, 80] {
        let Some(mut heard) = heard().await else {
            return;
        };
        for sid in heard.you.sids(TrackSource::Microphone) {
            let me = heard.you.call.room.local_participant();
            me.unpublish_track(&sid).await.unwrap();
        }
        heard.you.call.microphone.look();
        tokio::time::sleep(Duration::from_millis(after)).await;
        heard.may_send(&[MediaSource::Camera]).await;
        heard.said_until(MicrophoneState::NotAllowed).await;
        tokio::time::sleep(A_WHILE).await;
        let left = heard.you.sids(TrackSource::Microphone);
        assert!(left.is_empty(), "{after} ms into it: {left:?}");

        heard.may_send(&[MediaSource::Microphone]).await;
        heard.said_until(MicrophoneState::InTheCall).await;
        assert!(heard.comes_through().await, "{after} ms into it");
        heard.over().await;
    }
}

/// Let in to listen only, as someone muted for everyone is, then allowed to speak.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_begun_without_the_right_to_speak_gets_its_microphone_later() {
    let _turn = turn().await;
    let Some(media) = livekit() else { return };
    let channel = ChannelId::new();
    let listening = pass(&media, channel, &[MediaSource::Camera]);
    let speaking = Headless {
        say: Headless::tone(440.0),
        hear: None,
        pace: Pace::default(),
    };
    let mut you = placed_with(media, channel, listening, speaking).await;
    assert!(you.sids(TrackSource::Microphone).is_empty());
    you.may_send(&[MediaSource::Microphone]).await;
    you.wait(|you| !you.sids(TrackSource::Microphone).is_empty())
        .await;
    let back = |heard| (heard == CallEvent::Microphone(MicrophoneState::InTheCall)).then_some(());
    you.hears(back).await;
    Box::new(you.call).hang_up().await;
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
        assert_eq!(standing(&room, "none"), expected, "{sources:?}");
        room.close().await.unwrap();
    }
}

/// Muted while your share's sound is sent, the engine goes on recording for that track: from
/// no microphone then, also once the call is over and the room isn't left yet. No test has a
/// microphone: this goes by what the device module is asked for.
#[tokio::test(flavor = "multi_thread")]
async fn muted_beside_a_shares_sound_no_microphone_records() {
    use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;

    let _turn = turn().await;
    let _alone = device_alone().await;
    let Some(media) = livekit() else {
        return;
    };
    let sources = [MediaSource::Microphone, MediaSource::ScreenShareAudio];
    let pass = pass(&media, ChannelId::new(), &sources);
    let connected = Room::connect(&pass.url, &pass.token, RoomOptions::default());
    let room = connected.await.unwrap().0;
    let runtime = LkRuntime::instance();
    let is_closed = || runtime.pc_factory().adm_recording_silent();

    let track = LocalAudioTrack::create_audio_track("microphone", RtcAudioSource::Device);
    let (gate, told) = (Gate::default(), Arc::new(|_| {}));
    let in_silence = Some(device_in_silence());
    let microphone = InCall(Microphone::new(track, gate, false, true, told, in_silence));
    let me = room.local_participant();
    let usual = LocalTrack::Audio(microphone.track());
    (me.publish_track(usual, microphone_publish_options()).await).unwrap();
    let sound = NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 1000);
    let sound = LocalAudioTrack::create_audio_track("screen_audio", RtcAudioSource::Native(sound));
    let options = TrackPublishOptions {
        source: TrackSource::ScreenshareAudio,
        ..Default::default()
    };
    let published = me.publish_track(LocalTrack::Audio(sound.clone()), options);
    published.await.unwrap();
    assert!(!sound.is_muted() && sound.is_enabled(), "the sound is sent");

    assert!(is_closed(), "muted");
    microphone.send(true);
    assert!(!is_closed());
    microphone.send(false);
    assert!(is_closed(), "muted again");
    microphone.send(true);
    drop(microphone);
    assert!(is_closed(), "the call is over");
    assert_eq!(
        runtime.pc_factory().recording_devices(),
        0,
        "none was looked for"
    );
    room.close().await.unwrap();
}
