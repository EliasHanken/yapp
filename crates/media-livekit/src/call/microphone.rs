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
//!
//! While you talk aside there's a second track of the same sound, for a few ([`On`]). Which
//! of the two gets your voice is said here ([`Microphone::take_turn`]), and when by
//! [`super::aside`], which looks after the second.
//!
//! The device is open only while one of the two is to carry what you say ([`InSilence`]).
//! The engine records whenever it sends a sound that isn't muted, and that needn't be your
//! voice: a share's sound, the second track on trial, a track the SDK opens as it publishes
//! it. Muted, all of that gets made-up silence, and no microphone is live inside the engine.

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
use super::handing::{Handed, Step};
use super::{microphone_publish_options, set_chain};
use crate::announcing::Announcing;
use crate::asides;
use crate::gate::{Feed, Gate};
use crate::noise::Chain;
use crate::reception::{self, Numbers, Reception, Unanswered};
use crate::rights::allowed;
use crate::taking_out::{UNTIL_GONE, take_out};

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

/// The SDK (0.13) puts it back once the server answers, which it waits for as long as this.
/// Another reconnect in between, and upstream's sends it over a connection where nobody
/// announced it. Ours announces it again; what's for a few doesn't count on that, and has
/// the microphone announced anew ([`Told::Doubtful`]).
const PUTTING_BACK: Duration = Duration::from_secs(10);

/// The wait before looking again at one that should send and doesn't.
const AGAIN: Duration = Duration::from_secs(5);

/// Is told that your microphone is in the room, or out of it.
pub(super) type InTheRoom = Arc<dyn Fn(bool) + Send + Sync>;

/// Has silence sent as if it were recorded, while the microphone's device stays closed
/// (`true`), or lets the device record (`false`). It's closed before the first word here,
/// and told only of changes.
pub(super) type InSilence = Arc<dyn Fn(bool) + Send + Sync>;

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
    /// Tells [`Microphone::keep`] at once that it's to be announced anew.
    to_announce: Arc<Notify>,
    /// For the connection there is now.
    pub(super) unanswered: Arc<Mutex<Unanswered>>,
    pub(super) fresh_starts: Arc<FreshStarts>,
    connection: Arc<Mutex<Connection>>,
    pub(super) announcing: Announcing,
    /// Asks [`Microphone::hand_over`] to look, and is told by it once something changed.
    to_hand_over: Arc<Notify>,
    handed_over: Arc<Notify>,
}

/// The connection it's sent over, as far as the end of each reconnect told.
#[derive(Debug, Default)]
struct Connection {
    /// `None` before the first reconnect.
    session: Option<ParticipantSid>,
    /// When a reconnect ended last.
    since: Option<Instant>,
    announced: Announced,
}

/// How it stands with telling the server of the microphone in this connection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Announced {
    /// It was told, as far as can be known.
    #[default]
    Yes,
    /// It may never have been.
    Doubtful,
    /// So it's to be told anew, which [`Microphone::keep`] has yet to begin.
    ToDo,
    /// It's at it, until another is published.
    UnderWay,
}

/// Whom your voice is for ([`super::asking`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VoiceFor {
    Call,
    /// Something on this computer that listens, and nobody in the call.
    Ear,
    /// Nothing opens the microphone for it.
    Nobody,
}

/// Whether the server was told of the microphone in this connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Told {
    /// As far as can be known.
    Yes,
    /// It's not in the room or being announced anew, or a reconnect has only just ended.
    NotYet,
    /// Maybe never.
    Doubtful,
}

impl Connection {
    fn reconnected(&mut self, session: ParticipantSid, now: Instant) {
        let before = self.since.replace(now);
        if self.session.as_ref() != Some(&session) {
            self.session = Some(session);
            let again = before.is_some_and(|before| now - before < PUTTING_BACK);
            self.announced = match again {
                true => Announced::Doubtful,
                false => Announced::Yes,
            };
        }
    }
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
    /// The track for those you talk aside to, if there is one.
    aside: Option<LocalAudioTrack>,
    /// Who gets your voice while you talk aside; `None`: the room, unless you're muted.
    turn: Option<Turn>,
    /// Over all that `turn` says.
    is_for: VoiceFor,
    /// Who got it last.
    was_on: On,
    /// A track of yours is being published, and which the SDK opens meanwhile isn't said.
    publishing: bool,
    /// The second track is open though it isn't its turn, with the silence or the sound that
    /// the room gets, to see whether the server receives it. Nobody may have it yet.
    on_trial: bool,
    /// Who may be handed what you say by now, whoever is to be.
    handed: Handed,
    /// That's being changed, and libwebrtc may have whoever asks anything of it wait for as
    /// long: the tracks follow once it's done.
    changing: bool,
    /// Changing that takes too long, or failed.
    late: bool,
    to_hand_over: Arc<Notify>,
    /// `None` with no device.
    in_silence: Option<InSilence>,
    /// Whether the device is closed, as it was last told.
    is_silence: bool,
    /// The call is over.
    over: bool,
}

/// Which of your two tracks is open.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum On {
    /// The one the whole room may have, unless you're muted.
    #[default]
    Room,
    /// The one for those you talk aside to.
    Aside,
}

/// What becomes of your voice while you talk aside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Turn {
    pub(super) feed: Feed,
    pub(super) on: On,
}

impl Turn {
    /// Nobody hears you.
    pub(super) fn silent(on: On) -> Turn {
        let feed = Feed::Silent;
        Turn { feed, on }
    }
}

impl Now {
    fn carry_out(&mut self) {
        let may = self.may_speak && !self.over;
        let turn = self.turn.filter(|_| self.is_for == VoiceFor::Call);
        let on = turn.map_or(On::Room, |turn| turn.on);
        // While something here listens to you the usual track is open, muted or not: without an
        // open one the device doesn't record. It carries the gate's silence.
        let usual = may && (self.sending || self.is_for == VoiceFor::Ear) && on == On::Room;
        self.look_who_is_handed(on);
        let room_is = matches!(self.handed, Handed::Room | Handed::RoomFirst);
        let few_are = matches!(self.handed, Handed::Few(_));
        let feed = match turn {
            _ if !may => Feed::Shut,
            _ if usual && self.is_for != VoiceFor::Call => Feed::Silent,
            None if usual && !room_is => Feed::Silent,
            None if usual => Feed::Live,
            None => Feed::Shut,
            // The usual track may open for a moment, and this isn't for the room. Nor may
            // those it's for have a track that's on trial.
            Some(turn) if (self.publishing || self.on_trial) && turn.on == On::Aside => {
                turn.feed.not_yet()
            }
            Some(turn) if !few_are => turn.feed.not_yet(),
            Some(turn) => turn.feed,
        };
        if self.changing {
            self.gate.set(feed);
            return;
        }
        // Silence comes first, so what's said from here on isn't sent even if the server
        // hears of the mute late. Shut only while it isn't to send, which is when a silent
        // microphone isn't looked after either: it's never taken for one that's stuck.
        // And while you may not speak: the SDK can put a track back by itself.
        let turns = self.was_on != on;
        match feed {
            Feed::Live if turns => self.gate.set(Feed::Shut),
            Feed::Behind | Feed::RunningOut if turns => self.gate.set(feed.not_yet()),
            Feed::Live | Feed::Behind | Feed::RunningOut => {}
            Feed::Shut | Feed::HeldBack | Feed::Silent | Feed::Kept => self.gate.set(feed),
        }
        // The device records only for a track that's to carry what you say. On trial while
        // you're muted, the second one has to send something, and nothing you say; and the
        // engine goes on recording for whatever else it sends, a share's sound or a track the
        // SDK opens by itself. No reason to open the microphone, and light the system's sign
        // that it's on.
        let hears = usual || (may && on == On::Aside && self.aside.is_some());
        let is_silence = !hears;
        // The one opens before the other closes: with both shut the microphone stops.
        // Until the room's is sent again, only the other has the device record.
        let aside_is_open = on == On::Aside || self.on_trial || (usual && !room_is);
        let aside = self.aside.as_ref().map(|track| (track, aside_is_open));
        let tracks = [Some((&self.track, usual)), aside];
        let tracks = || {
            tracks
                .iter()
                .flatten()
                .map(|(track, open)| (track, *open && may))
        };
        if tracks().any(|(_, open)| open) {
            record_silence(&self.in_silence, &mut self.is_silence, is_silence);
        }
        for (track, _) in tracks().filter(|(_, open)| *open) {
            track.unmute();
        }
        for (track, _) in tracks().filter(|(_, open)| !*open) {
            close(track);
        }
        // Only now, or the device would open for a moment.
        record_silence(&self.in_silence, &mut self.is_silence, is_silence);
        if turns {
            self.was_on = on;
            self.gate.changed_tracks();
            // Opening one may set what's done to the sound back to what a track began with.
            self.set_chain();
        }
        self.gate.set(feed);
    }

    /// Who may be handed what you say, now that it's `on` that track. Another sender than the
    /// one that was stopped is handed everything.
    fn look_who_is_handed(&mut self, on: On) {
        // Without one in the room it's asked for all the same: a direct connection lives on.
        let usual = self.track.rtc_sender_number();
        if matches!(self.handed, Handed::Few(stopped) if stopped != usual) {
            self.handed = Handed::Nobody;
        }
        if self.next_step(on).is_some() {
            self.to_hand_over.notify_one();
        }
    }

    fn next_step(&self, on: On) -> Option<Step> {
        let usual = || self.track.clone();
        match (on, self.handed) {
            (On::Room, Handed::Room) | (On::Aside, Handed::Few(_)) => None,
            (On::Aside, _) => Some(Step::Few(usual())),
            (On::Room, Handed::RoomFirst) => Some(Step::Room(self.aside.clone())),
            (On::Room, _) => Some(Step::RoomFirst(usual())),
        }
    }

    /// On which track what you say is to go.
    fn on(&self) -> On {
        let turn = self.turn.filter(|_| self.is_for == VoiceFor::Call);
        turn.map_or(On::Room, |turn| turn.on)
    }

    fn set_chain(&self) {
        if let Some(chain) = self.chain {
            for track in [Some(&self.track), self.aside.as_ref()]
                .into_iter()
                .flatten()
            {
                set_chain(track, chain);
            }
        }
    }

    /// The SDK may have opened the usual track just now: as after a turn of the two, nothing
    /// for a few goes out before it's shut for sure.
    fn usual_may_be_open(&mut self) {
        self.was_on = On::Room;
        self.carry_out();
    }

    /// Whether the room should get it now: sound, or silence.
    fn sends(&self) -> bool {
        self.sending && self.turn.is_none_or(|turn| turn.on == On::Room)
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

impl Drop for Now {
    /// One that's let go of without having ended holds the device open no longer.
    fn drop(&mut self) {
        record_silence(&self.in_silence, &mut self.is_silence, true);
    }
}

/// `is` whether the device is closed by now: said only when that changes, as other calls
/// have the same device, and it's open while any of them wants it.
fn record_silence(in_silence: &Option<InSilence>, is: &mut bool, wanted: bool) {
    if let Some(in_silence) = in_silence
        && std::mem::replace(is, wanted) != wanted
    {
        in_silence(wanted);
    }
}

fn close(track: &LocalAudioTrack) {
    track.mute();
    // Muting a muted track does nothing, and publishing may have enabled this one just as
    // it was muted.
    track.disable();
}

impl Microphone {
    /// `track`, whose sound comes through `gate`, muted from here on unless it's to `send`
    /// and you `may_speak` in this call. If it's a device's, `in_silence` keeps that closed,
    /// and has done so from before this.
    pub(super) fn new(
        track: LocalAudioTrack,
        gate: Gate,
        send: bool,
        may_speak: bool,
        in_the_room: InTheRoom,
        in_silence: Option<InSilence>,
    ) -> Self {
        let to_hand_over = Arc::<Notify>::default();
        let microphone = Microphone {
            now: Arc::new(Mutex::new(Now {
                track,
                gate,
                sending: send,
                may_speak,
                chain: None,
                aside: None,
                turn: None,
                is_for: VoiceFor::Call,
                was_on: On::Room,
                publishing: false,
                on_trial: false,
                handed: Handed::default(),
                changing: false,
                late: false,
                to_hand_over: to_hand_over.clone(),
                in_silence,
                is_silence: true,
                over: false,
            })),
            silenced: Arc::default(),
            in_the_room,
            look: Arc::default(),
            unseen: Arc::default(),
            to_announce: Arc::default(),
            unanswered: Arc::default(),
            fresh_starts: Arc::default(),
            connection: Arc::default(),
            announcing: Announcing::default(),
            to_hand_over,
            handed_over: Arc::default(),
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
        if send {
            self.look_if_unseen();
        }
    }

    /// The room is to hear you from now on. One that nobody could judge while it was shut is
    /// looked at.
    fn look_if_unseen(&self) {
        if self.unseen.swap(false, Ordering::SeqCst) {
            self.look();
        }
    }

    /// The call ends: silent for good, whatever is still under way with it.
    pub(super) fn end(&self) {
        let mut now = self.lock();
        now.sending = false;
        now.over = true;
        now.turn = None;
        now.gate.set(Feed::Shut);
        // Muted too: once our processor is out of the capture hook, there's no gate. The SDK
        // tells the server of a mute, which it can't outside a runtime.
        for track in [Some(&now.track), now.aside.as_ref()].into_iter().flatten() {
            if Handle::try_current().is_ok() {
                close(track);
            } else {
                track.disable();
            }
        }
        // Its sounds may be sent on until the room is left: from no microphone.
        let now = &mut *now;
        record_silence(&now.in_silence, &mut now.is_silence, true);
    }

    /// Whether a track of it is open for what the device records.
    #[cfg(test)]
    fn records(&self) -> bool {
        let now = self.lock();
        let mut tracks = [Some(&now.track), now.aside.as_ref()].into_iter().flatten();
        let is_open = tracks.any(|track| !track.is_muted() && track.is_enabled());
        is_open && !now.is_silence
    }

    /// Your voice goes this way from now on, whoever would get it otherwise.
    pub(super) fn take_turn(&self, turn: Turn) {
        let mut now = self.lock();
        now.turn = Some(turn);
        now.carry_out();
    }

    /// You don't talk aside any more: the room hears you, unless you're muted.
    pub(super) fn room_hears(&self) {
        let sends = {
            let mut now = self.lock();
            now.turn = None;
            now.carry_out();
            now.sends()
        };
        // Muted, it stays to be seen until you unmute.
        if sends {
            self.look_if_unseen();
        }
    }

    /// [`Self::next_step`] may have something to say.
    pub(super) fn is_to_hand_over(&self) -> impl Future<Output = ()> + use<> {
        let asked = self.to_hand_over.clone();
        async move { asked.notified().await }
    }

    /// What [`Self::hand_over`] is to do next. Nobody is handed anything until that's done,
    /// but the room if it's only the track for a few that's still to be emptied.
    pub(super) fn next_step(&self) -> Option<Step> {
        let mut now = self.lock();
        let step = now.next_step(now.on())?;
        if !matches!(step, Step::Room(_)) {
            now.handed = Handed::Nobody;
            now.carry_out();
        }
        now.changing = true;
        Some(step)
    }

    /// The step is over, and it's so by now, unless it failed.
    pub(super) fn handed_over(&self, to: Option<Handed>) {
        let mut now = self.lock();
        now.changing = false;
        now.handed = to.unwrap_or(now.handed);
        now.carry_out();
        drop(now);
        self.handed_over.notify_one();
    }

    pub(super) fn is_late(&self, late: bool) {
        let before = std::mem::replace(&mut self.lock().late, late);
        if before != late {
            self.handed_over.notify_one();
        }
    }

    pub(super) fn hands_over_late(&self) -> bool {
        self.lock().late
    }

    /// Comes back once that may have changed, or who is handed what you say.
    pub(super) async fn handed_to_others(&self) {
        self.handed_over.notified().await;
    }

    /// Whether what you say goes to those you talk aside to by now, if it's to.
    pub(super) fn is_handed_to_few(&self) -> bool {
        let mut now = self.lock();
        let is_so = |now: &Now| now.handed == Handed::Few(now.track.rtc_sender_number());
        // The SDK publishes it again by itself after a reconnect: that one is to be stopped.
        if matches!(now.handed, Handed::Few(_)) && !is_so(&now) {
            now.carry_out();
        }
        now.on() == On::Aside && is_so(&now)
    }

    /// Whether the room would get what you say from here on.
    pub(super) fn is_handed_to_room(&self) -> bool {
        matches!(self.lock().handed, Handed::Room | Handed::RoomFirst)
    }

    /// Whether nothing you said to a few waits anywhere any more.
    pub(super) fn is_emptied(&self) -> bool {
        self.lock().handed == Handed::Room
    }

    /// Whom your voice is for from now on. Unless that's the call, nobody in it gets anything,
    /// muted or not, whomever you talk aside to.
    pub(super) fn is_for(&self, whom: VoiceFor) {
        let mut now = self.lock();
        now.is_for = whom;
        now.carry_out();
    }

    pub(super) fn gate(&self) -> Gate {
        self.lock().gate.clone()
    }

    /// Whether the room gets it now.
    pub(super) fn is_open(&self) -> bool {
        let now = self.lock();
        now.sends() && now.may_speak && now.is_for == VoiceFor::Call
    }

    pub(super) fn may_speak(&self) -> bool {
        let now = self.lock();
        now.may_speak && !now.over
    }

    /// Another second track of the same sound, on trial until [`Self::tried_aside`], in place
    /// of any before, which is closed for good.
    pub(super) fn new_aside(&self) -> LocalAudioTrack {
        let mut now = self.lock();
        if let Some(before) = &now.aside {
            close(before);
        }
        let track = LocalAudioTrack::create_audio_track(asides::NAME, now.track.rtc_source());
        now.aside = Some(track.clone());
        now.on_trial = true;
        now.carry_out();
        now.set_chain();
        track
    }

    /// The second track's trial is over: it's shut until it's its turn.
    pub(super) fn tried_aside(&self) {
        let mut now = self.lock();
        now.on_trial = false;
        now.carry_out();
        now.set_chain();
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
        self.lock().usual_may_be_open();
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
        (self.connection()).reconnected(room.local_participant().sid(), Instant::now());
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
        self.may_speak_now(may_speak);
        if !may_speak {
            // Before looking what's published: `publish` looks at this after publishing,
            // so one of the two finds the track.
            self.silenced.fetch_add(1, Ordering::SeqCst);
            self.take_all_out(room).await;
        }
        self.look();
    }

    fn may_speak_now(&self, may_speak: bool) {
        let mut now = self.lock();
        now.may_speak = may_speak;
        now.carry_out();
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
    /// Looked at after that is noted down, as [`Microphone::send`] and
    /// [`Microphone::room_hears`] do the other way around: so neither is missed just before.
    fn is_unseen(&self) -> bool {
        self.unseen.load(Ordering::SeqCst) && self.lock().sends()
    }

    fn standing(&self, room: &Room) -> Standing {
        standing(room, &self.lock().id())
    }

    /// How it stands with `room`, going by what the server receives. One it doesn't is
    /// taken out: then nobody hears you, as the app says, until it's published again.
    pub(super) async fn stands(&self, room: &Room) -> Standing {
        self.unseen.store(false, Ordering::SeqCst);
        let session = room.local_participant().sid();
        let sent = || self.numbers(room, &session);
        // Muted when that was found out: now it's missed.
        if self.fresh_starts.is_stuck(&session)
            && self.lock().sends()
            && sent().await.is_some_and(|now| now.lineless)
        {
            return self.without_a_line(room, &session).await;
        }
        let reception = tokio::select! {
            biased;
            () = self.is_to_announce(room) => {
                tracing::info!("the media server may not know the microphone: announcing it anew");
                // The SDK may put one back meanwhile, which what's for a few would wait for.
                loop {
                    self.make_way(room).await;
                    let standing = self.standing(room);
                    if standing != Standing::InTheRoom {
                        return standing;
                    }
                }
            }
            reception = reception::watch(sent, &self.unanswered) => reception,
        };
        match reception {
            Reception::Received => self.fresh_starts.received(),
            Reception::Unknown => {
                let there = self.standing(room) == Standing::InTheRoom;
                self.unseen.store(there, Ordering::SeqCst);
            }
            Reception::NotReceived => {
                tracing::warn!("the media server doesn't receive the microphone");
                self.make_way(room).await;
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

    /// Takes it out, and waits until another can be announced.
    async fn make_way(&self, room: &Room) {
        self.take_all_out(room).await;
        tokio::time::sleep(UNTIL_GONE).await;
    }

    /// Whether the server was told of it, which the second track in `room` waits for: one it
    /// wasn't told of would get that one's place ([`crate::announcing`]).
    pub(super) fn is_announced(&self, room: &Room) -> Told {
        let session = room.local_participant().sid();
        let announced = {
            let connection = self.connection();
            if (connection.session.as_ref()).is_some_and(|known| *known != session) {
                return Told::NotYet;
            }
            connection.announced
        };
        match announced {
            Announced::Doubtful => Told::Doubtful,
            Announced::Yes if self.standing(room) == Standing::InTheRoom => Told::Yes,
            Announced::Yes | Announced::ToDo | Announced::UnderWay => Told::NotYet,
        }
    }

    /// The server may never have been told of it: it's taken out, and published again.
    ///
    /// Both words are needed. [`Self::look`] wakes [`Self::keep`] where it waits for
    /// something to do. The other reaches it in the middle of a look, which can wait long
    /// for the server's word on a track that's about to go. Where the second did it, the
    /// first leaves one more look to come after: that finds the new track in the room and
    /// changes nothing.
    pub(super) fn announce_anew(&self) {
        self.connection().announced = Announced::ToDo;
        self.look();
        self.to_announce.notify_waiters();
    }

    /// Comes back once it's to be announced anew, one time each. Once more if one is in `room`
    /// before that's done: the SDK put it back, and were it kept, no other would be published.
    async fn is_to_announce(&self, room: &Room) {
        loop {
            // Before looking, so none is missed.
            let asked = self.to_announce.notified();
            let there = self.standing(room) == Standing::InTheRoom;
            {
                let announced = &mut self.connection().announced;
                let again = *announced == Announced::UnderWay && there;
                if *announced == Announced::ToDo || again {
                    *announced = Announced::UnderWay;
                    return;
                }
            }
            asked.await;
        }
    }

    fn connection(&self) -> MutexGuard<'_, Connection> {
        (self.connection.lock()).unwrap_or_else(PoisonError::into_inner)
    }

    /// It's in `room`, and has no line to the server in this `session`.
    async fn without_a_line(&self, room: &Room, session: &ParticipantSid) -> Standing {
        // First, so an unmute from here on is looked at.
        self.unseen.store(true, Ordering::SeqCst);
        let sends = || self.lock().sends();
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

    /// Take the microphones out of `room` whose track's id is `which`. Not the one for those
    /// you talk aside to, which [`super::aside`] looks after.
    async fn take_out(&self, room: &Room, which: impl Fn(&str) -> bool) {
        let me = room.local_participant();
        for (sid, publication) in &me.track_publications() {
            if publication.source() == TrackSource::Microphone
                && !asides::is_ours(publication)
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

    /// It's being `publishing`: nothing meant for a few goes out meanwhile.
    fn publishing(&self, publishing: bool) {
        let mut now = self.lock();
        now.publishing = publishing;
        now.usual_may_be_open();
    }

    async fn publish(&self, room: &Room) {
        let me = room.local_participant();
        let session = me.sid();
        let silenced = self.silenced.load(Ordering::SeqCst);
        let track = self.renew();
        let id = track.rtc_track().id();
        self.publishing(true);
        let announced = self.announcing.begin();
        let published = me
            .publish_track(LocalTrack::Audio(track), microphone_publish_options())
            .await;
        drop(announced);
        self.publishing(false);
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
            Ok(_) => {
                let mut connection = self.connection();
                if connection
                    .session
                    .as_ref()
                    .is_none_or(|now| *now == session)
                {
                    connection.announced = Announced::Yes;
                }
                tracing::info!("the microphone is back in the room");
            }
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
    use crate::direct::Direct;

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

    #[test]
    fn after_two_reconnects_in_a_row_it_may_not_have_been_announced() {
        let session = |n: u8| ParticipantSid::try_from(format!("PA_{n}")).unwrap();
        let (mut connection, began) = (Connection::default(), Instant::now());
        let mut doubtful = |n: u8, s: u64| {
            connection.reconnected(session(n), began + Duration::from_secs(s));
            connection.announced == Announced::Doubtful
        };
        assert!(!doubtful(1, 0), "the first");
        assert!(!doubtful(2, 60), "long after");
        assert!(doubtful(3, 61), "a second after");
        assert!(doubtful(3, 90), "still the same connection");
        assert!(!doubtful(4, 120), "a new one, long after");
    }

    fn source() -> RtcAudioSource {
        let options = AudioSourceOptions::default();
        RtcAudioSource::Native(NativeAudioSource::new(options, 48_000, 1, 1000))
    }

    fn track() -> LocalAudioTrack {
        LocalAudioTrack::create_audio_track("microphone", source())
    }

    fn microphone(send: bool) -> Microphone {
        Microphone::new(track(), Gate::default(), send, true, Arc::new(|_| {}), None)
    }

    /// The same with a device, and whether that's closed: it is before any call, as
    /// [`super::super::device_in_silence`] leaves it.
    fn with_a_device(send: bool, may_speak: bool) -> (Microphone, Arc<AtomicBool>) {
        let closed = Arc::new(AtomicBool::new(true));
        let tell = closed.clone();
        let in_silence: InSilence = Arc::new(move |is| tell.store(is, Ordering::SeqCst));
        let told = Arc::new(|_| {});
        let gate = Gate::default();
        let microphone = Microphone::new(track(), gate, send, may_speak, told, Some(in_silence));
        (microphone, closed)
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

    /// Muted, the engine may go on recording for something else it sends, a share's sound
    /// or a track the SDK opens as it publishes it: then from no microphone.
    #[tokio::test]
    async fn the_device_is_open_only_while_a_track_is_to_carry_what_you_say() {
        let (microphone, closed) = with_a_device(false, true);
        let is_closed = || closed.load(Ordering::SeqCst);
        assert!(is_closed(), "muted from the start");
        microphone.send(true);
        assert!(!is_closed());
        microphone.send(false);
        assert!(is_closed(), "muted");
        microphone.publishing(true);
        assert!(is_closed(), "while it's published anew");
        microphone.publishing(false);
        microphone.renew();
        assert!(is_closed(), "a new track of it");
        microphone.send(true);
        assert!(!is_closed());
    }

    #[tokio::test]
    async fn where_you_may_not_speak_the_device_stays_closed() {
        let (microphone, closed) = with_a_device(true, false);
        let is_closed = || closed.load(Ordering::SeqCst);
        assert!(is_closed(), "a call to listen in");
        microphone.send(false);
        microphone.send(true);
        assert!(is_closed());
        microphone.may_speak_now(true);
        assert!(!is_closed(), "allowed since");
        microphone.may_speak_now(false);
        assert!(is_closed(), "and not any more");
    }

    #[tokio::test]
    async fn once_the_call_is_over_the_device_is_closed() {
        let (microphone, closed) = with_a_device(true, true);
        let is_closed = || closed.load(Ordering::SeqCst);
        assert!(!is_closed());
        microphone.end();
        assert!(is_closed(), "whatever is still sent while it leaves");
        microphone.send(true);
        assert!(is_closed(), "nor does anything late open it");

        let (microphone, closed) = with_a_device(true, true);
        assert!(!closed.load(Ordering::SeqCst));
        drop(microphone);
        assert!(
            closed.load(Ordering::SeqCst),
            "one that's let go of unended"
        );
    }

    /// What's for a few waits while a track of yours is published, or theirs is on trial.
    /// After you let go nothing joins it.
    #[tokio::test]
    async fn while_it_has_to_wait_nothing_said_after_you_let_go_is_held_back() {
        for (feed, waiting) in [
            (Feed::Behind, Feed::HeldBack),
            (Feed::RunningOut, Feed::Kept),
            (Feed::Silent, Feed::Silent),
        ] {
            let (microphone, _closed) = with_a_device(true, true);
            microphone.new_aside();
            let on = On::Aside;
            microphone.take_turn(Turn { feed, on });
            microphone.hand_over_at_once(&Direct::alone(source()));
            assert_eq!(microphone.gate().feed(), waiting, "on trial");
            microphone.tried_aside();
            assert_eq!(microphone.gate().feed(), feed);
            microphone.publishing(true);
            assert_eq!(microphone.gate().feed(), waiting, "published");
            microphone.publishing(false);
            assert_eq!(microphone.gate().feed(), feed);
        }
    }

    /// Muted, on the way to a few, or neither: your voice is kept from all of them, whether
    /// something here listens to it or not, and given back as it was.
    #[tokio::test]
    async fn while_you_ask_the_call_gets_silence_and_afterwards_all_is_as_before() {
        let direct = Direct::alone(source());
        for (send, turn, before) in [
            (true, None, Feed::Live),
            (false, None, Feed::Shut),
            (
                true,
                Some(Turn {
                    feed: Feed::Behind,
                    on: On::Aside,
                }),
                Feed::Behind,
            ),
        ] {
            let (microphone, closed) = with_a_device(send, true);
            let aside = microphone.new_aside();
            microphone.tried_aside();
            if let Some(turn) = turn {
                microphone.take_turn(turn);
                microphone.hand_over_at_once(&direct);
            }
            let is_closed = || closed.load(Ordering::SeqCst);
            let open = |track: &LocalAudioTrack| !track.is_muted() && track.is_enabled();
            let was = (is_closed(), open(&microphone.track()), open(&aside));
            assert_eq!(microphone.gate().feed(), before);
            microphone.is_for(VoiceFor::Ear);
            // What the call does meanwhile changes nothing of it.
            let meanwhile: [&dyn Fn(); 5] = [
                &|| {},
                &|| microphone.send(!send),
                &|| microphone.send(send),
                &|| microphone.publishing(true),
                &|| microphone.publishing(false),
            ];
            for happens in meanwhile {
                happens();
                microphone.hand_over_at_once(&direct);
                assert_eq!(microphone.gate().feed(), Feed::Silent);
                assert!(!is_closed(), "the device records");
                assert!(!open(&aside) && !microphone.is_open());
            }
            microphone.is_for(VoiceFor::Nobody);
            for happens in meanwhile {
                happens();
                microphone.hand_over_at_once(&direct);
                let feed = microphone.gate().feed();
                assert!(matches!(feed, Feed::Silent | Feed::Shut), "{feed:?}");
                assert!(!open(&aside) && !microphone.is_open());
            }
            microphone.send(send);
            assert_eq!(is_closed(), !send, "muted, it records for nobody");
            microphone.is_for(VoiceFor::Call);
            microphone.hand_over_at_once(&direct);
            assert_eq!(microphone.gate().feed(), before);
            let now = (is_closed(), open(&microphone.track()), open(&aside));
            assert_eq!(now, was);
        }
    }

    #[tokio::test]
    async fn asking_opens_nothing_where_you_may_not_speak_or_once_the_call_is_over() {
        let (microphone, closed) = with_a_device(false, false);
        microphone.is_for(VoiceFor::Ear);
        assert!(closed.load(Ordering::SeqCst));
        assert_eq!(microphone.gate().feed(), Feed::Shut);
        microphone.may_speak_now(true);
        assert!(!closed.load(Ordering::SeqCst));
        microphone.end();
        assert!(closed.load(Ordering::SeqCst));
        assert_eq!(microphone.gate().feed(), Feed::Shut);
        microphone.is_for(VoiceFor::Ear);
        assert!(closed.load(Ordering::SeqCst), "nor late");
    }

    /// Choosing people while muted doesn't open it, and nor does what comes after the trial.
    #[tokio::test]
    async fn muted_it_records_only_while_a_track_is_open() {
        let (microphone, closed) = with_a_device(false, true);
        let is_closed = || closed.load(Ordering::SeqCst);
        let records = || microphone.records();
        let track = microphone.new_aside();
        assert!(!track.is_muted() && track.is_enabled(), "on trial");
        assert!(is_closed() && !records(), "in silence");
        microphone.tried_aside();
        assert!(!records() && is_closed());
        microphone.take_turn(Turn {
            feed: Feed::HeldBack,
            on: On::Room,
        });
        assert!(!records(), "the key is down, and nobody can hear you yet");
        assert!(is_closed());
        microphone.take_turn(Turn {
            feed: Feed::Behind,
            on: On::Aside,
        });
        assert!(records() && !is_closed(), "those you chose hear you");
        microphone.room_hears();
        assert!(!records() && is_closed(), "muted again");
        microphone.send(true);
        assert!(records() && !is_closed());
    }

    #[tokio::test]
    async fn on_trial_the_device_is_open_whenever_someone_is_to_hear_you() {
        let (microphone, closed) = with_a_device(true, true);
        let is_closed = || closed.load(Ordering::SeqCst);
        microphone.new_aside();
        assert!(!is_closed(), "the room hears you");
        microphone.send(false);
        assert!(is_closed(), "muted");
        microphone.send(true);
        assert!(!is_closed());
        microphone.send(false);
        microphone.take_turn(Turn::silent(On::Aside));
        assert!(!is_closed(), "it's their turn");
        microphone.room_hears();
        assert!(is_closed());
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
