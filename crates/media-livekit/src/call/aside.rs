//! Talking aside: a few people in the call hear you, and nobody else
//! (docs/plans/2026-12-22-side-talk.md).
//!
//! What you say to them goes into a second microphone track, and the media server hands
//! that only to those on a list it gets from here. In what order things happen is all of
//! it:
//!
//! 1. A list by which everyone may have your usual tracks, and nothing else.
//! 2. Once that holds, the second track, muted. It isn't on the list, so nobody gets it.
//! 3. A list with it on, for those you chose. Once that holds, you can talk ([`turns`]).
//!
//! From the first list on there always is one, for the rest of the call: without, everyone
//! may have everything. So whoever comes, and every new track of yours, has to go on it at
//! once.
//!
//! Someone who isn't chosen any more goes off the list at once, and nothing goes into the
//! second track until the media server is sure to know. Someone new comes on it only after
//! a silence, so they get nothing that was said before. The same after a lost connection:
//! the list first. The SDK puts the second track back into the room by itself then, for
//! anyone to have until it has sent the list it had: that one goes, and another comes.

mod turns;

use std::collections::BTreeSet;
use std::future::pending;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use livekit::participant::ParticipantTrackPermission;
use livekit::prelude::*;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use yapp_client_core::call::{Aside as Wish, AsideWay, BoxFuture, CallEvent, CallEvents};

use super::microphone::Microphone;
use super::microphone_publish_options;
use crate::asides;
use crate::direct::Direct;
use crate::taking_out::take_out;
use turns::{Turns, Way};

/// The waits before another try to send a list or the track, the last one again and again.
const WAITS: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(4),
];

/// Looked at this often even if nothing happens, once there's a list.
const NOW_AND_THEN: Duration = Duration::from_secs(1);

/// What talks aside in a call, until dropped.
pub(super) struct Aside {
    /// Changed only while holding `turns`, so nobody goes by the one before after that.
    wish: watch::Sender<Wish>,
    turns: SharedTurns,
    task: JoinHandle<()>,
}

type SharedTurns = Arc<Mutex<Turns>>;

fn lock(turns: &SharedTurns) -> MutexGuard<'_, Turns> {
    turns.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Aside {
    pub(super) fn new(
        room: Arc<Room>,
        microphone: Microphone,
        direct: Direct,
        events: CallEvents,
    ) -> Self {
        let (wish, wished) = watch::channel(Wish::default());
        let turns = Arc::new(Mutex::new(Turns::new(microphone.clone(), direct)));
        let talk = Talk {
            turns: turns.clone(),
            room,
            microphone,
            events,
            wish: Wish::default(),
            told: None,
            known: None,
            may_have: BTreeSet::new(),
            ours: None,
            telling: Job::default(),
            placing: Job::default(),
            said: AsideWay::Off,
        };
        let task = yapp_client_core::spawning::spawn(talk.go_on(wished));
        Aside { wish, turns, task }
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

    pub(super) fn stop(&self) {
        self.task.abort();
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

/// What became of the second track.
enum Placed {
    /// It's in the room, by this id, over that connection.
    In(String, ParticipantSid),
    NotIn,
    /// The ordinary microphone comes first.
    NotYet,
    /// Those that had no business there were taken out.
    Cleared,
}

struct Talk {
    room: Arc<Room>,
    microphone: Microphone,
    events: CallEvents,
    turns: SharedTurns,
    wish: Wish,
    /// The last list sent over this connection. Before the first, none was needed.
    told: Option<List>,
    /// The one the media server is sure to go by.
    known: Option<List>,
    /// Whoever may have the second track by any list it may still go by.
    may_have: BTreeSet<String>,
    ours: Option<Ours>,
    telling: Job<bool>,
    placing: Job<Placed>,
    said: AsideWay,
}

impl Talk {
    async fn go_on(mut self, mut wished: watch::Receiver<Wish>) {
        // Nothing to look after in a call where nobody is talked to aside.
        if wished.wait_for(|wish| !wish.to.is_empty()).await.is_err() {
            return;
        }
        let mut happens = self.room.subscribe();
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
                () = tokio::time::sleep(wait) => {}
            }
        }
    }

    fn happened(&mut self, event: &RoomEvent) {
        match event {
            RoomEvent::LocalTrackSubscribed { track } => {
                if let Some(ours) = &mut self.ours {
                    ours.taken |= track.sid().as_str() == ours.sid;
                }
            }
            // What was sent over the connection before may be lost.
            RoomEvent::Reconnecting | RoomEvent::Reconnected => {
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
        let me = self.room.local_participant();
        let connected = self.room.connection_state() == ConnectionState::Connected;
        let here = me.track_publications();
        if let Some(ours) = &self.ours
            && connected
            && (ours.session != me.sid() || !here.keys().any(|sid| sid.as_str() == ours.sid))
        {
            self.ours = None;
            self.may_have.clear();
        }
        let wanted = !self.wish.to.is_empty() && self.microphone.may_speak();
        let way = self.way(connected && wanted && self.wish.may_talk);
        let mut wait = NOW_AND_THEN;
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
        if connected {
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

    fn say(&mut self, way: Way, wanted: bool, is_aside: bool) {
        let now = match way.there && way.theirs_alone {
            _ if !wanted => AsideWay::Off,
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
        let people = self.room.remote_participants();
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
        self.may_have.extend(list.chosen());
        self.told = Some(list.clone());
        let me = me.clone();
        self.telling.under_way = Some(Box::pin(async move {
            let _ = me
                .set_track_subscription_permissions(false, list.permissions())
                .await;
            has_heard(&me).await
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
        let ours = self.ours.as_ref().filter(|_| wanted).map(|ours| &ours.sid);
        let strays: Vec<TrackSid> = (me.track_publications().into_values())
            .filter(asides::is_ours)
            .map(|publication| publication.sid())
            .filter(|sid| ours.is_none_or(|ours| sid.as_str() != ours))
            .collect();
        if !strays.is_empty() {
            self.ours = self.ours.take().filter(|_| wanted);
            let me = me.clone();
            self.placing.under_way = Some(Box::pin(async move {
                for sid in &strays {
                    take_out(&me, sid).await;
                }
                Placed::Cleared
            }));
        } else if wanted && ours.is_none() && self.known.is_some() && self.placing.may_begin(now) {
            let (me, session) = (me.clone(), me.sid());
            let (room, microphone) = (self.room.clone(), self.microphone.clone());
            self.placing.under_way = Some(Box::pin(async move {
                if !microphone.is_announced(&room).await || me.sid() != session {
                    return Placed::NotYet;
                }
                let track = LocalTrack::Audio(microphone.new_aside());
                match me.publish_track(track, microphone_publish_options()).await {
                    Ok(publication) if me.sid() == session => {
                        Placed::In(publication.sid().to_string(), session)
                    }
                    // Reconnected meanwhile: it's a stray.
                    Ok(_) => Placed::NotIn,
                    Err(e) => {
                        tracing::warn!(error = %e, "couldn't publish the track for talking aside");
                        Placed::NotIn
                    }
                }
            }));
        }
    }

    fn placed(&mut self, placed: Placed) {
        match placed {
            Placed::In(sid, session) => {
                self.placing.ended(true);
                self.microphone.aside_is_in();
                self.may_have.clear();
                self.ours = Some(Ours {
                    sid,
                    session,
                    taken: false,
                });
            }
            Placed::NotIn => self.placing.ended(false),
            Placed::NotYet => {
                self.placing.under_way = None;
                self.placing.not_before = Some(Instant::now() + NOT_YET);
            }
            Placed::Cleared => self.placing.under_way = None,
        }
    }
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
