//! Passes from before someone may send less (T66). A pass says what held when it was
//! made, and the media server goes by it whenever someone connects with it. It voids
//! passes only by taking out whoever is connected, which would cut off someone who
//! listens quietly. So whoever stays connected keeps their place, and their older passes
//! end as soon as they're gone from the room, or there by another connection than the
//! one the media server was told about. Everyone of whom there may be such a pass is looked
//! at every so often, and at once when the media server says that they came in
//! ([`OlderPasses::came`]).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use time::OffsetDateTime;
use tokio::sync::Notify;

use super::{Connection, MediaBackend, MediaSource, Occupant, sources, within};
use crate::app::AppState;
use crate::hub::Hub;

/// How long a pass from before can still let someone in: ours for a minute
/// ([`super::GRANT_TTL`]), then what LiveKit renewed it to for whoever used it, ten more
/// (measured on 1.14).
pub(super) const LIVE_FOR: Duration = Duration::from_secs(11 * 60);
/// How often whoever holds one is looked at ([`crate::app::Config::older_passes_look`]).
pub(crate) const LOOK_EVERY: Duration = Duration::from_secs(1);

/// Those who may hold a pass that says more than they may send.
#[derive(Debug, Default)]
pub(crate) struct OlderPasses {
    held: Mutex<HashMap<Occupant, Held>>,
    /// Those of them who came into their room since the last look.
    came: Mutex<HashSet<Occupant>>,
    /// Rung when someone did.
    look_now: Notify,
}

#[derive(Debug, Clone)]
struct Held {
    /// What the passes may say.
    could: Vec<MediaSource>,
    /// None was made after this.
    since: OffsetDateTime,
    told: Told,
}

/// Whether the media server was told that they may send less.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Told {
    NotYet,
    /// They weren't there.
    Gone,
    /// It holds this connection to it.
    Of(Connection),
}

/// What to do about someone's older passes.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Wait,
    Tell,
    /// Void them, taking out whoever came in with one.
    End,
}

fn step(told: &Told, there: Option<&Connection>) -> Step {
    match (told, there) {
        (Told::NotYet, Some(_)) => Step::Tell,
        (Told::Of(told), Some(now)) if told == now => Step::Wait,
        _ => Step::End,
    }
}

impl OlderPasses {
    /// `who` may send less from now on; passes made until `now` may say `could`.
    pub(super) fn hold(&self, who: &Occupant, could: &[MediaSource], now: OffsetDateTime) {
        let mut all = self.all();
        // What passes from before an earlier change said still counts.
        let mut said = all.remove(who).map_or_else(Vec::new, |held| held.could);
        said.extend(
            could
                .iter()
                .filter(|s| !said.contains(s))
                .copied()
                .collect::<Vec<_>>(),
        );
        let held = Held {
            could: said,
            since: now,
            told: Told::NotYet,
        };
        all.insert(who.clone(), held);
    }

    /// The media server says that `who` came into their room. Whether by an older pass is
    /// seen by looking, so it may say so late, twice or of anyone.
    pub(super) fn came(&self, who: Occupant) {
        if self.all().contains_key(&who) {
            self.just_came().insert(who);
            self.look_now.notify_one();
        }
    }

    /// `who` was taken out, their passes voided.
    pub(super) fn ended(&self, who: &Occupant) {
        self.all().remove(who);
    }

    /// The media server holds `who` to it on `connection`; `None` if they weren't there.
    pub(super) fn told(&self, who: &Occupant, connection: Option<Connection>) {
        if let Some(held) = self.all().get_mut(who) {
            held.told = connection.map_or(Told::Gone, Told::Of);
        }
    }

    /// End the passes of whoever left or came back since: of `these`, or of everyone. What
    /// fails is tried again at the next look at everyone.
    async fn look(
        &self,
        media: &dyn MediaBackend,
        hub: &Hub,
        now: OffsetDateTime,
        these: Option<&HashSet<Occupant>>,
    ) {
        for (room, everyone) in self.due(now, these) {
            let present = match media.in_room(&room).await {
                Ok(present) => present,
                Err(e) => {
                    tracing::warn!(error = %e, room, "looking for older passes failed");
                    continue;
                }
            };
            for (who, held) in everyone {
                let there = present.iter().find(|p| p.who == who);
                let there = there.map(|p| &p.connection);
                if let Err(e) = self.settle(media, hub, &who, &held, there).await {
                    tracing::warn!(error = %e, room, identity = %who.identity, "ending someone's older passes failed");
                }
            }
        }
    }

    async fn settle(
        &self,
        media: &dyn MediaBackend,
        hub: &Hub,
        who: &Occupant,
        held: &Held,
        there: Option<&Connection>,
    ) -> anyhow::Result<()> {
        let seat = who.seat();
        let rights = seat.and_then(|(user, channel)| hub.seat_rights(user, channel));
        let may = rights.map(|seat| sources(seat.rights));
        let todo = match &may {
            // A pass that says no more than they may send again does no harm.
            Some(may) if within(&held.could, may) => {
                self.forget(who, held);
                return Ok(());
            }
            Some(_) => step(&held.told, there),
            // Their seat ended, and taking them out for it may have failed.
            None => Step::End,
        };
        match todo {
            Step::Wait => {}
            Step::Tell => {
                let connection = match seat {
                    Some((user, channel)) => super::tell(media, hub, user, channel).await?,
                    None => None,
                };
                self.told(who, connection);
            }
            Step::End => {
                media.evict(who).await?;
                self.forget(who, held);
            }
        }
        Ok(())
    }

    /// Those to look at, by room, `these` or everyone: until their passes ran out.
    fn due(
        &self,
        now: OffsetDateTime,
        these: Option<&HashSet<Occupant>>,
    ) -> HashMap<String, Vec<(Occupant, Held)>> {
        let mut all = self.all();
        all.retain(|_, held| now - held.since < LIVE_FOR);
        let mut rooms: HashMap<String, Vec<_>> = HashMap::new();
        let asked_for = |who: &Occupant| these.is_none_or(|these| these.contains(who));
        for (who, held) in all.iter().filter(|(who, _)| asked_for(who)) {
            let room = rooms.entry(who.room.clone()).or_default();
            room.push((who.clone(), held.clone()));
        }
        rooms
    }

    /// Done with what was `held`, unless they may send less once more since.
    fn forget(&self, who: &Occupant, held: &Held) {
        let mut all = self.all();
        if all.get(who).is_some_and(|now| now.since == held.since) {
            all.remove(who);
        }
    }

    fn all(&self) -> std::sync::MutexGuard<'_, HashMap<Occupant, Held>> {
        self.held.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn just_came(&self) -> std::sync::MutexGuard<'_, HashSet<Occupant>> {
        self.came.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Look at `older` every so often, and at whoever just came, until shutdown.
pub(super) fn spawn_looker(state: AppState, media: Arc<dyn MediaBackend>, older: Arc<OlderPasses>) {
    tokio::spawn(async move {
        let mut look = tokio::time::interval(state.config.older_passes_look);
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = state.shutdown.cancelled() => return,
                _ = look.tick() => {
                    let now = OffsetDateTime::now_utc();
                    older.look(media.as_ref(), &state.hub, now, None).await;
                }
                () = older.look_now.notified() => {
                    let came = std::mem::take(&mut *older.just_came());
                    let now = OffsetDateTime::now_utc();
                    older.look(media.as_ref(), &state.hub, now, Some(&came)).await;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::{ChannelId, UserId};

    #[test]
    fn only_the_connection_that_was_told_keeps_its_place() {
        let (first, second) = (Connection("a".into()), Connection("b".into()));
        let told = Told::Of(first.clone());
        assert_eq!(step(&told, Some(&first)), Step::Wait);
        assert_eq!(step(&told, Some(&second)), Step::End, "came back");
        assert_eq!(step(&told, None), Step::End, "left");
        assert_eq!(step(&Told::Gone, Some(&first)), Step::End);
        assert_eq!(step(&Told::Gone, None), Step::End);
        // The media server didn't answer: whoever is there may have been all along.
        assert_eq!(step(&Told::NotYet, Some(&first)), Step::Tell);
        assert_eq!(step(&Told::NotYet, None), Step::End);
    }

    #[test]
    fn older_passes_are_looked_at_until_they_run_out() {
        let who = Occupant::of(UserId::new(), ChannelId::new());
        let now = OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
        let older = OlderPasses::default();
        older.hold(&who, &[MediaSource::Microphone], now);
        let half = Duration::from_millis(500);
        assert_eq!(older.due(now + half, None).len(), 1);
        assert_eq!(older.due(now + LIVE_FOR - half, None).len(), 1);
        assert!(older.due(now + LIVE_FOR, None).is_empty());
        assert!(older.all().is_empty(), "forgotten");
    }

    /// Most people who come into a room hold no older pass, and anyone may come in often.
    #[test]
    fn only_someone_with_an_older_pass_is_looked_at_as_they_come() {
        let (bob, kim) = (
            Occupant::of(UserId::new(), ChannelId::new()),
            Occupant::of(UserId::new(), ChannelId::new()),
        );
        let now = OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
        let older = OlderPasses::default();
        older.hold(&bob, &[MediaSource::Microphone], now);
        for _ in 0..3 {
            older.came(bob.clone());
            older.came(kim.clone());
        }
        let came = std::mem::take(&mut *older.just_came());
        assert_eq!(came, HashSet::from([bob.clone()]));
        older.hold(&kim, &[MediaSource::Microphone], now);
        let due = older.due(now, Some(&came));
        assert_eq!(due.keys().collect::<Vec<_>>(), [&bob.room], "not kim's");
    }
}
