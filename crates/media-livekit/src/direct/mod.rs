//! Direct connections beside a call (fast voice slice 7a,
//! docs/plans/2026-12-20-fast-voice.md "Direct 1:1 calls",
//! docs/plans/2026-12-22-direct.md): client-core's [`DirectWay`].
//!
//! While one is up, both send their voice both ways, through the media server and
//! straight to each other, and each hears one of the two. So a direct connection that
//! breaks costs nothing but the time to notice, and the change back is this side's alone.
//!
//! - [`sdp`]: what the two tell each other, cut down to what a call needs, and which
//!   addresses may be named.
//! - [`path`]: the connection.
//! - [`pulse`]: whether it still brings what they send.
//! - [`switch`], [`gate`]: which way is heard, changed without a gap.
//!
//! The media server keeps the last word on who speaks. Nothing of someone is heard
//! directly unless their microphone is in the room too; once it's taken out, they leave, or
//! you may not speak yourself, the direct connection ends with it. And only who is in the
//! room gets this device's addresses. Mute and deafen act on both
//! ways in the same call ([`Direct::send`], [`Direct::deafen`]), and so does the volume you
//! chose for someone ([`crate::own_volumes`]).

mod gate;
mod path;
mod pulse;
mod sdp;
mod switch;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use livekit::prelude::{LocalAudioTrack, RtcAudioSource};
use livekit::webrtc::audio_track::RtcAudioTrack;
#[cfg(test)]
use livekit::webrtc::rtp_sender::RtpSender;
use livekit::webrtc::stats::RtcStats;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use yapp_client_core::call::{
    BoxFuture, CallError, CallEvent, CallEvents, DirectNews, DirectTry, DirectWay,
};

use crate::even::EvenVoices;
use crate::headless::Hear;
use crate::noise::Chain;
use crate::own_volumes::OwnVolumes;
use gate::{Gate, Route};
use path::Path;
use pulse::{Pulse, Turn, beats};
use sdp::Addresses;
use switch::{Want, Way};

/// How long a connection that ends still brings your voice, so they can change to the
/// media server's copy first.
const LEAVING: Duration = Duration::from_millis(100);

/// How often it's checked that nothing but their voice comes.
const STRANGERS: Duration = Duration::from_secs(1);

/// How long some things may take.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Patience {
    /// How long a direct connection goes on while the room is connecting again. That someone
    /// left, was removed or blocked comes from YAPP's server and ends it all the same, and so
    /// it tells the app of someone muted for everyone. But that theirs keeps to it is for the
    /// media server to say, which it can't then, and nothing comes at all if this device is
    /// offline. Most reconnects take a few seconds; the server waits 30 before it ends the
    /// call of a device that's gone, and this is well within that.
    without_room: Duration,
    /// How long a try waits for someone who isn't in the room yet: they took their seat, and
    /// are still connecting.
    for_them: Duration,
}

impl Default for Patience {
    fn default() -> Patience {
        Patience {
            without_room: Duration::from_secs(10),
            for_them: Duration::from_secs(10),
        }
    }
}

/// Sets libwebrtc's part of the noise suppression on a microphone track.
pub(crate) type SetTrackChain = fn(&LocalAudioTrack, Chain);

/// A call's direct connection, if it has one, and which way each person is heard. Cheap
/// to clone.
#[derive(Clone)]
pub(crate) struct Direct(Arc<Inner>);

/// The call it goes beside.
pub(crate) struct Beside {
    /// Your microphone.
    pub(crate) source: RtcAudioSource,
    pub(crate) voices: Arc<EvenVoices>,
    pub(crate) own_volumes: Arc<OwnVolumes>,
    /// Headless only: gets what is heard.
    pub(crate) hear: Option<Hear>,
    /// Devices only.
    pub(crate) set_chain: Option<SetTrackChain>,
    pub(crate) events: CallEvents,
    pub(crate) patience: Patience,
}

struct Inner {
    call: Beside,
    /// Someone came into the room, or it's back.
    arrived: Notify,
    /// libwebrtc is called with this held, so its callbacks never take it.
    state: Mutex<State>,
}

struct State {
    sending: bool,
    deafened: bool,
    /// The media server lets you speak.
    may_speak: bool,
    /// Your microphone is in its room.
    in_the_room: bool,
    /// You talk aside: it has a track of its own in the room, for those you chose, and
    /// nobody else is to hear it.
    aside: bool,
    /// Who sends your voice is being changed: the tracks follow once that's done.
    waits: bool,
    /// Your voice is for nobody in the call.
    withheld: bool,
    /// The call is over.
    stopped: bool,
    /// The room is connecting again: who isn't in it now may still be.
    reconnecting: bool,
    /// How often it did.
    outages: u64,
    chain: Option<Chain>,
    people: HashMap<String, Person>,
    /// Who is in the room, with a microphone or without: nobody else may learn this
    /// device's addresses.
    present: HashSet<String>,
    current: Option<Live>,
    /// Each connection that still sends, the ones that are ending too, and to whom.
    sending_on: Vec<(String, Weak<Path>)>,
    /// Whether those are handed what you say, and so is one that begins.
    active: bool,
}

/// Someone who is in the call, or was.
#[derive(Default)]
struct Person {
    route: Arc<Route>,
    /// Their microphone is in the room.
    here: bool,
    /// What addresses they named in this call.
    addresses: Arc<Mutex<Addresses>>,
}

/// Someone in the room, as it says itself.
pub(crate) struct Present {
    pub(crate) identity: String,
    /// Their microphone is there, too.
    pub(crate) microphone: bool,
}

/// The direct connection there is.
struct Live {
    the_try: DirectTry,
    identity: String,
    path: Arc<Path>,
    route: Arc<Route>,
    works: bool,
    watch: JoinHandle<()>,
}

impl Direct {
    pub(crate) fn new(call: Beside) -> Direct {
        Direct(Arc::new(Inner {
            call,
            arrived: Notify::new(),
            state: Mutex::new(State {
                sending: false,
                deafened: false,
                may_speak: true,
                in_the_room: true,
                aside: false,
                waits: false,
                withheld: false,
                stopped: false,
                reconnecting: false,
                outages: 0,
                chain: None,
                people: HashMap::new(),
                present: HashSet::new(),
                current: None,
                sending_on: Vec::new(),
                active: true,
            }),
        }))
    }

    /// What sends `source` directly where there's no call around it.
    #[cfg(test)]
    pub(crate) fn alone(source: RtcAudioSource) -> Direct {
        use yapp_client_core::call::PersonVolumes;
        Direct::new(Beside {
            source,
            voices: Arc::default(),
            own_volumes: Arc::new(OwnVolumes::new(false, PersonVolumes::new())),
            hear: None,
            set_chain: None,
            events: CallEvents::channel().0,
            patience: Patience::default(),
        })
    }

    /// Sends your voice directly, too, or silence.
    pub(crate) fn send(&self, send: bool) {
        let mut state = self.lock();
        state.sending = send;
        self.carry_out_sending(&mut state);
    }

    fn carry_out_sending(&self, state: &mut State) {
        if state.waits {
            return;
        }
        let send = state.sends();
        state.each_sending(|path| path.send(send));
        if send {
            // Unmuting may put libwebrtc's own processing back to what a track began with.
            self.carry_out_chain(state);
        }
    }

    /// Your microphone is in the media server's room, or out of it: then the app says that
    /// nobody hears you, and nobody does.
    pub(crate) fn in_the_room(&self, there: bool) {
        let mut state = self.lock();
        state.in_the_room = there;
        self.carry_out_sending(&mut state);
    }

    /// While you talk `aside` nothing of you goes out directly, to nobody: whoever is to
    /// hear it gets it through the room.
    pub(crate) fn aside(&self, aside: bool) {
        let mut state = self.lock();
        state.aside = aside;
        self.carry_out_sending(&mut state);
    }

    /// Libwebrtc may have whoever asks anything of it wait from now on, or not any more. Until
    /// then the microphone's gate alone keeps you silent, which it does at once.
    pub(crate) fn waits(&self, waits: bool) {
        let mut state = self.lock();
        state.waits = waits;
        self.carry_out_sending(&mut state);
    }

    /// Whether what you say is handed to any direct connection there is, once this comes back
    /// ([`crate::call`]'s `handing`), or to one that begins later: it waits. False if one
    /// couldn't be told.
    pub(crate) fn set_active(&self, active: bool) -> bool {
        // Not under the lock, which the app takes.
        let paths: Vec<_> = {
            let mut state = self.lock();
            state.active = active;
            let paths = state.sending_on.iter();
            paths.filter_map(|(_, path)| path.upgrade()).collect()
        };
        paths.iter().all(|path| path.set_active(active))
    }

    /// While your voice is for nobody in the call nothing of you goes out directly either.
    pub(crate) fn withheld(&self, withheld: bool) {
        let mut state = self.lock();
        state.withheld = withheld;
        self.carry_out_sending(&mut state);
    }

    /// Whether your voice goes out directly, if there is a connection.
    #[cfg(test)]
    pub(crate) fn sends(&self) -> bool {
        self.lock().sends()
    }

    /// Whether the microphone of `identity` is in the room, as far as was said here.
    #[cfg(test)]
    pub(crate) fn knows_the_voice_of(&self, identity: &str) -> bool {
        let state = self.lock();
        state.people.get(identity).is_some_and(|person| person.here)
    }

    /// What sends your voice directly, and theirs as it comes, played or not.
    #[cfg(test)]
    pub(crate) fn ends(&self) -> (RtpSender, RtcAudioTrack) {
        let state = self.lock();
        state.current.as_ref().expect("a connection").path.ends()
    }

    /// Plays what comes directly, or not.
    pub(crate) fn deafen(&self, deafened: bool) {
        let mut state = self.lock();
        state.deafened = deafened;
        for person in state.people.values() {
            person.hush(deafened);
        }
    }

    /// libwebrtc's part of the noise suppression changed. All of a device's tracks share
    /// one, and the last one set decides: so they're all set alike.
    pub(crate) fn set_chain(&self, chain: Chain) {
        let mut state = self.lock();
        state.chain = Some(chain);
        self.carry_out_chain(&mut state);
    }

    fn carry_out_chain(&self, state: &mut State) {
        if let (Some(set), Some(chain)) = (self.0.call.set_chain, state.chain) {
            state.each_sending(|path| set(path.ours(), chain));
        }
    }

    /// The voice of `identity` comes from the media server, in `track`: evened out, and
    /// heard at `own` percent unless it's heard directly.
    pub(crate) fn relayed(&self, identity: &str, track: &RtcAudioTrack, own: Arc<AtomicU8>) {
        let mut state = self.lock();
        let deafened = state.deafened;
        let person = state.people.entry(identity.to_owned()).or_default();
        person.here = true;
        person.hush(deafened);
        let voices = &self.0.call.voices;
        let voice = Box::new(voices.voice(identity, own));
        let gate = Box::new(Gate::new(person.route.clone(), Way::Relay, voice));
        #[cfg(test)]
        let gate = voices.seen(gate);
        track.set_playout_processor(gate);
    }

    /// `hear`, for the voice of `identity` as it comes from the media server.
    pub(crate) fn relay_ear(&self, identity: &str, hear: Hear) -> Hear {
        let mut state = self.lock();
        let person = state.people.entry(identity.to_owned()).or_default();
        person.route.ear(Way::Relay, hear)
    }

    /// The microphone of `identity` left the room: they left, or may not speak any more.
    /// Nothing is heard of them directly from here on. While the room is connecting again
    /// it says so of everyone, which means nothing yet ([`Direct::reconnected`]).
    pub(crate) fn gone(&self, identity: &str) {
        let mut state = self.lock();
        if state.reconnecting {
            return;
        }
        if let Some(person) = state.people.get_mut(identity) {
            person.here = false;
            person.hush(true);
        }
        self.over_with(&mut state, identity);
    }

    /// The room is connecting again. A direct connection goes on for a while
    /// ([`Patience::without_room`]): it may be the only way they are heard meanwhile.
    pub(crate) fn reconnecting(&self) {
        let outage = {
            let mut state = self.lock();
            state.reconnecting = true;
            state.outages += 1;
            state.outages
        };
        let direct = self.clone();
        yapp_client_core::spawning::spawn(async move {
            tokio::time::sleep(direct.0.call.patience.without_room).await;
            let mut state = direct.lock();
            if state.reconnecting && state.outages == outage {
                direct.over(&mut state);
            }
        });
    }

    /// `identity` is in the room now.
    pub(crate) fn joined(&self, identity: &str) {
        self.lock().present.insert(identity.to_owned());
        self.0.arrived.notify_waiters();
    }

    /// Waits until `identity` is in the room, for a while. Whether they are is for
    /// [`Direct::begin`] to say.
    async fn arrival(&self, identity: &str) {
        let here = async {
            loop {
                let arrived = self.0.arrived.notified();
                if self.lock().has(identity) {
                    return;
                }
                arrived.await;
            }
        };
        let _ = tokio::time::timeout(self.0.call.patience.for_them, here).await;
    }

    /// What the direct connection there is can be measured by.
    pub(crate) fn measure(&self) -> Option<Measure> {
        let state = self.lock();
        let live = state.current.as_ref()?;
        Some(Measure {
            path: live.path.clone(),
            route: live.route.clone(),
            identity: live.identity.clone(),
        })
    }

    /// `identity` left the room, whether or not their microphone was in it. As with
    /// [`Direct::gone`], that means nothing yet while the room is connecting again.
    pub(crate) fn left(&self, identity: &str) {
        self.gone(identity);
        let mut state = self.lock();
        if !state.reconnecting {
            state.present.remove(identity);
            self.over_with(&mut state, identity);
        }
    }

    /// The room is back, with `present` in it.
    pub(crate) fn reconnected(&self, present: &[Present]) {
        let mut state = self.lock();
        state.reconnecting = false;
        state.present = present.iter().map(|p| p.identity.clone()).collect();
        let away = (state.current.as_ref())
            .map(|live| live.identity.clone())
            .filter(|identity| !state.present.contains(identity));
        let speaks = |identity: &str| {
            present
                .iter()
                .any(|p| p.microphone && p.identity == identity)
        };
        let gone: Vec<String> = (state.people.iter())
            .filter(|(identity, person)| person.here && !speaks(identity))
            .map(|(identity, _)| identity.clone())
            .chain(away)
            .collect();
        drop(state);
        self.0.arrived.notify_waiters();
        for identity in gone {
            self.gone(&identity);
        }
    }

    /// Whether the media server lets you speak: if not, nor do you directly.
    pub(crate) fn may_speak(&self, may: bool) {
        let mut state = self.lock();
        state.may_speak = may;
        self.carry_out_sending(&mut state);
        if !may {
            self.over(&mut state);
        }
    }

    /// The call is over, and this with it, for good and without a wait.
    pub(crate) fn stop(&self) {
        let mut state = self.lock();
        state.stopped = true;
        self.carry_out_sending(&mut state);
        if let Some(live) = state.current.take() {
            live.watch.abort();
            live.path.say_leaving();
        }
    }

    /// Makes `the_try`'s connection with `identity`, in place of any before it. If it can't,
    /// the one before stays as it is.
    fn begin(
        &self,
        the_try: DirectTry,
        identity: &str,
    ) -> Result<(Arc<Path>, Arc<Mutex<Addresses>>), CallError> {
        let mut state = self.lock();
        if state.stopped {
            return Err(CallError::Direct("the call is over".into()));
        }
        if !state.may_speak {
            return Err(CallError::Direct("you may not speak here".into()));
        }
        if !state.has(identity) {
            return Err(not_here());
        }
        let (deafened, sends, active) = (state.deafened, state.sends(), state.active);
        let person = state.people.entry(identity.to_owned()).or_default();
        // Not heard until their microphone is in the room.
        person.hush(deafened);
        let (route, addresses) = (person.route.clone(), person.addresses.clone());
        // As loud as through the media server, and silent if you've muted them for yourself.
        let own = self.0.call.own_volumes.plays_at(identity);
        let audible = own.clone();
        let voice = Box::new(self.0.call.voices.voice(identity, own));
        let gate = Gate::new(route.clone(), Way::Direct, voice);
        let ear = self.0.call.hear.clone().map(|hear| {
            let hear = route.ear(Way::Direct, unless_silent(audible, hear));
            (identity.to_owned(), hear)
        });
        let path = Path::new(self.0.call.source.clone(), sends, active, gate, ear)?;
        let path = Arc::new(path);
        if let Some(before) = state.current.take() {
            before.end();
        }
        let sending_to = (identity.to_owned(), Arc::downgrade(&path));
        state.sending_on.push(sending_to);
        self.carry_out_chain(&mut state);
        let watch = yapp_client_core::spawning::spawn(self.clone().watch(
            the_try,
            path.clone(),
            route.clone(),
        ));
        state.current = Some(Live {
            the_try,
            identity: identity.to_owned(),
            path: path.clone(),
            route,
            works: false,
            watch,
        });
        Ok((path, addresses))
    }

    /// The microphone's track is only now part of a connection, with processing of its own.
    fn described(&self) {
        self.carry_out_chain(&mut self.lock());
    }

    /// Passes on how a step of `the_try` went. One that failed ends it, and one that was
    /// given up meanwhile came to nothing: its addresses aren't for sending any more.
    fn stepped<T>(&self, the_try: DirectTry, step: Result<T, CallError>) -> Result<T, CallError> {
        let mut state = self.lock();
        let Some(live) = state.live(the_try) else {
            return Err(given_up());
        };
        let identity = live.identity.clone();
        let step = match state.has(&identity) {
            true => step,
            false => Err(not_here()),
        };
        match &step {
            // Their part may have changed it again.
            Ok(_) => self.carry_out_chain(&mut state),
            Err(_) => state.current.take().into_iter().for_each(Live::end),
        }
        step
    }

    /// Follows a connection until it's over.
    async fn watch(self, the_try: DirectTry, path: Arc<Path>, route: Arc<Route>) {
        let strangers = async {
            loop {
                tokio::time::sleep(STRANGERS).await;
                if path.has_strangers().await {
                    tracing::warn!("a direct connection brought more than a voice");
                    return;
                }
            }
        };
        tokio::select! {
            () = self.beat(the_try, &path, &route) => {}
            () = strangers => {}
        }
        let mut state = self.lock();
        if state.live(the_try).is_some() {
            self.over(&mut state);
        }
    }

    /// Says this side is there, and listens whether the other is, until it's over.
    async fn beat(&self, the_try: DirectTry, path: &Path, route: &Route) {
        let mut pulse = Pulse::new(Instant::now());
        let mut beats = beats();
        while !path.is_over() {
            let look_by = pulse.look_by(path.last_beat());
            let quiet = async {
                match look_by {
                    Some(at) => tokio::time::sleep_until(at.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = beats.tick() => path.beat(),
                () = quiet => {}
            }
            // The relay may have taken over after this side said that it's quiet, or before.
            let took_over = route.took_over() && pulse.distrust();
            // Read before the clock: a beat that comes in between isn't in the future.
            let last = path.last_beat();
            let turn = pulse.look(Instant::now(), last);
            match turn {
                Some(Turn::Unreached) => return,
                Some(Turn::Works) => self.turned(the_try, true),
                Some(Turn::Quiet) => self.turned(the_try, false),
                None if took_over => self.turned(the_try, false),
                None => {}
            }
        }
    }

    /// The connection of `the_try` works now, or not.
    fn turned(&self, the_try: DirectTry, works: bool) {
        let mut state = self.lock();
        let Some(live) = state.live(the_try) else {
            return;
        };
        live.works = works;
        if !works {
            live.route.want(Want::RelayAtOnce);
        }
        let news = if works {
            DirectNews::Works
        } else {
            DirectNews::Quiet
        };
        self.0.call.events.send(CallEvent::Direct(the_try, news));
    }

    /// Ends the current connection by itself, and says so.
    fn over(&self, state: &mut State) {
        if let Some(live) = state.current.take() {
            let the_try = live.the_try;
            live.end();
            let news = CallEvent::Direct(the_try, DirectNews::Over);
            self.0.call.events.send(news);
        }
    }

    /// Ends the current connection if it's with `identity`. They may have been removed: no
    /// connection sends them your voice from here on, one that is ending already included.
    fn over_with(&self, state: &mut State, identity: &str) {
        state.silence(|to| to == identity);
        if state
            .current
            .as_ref()
            .is_some_and(|live| live.identity == identity)
        {
            self.over(state);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    fn tap(&self, identity: &str, tap: gate::Tap) {
        let mut state = self.lock();
        let person = state.people.entry(identity.to_owned()).or_default();
        *person.route.tap.lock().unwrap() = Some(tap);
    }
}

impl DirectWay for Direct {
    fn arrives(&self, identity: &str) -> BoxFuture<'static, ()> {
        let (direct, identity) = (self.clone(), identity.to_owned());
        Box::pin(async move { direct.arrival(&identity).await })
    }

    fn offer(
        &self,
        the_try: DirectTry,
        identity: &str,
    ) -> BoxFuture<'static, Result<String, CallError>> {
        let (direct, identity) = (self.clone(), identity.to_owned());
        Box::pin(async move {
            let (path, _) = direct.begin(the_try, &identity)?;
            let offer = path.offer(|| direct.described()).await;
            direct.stepped(the_try, offer)
        })
    }

    fn answer(
        &self,
        the_try: DirectTry,
        identity: &str,
        offer: String,
    ) -> BoxFuture<'static, Result<String, CallError>> {
        let (direct, identity) = (self.clone(), identity.to_owned());
        Box::pin(async move {
            let (path, addresses) = direct.begin(the_try, &identity)?;
            let described = || direct.described();
            let answer = path.answer(&offer, &addresses, described).await;
            direct.stepped(the_try, answer)
        })
    }

    fn accept(
        &self,
        the_try: DirectTry,
        answer: String,
    ) -> BoxFuture<'static, Result<(), CallError>> {
        let direct = self.clone();
        Box::pin(async move {
            let (path, addresses) = {
                let mut state = direct.lock();
                let live = state.live(the_try).ok_or_else(given_up)?;
                let (path, identity) = (live.path.clone(), live.identity.clone());
                // Taking the answer sends packets to them.
                if !state.has(&identity) {
                    return Err(not_here());
                }
                let person = state.people.entry(identity).or_default();
                (path, person.addresses.clone())
            };
            let accepted = path.accept(&answer, &addresses).await;
            direct.stepped(the_try, accepted)
        })
    }

    fn listen(&self, the_try: DirectTry, directly: bool) {
        let mut state = self.lock();
        if let Some(live) = state.live(the_try) {
            match directly {
                true if live.works => live.route.want(Want::Direct),
                // It just went quiet: the news of it is on its way.
                true => {}
                false => live.route.want(Want::Relay),
            }
        }
    }

    fn close(&self) {
        if let Some(live) = self.lock().current.take() {
            live.end();
        }
    }

    fn cut(&self, identity: Option<&str>) {
        let mut state = self.lock();
        let with = |of: &str| identity.is_none_or(|identity| identity == of);
        state.silence(with);
        if let Some(live) = state.current.take_if(|live| with(&live.identity)) {
            live.end();
        }
    }
}

/// A direct connection, to be measured.
pub(crate) struct Measure {
    path: Arc<Path>,
    route: Arc<Route>,
    identity: String,
}

/// Its numbers, as libwebrtc has them.
pub(crate) struct Measured {
    pub(crate) stats: Vec<RtcStats>,
    /// Who it's with, and their voice's track.
    pub(crate) identity: String,
    pub(crate) track: String,
    /// They're heard by it now.
    pub(crate) heard: bool,
}

impl Measure {
    pub(crate) async fn read(self) -> Measured {
        Measured {
            stats: self.path.stats().await,
            track: self.path.their_track(),
            heard: self.route.hears() == Way::Direct,
            identity: self.identity,
        }
    }
}

impl State {
    /// Whether `identity` is in the call, as far as the room can say now.
    fn has(&self, identity: &str) -> bool {
        !self.reconnecting && self.present.contains(identity)
    }

    /// Whether your voice goes out.
    fn sends(&self) -> bool {
        let elsewhere = self.aside || self.withheld;
        self.sending && self.may_speak && self.in_the_room && !elsewhere && !self.stopped
    }

    /// Nothing of you goes to whom it `concerns` any more, for good.
    fn silence(&mut self, concerns: impl Fn(&str) -> bool) {
        self.sending_on.retain(|(to, path)| {
            let concerned = concerns(to);
            if concerned && let Some(path) = path.upgrade() {
                path.send(false);
            }
            !concerned
        });
    }

    /// The connection, if it's still that of `the_try`.
    fn live(&mut self, the_try: DirectTry) -> Option<&mut Live> {
        self.current.as_mut().filter(|live| live.the_try == the_try)
    }

    fn each_sending(&mut self, f: impl Fn(&Path)) {
        self.sending_on.retain(|(_, path)| {
            let path = path.upgrade();
            path.iter().for_each(|path| f(path));
            path.is_some()
        });
    }
}

impl Person {
    /// Nothing of them is heard directly while you're deafened or they aren't here.
    fn hush(&self, hushed: bool) {
        self.route.hush(hushed || !self.here);
    }
}

impl Live {
    /// Ends the connection, once each side hears the other through the media server.
    fn end(self) {
        self.watch.abort();
        self.route.want(Want::RelayAtOnce);
        self.path.say_leaving();
        let path = self.path;
        yapp_client_core::spawning::spawn(async move {
            tokio::time::sleep(LEAVING).await;
            drop(path);
        });
    }
}

/// `hear`, while what it hears plays at more than nothing.
fn unless_silent(plays_at: Arc<AtomicU8>, hear: Hear) -> Hear {
    Arc::new(move |who: &str, samples: &[i16]| {
        if plays_at.load(Ordering::Relaxed) > 0 {
            hear(who, samples);
        }
    })
}

fn not_here() -> CallError {
    CallError::Direct("they aren't in the call".into())
}

fn given_up() -> CallError {
    CallError::Direct("it was given up".into())
}
