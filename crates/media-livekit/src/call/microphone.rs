//! Your microphone in one call: sent or muted as you last chose, whatever happens to the
//! connection.
//!
//! After a full reconnect the SDK publishes every track anew, under a new publication, and
//! the one from before does nothing any more. So nothing here goes by a publication: the
//! track itself is muted, which the SDK tells whichever publication carries it then.
//!
//! The SDK tries once to publish it anew; if that fails, the track is out of the room and
//! nobody hears you. [`Microphone::keep`] then brings it back, and says how that goes
//! ([`CallEvent::Microphone`]). If you may not speak any more, it isn't lost: there's
//! nothing to try until you may again ([`Microphone::rights_changed`]).
//!
//! A track can also be in the room as far as the SDK knows, and not as far as the media
//! server does. So after each reconnect, [`reception`] looks whether the server receives
//! it; one that isn't goes out, and is brought back the same way. If even that one isn't
//! sent, the connection is stuck, and a new one takes its place ([`FreshStarts`]).
//!
//! What's brought back is a new track of the same sound ([`Microphone::renew`]). The one
//! before is closed for good, and goes out if the SDK still puts it back late: others
//! never get you twice.

use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use livekit::prelude::*;
use tokio::runtime::Handle;
use tokio::sync::Notify;
use tokio::time::Instant;
use yapp_client_core::call::{CallEvent, CallEvents, MicrophoneState};

use super::fresh_start::{FreshStarts, Next};
use super::{microphone_publish_options, set_chain};
use crate::gate::Gate;
use crate::noise::Chain;
use crate::reception::{self, Numbers, Reception, Unanswered};
use crate::rights::allowed;
use crate::taking_out::take_out;

/// The waits before each try to bring the microphone back.
const WAITS: [Duration; 4] = [
    Duration::ZERO,
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

/// No new try after this long: one the server doesn't answer takes the SDK 10 s alone, and
/// you should soon hear that it's no use, and can try again yourself.
const TRYING: Duration = Duration::from_secs(10);

/// The wait after taking out one the server doesn't know, before another is published. The
/// SDK tells of it 150 ms later. A track announced before that is taken for the one that
/// goes: LiveKit (1.14) gives what came unasked to the next of its kind.
const UNTIL_GONE: Duration = Duration::from_secs(1);

/// The wait before looking again at one that should send and doesn't.
const AGAIN: Duration = Duration::from_secs(5);

/// Is told that your microphone is in the room, or out of it.
pub(super) type InTheRoom = Arc<dyn Fn(bool) + Send + Sync>;

/// Cheap to clone.
#[derive(Clone)]
pub(super) struct Microphone {
    /// Held while carrying out whether it sends, so nothing that finishes late can undo a
    /// mute.
    now: Arc<Mutex<Now>>,
    /// How often the right to speak was taken away: a track published meanwhile is dead.
    silenced: Arc<AtomicU64>,
    in_the_room: InTheRoom,
    /// Asks [`Microphone::keep`] to look whether it's still in the room.
    look: Arc<Notify>,
    /// It sent nothing when it was looked at, muted as a rule: whether the server receives
    /// it is still to be seen.
    unseen: Arc<AtomicBool>,
    /// For the connection there is now.
    pub(super) unanswered: Arc<Mutex<Unanswered>>,
    pub(super) fresh_starts: Arc<FreshStarts>,
}

/// The track that is your microphone now, and how it is to be.
struct Now {
    track: LocalAudioTrack,
    /// What the sound goes through before any track of it: open only while it sends.
    gate: Gate,
    /// Whether it should send, as last applied.
    sending: bool,
    /// Whether you may speak here, as the call goes by it: not always what the SDK says
    /// ([`super::held_rights`]).
    may_speak: bool,
    /// Libwebrtc's part of the noise suppression, once it was set.
    chain: Option<Chain>,
}

impl Now {
    fn carry_out(&self) {
        // First, so what's said from here on isn't sent even if the server hears of the
        // mute late. Shut only while it isn't to send, which is when a silent microphone
        // isn't looked after either: it's never taken for one that's stuck.
        // And while you may not speak: the SDK can put a track back by itself.
        let send = self.sending && self.may_speak;
        self.gate.set_open(send);
        if send {
            self.track.unmute();
        } else {
            close(&self.track);
        }
    }

    fn set_chain(&self) {
        if let Some(chain) = self.chain {
            set_chain(&self.track, chain);
        }
    }

    fn id(&self) -> String {
        self.track.rtc_track().id()
    }
}

/// Your microphone for as long as a call lasts, being connected included. However the call
/// ends, nothing you say goes out from there on, also while leaving the room takes long or
/// fails.
pub(super) struct InCall(pub(super) Microphone);

impl Deref for InCall {
    type Target = Microphone;

    fn deref(&self) -> &Microphone {
        &self.0
    }
}

impl Drop for InCall {
    fn drop(&mut self) {
        self.0.end();
    }
}

fn close(track: &LocalAudioTrack) {
    track.mute();
    // Muting a muted track does nothing, and publishing may have enabled this one just as
    // it was muted.
    track.disable();
}

impl Microphone {
    /// `track`, whose sound comes through `gate`, muted from here on unless it's to `send`.
    pub(super) fn new(
        track: LocalAudioTrack,
        gate: Gate,
        send: bool,
        in_the_room: InTheRoom,
    ) -> Self {
        let microphone = Microphone {
            now: Arc::new(Mutex::new(Now {
                track,
                gate,
                sending: send,
                may_speak: true,
                chain: None,
            })),
            silenced: Arc::default(),
            in_the_room,
            look: Arc::default(),
            unseen: Arc::default(),
            unanswered: Arc::default(),
            fresh_starts: Arc::default(),
        };
        microphone.send(send);
        microphone
    }

    /// The track that is your microphone now; another may take its place.
    pub(super) fn track(&self) -> LocalAudioTrack {
        self.lock().track.clone()
    }

    pub(super) fn send(&self, send: bool) {
        {
            let mut now = self.lock();
            now.sending = send;
            now.carry_out();
        }
        if send && self.unseen.swap(false, Ordering::SeqCst) {
            self.look();
        }
    }

    /// The call ends: silent for good, whatever is still under way with it.
    pub(super) fn end(&self) {
        let mut now = self.lock();
        now.sending = false;
        now.gate.set_open(false);
        // Muted too: once our processor is out of the capture hook, there's no gate. The SDK
        // tells the server of a mute, which it can't outside a runtime.
        if Handle::try_current().is_ok() {
            close(&now.track);
        } else {
            now.track.disable();
        }
    }

    /// Runs `f` with whether it should send, which doesn't change meanwhile.
    pub(super) fn with_sending<R>(&self, f: impl FnOnce(bool) -> R) -> R {
        f(self.lock().sending)
    }

    /// Libwebrtc's part of the noise suppression is `chain` from now on.
    pub(super) fn set_chain(&self, chain: Chain) {
        let mut now = self.lock();
        now.chain = Some(chain);
        now.set_chain();
    }

    fn lock(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What was counted for another connection, or another track, says nothing of this one.
    fn count_anew(&self) {
        *(self.unanswered.lock()).unwrap_or_else(PoisonError::into_inner) = Unanswered::default();
    }

    /// The SDK put it back into `room` as `publication`: it sends only if it should by now.
    /// One that has been replaced meanwhile goes out.
    pub(super) async fn republished(&self, room: &Room, publication: &LocalTrackPublication) {
        self.count_anew();
        self.lock().carry_out();
        if id_of(publication).is_some_and(|id| id != self.lock().id()) {
            tracing::debug!("a microphone that has been replaced came back");
            take_out(&room.local_participant(), &publication.sid()).await;
        }
        // This may come after the reconnect's end, and nothing after it.
        self.look();
    }

    /// Tells the app how it stands, and first whoever sends it another way.
    fn say(&self, events: &CallEvents, state: MicrophoneState) {
        (self.in_the_room)(state == MicrophoneState::InTheCall);
        events.send(CallEvent::Microphone(state));
    }

    /// A reconnect is over: say so if it left the microphone out of `room`, and have it
    /// brought back.
    pub(super) fn reconnected(&self, room: &Room, events: &CallEvents) {
        if self.standing(room) == Standing::Missing {
            tracing::warn!("the microphone isn't in the room after a reconnect");
            self.say(events, MicrophoneState::GettingBack);
        }
        self.count_anew();
        self.look();
    }

    /// What you may send changed: whether you `may_speak`, as it was said then. By now it
    /// may have changed again, but a track you might not send for a moment is out of the
    /// room by the server's doing. The SDK (0.13) still counts it as published: it goes
    /// here too, so it's published again once you may.
    pub(super) async fn rights_changed(&self, room: &Room, may_speak: bool) {
        {
            let mut now = self.lock();
            now.may_speak = may_speak;
            now.carry_out();
        }
        if !may_speak {
            // Before looking what's published: `publish` looks at this after publishing,
            // so one of the two finds the track.
            self.silenced.fetch_add(1, Ordering::SeqCst);
            self.take_all_out(room).await;
        }
        self.look();
    }

    /// Look whether it's in the room, and bring it back if not.
    pub(super) fn look(&self) {
        self.look.notify_one();
    }

    /// Brings the microphone back into `room` whenever it's asked to look and it's
    /// missing, until aborted.
    ///
    /// When in doubt, it leaves the microphone alone. One that's in the room goes out only
    /// if the server is demonstrably answering and demonstrably not getting it: a repair of
    /// one that works silences you, and holds up the SDK's own reconnect.
    pub(super) async fn keep(self, room: Arc<Room>, events: CallEvents) {
        look_after(
            &self.look,
            || self.is_unseen(),
            || self.stands(&room),
            || self.publish(&room),
            |state| self.say(&events, state),
        )
        .await
    }

    /// Whether it should send, and it's still to be seen whether the server receives it.
    /// Looked at after that is noted down, as [`Microphone::send`] does the other way
    /// around: so an unmute just before isn't missed.
    fn is_unseen(&self) -> bool {
        self.unseen.load(Ordering::SeqCst) && self.lock().sending
    }

    fn standing(&self, room: &Room) -> Standing {
        standing(room, &self.lock().id())
    }

    /// How it stands with `room`, going by what the server receives. One it doesn't is
    /// taken out: then nobody hears you, as the app says, until it's published again.
    async fn stands(&self, room: &Room) -> Standing {
        self.unseen.store(false, Ordering::SeqCst);
        let session = room.local_participant().sid();
        let sent = || self.numbers(room, &session);
        // Muted when that was found out: now it's missed.
        if self.fresh_starts.is_stuck(&session)
            && self.lock().sending
            && sent().await.is_some_and(|now| now.lineless)
        {
            return self.without_a_line(room, &session).await;
        }
        match reception::watch(sent, &self.unanswered).await {
            Reception::Received => self.fresh_starts.received(),
            Reception::Unknown => {
                let there = self.standing(room) == Standing::InTheRoom;
                self.unseen.store(there, Ordering::SeqCst);
            }
            Reception::NotReceived => {
                tracing::warn!("the media server doesn't receive the microphone");
                self.take_all_out(room).await;
                tokio::time::sleep(UNTIL_GONE).await;
            }
            Reception::NotSent => return self.without_a_line(room, &session).await,
        }
        self.standing(room)
    }

    /// What's sent of it in this `session`; `None` if it isn't in `room` or that's over.
    async fn numbers(&self, room: &Room, session: &ParticipantSid) -> Option<Numbers> {
        let stats = reception::numbers_of(room).await?;
        let there = self.standing(room) == Standing::InTheRoom
            && room.local_participant().sid() == *session;
        there.then(|| Numbers::of(&stats, &self.lock().id()))
    }

    /// It's in `room`, and has no line to the server in this `session`.
    async fn without_a_line(&self, room: &Room, session: &ParticipantSid) -> Standing {
        // First, so an unmute from here on is looked at.
        self.unseen.store(true, Ordering::SeqCst);
        let sends = || self.lock().sending;
        match self.fresh_starts.next(session, sends()) {
            Next::WaitForUnmute => {}
            Next::PublishAgain | Next::GiveUp => {
                tracing::warn!("the microphone isn't sent");
                self.take_all_out(room).await;
            }
            Next::Reconnect(pause) => {
                tokio::time::sleep(pause).await;
                // A slow server may have given it one meanwhile: then people hear you.
                let numbers = self.numbers(room, session).await;
                let still = numbers.is_some_and(|now| now.lineless) && sends();
                if still && self.fresh_starts.reconnect(room).await {
                    return Standing::Away;
                }
            }
        }
        self.standing(room)
    }

    /// Nobody in `room` hears you from here on, until it's published again.
    async fn take_all_out(&self, room: &Room) {
        (self.in_the_room)(false);
        self.take_out(room, |_| true).await;
    }

    /// Take the microphones out of `room` whose track's id is `which`.
    async fn take_out(&self, room: &Room, which: impl Fn(&str) -> bool) {
        let me = room.local_participant();
        for (sid, publication) in &me.track_publications() {
            if publication.source() == TrackSource::Microphone
                && id_of(publication).is_none_or(|id| which(&id))
            {
                take_out(&me, sid).await;
            }
        }
    }

    /// Have a new track of the same sound take the place of the one so far, which is closed
    /// for good. It sends only if the one before did, and is processed the same.
    fn renew(&self) -> LocalAudioTrack {
        let mut now = self.lock();
        close(&now.track);
        let (name, source) = (now.track.name(), now.track.rtc_source());
        now.track = LocalAudioTrack::create_audio_track(&name, source);
        self.count_anew();
        now.set_chain();
        now.carry_out();
        now.track.clone()
    }

    async fn publish(&self, room: &Room) {
        let me = room.local_participant();
        let session = me.sid();
        let silenced = self.silenced.load(Ordering::SeqCst);
        let track = self.renew();
        let id = track.rtc_track().id();
        let published = me
            .publish_track(LocalTrack::Audio(track), microphone_publish_options())
            .await;
        self.lock().carry_out();
        // The SDK may have put the one before back meanwhile.
        self.take_out(room, |other| other != id).await;
        match published {
            // A full reconnect came in between: the server may know nothing of it.
            Ok(publication) if me.sid() != session => {
                tracing::debug!("reconnected while publishing the microphone");
                take_out(&me, &publication.sid()).await;
            }
            // If you may again already, it's missing, and published once more.
            Ok(publication) if self.silenced.load(Ordering::SeqCst) != silenced => {
                tracing::debug!("the right to speak was taken away while publishing");
                take_out(&me, &publication.sid()).await;
            }
            Ok(_) => tracing::info!("the microphone is back in the room"),
            Err(e) => tracing::warn!(error = %e, "couldn't publish the microphone again"),
        }
    }
}

/// The id of the track `publication` carries, which stays when it's published again.
fn id_of(publication: &LocalTrackPublication) -> Option<String> {
    match publication.track()? {
        LocalTrack::Audio(track) => Some(track.rtc_track().id()),
        LocalTrack::Video(_) => None,
    }
}

/// How the microphone stands with the room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Standing {
    InTheRoom,
    Missing,
    /// You may not speak here now.
    NotAllowed,
    /// Reconnecting, or over: the reconnect's end says to look again.
    Away,
}

/// `track`: the id of the one that is your microphone.
pub(super) fn standing(room: &Room, track: &str) -> Standing {
    let me = room.local_participant();
    let published = (me.track_publications().values()).any(|p| id_of(p).as_deref() == Some(track));
    if room.connection_state() != ConnectionState::Connected {
        Standing::Away
    } else if published {
        Standing::InTheRoom
    } else if allowed(&me, TrackSource::Microphone) {
        Standing::Missing
    } else {
        Standing::NotAllowed
    }
}

/// Bring the microphone back whenever it's `asked` for, and look at one still `unseen` every
/// [`AGAIN`], without a word unless it's not in the room after all.
async fn look_after<S: Future<Output = Standing>, P: Future<Output = ()>>(
    asked: &Notify,
    unseen: impl Fn() -> bool,
    standing: impl Fn() -> S,
    publish: impl Fn() -> P,
    say: impl Fn(MicrophoneState),
) {
    loop {
        tokio::select! {
            () = asked.notified() => {}
            () = tokio::time::sleep(AGAIN), if unseen() => {
                if standing().await == Standing::InTheRoom {
                    continue;
                }
            }
        }
        bring_back(&standing, &publish, &say).await;
    }
}

/// Publish the microphone until `standing` finds it in the room or there's no use, a try
/// after each of [`WAITS`] for as long as [`TRYING`], and `say` how it goes.
async fn bring_back<S: Future<Output = Standing>, P: Future<Output = ()>>(
    standing: impl Fn() -> S,
    publish: impl Fn() -> P,
    say: impl Fn(MicrophoneState),
) {
    let mut found = standing().await;
    let started = Instant::now();
    let mut waits = WAITS.into_iter();
    while found == Standing::Missing
        && started.elapsed() < TRYING
        && let Some(wait) = waits.next()
    {
        say(MicrophoneState::GettingBack);
        tokio::time::sleep(wait).await;
        // Another reconnect, or a right to speak taken away, may have come meanwhile.
        found = standing().await;
        if found == Standing::Missing {
            publish().await;
            found = standing().await;
        }
    }
    match found {
        Standing::InTheRoom => say(MicrophoneState::InTheCall),
        Standing::NotAllowed => say(MicrophoneState::NotAllowed),
        Standing::Missing => say(MicrophoneState::Lost),
        Standing::Away => {}
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use livekit::webrtc::audio_source::native::NativeAudioSource;
    use livekit::webrtc::prelude::{AudioSourceOptions, RtcAudioSource};

    use super::*;

    /// What is said, and how often it's published, while `standing` goes from one try to
    /// the next.
    async fn goes(standing: impl Fn(usize) -> Standing) -> (Vec<MicrophoneState>, usize) {
        let (tries, said) = (Cell::new(0), RefCell::new(Vec::new()));
        bring_back(
            || std::future::ready(standing(tries.get())),
            || {
                tries.set(tries.get() + 1);
                std::future::ready(())
            },
            |state| said.borrow_mut().push(state),
        )
        .await;
        let mut said = said.into_inner();
        said.dedup();
        (said, tries.get())
    }

    #[tokio::test(start_paused = true)]
    async fn a_missing_microphone_is_tried_a_few_times_and_then_said_to_be_lost() {
        use MicrophoneState::{GettingBack, InTheCall, Lost};
        let back_on_the_third = |tries| match tries {
            3 => Standing::InTheRoom,
            _ => Standing::Missing,
        };
        assert_eq!(
            goes(back_on_the_third).await,
            (vec![GettingBack, InTheCall], 3)
        );
        let never = |_| Standing::Missing;
        assert_eq!(goes(never).await, (vec![GettingBack, Lost], WAITS.len()));
        assert_eq!(goes(|_| Standing::InTheRoom).await, (vec![InTheCall], 0));
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_that_doesnt_answer_isnt_waited_for_long() {
        let (from, said) = (Instant::now(), RefCell::new(Vec::new()));
        bring_back(
            || std::future::ready(Standing::Missing),
            || tokio::time::sleep(Duration::from_secs(10)),
            |state| said.borrow_mut().push(state),
        )
        .await;
        assert_eq!(said.into_inner().last(), Some(&MicrophoneState::Lost));
        assert!(
            from.elapsed() <= Duration::from_secs(20),
            "{:?}",
            from.elapsed()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_right_to_speak_taken_away_isnt_tried_against() {
        use MicrophoneState::{GettingBack, NotAllowed};
        assert_eq!(goes(|_| Standing::NotAllowed).await, (vec![NotAllowed], 0));
        let after_a_try = |tries| match tries {
            0 => Standing::Missing,
            _ => Standing::NotAllowed,
        };
        assert_eq!(goes(after_a_try).await, (vec![GettingBack, NotAllowed], 1));
    }

    #[tokio::test(start_paused = true)]
    async fn while_reconnecting_it_waits_for_the_end() {
        assert_eq!(goes(|_| Standing::Away).await, (vec![], 0));
    }

    /// Unmuted, and nothing goes out yet as it's looked at: the first look can't tell.
    #[tokio::test(start_paused = true)]
    async fn one_that_should_send_and_doesnt_yet_is_looked_at_again() {
        use MicrophoneState::{GettingBack, InTheCall};
        let (asked, unseen, looks) = (Notify::new(), Cell::new(false), Cell::new(0));
        let said = RefCell::new(Vec::new());
        let published = Cell::new(false);
        let standing = || {
            looks.set(looks.get() + 1);
            // It sends by the third look, which finds the server doesn't receive it.
            unseen.set(looks.get() < 3);
            let there = looks.get() < 3 || published.get();
            std::future::ready(if there {
                Standing::InTheRoom
            } else {
                Standing::Missing
            })
        };
        let publish = || {
            published.set(true);
            std::future::ready(())
        };
        let say = |state| said.borrow_mut().push(state);
        asked.notify_one();
        let looking = look_after(&asked, || unseen.get(), standing, publish, say);
        let a_minute = tokio::time::timeout(Duration::from_secs(60), looking);
        assert!(a_minute.await.is_err(), "looks after it until the end");
        let mut said = said.into_inner();
        said.dedup();
        assert_eq!(said, [InTheCall, GettingBack, InTheCall]);
        assert!(looks.get() < 10, "and rests once it's seen: {looks:?}");
    }

    fn microphone(send: bool) -> Microphone {
        let source = RtcAudioSource::Native(NativeAudioSource::new(
            AudioSourceOptions::default(),
            48_000,
            1,
            1000,
        ));
        let track = LocalAudioTrack::create_audio_track("microphone", source);
        Microphone::new(track, Gate::default(), send, Arc::new(|_| {}))
    }

    /// Whatever the app says of the microphone, whoever sends it another way is told first.
    #[tokio::test]
    async fn what_is_said_of_the_microphone_is_told_beside_the_room() {
        use MicrophoneState::{GettingBack, InTheCall, Lost, NotAllowed};
        let told = Arc::new(Mutex::new(Vec::new()));
        let (events, mut said) = CallEvents::channel();
        let mut microphone = microphone(true);
        microphone.in_the_room = {
            let told = told.clone();
            Arc::new(move |there| told.lock().unwrap().push(there))
        };
        for state in [GettingBack, InTheCall, GettingBack, Lost, NotAllowed] {
            microphone.say(&events, state);
            assert!(matches!(said.try_recv(), Ok(CallEvent::Microphone(s)) if s == state));
            assert_eq!(told.lock().unwrap().pop(), Some(state == InTheCall));
        }
    }

    /// Whichever comes first, the unmute or the look that ends without having seen it send.
    #[tokio::test]
    async fn an_unmute_as_a_look_ends_isnt_missed() {
        let microphone = microphone(false);
        microphone.unseen.store(true, Ordering::SeqCst);
        assert!(!microphone.is_unseen(), "muted: nothing to see");
        microphone.send(true);
        microphone.look.notified().await;

        microphone.send(true);
        microphone.unseen.store(true, Ordering::SeqCst);
        assert!(microphone.is_unseen(), "looked at again by itself");
    }

    /// Nothing of the call that comes late opens it: a reconnect that puts it back, or a try
    /// to bring it back.
    #[tokio::test]
    async fn once_the_call_is_over_nothing_opens_it() {
        let microphone = InCall(microphone(true));
        let late = microphone.0.clone();
        let is_open = || {
            let now = late.lock();
            now.gate.is_open() || !now.track.is_muted()
        };
        assert!(is_open());
        drop(microphone);
        assert!(!is_open(), "at once");
        late.lock().carry_out();
        assert!(!is_open());
        late.renew();
        assert!(!is_open(), "nor a new track of it");
    }
}
