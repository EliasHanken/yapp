//! Talking aside: a few people in the call hear you, and nobody else
//! (docs/plans/2026-12-22-side-talk.md).
//!
//! What you say to them goes into a second microphone track, and the media server hands
//! that only to those on a list it gets from here. In what order things happen is all of
//! it:
//!
//! 1. A list by which everyone may have your usual tracks, and nothing else.
//! 2. Once that holds, the second track. It isn't on the list, so nobody gets it.
//! 3. Once the media server is sure to have it for what it is ([`placing`]), and it's shut,
//!    a list with it on, for those you chose. Once that holds, you can talk ([`turns`]).
//!
//! From the first list on there always is one, for the rest of the call: without, everyone
//! may have everything. So whoever comes, and every new track of yours, has to go on it at
//! once.
//!
//! Someone who isn't chosen any more goes off the list at once, and nothing goes into the
//! second track until the media server is sure to know. Someone new comes on it only after
//! a silence, so they get nothing that was said before.
//!
//! After a lost connection the list comes first too, and twice, as the SDK may still send
//! the one from before. It puts the second track back into the room by itself then, for
//! anyone to have until it has sent the list it had: that one goes, and another comes.

mod placing;
mod turns;

use std::collections::BTreeSet;
use std::future::pending;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use livekit::participant::ParticipantTrackPermission;
use livekit::prelude::*;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use yapp_client_core::call::{
    Aside as Wish, AsideWay, BoxFuture, CallEnd, CallEvent, CallEvents, ShutsTheRoom,
};

use super::microphone::Microphone;
use crate::asides;
use crate::direct::Direct;
use crate::share::OwnSound;
use placing::{Placed, Sounds};
use turns::{Turns, Way};

/// The waits before another try to send a list or the track, the last one again and again.
const WAITS: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(4),
];

/// Whoever you chose is waited for this long to take the track, once they may. An app that
/// doesn't isn't to keep you from the others.
const TAKING: Duration = Duration::from_secs(1);

/// For so long after a reconnect the SDK may still send the list it had: it does once the
/// server has every track again, which it waits for up to 10 s.
const SENDS_ITS_OWN: Duration = Duration::from_secs(15);

/// Looked at this often even if nothing happens, once there's a list.
const NOW_AND_THEN: Duration = Duration::from_secs(1);

/// What talks aside in a call, until dropped.
pub(super) struct Aside {
    /// Changed only while holding `turns`, so nobody goes by the one before after that.
    wish: Arc<watch::Sender<Wish>>,
    turns: SharedTurns,
    task: JoinHandle<()>,
    /// Hands what you say to whom it's for ([`super::handing`]).
    hands_over: JoinHandle<()>,
}

type SharedTurns = Arc<Mutex<Turns>>;

fn lock(turns: &SharedTurns) -> MutexGuard<'_, Turns> {
    turns.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Aside {
    pub(super) fn new(
        room: Arc<Room>,
        microphone: Microphone,
        share: OwnSound,
        direct: Direct,
        events: CallEvents,
    ) -> Self {
        let (wish, wished) = watch::channel(Wish::default());
        let hands_over = microphone.clone().hand_over(direct.clone());
        let hands_over = yapp_client_core::spawning::spawn(hands_over);
        let turns = Arc::new(Mutex::new(Turns::new(microphone.clone(), direct)));
        let talk = Talk {
            turns: turns.clone(),
            sounds: Sounds {
                room,
                microphone,
                share,
            },
            events,
            wish: Wish::default(),
            is_needed: false,
            told: None,
            known: None,
            may_have: BTreeSet::new(),
            reconnected: None,
            ours: None,
            telling: Job::default(),
            placing: Job::default(),
            left_over: None,
            said: AsideWay::Off,
        };
        let task = yapp_client_core::spawning::spawn(talk.go_on(wished));
        Aside {
            wish: Arc::new(wish),
            turns,
            task,
            hands_over,
        }
    }

    /// It's so from now on, for what's said next too: what has to fall silent does before
    /// this returns.
    pub(super) fn set(&self, wish: Wish) {
        let mut turns = lock(&self.turns);
        let now = Instant::now();
        {
            let before = self.wish.borrow();
            if !wish.to.is_subset(&before.to) {
                turns.someone_new(now);
            } else if wish.to != before.to || !wish.may_talk {
                turns.wait();
            }
        }
        if wish.held {
            turns.key_down(now);
        }
        self.wish.send_replace(wish);
    }

    /// The key goes down, whoever says so: [`Self::set`] with it held, and nothing else new.
    pub(super) fn shuts_the_room(&self) -> ShutsTheRoom {
        let (wish, turns) = (self.wish.clone(), self.turns.clone());
        Arc::new(move || {
            let mut turns = lock(&turns);
            turns.key_down(Instant::now());
            wish.send_modify(|wish| wish.held = true);
        })
    }

    pub(super) fn stop(&self) {
        self.task.abort();
        self.hands_over.abort();
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Who may have which of your tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
struct List {
    everyone: BTreeSet<String>,
    usual: BTreeSet<String>,
    /// The second track, and whom it's for.
    aside: Option<(String, BTreeSet<String>)>,
}

impl List {
    fn chosen(&self) -> BTreeSet<String> {
        let aside = self.aside.as_ref();
        aside.map(|(_, to)| to.clone()).unwrap_or_default()
    }

    fn permissions(&self) -> Vec<ParticipantTrackPermission> {
        let chosen = self.chosen();
        let theirs = |person: &String| {
            let aside = (self.aside.iter()).filter(|_| chosen.contains(person));
            let sids = self.usual.iter().chain(aside.map(|(sid, _)| sid));
            ParticipantTrackPermission {
                participant_identity: person.clone().into(),
                allow_all: false,
                allowed_track_sids: sids.filter_map(|sid| sid.clone().try_into().ok()).collect(),
            }
        };
        self.everyone.union(&chosen).map(theirs).collect()
    }
}

/// The second track as it's in the room.
struct Ours {
    sid: String,
    /// The connection it was published over.
    session: ParticipantSid,
    /// Since when all those you chose may have it, and nobody else.
    theirs_since: Option<Instant>,
    /// Someone was seen to have it, or was waited for long enough.
    taken: bool,
}

/// Something under way with the media server, and when it may be tried next.
struct Job<T> {
    under_way: Option<BoxFuture<'static, T>>,
    failed: usize,
    not_before: Option<Instant>,
}

impl<T> Default for Job<T> {
    fn default() -> Self {
        Job {
            under_way: None,
            failed: 0,
            not_before: None,
        }
    }
}

impl<T> Job<T> {
    fn may_begin(&self, now: Instant) -> bool {
        self.under_way.is_none() && self.not_before.is_none_or(|at| at <= now)
    }

    fn ended(&mut self, well: bool) {
        self.under_way = None;
        self.failed = if well { 0 } else { self.failed + 1 };
        let waits = WAITS.get(..self.failed).unwrap_or(&WAITS);
        self.not_before = waits.last().map(|wait| Instant::now() + *wait);
    }

    async fn done(&mut self) -> T {
        match &mut self.under_way {
            Some(job) => job.await,
            None => pending().await,
        }
    }
}

/// How long the second track waits before it looks again whether it may come.
const NOT_YET: Duration = Duration::from_millis(100);

struct Talk {
    sounds: Sounds,
    events: CallEvents,
    turns: SharedTurns,
    wish: Wish,
    /// Someone was chosen in this call: from then on there's a list.
    is_needed: bool,
    /// The last list sent over this connection. Before the first, none was needed.
    told: Option<List>,
    /// The one the media server is sure to go by.
    known: Option<List>,
    /// Whoever may have the second track by any list it may still go by.
    may_have: BTreeSet<String>,
    /// When a reconnect began or ended last.
    reconnected: Option<Instant>,
    ours: Option<Ours>,
    telling: Job<bool>,
    placing: Job<Placed>,
    /// In which connection it was left over last.
    left_over: Option<ParticipantSid>,
    said: AsideWay,
}

impl Talk {
    async fn go_on(mut self, mut wished: watch::Receiver<Wish>) {
        let _end = EndsTheCall(self.events.clone());
        // Nothing to look after in a call where nobody is talked to aside.
        let begins = |wish: &Wish| !wish.to.is_empty() || wish.held;
        if wished.wait_for(begins).await.is_err() {
            return;
        }
        let mut happens = self.sounds.room.subscribe();
        let microphone = self.sounds.microphone.clone();
        loop {
            let wait = {
                let turns = self.turns.clone();
                let mut turns = lock(&turns);
                self.wish = wished.borrow_and_update().clone();
                self.look(&mut turns, Instant::now())
            };
            tokio::select! {
                biased;
                event = happens.recv() => match event {
                    Some(event) => self.happened(&event),
                    None => return,
                },
                changed = wished.changed() => if changed.is_err() {
                    return;
                },
                known = self.telling.done() => self.told(known),
                placed = self.placing.done() => self.placed(placed),
                () = microphone.handed_to_others() => {}
                () = tokio::time::sleep(wait) => {}
            }
        }
    }

    fn happened(&mut self, event: &RoomEvent) {
        match event {
            RoomEvent::LocalTrackSubscribed { track } => {
                if let Some(ours) = &mut self.ours
                    && track.sid().as_str() == ours.sid
                {
                    let after = ours.theirs_since.map(|since| since.elapsed());
                    tracing::debug!(?after, "someone takes what's for a few");
                    ours.taken = true;
                }
            }
            // What was sent over the connection before may be lost.
            RoomEvent::Reconnecting | RoomEvent::Reconnected => {
                self.reconnected = Some(Instant::now());
                self.told = None;
                self.known = None;
                self.telling = Job::default();
                self.placing.not_before = None;
            }
            _ => {}
        }
    }

    /// Does what's next, as things stand. When to look again.
    fn look(&mut self, turns: &mut Turns, now: Instant) -> Duration {
        let me = self.sounds.room.local_participant();
        let connected = self.sounds.room.connection_state() == ConnectionState::Connected;
        let here = me.track_publications();
        if let Some(ours) = &self.ours
            && connected
            && (ours.session != me.sid() || !here.keys().any(|sid| sid.as_str() == ours.sid))
        {
            self.ours = None;
            self.may_have.clear();
        }
        let wanted = !self.wish.to.is_empty() && self.sounds.microphone.may_speak();
        self.is_needed |= wanted;
        if turns.needs_another() && !self.wish.to.is_subset(&self.may_have) {
            // The one there is goes, and another comes in its place.
            self.ours = None;
            turns.has_another();
        }
        let mut way = self.way(connected && wanted && self.wish.may_talk);
        let mut wait = NOW_AND_THEN;
        if let Some(left) = self.wait_for_someone(&mut way, now) {
            wait = left;
        }
        // First, whatever else there is to do: it may have to fall silent.
        if let Some(soon) = turns.go_on(self.wish.held, way, now) {
            wait = wait.min(soon);
        }
        if turns.is_aside()
            && let Some(ours) = &mut self.ours
        {
            // Whoever wasn't there by now isn't waited for each time.
            ours.taken = true;
        }
        self.say(way, wanted, turns.is_aside());
        if connected && self.is_needed {
            self.tell(now, &me, turns.may_let_in());
            self.place(now, &me, wanted);
        }
        for at in [self.telling.not_before, self.placing.not_before]
            .into_iter()
            .flatten()
        {
            let left = at.saturating_duration_since(now);
            if !left.is_zero() {
                wait = wait.min(left);
            }
        }
        wait
    }

    fn way(&self, may: bool) -> Way {
        let (Some(ours), true) = (&self.ours, may) else {
            return Way::default();
        };
        let to = &self.wish.to;
        let has_all = |(sid, has): &(String, _)| *sid == ours.sid && to.is_subset(has);
        let known = self.known.as_ref().and_then(|list| list.aside.as_ref());
        Way {
            there: known.is_some_and(has_all),
            theirs_alone: self.may_have.is_subset(to),
            taken: ours.taken,
        }
    }

    /// Once all those you chose may have the track, someone is to take it before you're told
    /// that you can talk: what you said until then would come late. How much longer that's
    /// waited for.
    fn wait_for_someone(&mut self, way: &mut Way, now: Instant) -> Option<Duration> {
        let ours = (self.ours.as_mut()).filter(|ours| way.is_open() && !ours.taken)?;
        let since = *ours.theirs_since.get_or_insert(now);
        let left = TAKING.saturating_sub(now.saturating_duration_since(since));
        if !left.is_zero() {
            return Some(left);
        }
        tracing::debug!("nobody takes what's for a few");
        ours.taken = true;
        way.taken = true;
        None
    }

    fn say(&mut self, way: Way, wanted: bool, is_aside: bool) {
        let now = match way.is_open() && (way.taken || is_aside) {
            _ if !wanted => AsideWay::Off,
            _ if self.sounds.microphone.hands_over_late() => AsideWay::Failed,
            true if is_aside => AsideWay::Open,
            true => AsideWay::Ready,
            false if self.placing.failed.max(self.telling.failed) > WAITS.len() => AsideWay::Failed,
            false => AsideWay::GettingReady,
        };
        if std::mem::replace(&mut self.said, now) != now {
            self.events.send(CallEvent::Aside(now));
        }
    }

    /// Everyone's list as it should be now. Someone new comes on it only if they `may_come`.
    fn list(&self, me: &LocalParticipant, may_come: bool) -> List {
        let people = self.sounds.room.remote_participants();
        let there = people.keys().map(|identity| identity.as_str().to_owned());
        let myself = me.identity();
        let everyone = there.chain(self.wish.everyone.iter().cloned());
        let published = me.track_publications();
        let usual = (published.values())
            .filter(|publication| !asides::is_ours(publication))
            .map(|publication| publication.sid().to_string());
        let already = |who: &&String| may_come || self.may_have.contains(*who);
        let to = || self.wish.to.iter().filter(already).cloned().collect();
        List {
            everyone: everyone.filter(|p| p != myself.as_str()).collect(),
            usual: usual.collect(),
            aside: self.ours.as_ref().map(|ours| (ours.sid.clone(), to())),
        }
    }

    /// Sends the list if it changed, at once: one that's still being waited for is out of
    /// date.
    fn tell(&mut self, now: Instant, me: &LocalParticipant, may_come: bool) {
        let list = self.list(me, may_come);
        let is_news = self.told.as_ref() != Some(&list);
        let again = !is_news && self.known.as_ref() != Some(&list) && self.telling.may_begin(now);
        if !is_news && !again {
            return;
        }
        let chosen = list.chosen();
        let times = times(
            self.known.is_none(),
            !self.may_have.is_subset(&chosen),
            self.reconnected.map(|at| now.saturating_duration_since(at)),
        );
        self.may_have.extend(chosen);
        self.told = Some(list.clone());
        let me = me.clone();
        self.telling.under_way = Some(Box::pin(async move {
            let send = || me.set_track_subscription_permissions(false, list.permissions());
            holds(times, send, || has_heard(&me)).await
        }));
    }

    fn told(&mut self, known: bool) {
        self.telling.ended(known);
        if known && let Some(list) = &self.told {
            self.may_have = list.chosen();
            self.known = Some(list.clone());
        }
    }

    /// Has the second track in the room while it's wanted, and no other of its kind.
    fn place(&mut self, now: Instant, me: &LocalParticipant, wanted: bool) {
        if self.placing.under_way.is_some() {
            return;
        }
        let ours = self.ours.as_ref().map(|ours| ours.sid.clone());
        let is_ours = |sid: &TrackSid| ours.as_deref() == Some(sid.as_str());
        let strays: Vec<TrackSid> = (me.track_publications().into_values())
            .filter(asides::is_ours)
            .map(|publication| publication.sid())
            .filter(|sid| !wanted || !is_ours(sid))
            .collect();
        if !strays.is_empty() {
            self.ours = self.ours.take().filter(|_| wanted);
            // One that was in its own place leaves none behind.
            let wait = !strays.iter().all(is_ours);
            self.placing.under_way = Some(Box::pin(self.sounds.clone().clear(strays, wait)));
        } else if wanted && ours.is_none() && self.known.is_some() && self.placing.may_begin(now) {
            self.placing.under_way = Some(Box::pin(self.sounds.clone().place()));
        }
    }

    fn placed(&mut self, placed: Placed) {
        match placed {
            Placed::In(sid, session) => {
                self.placing.ended(true);
                self.may_have.clear();
                self.ours = Some(Ours {
                    sid,
                    session,
                    theirs_since: None,
                    taken: false,
                });
            }
            Placed::NotIn => self.placing.ended(false),
            Placed::LeftOver(session) => {
                self.placing.ended(false);
                if self.left_over.as_ref() != Some(&session) {
                    tracing::warn!("another took the place of what's for a few: all anew");
                    self.left_over = Some(session);
                    self.sounds.announce_anew();
                }
            }
            Placed::NotYet => {
                self.placing.under_way = None;
                self.placing.not_before = Some(Instant::now() + NOT_YET);
            }
            Placed::Cleared => self.placing.under_way = None,
        }
    }
}

/// If what looks after your turns fails, nothing would let the room hear you again, nor say
/// so: the call ends, and another takes its place.
struct EndsTheCall(CallEvents);

impl Drop for EndsTheCall {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.send(CallEvent::Ended(CallEnd::Lost));
        }
    }
}

/// How often a list is sent. Twice while the SDK may still send the one it had: until the
/// first holds in this connection, and for a while after a reconnect. And whenever someone
/// `goes_off` it, as theirs is the one that mustn't come last.
fn times(is_first: bool, goes_off: bool, since_reconnect: Option<Duration>) -> usize {
    let may_send_its_own = since_reconnect.is_some_and(|since| since < SENDS_ITS_OWN);
    match is_first || goes_off || may_send_its_own {
        true => 2,
        false => 1,
    }
}

/// Sends a list so many `times`, each time until the media server has heard it. Whether it
/// goes by it then.
///
/// After a reconnect the SDK (0.13) sends the list it had, in a task of its own: maybe only
/// after the first new one. By when that has been answered it's sent, so the next is the
/// last.
async fn holds<S: Future, H: Future<Output = bool>>(
    times: usize,
    send: impl Fn() -> S,
    has_heard: impl Fn() -> H,
) -> bool {
    for _ in 0..times {
        send().await;
        if !has_heard().await {
            return false;
        }
    }
    true
}

/// Whether the media server has gone by all that was sent to it before this. It takes what
/// an app sends one after the other, and answers this: usually that you may not, which is
/// as good.
async fn has_heard(me: &LocalParticipant) -> bool {
    match me.set_metadata(me.metadata()).await {
        Ok(()) | Err(RoomError::Request { .. }) => true,
        Err(e) => {
            tracing::debug!(error = %e, "no word whether the media server has the list");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// The SDK sends what it had from before when it gets to it.
    #[tokio::test]
    async fn after_a_reconnect_the_last_list_the_media_server_hears_is_ours() {
        let heard = RefCell::new(Vec::new());
        let send = || {
            heard.borrow_mut().push("ours");
            std::future::ready(())
        };
        let answers = || {
            let mut heard = heard.borrow_mut();
            if !heard.contains(&"before") {
                heard.push("before");
            }
            std::future::ready(true)
        };
        assert!(holds(2, send, answers).await);
        assert_eq!(heard.borrow().last(), Some(&"ours"));
    }

    #[test]
    fn a_list_is_sent_twice_when_an_older_one_mustnt_come_last() {
        let s = |s| Some(Duration::from_secs(s));
        assert_eq!(times(false, false, None), 1);
        assert_eq!(times(true, false, None), 2);
        assert_eq!(times(false, true, None), 2, "someone goes");
        assert_eq!(times(false, false, s(14)), 2, "just after a reconnect");
        assert_eq!(times(false, false, s(15)), 1);
    }

    #[tokio::test]
    async fn one_the_media_server_didnt_answer_doesnt_hold() {
        let sent = RefCell::new(0);
        let send = || {
            *sent.borrow_mut() += 1;
            std::future::ready(())
        };
        assert!(!holds(2, send, || std::future::ready(false)).await);
        assert_eq!(sent.into_inner(), 1);
    }

    #[tokio::test]
    async fn if_your_turns_arent_looked_after_any_more_the_call_ends() {
        let (events, mut said) = CallEvents::channel();
        let fails = EndsTheCall(events.clone());
        let failed = tokio::spawn(async move {
            let _end = fails;
            panic!("as a test");
        });
        assert!(failed.await.is_err());
        assert!(matches!(
            said.try_recv(),
            Ok(CallEvent::Ended(CallEnd::Lost))
        ));
        drop(EndsTheCall(events));
        assert!(said.try_recv().is_err(), "ended as it should");
    }
}
